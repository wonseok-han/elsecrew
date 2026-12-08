//! Model-free control initialization. No prompt, launch, or permission authority.
//! Wire source: anthropics/claude-agent-sdk-python, _internal/query.py (2026-10-06).
//! System init and launch-policy observations remain separate from this handshake.
use super::{BoundedObservation, ProviderError};
use serde::Deserialize;
use serde_json::{json, value::RawValue};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    New,
    AwaitingResponse,
    Ready,
    Failed,
    Closed,
}

pub struct InitializeExchange {
    request_id: String,
    state: State,
    models: Vec<ModelEntry>,
    hooks_applied: bool,
    default_permission_mode: bool,
    diagnostic_stage: &'static str,
}

#[derive(Deserialize)]
struct ModelEntry {
    value: String,
    #[serde(rename = "resolvedModel")]
    resolved_model: Option<String>,
    #[serde(rename = "supportsEffort")]
    supports_effort: Option<bool>,
    #[serde(rename = "supportedEffortLevels")]
    efforts: Option<Vec<String>>,
}

/// Only fixed initialization can construct this wire frame. No caller command payload.
pub struct InitializeRequest(String);
impl InitializeRequest {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

fn invalid() -> ProviderError {
    ProviderError("Claude control initialization did not match".into())
}

impl InitializeExchange {
    pub fn new(request_id: &str) -> Result<Self, ProviderError> {
        if request_id.is_empty()
            || request_id.len() > 80
            || !request_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err(invalid());
        }
        Ok(Self {
            request_id: request_id.into(),
            state: State::New,
            models: Vec::new(),
            hooks_applied: false,
            default_permission_mode: false,
            diagnostic_stage: "response state",
        })
    }
    pub fn state(&self) -> State {
        self.state
    }

    pub fn request(&mut self) -> Result<InitializeRequest, ProviderError> {
        if self.state != State::New {
            return Err(invalid());
        }
        self.state = State::AwaitingResponse;
        // SDK callback only, never an on-disk command hook. Runtime admission
        // must establish callback failure/timeout semantics before activation.
        let frame = json!({"type":"control_request","request_id":self.request_id,
            "request":{"subtype":"initialize","hooks":{"PreToolUse":[{
                "matcher":null,"hookCallbackIds":[super::claude_approval::PRE_TOOL_CALLBACK]
            }]},"skills":[]}});
        Ok(InitializeRequest(format!("{frame}\n")))
    }

    /// The transport owner routes non-response frames separately and enforces
    /// deadlines/output budgets. This method accepts exactly the pending response.
    pub fn accept_response(&mut self, input: &BoundedObservation) -> Result<(), ProviderError> {
        if self.state != State::AwaitingResponse {
            self.state = State::Failed;
            return Err(invalid());
        }
        let result = self.accept_inner(input);
        self.state = if result.is_ok() {
            State::Ready
        } else {
            State::Failed
        };
        result
    }

    fn accept_inner(&mut self, input: &BoundedObservation) -> Result<(), ProviderError> {
        self.diagnostic_stage = match input.json()?.get("type").and_then(serde_json::Value::as_str) {
            Some("system") => "startup system frame",
            Some("control_request") => "startup control request",
            Some("keep_alive") => "startup keep-alive frame",
            Some("control_response") => "control response envelope",
            _ => "unexpected startup frame",
        };
        // Orca-style stage 1: fields a newer Claude Code adds are taken as
        // they are; type, correlation id and success still have to hold.
        #[derive(Deserialize)]
        struct Envelope {
            #[serde(rename = "type")]
            kind: String,
            response: Response,
        }
        #[derive(Deserialize)]
        struct Response {
            subtype: String,
            request_id: String,
            response: Box<RawValue>,
            // SDK 0.3.220 also reports pending request lists beside the
            // result; since stage 1 they are observed, not refused.
            #[serde(default, rename = "pending_permission_requests")]
            _pending_permission_requests: Vec<serde_json::Value>,
            #[serde(default, rename = "pending_user_dialog_requests")]
            _pending_user_dialog_requests: Vec<serde_json::Value>,
        }
        let wire: Envelope = serde_json::from_slice(&input.bytes).map_err(|_| {
            if let Ok(value) = input.json() {
                if value["type"] == "control_response" {
                    self.diagnostic_stage = if value["response"]["subtype"] == "error" {
                        "provider control error response"
                    } else if value.as_object().is_some_and(|v| v.len() != 2) {
                        "control response extra envelope fields"
                    } else if value["response"].as_object().is_some_and(|v| v.len() != 3) {
                        "control response extra or missing result fields"
                    } else { "control response field types" };
                }
            }
            invalid()
        })?;
        self.diagnostic_stage = "response correlation or status";
        if wire.kind != "control_response"
            || wire.response.subtype != "success"
            || wire.response.request_id != self.request_id
            || !serde_json::from_str::<serde_json::Value>(wire.response.response.get())
                .map_err(|_| invalid())?
                .is_object()
        {
            return Err(invalid());
        }
        #[derive(Deserialize)]
        struct Capabilities {
            #[serde(default)]
            models: Vec<ModelEntry>,
            hooks_applied: Option<bool>,
            current_permission_mode: Option<String>,
        }
        self.diagnostic_stage = "model catalog shape";
        let capabilities: Capabilities = serde_json::from_str(wire.response.response.get()).map_err(|_| invalid())?;
        self.diagnostic_stage = "model catalog identifiers or efforts";
        let valid_model = |s: &str| !s.is_empty() && s.len() <= 128 && !s.starts_with('-')
            && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b,b'-'|b'_'|b'.'));
        // Orca-style stage 1: entries this app cannot show (a new effort name,
        // an odd identifier, a repeat) are left out of the catalog, not fatal.
        let mut names = std::collections::BTreeSet::new();
        let mut models = capabilities.models;
        models.truncate(128);
        models.retain(|entry| valid_model(&entry.value) && names.insert(entry.value.clone())
            && entry.resolved_model.as_deref().is_none_or(valid_model));
        for entry in &mut models {
            if let Some(levels) = &mut entry.efforts {
                let mut seen = std::collections::BTreeSet::new();
                levels.retain(|s| matches!(s.as_str(), "low"|"medium"|"high"|"xhigh"|"max") && seen.insert(s.clone()));
            }
        }
        self.models = models;
        self.hooks_applied = capabilities.hooks_applied == Some(true);
        self.default_permission_mode = capabilities.current_permission_mode.as_deref() == Some("default");
        // Keep only bounded capability/mode evidence, never account or raw response data.
        Ok(())
    }

    /// Display-only catalog. Never grants execution permission or account entitlement.
    pub fn display_models(&self) -> Vec<super::codex_preflight::CatalogModel> {
        if self.state != State::Ready { return Vec::new(); }
        self.models.iter().map(|entry| super::codex_preflight::CatalogModel {
            model: entry.value.clone(),
            is_default: entry.value == "default",
            reasoning_efforts: if entry.supports_effort == Some(true) {
                entry.efforts.clone().unwrap_or_default()
            } else { Vec::new() },
            // Show what an alias such as "opus" resolves to; never a long or
            // non-identifier vendor string, and nothing when it is the alias.
            resolved_model: entry.resolved_model.as_ref()
                .filter(|resolved| *resolved != &entry.value && !resolved.is_empty() && resolved.len() <= 128
                    && resolved.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.' | b'[' | b']')))
                .cloned(),
        }).collect()
    }

    /// Fixed local labels only; never returns provider frame contents.
    pub fn diagnostic_stage(&self) -> &'static str {
        self.diagnostic_stage
    }

    /// Orca-style stage 1: the model the person picked, resolved through the
    /// catalog when the catalog names it; otherwise it goes to the CLI as it
    /// is and the CLI decides. Hooks and mode reports are observed only.
    pub fn profile_model<'a>(&'a self, model: &'a str, _effort: Option<&str>) -> Result<&'a str, ProviderError> {
        if self.state != State::Ready { return Err(invalid()); }
        if let Some(entry) = self.models.iter().find(|entry| entry.value == model) {
            return Ok(entry.resolved_model.as_deref().unwrap_or(&entry.value));
        }
        if let Some(entry) = self.models.iter().find(|entry| entry.resolved_model.as_deref() == Some(model)) {
            return entry.resolved_model.as_deref().ok_or_else(invalid);
        }
        Ok(model)
    }

    /// The strict resolution used before stage 1, kept for its tests.
    #[cfg(test)]
    fn strict_profile_model(&self, model: &str, effort: Option<&str>) -> Result<&str, ProviderError> {
        if self.state != State::Ready || !self.hooks_applied || !self.default_permission_mode { return Err(invalid()); }
        // None requests the provider default, not a measured effective effort.
        let supports = |entry: &ModelEntry| effort.is_none_or(|effort| entry.supports_effort == Some(true)
            && entry.efforts.as_ref().is_some_and(|levels| levels.iter().any(|level| level == effort)));
        // Prefer a directly advertised selector. A full ID may instead be
        // advertised as resolvedModel by several aliases; require agreement
        // on the requested effort rather than depending on catalog order.
        if let Some(entry) = self.models.iter().find(|entry| entry.value == model) {
            if !supports(entry) { return Err(invalid()); }
            return Ok(entry.resolved_model.as_deref().unwrap_or(&entry.value));
        }
        let mut matches = self.models.iter().filter(|entry| entry.resolved_model.as_deref() == Some(model));
        let entry = matches.next().ok_or_else(invalid)?;
        if !supports(entry) || matches.any(|entry| !supports(entry)) {
            return Err(invalid());
        }
        entry.resolved_model.as_deref().ok_or_else(invalid)
    }

    pub fn close(&mut self) {
        self.state = State::Closed;
        self.models.clear();
        self.hooks_applied = false;
        self.default_permission_mode = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fresh_initialization_observes_pending_request_lists() {
        // Orca-style stage 1: a pending list is observed; a wrong type still fails.
        for key in ["pending_permission_requests", "pending_user_dialog_requests"] {
            for (list, accepted) in [(json!([]), true), (json!([{}]), true), (json!(null), false)] {
                let mut exchange = InitializeExchange::new("init_a").unwrap();
                exchange.request().unwrap();
                let mut value = response();
                value["response"][key] = list;
                assert_eq!(exchange.accept_response(&input(&value)).is_ok(), accepted);
            }
        }
    }
    #[test]
    fn error_response_diagnostic_never_returns_provider_text() {
        let mut exchange = InitializeExchange::new("init_a").unwrap();
        exchange.request().unwrap();
        let value = json!({"type":"control_response","response":{
            "subtype":"error","request_id":"init_a","error":"PRIVATE_ACCOUNT_DETAIL"
        }});
        assert!(exchange.accept_response(&input(&value)).is_err());
        assert_eq!(exchange.diagnostic_stage(), "provider control error response");
        assert_eq!(exchange.state(), State::Failed);
    }
    fn response() -> serde_json::Value {
        json!({"type":"control_response","response":{"subtype":"success","request_id":"init_a","response":{"account":{"private":"SECRET"}}}})
    }
    fn input(value: &serde_json::Value) -> BoundedObservation {
        BoundedObservation::new(value.to_string().into_bytes()).unwrap()
    }
    #[test]
    fn profile_requires_reported_model_effort_and_registered_hooks() {
        let base = json!({"type":"control_response","response":{"subtype":"success","request_id":"init_a","response":{
            "hooks_applied":true,"current_permission_mode":"default","models":[{"value":"opus","resolvedModel":"claude-opus-test",
                "supportsEffort":true,"supportedEffortLevels":["low","high"]}],"account":{"private":"SECRET"}
        }}});
        let mut exchange = InitializeExchange::new("init_a").unwrap();
        exchange.request().unwrap();
        exchange.accept_response(&input(&base)).unwrap();
        assert_eq!(exchange.strict_profile_model("opus", None).unwrap(), "claude-opus-test");
        let choices = exchange.display_models();
        assert_eq!(choices[0].model, "opus");
        assert_eq!(choices[0].resolved_model.as_deref(), Some("claude-opus-test"));
        assert_eq!(choices[0].reasoning_efforts, vec!["low", "high"]);
        assert!(!choices[0].is_default);
        assert!(!format!("{choices:?}").contains("SECRET"));
        assert!(exchange.strict_profile_model("other", None).is_err());
        let mut no_effort = base.clone();
        let model = no_effort["response"]["response"]["models"][0].as_object_mut().unwrap();
        model.remove("supportsEffort");
        model.remove("supportedEffortLevels");
        let mut defaults = InitializeExchange::new("init_a").unwrap();
        defaults.request().unwrap();
        defaults.accept_response(&input(&no_effort)).unwrap();
        assert_eq!(defaults.strict_profile_model("opus", None).unwrap(), "claude-opus-test");
        assert!(defaults.strict_profile_model("opus", Some("high")).is_err());
        assert_eq!(exchange.strict_profile_model("opus", Some("high")).unwrap(), "claude-opus-test");
        assert_eq!(exchange.strict_profile_model("claude-opus-test", Some("high")).unwrap(), "claude-opus-test");
        assert!(exchange.strict_profile_model("claude-opus-test", Some("max")).is_err());
        assert!(exchange.strict_profile_model("opus", Some("max")).is_err());
        assert!(exchange.strict_profile_model("other", Some("high")).is_err());
        exchange.close();
        assert!(exchange.strict_profile_model("opus", Some("high")).is_err());
        for field in ["hooks_applied", "models", "current_permission_mode"] {
            let mut wire = base.clone();
            wire["response"]["response"].as_object_mut().unwrap().remove(field);
            let mut exchange = InitializeExchange::new("init_a").unwrap();
            exchange.request().unwrap();
            exchange.accept_response(&input(&wire)).unwrap();
            assert!(exchange.strict_profile_model("opus", Some("high")).is_err());
        }
        for mode in ["bypassPermissions", "acceptEdits", "auto", "plan", "unknown"] {
            let mut wire = base.clone();
            wire["response"]["response"]["current_permission_mode"] = json!(mode);
            let mut exchange = InitializeExchange::new("init_a").unwrap();
            exchange.request().unwrap();
            exchange.accept_response(&input(&wire)).unwrap();
            assert!(exchange.strict_profile_model("opus", Some("high")).is_err());
        }
        let mut duplicate = base.clone();
        let entry = duplicate["response"]["response"]["models"][0].clone();
        duplicate["response"]["response"]["models"].as_array_mut().unwrap().push(entry);
        // A repeated entry is left out of the catalog (stage 1), not fatal.
        let mut exchange = InitializeExchange::new("init_a").unwrap();
        exchange.request().unwrap();
        exchange.accept_response(&input(&duplicate)).unwrap();
        assert_eq!(exchange.display_models().len(), base["response"]["response"]["models"].as_array().unwrap().len());
        // The observing resolution: a catalog name resolves, anything else
        // goes to the CLI as it is.
        assert_eq!(exchange.profile_model("opus", Some("high")).unwrap(), "claude-opus-test");
        assert_eq!(exchange.profile_model("brand-new-model", Some("ultra")).unwrap(), "brand-new-model");
    }
    #[test]
    fn resolved_model_does_not_pick_an_arbitrary_conflicting_alias() {
        for reverse in [false, true] {
            let mut entries = vec![
                json!({"value":"default","resolvedModel":"claude-model","supportsEffort":true,"supportedEffortLevels":["high"]}),
                json!({"value":"opus","resolvedModel":"claude-model","supportsEffort":true,"supportedEffortLevels":["low"]}),
            ];
            if reverse { entries.reverse(); }
            let mut wire = response();
            wire["response"]["response"] = json!({"hooks_applied":true,"current_permission_mode":"default","models":entries});
            let mut exchange = InitializeExchange::new("init_a").unwrap();
            exchange.request().unwrap();
            exchange.accept_response(&input(&wire)).unwrap();
            assert!(exchange.strict_profile_model("claude-model", Some("high")).is_err());
            assert!(exchange.strict_profile_model("claude-model", Some("low")).is_err());
            assert_eq!(exchange.strict_profile_model("opus", Some("low")).unwrap(), "claude-model");
            assert!(exchange.strict_profile_model("claude-model-new", Some("low")).is_err());
            for entry in wire["response"]["response"]["models"].as_array_mut().unwrap() {
                entry["supportedEffortLevels"] = json!(["high"]);
            }
            let mut consistent = InitializeExchange::new("init_a").unwrap();
            consistent.request().unwrap();
            consistent.accept_response(&input(&wire)).unwrap();
            assert_eq!(consistent.strict_profile_model("claude-model", Some("high")).unwrap(), "claude-model");
        }
    }
    #[test]
    fn initializes_once_without_a_user_prompt_and_cannot_reuse_a_closed_connection() {
        let mut exchange = InitializeExchange::new("init_a").unwrap();
        let frame = exchange.request().unwrap();
        assert_eq!(frame.as_str().lines().count(), 1);
        let wire: serde_json::Value = serde_json::from_str(frame.as_str()).unwrap();
        assert_eq!(
            wire,
            json!({"type":"control_request","request_id":"init_a","request":{"subtype":"initialize","hooks":{"PreToolUse":[{"matcher":null,"hookCallbackIds":[super::super::claude_approval::PRE_TOOL_CALLBACK]}]},"skills":[]}})
        );
        assert!(exchange.request().is_err());
        exchange.accept_response(&input(&response())).unwrap();
        assert_eq!(exchange.state(), State::Ready);
        exchange.close();
        assert!(exchange.request().is_err());
        assert!(exchange.accept_response(&input(&response())).is_err());
    }
    #[test]
    fn wrong_correlation_errors_and_malformed_envelopes_fail_without_private_details() {
        for case in ["id", "error", "missing", "type", "duplicate", "unsolicited"] {
            let mut wire = response();
            match case {
                "id" => wire["response"]["request_id"] = json!("other"),
                "error" => {
                    wire["response"]["subtype"] = json!("error");
                    wire["response"]["error"] = json!("SECRET");
                }
                "missing" => {
                    wire["response"].as_object_mut().unwrap().remove("response");
                }
                "type" => wire["type"] = json!("control_request"),
                _ => {}
            }
            let mut exchange = InitializeExchange::new("init_a").unwrap();
            if case != "unsolicited" {
                exchange.request().unwrap();
            }
            let observation = if case == "duplicate" {
                BoundedObservation::new(
                    wire.to_string()
                        .replacen(
                            "\"request_id\":",
                            "\"request_id\":\"other\",\"request_id\":",
                            1,
                        )
                        .into_bytes(),
                )
                .unwrap()
            } else {
                input(&wire)
            };
            let error = exchange.accept_response(&observation).unwrap_err();
            assert!(!error.to_string().contains("SECRET"));
            assert_eq!(exchange.state(), State::Failed);
            assert!(exchange.accept_response(&input(&response())).is_err());
        }
    }
}
