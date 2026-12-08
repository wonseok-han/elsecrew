//! Reported initialization, not authentication, OS confinement, or launch authority.
//! https://code.claude.com/docs/en/agent-sdk/typescript#sdksystemmessage
//! Effort is normally absent in CLI init; do not infer reasoning configuration.
use super::{claude_events::SessionProjection, BoundedObservation, ProviderError};
use serde::Deserialize;
use serde_json::value::RawValue;
use std::collections::BTreeSet;

pub struct ExpectedInit<'a> {
    pub cwd: &'a str,
    pub model: &'a str,
    pub permission_mode: &'a str,
    pub tools: &'a [&'a str],
}

pub struct InitObservation {
    session_id: String,
    pub organization_guard: bool,
    pub privacy_guard: bool,
    /// Observing native sessions only: every registered plugin source the
    /// init reported (sorted, unique, bounded), recorded, never refused.
    pub observed_plugins: Vec<String>,
    /// Observing native sessions only: fixed labels of what differed from
    /// the request (model, tools, mcp, ...). Recorded, never refused.
    pub differences: Vec<&'static str>,
    pub interrupt_receipt: bool,
    pub interrupt_cancel_queued: bool,
}

impl InitObservation {
    pub fn session_id(&self) -> &str {
        &self.session_id
    }
    pub fn into_projection(self) -> Result<SessionProjection, ProviderError> {
        SessionProjection::new(&self.session_id)
    }
}

#[derive(Deserialize)]
struct Init {
    #[serde(rename = "type")]
    kind: String,
    subtype: String,
    uuid: String,
    session_id: String,
    cwd: String,
    model: String,
    #[serde(rename = "permissionMode")]
    permission_mode: String,
    tools: Vec<String>,
    mcp_servers: Vec<Box<RawValue>>,
    skills: Vec<String>,
    plugins: Vec<Box<RawValue>>,
    #[serde(default)]
    agents: Vec<String>,
    #[serde(default)]
    plugin_errors: Vec<Box<RawValue>>,
    #[serde(default)]
    capabilities: Vec<String>,
}

fn invalid() -> ProviderError {
    ProviderError("Claude initialization did not match the requested session".into())
}
fn name(value: &str) -> bool {
    !value.is_empty() && value.len() <= 128 && !value.chars().any(char::is_control)
}

pub fn observe(
    input: &BoundedObservation,
    expected: &ExpectedInit<'_>,
) -> Result<InitObservation, ProviderError> {
    observe_with_stage(input, expected, &mut "init expected")
}

pub(super) fn observe_with_stage(
    input: &BoundedObservation,
    expected: &ExpectedInit<'_>,
    stage: &mut &'static str,
) -> Result<InitObservation, ProviderError> {
    observe_with_guard_policy(input, expected, stage, false)
}

pub(super) fn observe_with_guard_policy(
    input: &BoundedObservation,
    expected: &ExpectedInit<'_>,
    stage: &mut &'static str,
    allow_organization_guard: bool,
) -> Result<InitObservation, ProviderError> {
    observe_with_builtin_policy(input, expected, stage, allow_organization_guard, false)
}

pub(super) fn observe_with_builtin_policy(
    input: &BoundedObservation,
    expected: &ExpectedInit<'_>,
    stage: &mut &'static str,
    allow_organization_guard: bool,
    allow_privacy_guard: bool,
) -> Result<InitObservation, ProviderError> {
    *stage = "init expected";
    // Local syntax only. The owner must bind the real snapshot directory identity.
    let path = std::path::Path::new(expected.cwd);
    if !path.is_absolute()
        || expected.cwd.len() > 16 * 1024
        || expected.cwd.chars().any(char::is_control)
        || path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
        || !name(expected.model)
        || !name(expected.permission_mode)
        || expected.tools.len() > 128
        || expected.tools.iter().any(|tool| !name(tool))
    {
        return Err(invalid());
    }
    *stage = "init shape";
    let wire: Init = serde_json::from_slice(&input.bytes).map_err(|_| invalid())?;
    let expected_tools: BTreeSet<_> = expected.tools.iter().copied().collect();
    let tools: BTreeSet<_> = wire.tools.iter().map(String::as_str).collect();
    *stage = "init identity";
    if wire.kind != "system"
        || wire.subtype != "init"
        || !name(&wire.uuid)
        || !name(&wire.session_id)
    { return Err(invalid()); }
    *stage = "init cwd";
    if wire.cwd != expected.cwd { return Err(invalid()); }
    *stage = "init model";
    if wire.model != expected.model { return Err(invalid()); }
    *stage = "init permission";
    if wire.permission_mode != expected.permission_mode { return Err(invalid()); }
    *stage = "init tools";
    if tools != expected_tools
        || tools.len() != wire.tools.len()
        || expected_tools.len() != expected.tools.len()
    { return Err(invalid()); }
    *stage = "init mcp";
    if !wire.mcp_servers.is_empty() { return Err(invalid()); }
    *stage = "init skills";
    if !wire.skills.is_empty() { return Err(invalid()); }
    *stage = "init plugins";
    // Only the native signed-provider owner opts in. Registration is an
    // observation, never authentication or authority to bypass tool checks.
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Guard { name: String, path: String, source: String }
    let mut organization_guard = false;
    let mut privacy_guard = false;
    let accepted_plugins = wire.plugins.len() <= 2 && wire.plugins.iter().all(|raw| {
        let Ok(plugin) = serde_json::from_str::<Guard>(raw.get()) else { return false; };
        if plugin.path != "builtin" { return false; }
        match (plugin.name.as_str(), plugin.source.as_str()) {
            ("cc-plugin-sec-default", "cc-plugin-sec-default@builtin") if allow_organization_guard && !organization_guard => {
                organization_guard = true; true
            }
            ("cc-plugin-privacy", "cc-plugin-privacy@builtin") if allow_privacy_guard && !privacy_guard => {
                privacy_guard = true; true
            }
            _ => false,
        }
    });
    if !accepted_plugins {
        // Classify only local labels; never log provider names or paths.
        let plugins: Vec<serde_json::Value> = wire.plugins.iter()
            .map(|raw| serde_json::from_str(raw.get()).unwrap_or(serde_json::Value::Null))
            .collect();
        *stage = if plugins.iter().all(|plugin| {
            plugin["path"] == "builtin" && matches!(plugin["source"].as_str(),
                Some("cc-plugin-agents-md@builtin" | "cc-plugin-plugin-authoring@builtin"))
        }) {
            "init plugins disabled builtins"
        } else if plugins.iter().all(|plugin| plugin["path"] == "builtin"
            && plugin["source"] == "cc-plugin-sec-default@builtin") {
            // Official organization guard cannot be disabled by a user. This
            // is diagnosis only, not trust in the provider's registration claim.
            "init plugins organization guard"
        } else if plugins.iter().all(|plugin| plugin["path"] == "builtin"
            && plugin["source"] == "cc-plugin-telemetry@builtin") {
            "init plugins telemetry"
        } else if plugins.iter().any(|plugin| plugin["source"] == "cc-plugin-privacy@builtin")
            && plugins.iter().all(|plugin| plugin["path"] == "builtin"
                && matches!(plugin["source"].as_str(), Some("cc-plugin-privacy@builtin" | "cc-plugin-sec-default@builtin"))) {
            // Diagnostic only: this combination remains rejected. Do not disable
            // a privacy/security module or treat its name as execution authority.
            "init plugins privacy"
        } else if plugins.iter().all(|plugin| plugin["path"] == "builtin") {
            "init plugins other builtins"
        } else {
            "init plugins other registration"
        };
        return Err(invalid());
    }
    *stage = "init agents";
    if !wire.agents.is_empty() { return Err(invalid()); }
    *stage = "init plugin errors";
    if !wire.plugin_errors.is_empty() { return Err(invalid()); }
    *stage = "init capabilities";
    if wire.capabilities.len() > 128
        || wire.capabilities.iter().any(|c| !name(c))
    {
        return Err(invalid());
    }
    // Capabilities are an open set. Unknown names do not enable known behavior.
    Ok(InitObservation {
        session_id: wire.session_id,
        organization_guard,
        privacy_guard,
        observed_plugins: Vec::new(),
        differences: Vec::new(),
        interrupt_receipt: wire
            .capabilities
            .iter()
            .any(|c| c == "interrupt_receipt_v1"),
        interrupt_cancel_queued: wire
            .capabilities
            .iter()
            .any(|c| c == "interrupt_cancel_queued_v1"),
    })
}

/// Orca-style stage 1 (2026-12-04): the person's own `claude` reports its
/// init, and the app records it instead of comparing it. Only an init that
/// cannot be read as a system/init with a session id stops the run; a
/// different model name, tool list, plugin (a new built-in such as
/// `cc-plugin-verbs@builtin`), MCP server, skill or agent is recorded as a
/// fixed difference label. The app's own tool and permission checks still
/// decide every tool request after this.
pub(super) fn observe_native(
    input: &BoundedObservation,
    expected: &ExpectedInit<'_>,
    stage: &mut &'static str,
) -> Result<InitObservation, ProviderError> {
    use serde_json::Value;
    *stage = "init shape";
    let wire: Value = serde_json::from_slice(&input.bytes).map_err(|_| invalid())?;
    let text = |key: &str| wire.get(key).and_then(Value::as_str);
    *stage = "init identity";
    let session_id = text("session_id").filter(|id| name(id)).ok_or_else(invalid)?;
    if text("type") != Some("system") || text("subtype") != Some("init") {
        return Err(invalid());
    }
    let mut differences = Vec::new();
    // A list a newer Claude reshapes is a recorded difference, never a refusal.
    let list = |key: &str, differences: &mut Vec<&'static str>, label: &'static str| -> Vec<Value> {
        match wire.get(key) {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(items)) => items.clone(),
            Some(_) => { differences.push(label); Vec::new() }
        }
    };
    if text("cwd") != Some(expected.cwd) { differences.push("cwd"); }
    if text("model") != Some(expected.model) { differences.push("model"); }
    if text("permissionMode") != Some(expected.permission_mode) { differences.push("permission"); }
    let tools = list("tools", &mut differences, "tools");
    let tools: BTreeSet<_> = tools.iter().filter_map(Value::as_str).collect();
    if tools != expected.tools.iter().copied().collect::<BTreeSet<_>>() { differences.push("tools"); }
    if !list("mcp_servers", &mut differences, "mcp").is_empty() { differences.push("mcp"); }
    if !list("skills", &mut differences, "skills").is_empty() { differences.push("skills"); }
    if !list("agents", &mut differences, "agents").is_empty() { differences.push("agents"); }
    if !list("plugin_errors", &mut differences, "plugin errors").is_empty() { differences.push("plugin errors"); }
    let mut plugins = BTreeSet::new();
    for value in list("plugins", &mut differences, "plugins") {
        match value["source"].as_str().or(value["name"].as_str()).or(value.as_str()) {
            Some(source) if name(source) => { plugins.insert(source.to_owned()); }
            _ => differences.push("plugin unnamed"),
        }
    }
    let organization_guard = plugins.contains("cc-plugin-sec-default@builtin");
    let privacy_guard = plugins.contains("cc-plugin-privacy@builtin");
    let capabilities = list("capabilities", &mut differences, "capabilities");
    let capability = |wanted: &str| capabilities.iter().any(|value| value.as_str() == Some(wanted));
    differences.sort_unstable();
    differences.dedup();
    *stage = "init observed";
    Ok(InitObservation {
        session_id: session_id.to_owned(),
        organization_guard,
        privacy_guard,
        observed_plugins: plugins.into_iter().take(32).collect(),
        differences,
        interrupt_receipt: capability("interrupt_receipt_v1"),
        interrupt_cancel_queued: capability("interrupt_cancel_queued_v1"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    fn expected() -> ExpectedInit<'static> {
        ExpectedInit {
            cwd: test_path!("/managed/snapshot"),
            model: "selected-model",
            permission_mode: "default",
            tools: &["Read", "Edit"],
        }
    }
    fn init() -> Value {
        json!({"type":"system","subtype":"init","uuid":"init-a","session_id":"session-a",
            "cwd":test_path!("/managed/snapshot"),"model":"selected-model","permissionMode":"default",
            "tools":["Edit","Read"],"mcp_servers":[],"skills":[],"plugins":[]})
    }
    fn input(value: &Value) -> BoundedObservation {
        BoundedObservation::new(value.to_string().into_bytes()).unwrap()
    }
    #[test]
    fn native_guard_policy_is_exact_and_opt_in() {
        let guard = json!({"name":"cc-plugin-sec-default","path":"builtin","source":"cc-plugin-sec-default@builtin"});
        let mut wire = init();
        wire["plugins"] = json!([guard.clone()]);
        assert!(observe(&input(&wire), &expected()).is_err());
        assert!(
            observe_with_guard_policy(&input(&wire), &expected(), &mut "", true)
                .unwrap()
                .organization_guard
        );
        for plugins in [
            json!([guard.clone(), guard.clone()]),
            json!([guard.clone(),{"path":"builtin"}]),
            json!([{"name":"other","path":"builtin","source":"cc-plugin-sec-default@builtin"}]),
            json!([{"name":"cc-plugin-sec-default","path":test_path!("/tmp/plugin"),"source":"cc-plugin-sec-default@builtin"}]),
            json!([{"name":"cc-plugin-sec-default","path":"builtin","source":"cc-plugin-sec-default@builtin","extra":true}]),
            json!([{"path":"builtin","source":"cc-plugin-sec-default@builtin"}]),
        ] {
            wire["plugins"] = plugins;
            assert!(observe_with_guard_policy(&input(&wire), &expected(), &mut "", true).is_err());
        }
        wire = init();
        assert!(
            !observe_with_guard_policy(&input(&wire), &expected(), &mut "", true)
                .unwrap()
                .organization_guard
        );
        wire["plugins"] = json!([guard]);
        wire["tools"] = json!(["Bash"]);
        assert!(observe_with_guard_policy(&input(&wire), &expected(), &mut "", true).is_err());
    }

    #[test]
    fn mismatch_stage_contains_only_fixed_labels() {
        for (key, value, stage) in [
            ("cwd", json!("PRIVATE"), "init cwd"),
            ("model", json!("PRIVATE"), "init model"),
            ("permissionMode", json!("PRIVATE"), "init permission"),
            ("tools", json!(["PRIVATE"]), "init tools"),
            ("skills", json!(["PRIVATE"]), "init skills"),
            ("agents", json!(["PRIVATE"]), "init agents"),
            ("mcp_servers", json!([{"name":"PRIVATE"}]), "init mcp"),
            (
                "plugins",
                json!([{"name":"PRIVATE"}]),
                "init plugins other registration",
            ),
            (
                "plugins",
                json!([{"name":"PRIVATE","path":"builtin","source":"cc-plugin-agents-md@builtin"}]),
                "init plugins disabled builtins",
            ),
            (
                "plugins",
                json!([{"name":"PRIVATE","path":"builtin","source":"PRIVATE"}]),
                "init plugins other builtins",
            ),
            (
                "plugins",
                json!([{"name":"PRIVATE","path":"builtin","source":"cc-plugin-sec-default@builtin"}]),
                "init plugins organization guard",
            ),
            (
                "plugins",
                json!([{"path":"builtin","source":"cc-plugin-telemetry@builtin"}]),
                "init plugins telemetry",
            ),
            (
                "plugins",
                json!([{"path":"PRIVATE","source":"cc-plugin-sec-default@builtin"}]),
                "init plugins other registration",
            ),
            (
                "plugins",
                json!([{"path":"builtin","source":"cc-plugin-sec-default@builtin"},{"path":"builtin","source":"PRIVATE"}]),
                "init plugins other builtins",
            ),
            ("plugins", json!([null]), "init plugins other registration"),
            (
                "plugin_errors",
                json!([{"message":"PRIVATE"}]),
                "init plugin errors",
            ),
            ("uuid", json!(""), "init identity"),
            ("capabilities", json!([""]), "init capabilities"),
            ("model", json!(null), "init shape"),
        ] {
            let mut wire = init();
            wire[key] = value;
            let mut observed = "";
            assert!(observe_with_stage(&input(&wire), &expected(), &mut observed).is_err());
            assert_eq!(observed, stage);
        }
    }

    #[test]
    fn privacy_diagnostic_never_grants_native_plugin_authority() {
        let guard = json!({"name":"cc-plugin-sec-default","path":"builtin","source":"cc-plugin-sec-default@builtin"});
        let privacy = json!({"name":"cc-plugin-privacy","path":"builtin","source":"cc-plugin-privacy@builtin"});
        for plugins in [json!([privacy.clone()]), json!([guard.clone(), privacy.clone()])] {
            for opt_in in [false, true] {
                let mut wire = init();
                wire["plugins"] = plugins.clone();
                let mut stage = "";
                assert!(observe_with_guard_policy(&input(&wire), &expected(), &mut stage, opt_in).is_err());
                assert_eq!(stage, "init plugins privacy");
            }
        }
        for plugin in [json!({"path":"PRIVATE","source":"cc-plugin-privacy@builtin"}),
            json!({"path":"builtin","source":"PRIVATE"})] {
            let mut wire = init();
            wire["plugins"] = json!([privacy.clone(), plugin]);
            let mut stage = "";
            assert!(observe_with_guard_policy(&input(&wire), &expected(), &mut stage, true).is_err());
            assert!(stage == "init plugins other builtins" || stage == "init plugins other registration");
            assert!(!stage.contains("PRIVATE"));
        }
    }

    #[test]
    fn capabilities_are_feature_detected_not_version_pinned() {
        let baseline = observe(&input(&init()), &expected()).unwrap();
        assert!(!baseline.interrupt_receipt && !baseline.interrupt_cancel_queued);
        assert_eq!(baseline.session_id(), "session-a");
        let mut wire = init();
        wire["claude_code_version"] = json!("future-version");
        wire["capabilities"] = json!([
            "interrupt_receipt_v1",
            "interrupt_cancel_queued_v1",
            "new_feature"
        ]);
        let observation = observe(&input(&wire), &expected()).unwrap();
        assert!(observation.interrupt_receipt && observation.interrupt_cancel_queued);
        assert!(observation.into_projection().is_ok());
    }
    #[test]
    fn mismatched_target_or_loaded_extensions_are_not_matched() {
        for (key, value) in [
            ("cwd", json!(test_path!("/other"))),
            ("model", json!("other")),
            ("permissionMode", json!("bypassPermissions")),
            ("tools", json!(["Read", "Edit", "Bash"])),
            ("tools", json!(["Read", "Edit", "Read"])),
            ("mcp_servers", json!([{"name":"PRIVATE"}])),
            ("plugins", json!([{"path":"PRIVATE"}])),
            ("skills", json!(["PRIVATE"])),
            ("agents", json!(["PRIVATE"])),
            ("plugin_errors", json!([{"message":"PRIVATE"}])),
            ("capabilities", json!(null)),
            ("session_id", json!("")),
        ] {
            let mut wire = init();
            wire[key] = value;
            let error = observe(&input(&wire), &expected())
                .err()
                .expect("must reject");
            assert!(!error.to_string().contains("PRIVATE"));
        }
        let mut wire = init();
        wire.as_object_mut().unwrap().remove("mcp_servers");
        assert!(observe(&input(&wire), &expected()).is_err());
    }

    /// Orca-style stage 1: a Claude update's new built-in plugin, new init
    /// fields and reshaped lists run and are recorded; only an init that is
    /// not one stops the run.
    #[test]
    fn observing_native_init_records_new_plugins_and_fields_and_refuses_only_non_inits() {
        let mut wire = init();
        wire["plugins"] = json!([
            {"name":"cc-plugin-verbs","path":"builtin","source":"cc-plugin-verbs@builtin","added":true},
            {"name":"cc-plugin-sec-default","path":"builtin","source":"cc-plugin-sec-default@builtin"}
        ]);
        wire["model"] = json!("claude-opus-5-5[1m]");
        wire["mcp_servers"] = json!([{"name":"x","status":"connected"}]);
        wire["capabilities"] = json!({"new":"shape"});
        wire["brand_new_field"] = json!({"x":1});
        let mut stage = "";
        let observed = observe_native(&input(&wire), &expected(), &mut stage).unwrap();
        assert_eq!(observed.observed_plugins, vec!["cc-plugin-sec-default@builtin", "cc-plugin-verbs@builtin"]);
        assert!(observed.organization_guard);
        assert_eq!(observed.differences, vec!["capabilities", "mcp", "model"]);
        assert_eq!(stage, "init observed");
        for (key, value) in [("type", json!("assistant")), ("subtype", json!("other")), ("session_id", json!("")), ("session_id", json!(null))] {
            let mut wire = init();
            wire[key] = value;
            assert!(observe_native(&input(&wire), &expected(), &mut stage).is_err(), "{key}");
        }
        assert!(observe_native(&BoundedObservation::new(b"not json".to_vec()).unwrap(), &expected(), &mut stage).is_err());
    }
}
