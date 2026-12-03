//! Reported named settings; not process or filesystem enforcement authority.
use super::{ExpectedPermission, ExpectedProfile};
use serde_json::{json, Value};
use std::path::Path;

/// `<repo>/.git` when `workspace` is a linked worktree whose `.git` file and
/// the repository's back link name each other; otherwise none. One answer
/// for the OS sandbox, the Codex policy and the Claude settings: agents may
/// read the repository's Git data (user decision 2026-11-18), never write it.
pub fn linked_source_git(workspace: &Path) -> Option<std::path::PathBuf> {
    let link = workspace.join(".git");
    let metadata = std::fs::symlink_metadata(&link).ok()?;
    if !metadata.is_file() || metadata.len() > 4096 {
        return None;
    }
    let text = std::fs::read_to_string(&link).ok()?;
    let record = Path::new(text.strip_prefix("gitdir: ")?.strip_suffix('\n')?);
    let worktrees = record.parent()?;
    let git_dir = worktrees.parent()?;
    if worktrees.file_name()? != "worktrees"
        // `<repo>/.git`, or a plain folder's shadow history `<name>.git`.
        || !git_dir.file_name()?.to_str()?.ends_with(".git")
        || git_dir.canonicalize().ok()? != git_dir
        || workspace.starts_with(git_dir.parent()?)
        || git_dir.to_str()?.contains(['*', '?', '[', ']', '{', '}'])
    {
        return None;
    }
    let back = std::fs::read_to_string(record.join("gitdir")).ok()?;
    (Path::new(back.strip_suffix('\n')?) == link).then(|| git_dir.to_owned())
}

/// The active Apple developer folder (`xcode-select`'s link) when it is an
/// installed folder holding `usr/bin/git`. In a task worktree, Codex runs
/// that git directly: `/usr/bin/git` is an `xcrun` shim that needs the link,
/// the developer folder and a per-user cache, none of which the sandbox opens.
pub fn developer_dir() -> Option<std::path::PathBuf> {
    let dir = std::fs::canonicalize("/private/var/db/xcode_select_link").ok()?;
    let text = dir.to_str()?;
    // Command Line Tools, or an Xcode app's own developer folder only.
    let xcode = dir.parent().filter(|parent| parent.file_name() == Some("Contents".as_ref()))
        .and_then(Path::parent)
        .filter(|app| app.extension() == Some("app".as_ref()) && app.parent() == Some(Path::new("/Applications")))
        .is_some();
    let installed = dir == Path::new("/Library/Developer/CommandLineTools") || (xcode && dir.file_name() == Some("Developer".as_ref()));
    if !installed || text.contains(['*', '?', '[', ']', '{', '}', '"', '\\', '(', ')']) || !dir.join("usr/bin/git").is_file() {
        return None;
    }
    Some(dir)
}

/// The Git directory a project folder uses: its own `.git` folder, or the
/// directory its small `.git` link file names (a shadow history). Compared
/// with `linked_source_git` to tie a worktree to its own project.
pub fn source_git_dir(source: &Path) -> Option<std::path::PathBuf> {
    let link = source.join(".git");
    let metadata = std::fs::symlink_metadata(&link).ok()?;
    if metadata.is_dir() && !metadata.file_type().is_symlink() {
        return Some(link);
    }
    if !metadata.is_file() || metadata.len() > 4096 {
        return None;
    }
    let text = std::fs::read_to_string(&link).ok()?;
    let target = std::path::PathBuf::from(text.strip_prefix("gitdir: ")?.strip_suffix('\n')?);
    (target.canonicalize().ok()? == target).then_some(target)
}

pub fn expected_write_policy(home: &Path, workspace: &Path) -> Value {
    let (Some(home), Some(workspace_text)) = (home.to_str(), workspace.to_str()) else {
        return Value::Null;
    };
    let mut policy = json!({"filesystem":{
        ":root":"deny", ":minimal":"read", home:"deny",
        workspace_text:{".":"write",".git":"deny",".codex":"deny",".claude":"deny",".agents":"deny"}
    },"network":{"enabled":false}});
    // A task worktree: its `.git` link and the repository's Git data are
    // readable so `git status/diff/log` work; writes stay denied.
    if let Some(source_git) = linked_source_git(workspace).and_then(|path| path.to_str().map(str::to_owned)) {
        policy["filesystem"][workspace_text][".git"] = json!("read");
        policy["filesystem"][source_git] = json!("read");
        if let Some(developer) = developer_dir().and_then(|path| path.to_str().map(str::to_owned)) {
            policy["filesystem"][developer] = json!("read");
        }
    }
    policy
}

pub fn matches_write_policy(value: &Value, home: &Path, workspace: &Path) -> bool {
    matches_policy(value, &expected_write_policy(home, workspace))
}

fn matches_policy(value: &Value, expected: &Value) -> bool {
    normalized_policy(value).is_some_and(|normalized| normalized == *expected)
}

/// The reported policy without the vendor's known `null` serializer defaults.
/// None when a section is not an object (always a mismatch).
fn normalized_policy(value: &Value) -> Option<Value> {
    let mut normalized = value.clone();
    // Observed serializer defaults (0.159.2; `transparent_tcp` since 0.171;
    // top-level `credentials` since 0.173), not an arbitrary null-field
    // bypass. `credentials` is a reserved table that accepts no settings yet
    // (openai/codex#62358, `CredentialPermissionsToml {}`): only its absent
    // (`null`) form is neutral. An empty or filled table still mismatches.
    for (object, keys) in [
        ("", &["description", "extends", "workspace_roots", "credentials"][..]),
        ("filesystem", &["glob_scan_max_depth"][..]),
        (
            "network",
            &[
                "allow_local_binding",
                "allow_upstream_proxy",
                "dangerously_allow_all_unix_sockets",
                "dangerously_allow_non_loopback_proxy",
                "domains",
                "enable_socks5",
                "enable_socks5_udp",
                "mitm",
                "mode",
                "proxy_url",
                "socks_url",
                "transparent_tcp",
                "unix_sockets",
            ][..],
        ),
    ] {
        let target = if object.is_empty() {
            Some(&mut normalized)
        } else {
            normalized.get_mut(object)
        };
        // A missing section has no defaults to remove; the comparison below
        // still refuses it. A section that is not an object refuses here.
        let Some(target) = target else { continue };
        let map = target.as_object_mut()?;
        for key in keys {
            if map.get(*key).is_some_and(Value::is_null) {
                map.remove(*key);
            }
        }
    }
    Some(normalized)
}

/// Top-level permission profile field names published by Codex itself
/// (`PermissionProfileToml` in openai/codex `codex-rs/config/src/permissions_toml.rs`,
/// `rust-v0.173.0-alpha.4.1`; `credentials` from openai/codex#62358). Only
/// these names may appear in a diagnostic. Diagnostic wording only: this list
/// grants nothing and is not consulted by the policy comparison.
const DOCUMENTED_POLICY_KEYS: &[&str] = &[
    "credentials",
    "description",
    "extends",
    "filesystem",
    "network",
    "workspace_roots",
];

/// Diagnostic only, never an admission decision: which top-level policy
/// entries differ from the expected policy, without values or paths, e.g.
/// `unexpected: credentials` for a documented field carrying a value.
/// A key outside `DOCUMENTED_POLICY_KEYS` is never named: it is only counted
/// as `unknown policy entries: N`, so a report cannot echo its name.
pub(super) fn policy_mismatch_summary(value: &Value, expected: &Value) -> Option<String> {
    let documented = |key: &str| DOCUMENTED_POLICY_KEYS.contains(&key);
    let Some(normalized) = normalized_policy(value) else {
        return Some("policy shape".into());
    };
    let (Some(observed), Some(expected)) = (normalized.as_object(), expected.as_object()) else {
        return Some("policy shape".into());
    };
    let extra = observed.keys().filter(|key| !expected.contains_key(*key));
    let unexpected: Vec<&str> = extra.clone().map(String::as_str).filter(|key| documented(key)).collect();
    let unknown = extra.filter(|key| !documented(key)).count();
    // Expected keys come from this app's own policy; still name only documented ones.
    let differs: Vec<&str> = expected.iter()
        .filter(|(key, value)| observed.get(*key) != Some(*value))
        .map(|(key, _)| key.as_str()).filter(|key| documented(key)).collect();
    let mut parts = Vec::new();
    if !unexpected.is_empty() {
        parts.push(format!("unexpected: {}", unexpected.join(", ")));
    }
    if unknown > 0 {
        parts.push(format!("unknown policy entries: {unknown}"));
    }
    if !differs.is_empty() {
        parts.push(format!("differs: {}", differs.join(", ")));
    }
    (!parts.is_empty()).then(|| parts.join("; "))
}

/// Why a reported configuration was refused: a fixed stage label, plus for
/// a policy mismatch the differing top-level key names (never values).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ConfigurationMismatch {
    pub(super) reason: &'static str,
    pub(super) policy_keys: Option<String>,
}

impl From<&'static str> for ConfigurationMismatch {
    fn from(reason: &'static str) -> Self {
        Self { reason, policy_keys: None }
    }
}

/// Reported layer provenance only. This does not prove that startup extensions
/// never ran, nor authorize a process/turn. The RPC owner must validate framing.
pub fn matches_configuration_layers(
    result: &serde_json::Value,
    home: &Path,
    expected: &ExpectedProfile<'_>,
    expected_policy: &serde_json::Value,
    approval: &str,
) -> bool {
    check_configuration_layers(result, home, expected, expected_policy, approval).is_ok()
}

fn check_configuration_layers(
    result: &Value,
    home: &Path,
    expected: &ExpectedProfile<'_>,
    expected_policy: &Value,
    approval: &str,
) -> Result<(), &'static str> {
    use serde_json::json;
    if !matches!(approval, "never" | "on-request") {
        return Err("approval expectation");
    }
    let flags = json!({
        "model":expected.model,"model_reasoning_effort":expected.reasoning_effort,
        "model_provider":"openai","approval_policy":approval,
        "default_permissions":"elsecrew-snapshot",
        "permissions":{"elsecrew-snapshot":expected_policy},
        "features":{"hooks":false,"apps":false,"plugins":false}
    });
    let Some(layers) = result["layers"].as_array() else {
        return Err("layers shape");
    };
    if layers.len() != 3 {
        return Err("layers count");
    }
    let Some(home) = home.to_str() else {
        return Err("profile path");
    };
    let mut seen = [false; 3];
    for layer in layers {
        if !layer["disabledReason"].is_null() {
            return Err("disabled layer");
        }
        let (index, expected_name, expected_config) = match layer["name"]["type"].as_str() {
            Some("sessionFlags") => (0, json!({"type":"sessionFlags"}), flags.clone()),
            Some("user") => (
                1,
                json!({"type":"user","file":format!("{home}/config.toml")}),
                json!({"cli_auth_credentials_store":"file"}),
            ),
            Some("system") => (
                2,
                json!({"type":"system","file":"/etc/codex/config.toml"}),
                json!({}),
            ),
            _ => return Err("layer source"),
        };
        let mut name = layer["name"].clone();
        // Codex serializes the absent user config profile as explicit null.
        // A selected profile or any other extra source field still differs.
        if index == 1 && name.get("profile").is_some_and(Value::is_null) {
            if let Some(object) = name.as_object_mut() {
                object.remove("profile");
            }
        }
        if name != expected_name {
            return Err("layer identity");
        }
        let mut layer_config = layer["config"].clone();
        if index == 0 {
            super::strip_unsupervised_tool_flags(&mut layer_config)?;
            super::super::codex_profile_config::strip_isolation_flag(
                &mut layer_config, &result["config"], &[Path::new(home)],
            )?;
        }
        let matches = if index == 1 {
            let reported_flags = layers.iter()
                .find(|candidate| candidate["name"]["type"] == "sessionFlags")
                .map(|candidate| &candidate["config"]).ok_or("session flags missing")?;
            super::super::codex_profile_config::ProfileConfig::matches_observed_layer(
                &layer_config, reported_flags, &result["config"], Path::new(home),
            )
        } else {
            layer_config == expected_config
        };
        if !matches {
            return Err(match index {
                0 => "session flags",
                1 => "user layer",
                _ => "system layer",
            });
        }
        if std::mem::replace(&mut seen[index], true) {
            return Err("duplicate layer");
        }
    }
    let config = &result["config"];
    for key in [
        "model",
        "model_provider",
        "model_reasoning_effort",
        "approval_policy",
        "default_permissions",
    ] {
        if config[key] != flags[key] {
            return Err("effective model or permission selector");
        }
    }
    for feature in ["hooks", "apps", "plugins"] {
        if config["features"][feature] != false {
            return Err("effective extensions");
        }
    }
    if !super::unsupervised_tools_off(config) {
        return Err("effective extensions");
    }
    if !config["sandbox_mode"].is_null() || !config["sandbox_workspace_write"].is_null() {
        return Err("legacy sandbox settings");
    }
    Ok(())
}

pub(super) fn match_configuration(
    input: &super::BoundedObservation,
    home: &Path,
    workspace: &Path,
    expected: &ExpectedProfile<'_>,
    permission: ExpectedPermission,
) -> Result<(), ConfigurationMismatch> {
    let mut policy = expected_write_policy(home, workspace);
    if permission == ExpectedPermission::ReadOnly {
        policy["filesystem"][workspace.to_str().ok_or("workspace path")?]["."] = json!("read");
    }
    let result = input.json().map_err(|_| "configuration JSON")?;
    if let Some(layers) = result["layers"].as_array() {
        for layer in layers {
            if layer["name"]["type"] == "sessionFlags" {
                super::super::codex_profile_config::strip_isolation_flag(
                    &mut layer["config"].clone(), &result["config"], &[home, workspace],
                )?;
            }
        }
    }
    // The process setting stays on-request; the thread carries the run's policy.
    check_configuration_layers(&result, home, expected, &policy, "on-request")?;
    let effective = &result["config"]["permissions"]["elsecrew-snapshot"];
    if !matches_policy(effective, &policy) {
        return Err(ConfigurationMismatch {
            reason: "effective filesystem or network policy",
            policy_keys: policy_mismatch_summary(effective, &policy),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The 0.171 serializer reports the named policy with these explicit
    /// nulls (seen from `config/read`), including the new `transparent_tcp`.
    #[test]
    fn codex_0_171_null_defaults_still_match_and_set_values_do_not() {
        let home = Path::new("/managed/profile");
        let workspace = Path::new("/managed/workspace");
        let mut observed = expected_write_policy(home, workspace);
        for key in ["description", "extends", "workspace_roots"] {
            observed[key] = Value::Null;
        }
        observed["filesystem"]["glob_scan_max_depth"] = Value::Null;
        for key in [
            "proxy_url", "enable_socks5", "transparent_tcp", "socks_url", "enable_socks5_udp",
            "allow_upstream_proxy", "dangerously_allow_non_loopback_proxy",
            "dangerously_allow_all_unix_sockets", "mode", "domains", "unix_sockets",
            "allow_local_binding", "mitm",
        ] {
            observed["network"][key] = Value::Null;
        }
        assert!(matches_write_policy(&observed, home, workspace));
        let mut enabled = observed.clone();
        enabled["network"]["transparent_tcp"] = json!(true);
        assert!(!matches_write_policy(&enabled, home, workspace));
        let mut unknown = observed.clone();
        unknown["network"]["not_a_known_default"] = Value::Null;
        assert!(!matches_write_policy(&unknown, home, workspace));
    }

    /// 0.159.2 reported the named policy without `transparent_tcp` and
    /// without `credentials`; that form keeps matching.
    #[test]
    fn codex_0_159_2_null_defaults_still_match() {
        let home = Path::new("/managed/profile");
        let workspace = Path::new("/managed/workspace");
        let mut observed = expected_write_policy(home, workspace);
        for key in ["description", "extends", "workspace_roots"] {
            observed[key] = Value::Null;
        }
        observed["filesystem"]["glob_scan_max_depth"] = Value::Null;
        for key in [
            "proxy_url", "enable_socks5", "socks_url", "enable_socks5_udp", "allow_upstream_proxy",
            "dangerously_allow_non_loopback_proxy", "dangerously_allow_all_unix_sockets", "mode",
            "domains", "unix_sockets", "allow_local_binding", "mitm",
        ] {
            observed["network"][key] = Value::Null;
        }
        assert!(matches_write_policy(&observed, home, workspace));
    }

    /// Exactly what 0.173.0-alpha.4.1 reports from `config/read` for the
    /// catalog probe (offline, accountless CODEX_HOME; 2026-12-03): the 0.171
    /// nulls plus a top-level `"credentials": null`.
    fn codex_0_173_observed(home: &Path, workspace: &Path) -> Value {
        let mut observed = expected_write_policy(home, workspace);
        observed["filesystem"][workspace.to_str().unwrap()]["."] = json!("read");
        for key in ["description", "extends", "workspace_roots", "credentials"] {
            observed[key] = Value::Null;
        }
        observed["filesystem"]["glob_scan_max_depth"] = Value::Null;
        for key in [
            "proxy_url", "enable_socks5", "transparent_tcp", "socks_url", "enable_socks5_udp",
            "allow_upstream_proxy", "dangerously_allow_non_loopback_proxy",
            "dangerously_allow_all_unix_sockets", "mode", "domains", "unix_sockets",
            "allow_local_binding", "mitm",
        ] {
            observed["network"][key] = Value::Null;
        }
        observed
    }

    fn read_only_policy(home: &Path, workspace: &Path) -> Value {
        let mut policy = expected_write_policy(home, workspace);
        policy["filesystem"][workspace.to_str().unwrap()]["."] = json!("read");
        policy
    }

    #[test]
    fn codex_0_173_credentials_null_matches() {
        let home = Path::new("/managed/profile");
        let workspace = Path::new("/managed/workspace");
        let observed = codex_0_173_observed(home, workspace);
        assert!(matches_policy(&observed, &read_only_policy(home, workspace)));
        // The write form with the same nulls matches its own policy too.
        let mut write = observed.clone();
        write["filesystem"][workspace.to_str().unwrap()]["."] = json!("write");
        assert!(matches_write_policy(&write, home, workspace));
        assert_eq!(policy_mismatch_summary(&observed, &read_only_policy(home, workspace)), None);
    }

    #[test]
    fn codex_0_173_credentials_with_any_value_still_mismatches() {
        let home = Path::new("/managed/profile");
        let workspace = Path::new("/managed/workspace");
        let policy = read_only_policy(home, workspace);
        for value in [json!({}), json!({"inject":"x"}), json!("x"), json!(true), json!([]), json!(0)] {
            let mut observed = codex_0_173_observed(home, workspace);
            observed["credentials"] = value.clone();
            assert!(!matches_policy(&observed, &policy), "{value}");
            assert_eq!(policy_mismatch_summary(&observed, &policy).as_deref(), Some("unexpected: credentials"), "{value}");
        }
    }

    #[test]
    fn unknown_top_level_keys_and_changed_fields_still_mismatch() {
        let home = Path::new("/managed/profile");
        let workspace = Path::new("/managed/workspace");
        let policy = read_only_policy(home, workspace);
        for key in ["future_field", "secrets", "credential"] {
            for value in [Value::Null, json!({}), json!(false)] {
                let mut observed = codex_0_173_observed(home, workspace);
                observed[key] = value;
                assert!(!matches_policy(&observed, &policy), "{key}");
                assert_eq!(policy_mismatch_summary(&observed, &policy).as_deref(), Some("unknown policy entries: 1"));
            }
        }
        // Existing limits are not relaxed: a set default, a wider rule or
        // enabled network all still mismatch and name only the section.
        for (pointer, value, summary) in [
            ("/description", json!("x"), "unexpected: description"),
            ("/extends", json!(":workspace"), "unexpected: extends"),
            ("/workspace_roots", json!({"/outside":true}), "unexpected: workspace_roots"),
            ("/network/enabled", json!(true), "differs: network"),
            ("/network/transparent_tcp", json!(true), "differs: network"),
            ("/filesystem/:root", json!("read"), "differs: filesystem"),
            ("/filesystem/glob_scan_max_depth", json!(3), "differs: filesystem"),
        ] {
            let mut observed = codex_0_173_observed(home, workspace);
            let (parent, field) = pointer.rsplit_once('/').unwrap();
            let target = if parent.is_empty() { &mut observed } else { observed.pointer_mut(parent).unwrap() };
            target[field] = value;
            assert!(!matches_policy(&observed, &policy), "{pointer}");
            assert_eq!(policy_mismatch_summary(&observed, &policy).as_deref(), Some(summary), "{pointer}");
        }
        let mut wider = codex_0_173_observed(home, workspace);
        wider["filesystem"]["/Users"] = json!("write");
        assert!(!matches_policy(&wider, &policy));
        // The path itself is never echoed: only the section name.
        assert_eq!(policy_mismatch_summary(&wider, &policy).as_deref(), Some("differs: filesystem"));
        let mut missing = codex_0_173_observed(home, workspace);
        missing.as_object_mut().unwrap().remove("network");
        assert!(!matches_policy(&missing, &policy));
        assert_eq!(policy_mismatch_summary(&missing, &policy).as_deref(), Some("differs: network"));
    }

    #[test]
    fn mismatch_summary_never_echoes_values_or_paths() {
        let home = Path::new("/managed/profile");
        let workspace = Path::new("/managed/workspace");
        let policy = read_only_policy(home, workspace);
        let mut observed = codex_0_173_observed(home, workspace);
        observed["/Users/PRIVATE/.ssh"] = json!("write");
        observed["Token-PRIVATE"] = json!("sk-PRIVATE");
        for index in 0..12 {
            observed[format!("extra_{index:02}")] = Value::Null;
        }
        let summary = policy_mismatch_summary(&observed, &policy).unwrap();
        assert!(!summary.contains("PRIVATE") && !summary.contains('/') && !summary.contains("extra_"), "{summary}");
        assert_eq!(summary, "unknown policy entries: 14");
        // Lowercase, plausible field names are not echoed either: only documented ones are.
        let mut plausible = codex_0_173_observed(home, workspace);
        plausible["credentials"] = json!({"inject":"PRIVATE"});
        plausible["private_field_sentinel"] = Value::Null;
        plausible["network"]["enabled"] = json!(true);
        let summary = policy_mismatch_summary(&plausible, &policy).unwrap();
        assert_eq!(summary, "unexpected: credentials; unknown policy entries: 1; differs: network");
        assert!(!summary.contains("private_field_sentinel") && !summary.contains("inject"));
        assert_eq!(policy_mismatch_summary(&json!("x"), &policy).as_deref(), Some("policy shape"));
        assert_eq!(policy_mismatch_summary(&json!({"filesystem":"x","network":{}}), &policy).as_deref(), Some("policy shape"));
    }
}
