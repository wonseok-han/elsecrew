//! Orca-style stage 1 (2026-12-04): find the person's own `claude` and `codex`
//! the way their terminal does — the login shell's PATH — or at a path pinned
//! in Settings. No publisher signature is required; the chosen file is still
//! pinned by its bytes between the start check and the launch
//! (`PinnedExecutable::open_located`).
//!
//! Nothing here reads credentials, keychain items or the CLIs' own settings.
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cli {
    Claude,
    Codex,
}

impl Cli {
    pub(crate) fn from_runtime(runtime: &str) -> Option<Self> {
        match runtime {
            "claude-code" => Some(Self::Claude),
            "codex" => Some(Self::Codex),
            _ => None,
        }
    }
    pub(crate) fn runtime(self) -> &'static str {
        match self {
            Self::Claude => "claude-code",
            Self::Codex => "codex",
        }
    }
    fn program(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
        }
    }
    fn index(self) -> usize {
        self as usize
    }
}

/// Where the file came from, shown in Settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    Pinned,
    LoginPath,
    Fallback,
}

impl Source {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Pinned => "pinned",
            Self::LoginPath => "loginPath",
            Self::Fallback => "fallback",
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Located {
    /// The real file (links resolved): what is pinned and executed.
    pub(crate) path: PathBuf,
    pub(crate) source: Source,
}

fn missing(cli: Cli) -> crate::SidecarError {
    crate::SidecarError::new(
        "providerExecutableMissing",
        format!("{} was not found on the login PATH or at the pinned path", cli.program()),
    )
}

static PINS: Mutex<[Option<PathBuf>; 2]> = Mutex::new([None, None]);

/// Settings → the path the person pinned (`None` clears it). Called when the
/// sidecar opens its settings and whenever the person changes them.
pub(crate) fn set_pinned(cli: Cli, path: Option<PathBuf>) {
    if let Ok(mut pins) = PINS.lock() {
        pins[cli.index()] = path;
    }
}

pub(crate) fn pinned(cli: Cli) -> Option<PathBuf> {
    PINS.lock().ok().and_then(|pins| pins[cli.index()].clone())
}

/// A pinned path must be absolute plain text without control characters.
pub(crate) fn valid_pin(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 1024
        && Path::new(path).is_absolute()
        && !path.chars().any(char::is_control)
}

const FALLBACK_PATH: &str = "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin";
static LOGIN_PATH: OnceLock<String> = OnceLock::new();

/// The PATH a login shell of the person's own shell sets up (nvm, Homebrew,
/// npm global, `~/.local/bin`, ...). Read once per sidecar; an npm `codex`
/// launcher needs the same PATH at run time to find `node`.
pub(crate) fn login_path() -> &'static str {
    LOGIN_PATH.get_or_init(|| {
        let mut path = read_login_path().unwrap_or_else(|| FALLBACK_PATH.to_owned());
        // A native Claude install links into ~/.local/bin even when the
        // person's shell files never add it to PATH.
        if let Some(home) = home() {
            let local = home.join(".local/bin");
            if let Some(local) = local.to_str() {
                if !path.split(':').any(|entry| entry == local) {
                    path.push(':');
                    path.push_str(local);
                }
            }
        }
        path
    })
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from).filter(|home| home.is_absolute())
}

fn read_login_path() -> Option<String> {
    // Tests never start the person's own shell; they use the fixed PATH.
    if cfg!(test) {
        return None;
    }
    let shell = std::env::var_os("SHELL")
        .map(PathBuf::from)
        .filter(|shell| shell.is_absolute() && shell.is_file())
        .unwrap_or_else(|| PathBuf::from("/bin/zsh"));
    const START: &str = "__ELSECREW_PATH_START__";
    const END: &str = "__ELSECREW_PATH_END__";
    // Interactive login, like a new Terminal window: nvm and similar set PATH
    // in the interactive files. Their own output is cut away by the markers.
    let output = run_bounded(
        Command::new(&shell)
            .args(["-ilc", &format!("printf '{START}%s{END}' \"$PATH\"")]),
        Duration::from_secs(5),
    )?;
    let text = String::from_utf8(output).ok()?;
    let start = text.rfind(START)? + START.len();
    let end = start + text[start..].find(END)?;
    let path = text[start..end].trim();
    (!path.is_empty() && path.len() <= 16 * 1024 && path.split(':').any(|e| e.starts_with('/')))
        .then(|| path.to_owned())
}

/// Runs a short command with no input and a deadline; the child is killed at
/// the deadline. Only its standard output comes back.
fn run_bounded(command: &mut Command, limit: Duration) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = (&mut stdout).take(64 * 1024).read_to_end(&mut bytes);
        bytes
    });
    let deadline = Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    reader.join().ok()
}

fn executable_file(path: &Path) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let real = std::fs::canonicalize(path).ok()?;
    let meta = std::fs::metadata(&real).ok()?;
    (meta.is_file() && meta.permissions().mode() & 0o111 != 0).then_some(real)
}

fn fallbacks(cli: Cli) -> Vec<PathBuf> {
    let mut list = Vec::new();
    if cli == Cli::Codex {
        for app in ["ChatGPT", "Codex"] {
            list.push(PathBuf::from(format!(
                "/Applications/{app}.app/Contents/Resources/codex-cli/CodexCLI.app/Contents/MacOS/codex"
            )));
            list.push(PathBuf::from(format!("/Applications/{app}.app/Contents/Resources/codex")));
        }
    }
    if let Some(home) = home() {
        list.push(home.join(".local/bin").join(cli.program()));
    }
    list
}

/// The pinned path when set (and only that one), otherwise the first match on
/// the login PATH, otherwise the known install places.
pub(crate) fn locate(cli: Cli) -> Result<Located, crate::SidecarError> {
    if let Some(pin) = pinned(cli) {
        return executable_file(&pin)
            .map(|path| Located { path, source: Source::Pinned })
            .ok_or_else(|| missing(cli));
    }
    for entry in login_path().split(':').filter(|entry| entry.starts_with('/')) {
        if let Some(path) = executable_file(&Path::new(entry).join(cli.program())) {
            return Ok(Located { path, source: Source::LoginPath });
        }
    }
    fallbacks(cli)
        .iter()
        .find_map(|candidate| executable_file(candidate))
        .map(|path| Located { path, source: Source::Fallback })
        .ok_or_else(|| missing(cli))
}

/// Codex ships a `codex-code-mode-host` beside its native binary in some
/// installs. When there is none (npm, Homebrew), the CLI itself stands in so
/// the launch keeps one pair of pinned files.
pub(crate) fn codex_companion(cli: &Path) -> PathBuf {
    let parent = cli.parent();
    let candidates = [
        parent.map(|dir| dir.join("codex-code-mode-host")),
        // ChatGPT.app: codex-cli/CodexCLI.app/Contents/MacOS/codex → codex-cli/bin/
        parent.and_then(|dir| dir.ancestors().nth(3)).map(|dir| dir.join("bin/codex-code-mode-host")),
    ];
    candidates
        .into_iter()
        .flatten()
        .find_map(|candidate| executable_file(&candidate))
        .unwrap_or_else(|| cli.to_path_buf())
}

/// The CLI's own `--version` line (bounded, 128 characters), for Settings and
/// the run record. `None` when it does not answer in time.
pub(crate) fn version(path: &Path) -> Option<String> {
    let output = run_bounded(
        Command::new(path)
            .arg("--version")
            .env_clear()
            .env("PATH", login_path())
            .envs(home().map(|home| ("HOME", home)))
            .env("DISABLE_AUTOUPDATER", "1")
            .env("NO_COLOR", "1"),
        Duration::from_secs(10),
    )?;
    let text = String::from_utf8(output).ok()?;
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    let line: String = line.chars().filter(|c| !c.is_control()).take(128).collect();
    (!line.is_empty()).then_some(line)
}

/// Settings view of one CLI: what is pinned, what was found, its version.
pub(crate) fn describe(cli: Cli) -> serde_json::Value {
    let pinned = pinned(cli).and_then(|path| path.to_str().map(str::to_owned));
    match locate(cli) {
        Ok(found) => serde_json::json!({
            "pinned": pinned,
            "found": found.path.to_str(),
            "source": found.source.as_str(),
            "version": version(&found.path),
        }),
        Err(_) => serde_json::json!({"pinned": pinned, "found": null, "source": null, "version": null}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtimes_name_their_cli() {
        assert_eq!(Cli::from_runtime("codex"), Some(Cli::Codex));
        assert_eq!(Cli::from_runtime("claude-code").map(Cli::runtime), Some("claude-code"));
        assert_eq!(Cli::from_runtime("other"), None);
    }

    #[test]
    fn pins_must_be_plain_absolute_paths() {
        assert!(valid_pin("/opt/homebrew/bin/codex"));
        assert!(!valid_pin("codex"));
        assert!(!valid_pin("/bin/co\ndex"));
        assert!(!valid_pin(""));
    }

    #[test]
    fn a_pinned_file_wins_and_links_resolve_to_the_real_file() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let real = root.path().join("real-codex");
        std::fs::write(&real, b"#!/bin/sh\necho codex-cli 9.9.9\n").unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o755)).unwrap();
        let link = root.path().join("codex");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        set_pinned(Cli::Codex, Some(link));
        let found = locate(Cli::Codex).unwrap();
        assert_eq!(found.source, Source::Pinned);
        assert_eq!(found.path, std::fs::canonicalize(&real).unwrap());
        assert_eq!(version(&found.path).as_deref(), Some("codex-cli 9.9.9"));
        // No companion beside it: the CLI stands in for itself.
        assert_eq!(codex_companion(&found.path), found.path);
        // A pinned path that is gone is missing; nothing else is tried.
        set_pinned(Cli::Codex, Some(root.path().join("gone")));
        assert_eq!(locate(Cli::Codex).unwrap_err().kind(), "providerExecutableMissing");
        set_pinned(Cli::Codex, None);
    }
}
