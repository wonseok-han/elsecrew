//! Where the person's own `claude` and `codex` are, when they pin them in
//! Settings (Orca-style stage 1). Missing means "find it on the login PATH".
use super::*;
#[cfg(unix)]
use cap_std::fs::OpenOptionsExt;
const FILE: &str = "cli-paths.json";
const EMPTY: &str = r#"{"codex":null,"claude-code":null}"#;

fn valid(value: &Value) -> bool {
    let entry = |key: &str| value[key].is_null()
        || value[key].as_str().is_some_and(crate::cli_locator::valid_pin);
    value.as_object().map(|o| o.len()) == Some(2) && entry("codex") && entry("claude-code")
}

impl ProjectManager {
    pub(crate) fn cli_paths(&self) -> Result<Value, ProjectFailure> {
        self.verify_managed_paths()?;
        let dir = create_managed_directory(&self.data_root, &self.data_dir, "application-settings-v1")?.1;
        let mut options = CapOpenOptions::new();
        options.read(true).follow(FollowSymlinks::No);
        #[cfg(unix)]
        options.custom_flags(libc::O_NONBLOCK);
        let file = match dir.open_with(FILE, &options) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return serde_json::from_str(EMPTY).map_err(|e| ProjectFailure::manifest(e.to_string()))
            }
            Err(e) => return Err(ProjectFailure::manifest(e.to_string())),
        };
        let meta = file.metadata().map_err(|e| ProjectFailure::manifest(e.to_string()))?;
        if !meta.is_file() || meta.len() > 4096 {
            return Err(ProjectFailure::manifest("invalid cli paths file"));
        }
        #[cfg(unix)]
        if meta.nlink() != 1 {
            return Err(ProjectFailure::manifest("linked cli paths file"));
        }
        let mut bytes = Vec::new();
        file.take(4097).read_to_end(&mut bytes).map_err(|e| ProjectFailure::manifest(e.to_string()))?;
        let value: Value = serde_json::from_slice(&bytes).map_err(|e| ProjectFailure::manifest(e.to_string()))?;
        if !valid(&value) {
            return Err(ProjectFailure::manifest("invalid cli paths"));
        }
        Ok(value)
    }

    /// `None` clears the pin. The locator follows the saved value at once.
    pub(crate) fn set_cli_path(&self, runtime: &str, path: Option<&str>) -> Result<Value, ProjectFailure> {
        if !matches!(runtime, "codex" | "claude-code") || path.is_some_and(|path| !crate::cli_locator::valid_pin(path)) {
            return Err(ProjectFailure::manifest("invalid cli path"));
        }
        let mut value = self.cli_paths().or_else(|_| serde_json::from_str(EMPTY).map_err(|e| ProjectFailure::manifest(e.to_string())))?;
        value[runtime] = path.map_or(Value::Null, |path| json!(path));
        let dir = create_managed_directory(&self.data_root, &self.data_dir, "application-settings-v1")?.1;
        write_json_atomic(&dir, FILE, &value)?;
        self.apply_cli_paths();
        Ok(value)
    }

    /// Hands the saved pins to the locator (on open and after a change).
    /// An unreadable file pins nothing.
    pub(crate) fn apply_cli_paths(&self) {
        let value = self.cli_paths().unwrap_or(Value::Null);
        for cli in [crate::cli_locator::Cli::Codex, crate::cli_locator::Cli::Claude] {
            crate::cli_locator::set_pinned(cli, value[cli.runtime()].as_str().map(std::path::PathBuf::from));
        }
    }
}
