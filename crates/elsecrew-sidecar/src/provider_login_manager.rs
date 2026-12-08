//! App-owned Codex login only; never starts a thread/turn or reads legacy credentials.
use crate::{
    provider_executable::PinnedExecutable,
    provider_login_gate,
    provider_login_session::{LoginProgress, LoginSession},
    provider_profile::CodexProfileBinding,
    SidecarError, Storage,
};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

#[derive(Default)]
pub(crate) struct LoginManager {
    claude: bool,
    worker: Option<JoinHandle<()>>,
    cancel: Arc<AtomicBool>,
    view: Arc<Mutex<Value>>,
    attempt: Option<String>,
    code: Arc<Mutex<Option<String>>>,
}

impl LoginManager {
    pub(crate) fn claude() -> Self {
        let mut manager = Self::default();
        manager.claude = true;
        manager
    }
    #[cfg(test)]
    pub(crate) fn request(
        &mut self,
        storage: &Storage,
        params: &Value,
    ) -> Result<Value, SidecarError> {
        self.request_inner(storage, params, None)
    }

    pub(crate) fn request_with_projects(
        &mut self, storage: &Storage, params: &Value, projects: &crate::project::ProjectManager,
    ) -> Result<Value, SidecarError> {
        self.request_inner(storage, params, Some(projects))
    }

    /// After a deleted task's stopped run was settled, release a sign-in hold
    /// bound to that run while its workspace evidence still exists. Uses the
    /// same proof as the explicit "recover" action; a failed proof changes
    /// nothing and the user can still check again later.
    pub(crate) fn release_bound_fence(&mut self, storage: &Storage, projects: &crate::project::ProjectManager) -> bool {
        self.reap_finished();
        if self.worker.is_some() {
            return false;
        }
        // Run holds first: they never block the sign-in hold's proof.
        let sign_in = |profile: &dyn crate::provider_profile::LoginProfile| crate::provider_login_process::settling(|| {
            let _ = crate::provider_login_process::clean_publish_leftovers(profile);
            let _ = recover_run_holds(profile, storage, Some(projects));
            if !crate::provider_login_process::has_login_hold(profile)? {
                return Err(SidecarError::new("providerLoginRecoveryRequired", "no sign-in hold"));
            }
            crate::provider_login_process::recover_confirmed_login(profile)
                .or_else(|_| crate::provider_login_process::recover_settled_login(profile))
                .or_else(|error| recover_bound(profile, storage, Some(projects), error))
        });
        let result = if self.claude {
            crate::provider_claude_profile::ClaudeProfileBinding::from_storage(storage).and_then(|profile| sign_in(&profile))
        } else {
            CodexProfileBinding::from_storage(storage).and_then(|profile| sign_in(&profile))
        };
        let released = result.is_ok();
        if released {
            // Only a view that was showing this very hold is cleared; any
            // other state (for example "connected") stays what it was.
            let mut view = self.view.lock().unwrap_or_else(|e| e.into_inner());
            if view["error"] == "providerLoginRecoveryRequired" {
                *view = json!({"state":"idle","attemptId":self.attempt,"authUrl":null,"error":null});
            }
        }
        released
    }

    fn request_inner(
        &mut self, storage: &Storage, params: &Value, projects: Option<&crate::project::ProjectManager>,
    ) -> Result<Value, SidecarError> {
        self.reap_finished();
        let action = params
            .get("action")
            .and_then(Value::as_str)
            .ok_or_else(invalid)?;
        let id = params.get("attemptId").and_then(Value::as_str);
        let provider = params.get("provider");
        if provider.is_some_and(|value| {
            value.as_str() != Some(if self.claude { "claude" } else { "codex" })
        }) {
            return Err(invalid());
        }
        if params.as_object().is_none_or(|p| {
            p.len()
                != (if action == "status" {
                    1
                } else if action == "submitCode" {
                    3
                } else {
                    2
                }) + usize::from(provider.is_some())
        }) {
            return Err(invalid());
        }
        if action != "status"
            && id.is_none_or(|id| {
                id.is_empty()
                    || id.len() > 80
                    || !id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
            })
        {
            return Err(invalid());
        }
        match action {
            "status" => {}
            "diagnose" => {
                if self.attempt.as_deref() == id {
                    return Ok(self.status());
                }
                if self.worker.is_some()
                    || self.view.lock().unwrap_or_else(|e| e.into_inner())["error"]
                        == "providerLoginRecoveryRequired"
                {
                    return Err(invalid());
                }
                self.attempt = id.map(str::to_owned);
                self.cancel = Arc::new(AtomicBool::new(false));
                self.view = Arc::new(Mutex::new(
                    json!({"state":"diagnosing","attemptId":id,"authUrl":null,"error":null}),
                ));
                let view = self.view.clone();
                let cancel = self.cancel.clone();
                let claude = self.claude;
                let attempt = self.attempt.clone();
                // Inspect the same executable candidates as login. Codex uses
                // the OS signature verifier, not the provider or its credentials.
                self.worker = Some(thread::spawn(move || {
                    let result = if claude {
                        crate::provider_claude_login::diagnose()
                    } else {
                        select_installed_codex_pair().map(|_| ())
                    };
                    let (state, error) = if cancel.load(Ordering::Acquire) {
                        ("canceled", None)
                    } else {
                        match &result {
                            Ok(()) => ("installed", None),
                            Err(error) => ("failed", Some(error.kind())),
                        }
                    };
                    *view.lock().unwrap_or_else(|e| e.into_inner()) =
                        json!({"state":state,"attemptId":attempt,"authUrl":null,"error":error});
                }));
            }
            "recover" => {
                if self.worker.is_some() {
                    return Err(invalid());
                }
                // Runs' own holds whose runs ended, then the sign-in hold:
                // one recovery pass, one settle budget for all of it.
                let recover = |profile: &dyn crate::provider_profile::LoginProfile| crate::provider_login_process::settling(|| {
                    crate::provider_login_process::clean_publish_leftovers(profile)?;
                    let runs = recover_run_holds(profile, storage, projects);
                    if !crate::provider_login_process::has_login_hold(profile)? {
                        return runs;
                    }
                    crate::provider_login_process::recover_confirmed_login(profile)
                        .or_else(|_| crate::provider_login_process::recover_settled_login(profile))
                        .or_else(|error| recover_bound(profile, storage, projects, error))
                        .and(runs)
                });
                let result = if self.claude {
                    crate::provider_claude_profile::ClaudeProfileBinding::from_storage(storage).and_then(|profile| recover(&profile))
                } else {
                    CodexProfileBinding::from_storage(storage).and_then(|profile| recover(&profile))
                };
                self.attempt = id.map(str::to_owned);
                *self.view.lock().unwrap_or_else(|e| e.into_inner()) = match result {
                    Ok(()) => json!({"state":"idle","attemptId":id,"authUrl":null,"error":null}),
                    Err(error) => {
                        json!({"state":"failed","attemptId":id,"authUrl":null,"error":error.kind()})
                    }
                };
            }
            "submitCode" => {
                let code = params
                    .get("code")
                    .and_then(Value::as_str)
                    .ok_or_else(invalid)?;
                if !self.claude
                    || self.attempt.as_deref() != id
                    || !valid_code(code)
                    || self.cancel.load(Ordering::Acquire)
                    || self.worker.as_ref().is_none_or(|w| w.is_finished())
                {
                    return Err(invalid());
                }
                let mut view = self.view.lock().unwrap_or_else(|e| e.into_inner());
                if view["state"] != "waiting" {
                    return Err(invalid());
                }
                *self.code.lock().unwrap_or_else(|e| e.into_inner()) = Some(code.to_owned());
                view["state"] = "verifying".into();
                view["authUrl"] = Value::Null;
            }
            "cancel" => {
                if self.attempt.as_deref() == id {
                    self.cancel.store(true, Ordering::Release);
                    self.code.lock().unwrap_or_else(|e| e.into_inner()).take();
                    let mut view = self.view.lock().unwrap_or_else(|e| e.into_inner());
                    if view.is_object() {
                        view["authUrl"] = Value::Null;
                    }
                }
            }
            "start" | "check" => {
                if self.attempt.as_deref() == id {
                    return Ok(self.status());
                }
                if self.worker.as_ref().is_some_and(|w| !w.is_finished()) {
                    return Err(invalid());
                }
                if let Some(worker) = self.worker.take() {
                    let _ = worker.join();
                }
                self.attempt = id.map(str::to_owned);
                self.cancel = Arc::new(AtomicBool::new(false));
                self.code = Arc::new(Mutex::new(None));
                self.view = Arc::new(Mutex::new(
                    json!({"state":"starting","attemptId":id,"authUrl":null,"error":null}),
                ));
                let profile = match if self.claude {
                    crate::provider_claude_profile::ClaudeProfileBinding::from_storage(storage)
                        .map(Profile::Claude)
                } else {
                    CodexProfileBinding::from_storage(storage).map(Profile::Codex)
                } {
                    Ok(profile) => profile,
                    Err(error) => {
                        *self.view.lock().unwrap_or_else(|e| e.into_inner()) = json!({"state":"failed","attemptId":id,"authUrl":null,"error":error.kind()});
                        return Ok(self.status());
                    }
                };
                let view = self.view.clone();
                let cancel = self.cancel.clone();
                let code = self.code.clone();
                let attempt = self.attempt.clone().unwrap();
                let check_only = action == "check";
                self.worker = Some(thread::spawn(move || {
                    let publish = |state: &str, url: Option<String>, error: Option<&str>| {
                        let mut view = view.lock().unwrap_or_else(|e| e.into_inner());
                        if state == "waiting" && cancel.load(Ordering::Acquire) {
                            return;
                        }
                        *view =
                            json!({"state":state,"attemptId":attempt,"authUrl":url,"error":error});
                    };
                    let result = match &profile {
                        Profile::Codex(profile) => run(profile, &cancel, &publish, check_only),
                        Profile::Claude(profile) => crate::provider_claude_login::run(
                            profile, &cancel, &publish, check_only, &code,
                        ),
                    };
                    code.lock().unwrap_or_else(|e| e.into_inner()).take();
                    if let Err(error) = result {
                        if cancel.load(Ordering::Acquire)
                            && error.kind() != "providerLoginRecoveryRequired"
                        {
                            publish("canceled", None, None);
                        } else {
                            publish("failed", None, Some(error.kind()));
                        }
                    }
                }));
            }
            _ => return Err(invalid()),
        }
        Ok(self.status())
    }

    fn status(&self) -> Value {
        let mut view = self.view.lock().unwrap_or_else(|e| e.into_inner());
        if view.is_null() {
            return json!({"state":"idle","attemptId":null,"authUrl":null,"error":null});
        }
        let mut result = view.clone();
        if result["state"] == "installed" && self.cancel.load(Ordering::Acquire) {
            result["state"] = "canceled".into();
            view["state"] = "canceled".into();
        }
        // Do not trigger the renderer's account check until diagnosis releases
        // its worker slot, even if publication wins the final-thread-exit race.
        if result["state"] == "installed"
            && self
                .worker
                .as_ref()
                .is_some_and(|worker| !worker.is_finished())
        {
            result["state"] = "diagnosing".into();
        }
        view["authUrl"] = Value::Null; // one browser handoff; never persist or log OAuth URL
        result
    }

    /// Installation must not replace a binary while diagnosis/login/runtime owns it.
    /// Inspect only the app-data fence, without preparing or reading credentials.
    pub(crate) fn blocks_installation(&mut self, storage: &Storage) -> bool {
        self.reap_finished();
        if self.worker.is_some()
            || self.view.lock().unwrap_or_else(|e| e.into_inner())["error"]
                == "providerLoginRecoveryRequired"
        {
            return true;
        }
        let Some(parent) = storage.path().parent() else {
            return true;
        };
        let Ok(directory) = crate::provider_profile::open_absolute_directory(parent) else {
            return true;
        };
        let name = if self.claude {
            "claude-login.pending"
        } else {
            "codex-login.pending"
        };
        // A run's own hold (ADE multi-project P5) blocks an install as the sign-in hold does.
        let prefix = if self.claude { "claude" } else { "codex" };
        if crate::provider_login_process::run_hold_names(&directory, prefix).map_or(true, |names| !names.is_empty()) {
            return true;
        }
        match directory.symlink_metadata(name) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            _ => true,
        }
    }

    pub(crate) fn prepare_quit(&mut self) -> bool {
        self.cancel.store(true, Ordering::Release);
        self.code.lock().unwrap_or_else(|e| e.into_inner()).take();
        self.reap_finished();
        self.worker.as_ref().is_none_or(|w| w.is_finished())
            && self
                .view
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get("error")
                .and_then(Value::as_str)
                != Some("providerLoginRecoveryRequired")
    }

    fn reap_finished(&mut self) {
        if self
            .worker
            .as_ref()
            .is_some_and(|worker| worker.is_finished())
            && self.worker.take().unwrap().join().is_err()
        {
            *self.view.lock().unwrap_or_else(|e| e.into_inner()) = json!({"state":"failed","attemptId":self.attempt,"authUrl":null,"error":"providerLoginRecoveryRequired"});
        }
    }
}
fn recover_bound(profile: &dyn crate::provider_profile::LoginProfile, storage: &Storage,
    projects: Option<&crate::project::ProjectManager>, original: SidecarError) -> Result<(), SidecarError> {
    let Some(projects) = projects else { return Err(original); };
    crate::provider_login_process::recover_bound_run(profile, profile.pending_name(), |binding, identities| {
        crate::agent_runtime::verify_resolved_provider_fence(storage, projects, binding, identities)
    })
}

/// Each run's own hold (ADE multi-project P5) whose run has durably ended,
/// by the same proof as a bound sign-in hold. A hold a live run still owns is
/// busy and simply stays. The first unproven one is the error.
///
/// Contended holds are asked again together within one recovery pass's
/// budget (`provider_login_process::settling`): a first sweep answers every
/// contended lock at once, then only those are asked again until the
/// budget ends. However many runs are live, a pass waits once (PR #24
/// review I2).
pub(crate) fn recover_run_holds(profile: &dyn crate::provider_profile::LoginProfile, storage: &Storage,
    projects: Option<&crate::project::ProjectManager>) -> Result<(), SidecarError> {
    use crate::provider_login_process::{settle_deadline, settling, without_settling};
    settling(|| {
        let deadline = settle_deadline();
        // A model list, a check, or a run that died before it was bound: the
        // hold's own proof, no run record needed (PR #20 review B2).
        let attempt = |name: &str| without_settling(|| match crate::provider_login_process::recover_unbound_run(profile, name) {
            Ok(true) => Ok(()),
            Ok(false) => match projects {
                Some(projects) => crate::provider_login_process::recover_bound_run(profile, name, |binding, identities| {
                    crate::agent_runtime::verify_resolved_provider_fence(storage, projects, binding, identities)
                }),
                None => Err(SidecarError::new("providerLoginRecoveryRequired", "a run hold needs its run's record")),
            },
            Err(error) => Err(error),
        });
        let mut result = Ok(());
        let settle = |outcome: Result<(), SidecarError>, result: &mut Result<(), SidecarError>| match outcome {
            Ok(()) => false,
            Err(error) if error.kind() == "providerBusy" => true,
            Err(error) => {
                if result.is_ok() { *result = Err(error) }
                false
            }
        };
        let mut contended: Vec<String> = Vec::new();
        for name in crate::provider_login_process::profile_run_holds(profile)? {
            if settle(attempt(&name), &mut result) { contended.push(name); }
        }
        while !contended.is_empty() && deadline.is_some_and(|until| std::time::Instant::now() < until) {
            std::thread::sleep(std::time::Duration::from_millis(2));
            contended.retain(|name| settle(attempt(name), &mut result));
        }
        result
    })
}

pub(super) fn valid_code(code: &str) -> bool {
    !code.is_empty()
        && code.len() <= 4096
        && code
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-#.=~".contains(&b))
}
impl Drop for LoginManager {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
fn invalid() -> SidecarError {
    SidecarError::new("invalidParams", "invalid login request")
}
fn unavailable() -> SidecarError {
    SidecarError::new(
        "providerUnavailable",
        "supported Codex executable is unavailable",
    )
}
enum Profile {
    Codex(CodexProfileBinding),
    Claude(crate::provider_claude_profile::ClaudeProfileBinding),
}
#[cfg(test)]
pub(super) fn digest(value: &str) -> [u8; 32] {
    let mut bytes = [0; 32];
    for (i, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&value[i * 2..i * 2 + 2], 16).expect("fixed digest");
    }
    bytes
}

fn codex_installation_roots(home: Option<&Path>) -> Vec<PathBuf> {
    // Preserve existing bundle preference. The legacy installer places both
    // native executables in ~/.local/bin; never search PATH or run a launcher.
    let mut roots = vec![
        PathBuf::from("/Applications/ChatGPT.app/Contents/Resources"),
        PathBuf::from("/Applications/Codex.app/Contents/Resources"),
    ];
    if let Some(home) = home.filter(|home| {
        home.is_absolute()
            && home.components().all(|part| {
                matches!(
                    part,
                    std::path::Component::RootDir | std::path::Component::Normal(_)
                )
            })
    }) {
        roots.push(home.join(".local/bin"));
    }
    roots
}

/// The person's own `codex` (pinned in Settings, else the login PATH, else
/// the known install places) and its companion `codex-code-mode-host` when
/// one sits beside it, otherwise the CLI itself (Orca-style stage 1).
pub(crate) fn select_installed_codex_pair(
) -> Result<(PinnedExecutable, PinnedExecutable), SidecarError> {
    let found = crate::cli_locator::locate(crate::cli_locator::Cli::Codex)?;
    let companion = crate::cli_locator::codex_companion(&found.path);
    Ok((PinnedExecutable::open_located(&found.path)?, PinnedExecutable::open_located(&companion)?))
}

/// Before stage 1: only the app bundles and the native installer's places.
#[allow(dead_code)]
fn select_bundled_codex_pair(
) -> Result<(PinnedExecutable, PinnedExecutable), SidecarError> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let roots = codex_installation_roots(home.as_deref());
    match select_signed_pair(&roots.iter().map(PathBuf::as_path).collect::<Vec<_>>()) {
        Ok(pair) => Ok(pair),
        Err(original) => {
            // Official standalone installs use two fixed launcher links and one
            // current-release link. Resolve their contents without following them;
            // authenticate the concrete files, never execute a mutable launcher.
            if roots.len() != 3 {
                return Err(original);
            }
            let Ok(bin) = standalone_package_bin(home.as_deref().ok_or_else(unavailable)?) else {
                return Err(original);
            };
            authenticate_standalone_pair(&bin)
        }
    }
}

/// Exact native-installer destination. Never fall back to an existing app bundle
/// when verifying a newly completed standalone installation.
pub(crate) fn select_standalone_codex_pair(
    home: &Path,
) -> Result<(PinnedExecutable, PinnedExecutable), SidecarError> {
    let bin = standalone_package_bin(home)?;
    authenticate_standalone_pair(&bin)
}

fn authenticate_standalone_pair(
    bin: &Path,
) -> Result<(PinnedExecutable, PinnedExecutable), SidecarError> {
    Ok((
        PinnedExecutable::open_located(&bin.join("codex"))?,
        PinnedExecutable::open_located(&bin.join("codex-code-mode-host"))?,
    ))
}

fn standalone_package_bin(home: &Path) -> Result<PathBuf, SidecarError> {
    let base = home.join(".codex/packages/standalone");
    let launchers = crate::provider_profile::open_absolute_directory(&home.join(".local/bin"))?;
    for name in ["codex", "codex-code-mode-host"] {
        let target = launchers
            .read_link_contents(name)
            .map_err(|_| unavailable())?;
        if target.as_os_str() != base.join("current/bin").join(name).as_os_str() {
            return Err(unavailable());
        }
    }
    let directory = crate::provider_profile::open_absolute_directory(&base)?;
    let current = directory
        .read_link_contents("current")
        .map_err(|_| unavailable())?;
    let releases = base.join("releases");
    let name = current.strip_prefix(&releases).map_err(|_| unavailable())?;
    let name = name.to_str().ok_or_else(unavailable)?;
    // One installer-generated version/platform component; no nested directories,
    // relative traversal, shell syntax, or arbitrary CODEX_HOME override.
    if name.len() > 128
        || !name.as_bytes().first().is_some_and(u8::is_ascii_digit)
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'.' || byte == b'-')
        || !(name.ends_with("-aarch64-apple-darwin") || name.ends_with("-x86_64-apple-darwin"))
        || current.as_os_str() != releases.join(name).as_os_str()
    {
        return Err(unavailable());
    }
    let bin = releases.join(name).join("bin");
    // Reject linked release/bin ancestors before returning the concrete candidate.
    crate::provider_profile::open_absolute_directory(&bin)?;
    Ok(bin)
}

fn select_signed_pair(
    roots: &[&Path],
) -> Result<(PinnedExecutable, PinnedExecutable), SidecarError> {
    select_candidates(roots, |cli, host| {
        Ok((
            PinnedExecutable::open_located(cli)?,
            PinnedExecutable::open_located(host)?,
        ))
    })
}

#[cfg(test)]
fn select_pair(
    roots: &[&Path],
    pairs: &[(&str, &str)],
) -> Result<(PinnedExecutable, PinnedExecutable), SidecarError> {
    select_candidates(roots, |cli, host| {
        for (cli_hash, host_hash) in pairs {
            if let (Ok(cli), Ok(host)) = (
                PinnedExecutable::open(cli, digest(cli_hash)),
                PinnedExecutable::open(host, digest(host_hash)),
            ) {
                return Ok((cli, host));
            }
        }
        Err(unavailable())
    })
}

fn select_candidates(
    roots: &[&Path],
    authenticate: impl Fn(&Path, &Path) -> Result<(PinnedExecutable, PinnedExecutable), SidecarError>,
) -> Result<(PinnedExecutable, PinnedExecutable), SidecarError> {
    let mut present = false;
    for root in roots {
        // 0.158 packages a shell wrapper in bin/. Bypass it: pin and execute
        // the signed native binary inside CodexCLI.app directly.
        for (cli_relative, host_relative) in [
            (
                "codex-cli/CodexCLI.app/Contents/MacOS/codex",
                "codex-cli/bin/codex-code-mode-host",
            ),
            ("codex", "codex-code-mode-host"),
        ] {
            let path = root.join(cli_relative);
            present |= std::fs::symlink_metadata(&path).is_ok();
            if let Ok(pair) = authenticate(&path, &root.join(host_relative)) {
                return Ok(pair);
            }
        }
    }
    Err(SidecarError::new(
        if present {
            "providerExecutableChanged"
        } else {
            "providerExecutableMissing"
        },
        "Supported provider executable pair is unavailable",
    ))
}

fn run(
    profile: &CodexProfileBinding,
    cancel: &AtomicBool,
    publish: &impl Fn(&str, Option<String>, Option<&str>),
    check_only: bool,
) -> Result<(), SidecarError> {
    let (executable, helper) = select_installed_codex_pair()?;
    let home = profile.revalidate()?;
    if cancel.load(Ordering::Acquire) {
        publish("canceled", None, None);
        return Ok(());
    }
    let mut session = LoginSession::begin_with_barrier(
        profile,
        || {
            let path = executable
                .revalidate()
                .map_err(|_| std::io::Error::other("executable changed"))?;
            helper
                .revalidate()
                .map_err(|_| std::io::Error::other("helper changed"))?;
            // The person's own Codex and sign-in (`~/.codex`), shared with
            // their terminal (Orca-style stage 1); the app folder is only the
            // scratch place. Their MCP servers stay off here too.
            let mut command = provider_login_gate::command(
                path,
                &[
                    "app-server".as_ref(),
                    "--listen".as_ref(),
                    "stdio://".as_ref(),
                    "-c".as_ref(),
                    "mcp_servers={}".as_ref(),
                    "-c".as_ref(),
                    "features.hooks=false".as_ref(),
                    "-c".as_ref(),
                    "features.apps=false".as_ref(),
                    "-c".as_ref(),
                    "features.plugins=false".as_ref(),
                ],
                &home,
            )?;
            if let Some(user_home) = std::env::var_os("HOME").filter(|value| Path::new(value).is_absolute()) {
                command.env("HOME", user_home);
            }
            command
                .env("TMPDIR", home.join("tmp"))
                .env("PATH", crate::cli_locator::login_path());
            command.spawn()
        },
        |child| {
            executable
                .revalidate()
                .map_err(|_| std::io::Error::other("executable changed"))?;
            helper
                .revalidate()
                .map_err(|_| std::io::Error::other("helper changed"))?;
            if cancel.load(Ordering::Acquire) {
                return Err(std::io::Error::other("login canceled before release"));
            }
            provider_login_gate::release(child)
        },
        cancel,
        check_only,
    )?;
    loop {
        let progress = session.advance(cancel).inspect_err(|error| {
            if error.kind() == "providerLoginRecoveryRequired" {
                // Keep the owner alive across delayed OS observations. Even a
                // later successful reap cannot erase the original evidence fence.
                retry_cleanup_ticks(|| session.retry_cleanup());
            }
        })?;
        match progress {
            LoginProgress::Pending => {}
            LoginProgress::Browser(browser) => publish("waiting", Some(browser.auth_url), None),
            LoginProgress::CredentialsObserved => {
                publish("connected", None, None);
                return Ok(());
            }
            LoginProgress::CredentialsAbsent => {
                publish("idle", None, None);
                return Ok(());
            }
            LoginProgress::Canceled => {
                publish("canceled", None, None);
                return Ok(());
            }
        }
        thread::sleep(Duration::from_millis(25));
    }
}

pub(super) fn retry_cleanup_ticks(mut cleanup: impl FnMut() -> Result<(), SidecarError>) {
    for _ in 0..10 {
        thread::sleep(Duration::from_millis(100));
        if cleanup().is_ok() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn official_standalone_links_select_only_concrete_release_files() {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().canonicalize().unwrap();
        let base = home.join(".codex/packages/standalone");
        let launchers = home.join(".local/bin");
        let release = base.join("releases/0.999.0-aarch64-apple-darwin");
        std::fs::create_dir_all(release.join("bin")).unwrap();
        std::fs::create_dir_all(&launchers).unwrap();
        for name in ["codex", "codex-code-mode-host"] {
            symlink(base.join("current/bin").join(name), launchers.join(name)).unwrap();
        }
        symlink(&release, base.join("current")).unwrap();
        assert_eq!(standalone_package_bin(&home).unwrap(), release.join("bin"));
        for bad in [
            home.join("outside"),
            base.join("releases/../outside"),
            base.join("releases/0.999.0-aarch64-apple-darwin/extra"),
            base.join("releases/0.999.0-unknown-platform"),
            PathBuf::from("releases/0.999.0-aarch64-apple-darwin"),
        ] {
            std::fs::remove_file(base.join("current")).unwrap();
            symlink(bad, base.join("current")).unwrap();
            assert!(standalone_package_bin(&home).is_err());
        }
        std::fs::remove_file(base.join("current")).unwrap();
        symlink(&release, base.join("current")).unwrap();
        std::fs::remove_file(launchers.join("codex-code-mode-host")).unwrap();
        symlink(
            home.join("other-host"),
            launchers.join("codex-code-mode-host"),
        )
        .unwrap();
        assert!(standalone_package_bin(&home).is_err());
        std::fs::remove_file(launchers.join("codex-code-mode-host")).unwrap();
        symlink(
            base.join("current/bin/codex-code-mode-host"),
            launchers.join("codex-code-mode-host"),
        )
        .unwrap();
        let outside = home.join("outside-bin");
        std::fs::create_dir(&outside).unwrap();
        std::fs::remove_dir(release.join("bin")).unwrap();
        symlink(outside, release.join("bin")).unwrap();
        assert!(standalone_package_bin(&home).is_err());
    }

    #[test]
    fn installation_roots_preserve_bundles_and_bound_standalone_to_home() {
        let bundles = codex_installation_roots(None);
        assert_eq!(bundles.len(), 2);
        for invalid in ["", "relative", "/Users/example/../other"] {
            assert_eq!(codex_installation_roots(Some(Path::new(invalid))), bundles);
        }
        let roots = codex_installation_roots(Some(Path::new("/Users/example")));
        assert_eq!(&roots[..2], bundles.as_slice());
        assert_eq!(roots[2], Path::new("/Users/example/.local/bin"));
    }

    #[test]
    fn standalone_fallback_requires_a_complete_authenticated_pair_in_one_root() {
        use sha2::{Digest, Sha256};
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let bundle = root.join("bundle");
        let standalone = root.join(".local/bin");
        std::fs::create_dir_all(&bundle).unwrap();
        std::fs::create_dir_all(&standalone).unwrap();
        let cli_hash = format!("{:x}", Sha256::digest(b"cli"));
        let host_hash = format!("{:x}", Sha256::digest(b"host"));
        let pairs = [(cli_hash.as_str(), host_hash.as_str())];
        let write = |path: &Path, bytes: &[u8]| {
            std::fs::write(path, bytes).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
        };
        write(&bundle.join("codex"), b"cli");
        write(&standalone.join("codex-code-mode-host"), b"host");
        assert!(select_pair(&[&bundle, &standalone], &pairs).is_err());
        write(&standalone.join("codex"), b"untrusted");
        assert!(select_pair(&[&bundle, &standalone], &pairs).is_err());
        write(&standalone.join("codex"), b"cli");
        let (cli, host) = select_pair(&[&bundle, &standalone], &pairs).unwrap();
        assert_eq!(cli.revalidate().unwrap(), standalone.join("codex"));
        assert_eq!(
            host.revalidate().unwrap(),
            standalone.join("codex-code-mode-host")
        );
        write(&bundle.join("codex-code-mode-host"), b"host");
        let (cli, _) = select_pair(&[&bundle, &standalone], &pairs).unwrap();
        assert_eq!(cli.revalidate().unwrap(), bundle.join("codex"));
        std::fs::remove_file(standalone.join("codex")).unwrap();
        std::os::unix::fs::symlink(bundle.join("codex"), standalone.join("codex")).unwrap();
        assert!(select_pair(&[&standalone], &pairs).is_err());
    }

    #[test]
    fn diagnosis_cannot_clear_recovery_or_overlap_an_active_worker() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let storage = Storage::open(&root.join("elsecrew.sqlite3")).unwrap();
        let mut manager = LoginManager::default();
        *manager.view.lock().unwrap() = json!({"state":"failed","attemptId":"old","authUrl":null,"error":"providerLoginRecoveryRequired"});
        assert!(manager
            .request(&storage, &json!({"action":"diagnose","attemptId":"new"}))
            .is_err());
        assert!(!manager.prepare_quit());
        assert_eq!(manager.status()["error"], "providerLoginRecoveryRequired");
        manager.cancel.store(false, Ordering::Release);
        *manager.view.lock().unwrap() =
            json!({"state":"installed","attemptId":"old","authUrl":null,"error":null});
        let (release, wait) = std::sync::mpsc::channel();
        manager.worker = Some(thread::spawn(move || {
            let _ = wait.recv();
        }));
        assert_eq!(manager.status()["state"], "diagnosing");
        assert!(manager
            .request(&storage, &json!({"action":"diagnose","attemptId":"new"}))
            .is_err());
        release.send(()).unwrap();
        manager.worker.take().unwrap().join().unwrap();
        assert_eq!(manager.status()["state"], "installed");
        manager.cancel.store(true, Ordering::Release);
        assert_eq!(manager.status()["state"], "canceled");
        assert!(!root.join("codex-profile-v1").exists());
    }

    #[test]
    fn admission_requires_one_complete_pair_and_reports_drift_separately() {
        use sha2::{Digest, Sha256};
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let a = format!("{:x}", Sha256::digest(b"cli-a"));
        let b = format!("{:x}", Sha256::digest(b"host-a"));
        let c = format!("{:x}", Sha256::digest(b"cli-b"));
        let d = format!("{:x}", Sha256::digest(b"host-b"));
        let pairs = [(a.as_str(), b.as_str()), (c.as_str(), d.as_str())];
        assert_eq!(
            select_pair(&[&root], &pairs).err().unwrap().kind(),
            "providerExecutableMissing"
        );
        for (name, bytes) in [
            ("codex", b"cli-a".as_slice()),
            ("codex-code-mode-host", b"host-b".as_slice()),
        ] {
            std::fs::write(root.join(name), bytes).unwrap();
            std::fs::set_permissions(root.join(name), std::fs::Permissions::from_mode(0o700))
                .unwrap();
        }
        assert_eq!(
            select_pair(&[&root], &pairs).err().unwrap().kind(),
            "providerExecutableChanged"
        );
        std::fs::write(root.join("codex-code-mode-host"), b"host-a").unwrap();
        assert!(select_pair(&[&root], &pairs).is_ok());
        std::fs::write(root.join("codex"), b"cli-b").unwrap();
        std::fs::write(root.join("codex-code-mode-host"), b"host-b").unwrap();
        assert!(select_pair(&[&root], &pairs).is_ok());
        let native = root.join("codex-cli/CodexCLI.app/Contents/MacOS/codex");
        let host = root.join("codex-cli/bin/codex-code-mode-host");
        std::fs::create_dir_all(native.parent().unwrap()).unwrap();
        std::fs::create_dir_all(host.parent().unwrap()).unwrap();
        std::fs::rename(root.join("codex"), &native).unwrap();
        std::fs::rename(root.join("codex-code-mode-host"), &host).unwrap();
        std::fs::write(root.join("codex-cli/bin/codex"), b"untrusted shell wrapper").unwrap();
        let (cli, _) = select_pair(&[&root], &pairs).unwrap();
        assert_eq!(cli.revalidate().unwrap(), native);
        std::fs::write(&host, b"host-a").unwrap();
        assert!(select_pair(&[&root], &pairs).is_err());
    }

    #[test]
    fn code_submission_is_private_single_use_and_bound_to_live_claude_attempt() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let storage = Storage::open(&root.join("elsecrew.sqlite3")).unwrap();
        let mut manager = LoginManager::claude();
        manager.attempt = Some("current".into());
        *manager.view.lock().unwrap() =
            json!({"state":"waiting","attemptId":"current","authUrl":null,"error":null});
        let cancel = manager.cancel.clone();
        manager.worker = Some(thread::spawn(move || {
            while !cancel.load(Ordering::Acquire) {
                thread::sleep(Duration::from_millis(5));
            }
        }));
        let mut request = json!({"action":"submitCode","provider":"claude","attemptId":"old","code":"synthetic#state"});
        assert!(manager.request(&storage, &request).is_err());
        request["attemptId"] = "current".into();
        let response = manager.request(&storage, &request).unwrap();
        assert_eq!(response["state"], "verifying");
        assert!(!response.to_string().contains("synthetic"));
        assert!(manager.request(&storage, &request).is_err());
        manager
            .request(&storage, &json!({"action":"cancel","attemptId":"current"}))
            .unwrap();
        assert!(manager.code.lock().unwrap().is_none());
        assert!(manager.request(&storage, &request).is_err());
        assert!(LoginManager::default().request(&storage, &request).is_err());
        for invalid in ["", "x\ny", "code secret", "https://host/code", "a\u{0}"] {
            assert!(!valid_code(invalid));
        }
    }

    #[test]
    fn cleanup_owner_is_retained_through_delayed_observations() {
        let mut probes = 0;
        retry_cleanup_ticks(|| {
            probes += 1;
            if probes < 3 {
                Err(unavailable())
            } else {
                Ok(())
            }
        });
        assert_eq!(probes, 3);
    }

    #[test]
    fn panicked_worker_never_authorizes_clean_quit() {
        let mut manager = LoginManager::default();
        manager.worker = Some(thread::spawn(|| panic!("injected worker failure")));
        while !manager.worker.as_ref().unwrap().is_finished() {
            thread::yield_now();
        }
        assert!(!manager.prepare_quit());
        assert_eq!(manager.status()["error"], "providerLoginRecoveryRequired");
    }

    #[test]
    fn cancel_never_hands_browser_url_out_and_unknown_cleanup_blocks_quit() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let storage = Storage::open(&root.join("elsecrew.sqlite3")).unwrap();
        let mut manager = LoginManager::default();
        manager.attempt = Some("test".into());
        *manager.view.lock().unwrap() = json!({"state":"waiting","attemptId":"test","authUrl":"https://auth.openai.com/authorize?state=private","error":null});
        let response = manager
            .request(&storage, &json!({"action":"cancel","attemptId":"test"}))
            .unwrap();
        assert!(response["authUrl"].is_null());
        assert!(manager.cancel.load(Ordering::Acquire));
        *manager.view.lock().unwrap() = json!({"state":"failed","attemptId":"test","authUrl":null,"error":"providerLoginRecoveryRequired"});
        assert!(!manager.prepare_quit());
    }

    #[test]
    fn explicit_recovery_resets_failure_without_starting_a_provider() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let storage = Storage::open(&root.join("elsecrew.sqlite3")).unwrap();
        let profile = CodexProfileBinding::from_storage(&storage).unwrap();
        let home = profile.revalidate().unwrap();
        let mut owner = crate::provider_login_process::LoginProcess::reserve(&profile).unwrap();
        // Vendor cache names may evolve; instruction files remain forbidden.
        let obstacle = home.join("AGENTS.md");
        std::fs::write(&obstacle, b"synthetic").unwrap();
        assert!(owner.finish().is_err());
        std::fs::remove_file(obstacle).unwrap();
        drop(owner);
        let mut manager = LoginManager::default();
        let status = manager
            .request(&storage, &json!({"action":"recover","attemptId":"repair"}))
            .unwrap();
        assert_eq!(status["state"], "idle");
        assert!(status["error"].is_null());
        assert!(manager.worker.is_none());
        assert!(!root.join("codex-login.pending").exists());
        assert!(!home.join("auth.json").exists());
        // A legacy record is not upgraded by the recovery action.
        std::fs::write(
            root.join("codex-login.pending"),
            b"elsecrew provider login pending v1\n",
        )
        .unwrap();
        let status = manager
            .request(&storage, &json!({"action":"recover","attemptId":"legacy"}))
            .unwrap();
        assert_eq!(status["state"], "failed");
        assert_eq!(status["error"], "providerLoginRecoveryRequired");
        assert!(root.join("codex-login.pending").exists());
    }

    /// Asking to recover with no hold at all is nothing to do: it must not
    /// leave the profile looking fenced (that also blocked quitting).
    #[test]
    fn recovering_with_no_hold_is_idle_and_lets_the_app_quit() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let storage = Storage::open(&root.join("elsecrew.sqlite3")).unwrap();
        let mut manager = LoginManager::default();
        let status = manager
            .request(&storage, &json!({"action":"recover","attemptId":"nothing"}))
            .unwrap();
        assert_eq!((status["state"].as_str(), status["error"].is_null()), (Some("idle"), true));
        assert!(manager.prepare_quit());
    }

    #[test]
    fn invalid_requests_and_private_profile_conflicts_do_not_start_worker() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let storage = Storage::open(&root.join("elsecrew.sqlite3")).unwrap();
        let mut manager = LoginManager::default();
        assert_eq!(
            manager
                .request(&storage, &json!({"action":"status"}))
                .unwrap()["state"],
            "idle"
        );
        assert!(manager
            .request(&storage, &json!({"action":"start","attemptId":"bad/path"}))
            .is_err());
        std::fs::create_dir(root.join("codex-profile-v1")).unwrap();
        std::fs::write(root.join("codex-profile-v1/foreign"), b"preserve").unwrap();
        assert_eq!(
            manager
                .request(&storage, &json!({"action":"start","attemptId":"test"}))
                .unwrap()["state"],
            "failed"
        );
        assert!(manager.worker.is_none());
        assert_eq!(
            std::fs::read(root.join("codex-profile-v1/foreign")).unwrap(),
            b"preserve"
        );
    }

    /// New temporary app-owned profile only. Opens no browser and performs no
    /// model call; requests an OAuth URL and then immediately cancels the login.
    #[test]
    #[ignore = "explicit model-free installed providers check smoke"]
    fn installed_providers_check_empty_profiles_without_login() {
        for mut manager in [LoginManager::default(), LoginManager::claude()] {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().canonicalize().unwrap();
            let storage = Storage::open(&root.join("elsecrew.sqlite3")).unwrap();
            manager
                .request(&storage, &json!({"action":"check","attemptId":"check"}))
                .unwrap();
            let deadline = Instant::now() + Duration::from_secs(40);
            loop {
                let status = manager
                    .request(&storage, &json!({"action":"status"}))
                    .unwrap();
                assert!(status["authUrl"].is_null());
                assert_ne!(status["state"], "waiting");
                assert_ne!(status["state"], "failed", "safe error: {}", status["error"]);
                if status["state"] == "idle" {
                    break;
                }
                assert!(Instant::now() < deadline);
                thread::sleep(Duration::from_millis(50));
            }
            assert!(manager.prepare_quit());
            assert!(!root
                .join(if manager.claude {
                    "claude-login.pending"
                } else {
                    "codex-login.pending"
                })
                .exists());
        }
    }

    #[test]
    #[ignore = "explicit model-free installed Claude login URL cancellation smoke"]
    fn installed_claude_login_url_then_cancel() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let storage = Storage::open(&root.join("elsecrew.sqlite3")).unwrap();
        let mut manager = LoginManager::claude();
        manager
            .request(&storage, &json!({"action":"start","attemptId":"smoke"}))
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut observed = false;
        loop {
            let status = manager
                .request(&storage, &json!({"action":"status"}))
                .unwrap();
            if status["state"] == "waiting" {
                observed = status["authUrl"].as_str().is_some_and(|s| {
                    s.starts_with("https://claude.ai/oauth/authorize?")
                        || s.starts_with("https://claude.com/cai/oauth/authorize?")
                });
                break;
            }
            if status["state"] == "failed" || Instant::now() >= deadline {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        manager
            .request(&storage, &json!({"action":"cancel","attemptId":"smoke"}))
            .unwrap();
        let cleanup_deadline = Instant::now() + Duration::from_secs(10);
        while !manager.prepare_quit() && Instant::now() < cleanup_deadline {
            thread::sleep(Duration::from_millis(50));
        }
        assert!(
            manager.prepare_quit(),
            "safe error: {}",
            manager.status()["error"]
        );
        assert!(
            observed,
            "OAuth URL not observed; safe error: {}",
            manager.status()["error"]
        );
        assert!(!root.join("claude-login.pending").exists());
    }

    #[test]
    #[ignore = "explicit model-free installed Codex login smoke"]
    fn installed_codex_login_url_then_cancel_without_browser() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let storage = Storage::open(&root.join("elsecrew.sqlite3")).unwrap();
        let mut manager = LoginManager::default();
        manager
            .request(&storage, &json!({"action":"start","attemptId":"smoke"}))
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(40);
        loop {
            let status = manager
                .request(&storage, &json!({"action":"status"}))
                .unwrap();
            assert!(Instant::now() < deadline, "login preparation deadline");
            assert_ne!(
                status["state"], "failed",
                "safe error code: {}",
                status["error"]
            );
            if status["state"] == "waiting" {
                assert!(status["authUrl"]
                    .as_str()
                    .is_some_and(|url| url.starts_with("https://")));
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        manager
            .request(&storage, &json!({"action":"cancel","attemptId":"smoke"}))
            .unwrap();
        while !manager.prepare_quit() {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(manager.status()["state"], "canceled");
        assert!(!root.join("codex-login.pending").exists());
    }
}
