//! Pinned parent invocation; not evidence of tool confinement or managed policy.
use super::{scoped_arguments, failure, ToolAccess};
use crate::{provider_executable::PinnedExecutable, provider_login_process::LoginProcess, SidecarError};
use std::{path::{Path, PathBuf}, process::{Child, Command}};

pub(crate) struct Scope {
    workspace: PathBuf,
    home: PathBuf,
    model: String,
    effort: Option<String>,
    access: ToolAccess,
    executable: PinnedExecutable,
}

impl Scope {
    pub(crate) fn revalidate(&self) -> Result<(), SidecarError> {
        let program = self.executable.revalidate()?;
        // Other live runs of this profile may have their sockets here (P5).
        crate::provider_profile::verify_claude_home_files(&self.home, Some(program))
    }

    pub(crate) fn verify(&self, workspace: &Path, home: &Path, model: &str, effort: Option<&str>, access: ToolAccess, owner: elsecrew_core::proctree::ProcIdentity) -> Result<(), SidecarError> {
        if self.workspace != workspace || self.home != home || self.model != model
            || self.effort.as_deref() != effort || self.access != access {
            return Err(super::initialization_failure("launch scope identity"));
        }
        let program = self.executable.revalidate()?;
        crate::provider_profile::verify_claude_runtime_files(&self.home, owner, Some(program))
    }
}

pub(crate) struct ClaudeCommand {
    command: Command,
    scope: Scope,
}

impl ClaudeCommand {
    #[cfg(test)]
    pub(crate) fn toy(home: &Path, workspace: &Path, model: &str, effort: Option<&str>, access: ToolAccess, script: &str) -> Result<Self, SidecarError> {
        use sha2::{Digest, Sha256};
        let path = Path::new("/bin/sh");
        let digest = Sha256::digest(std::fs::read(path).map_err(|_| failure())?).into();
        let executable = PinnedExecutable::open(path, digest)?;
        let command = crate::provider_login_gate::command(path, &["-c".as_ref(), script.as_ref()], workspace)
            .map_err(|_| failure())?;
        Ok(Self { command, scope: Scope { workspace:workspace.into(), home:home.into(), model:model.into(), effort:effort.map(str::to_owned), access, executable } })
    }

    pub(crate) fn new(executable: &Path, home: &Path, workspace: &Path, source: &Path, model: &str, effort: Option<&str>, access: ToolAccess) -> Result<Self, SidecarError> {
        Self::with_pin(PinnedExecutable::open_located(executable)?, home, workspace, source, model, effort, access)
    }

    /// The same command from an executable pinned ahead,
    /// off the engine's loop (ADE stabilization A). Arguments and environment
    /// are composed here, from the files as they are now (PR #25 review I2).
    pub(crate) fn with_pin(executable: PinnedExecutable, home: &Path, workspace: &Path, source: &Path, model: &str, effort: Option<&str>, access: ToolAccess) -> Result<Self, SidecarError> {
        let user_home = PathBuf::from(std::env::var_os("HOME").ok_or_else(failure)?);
        if !user_home.is_absolute() || user_home == home || !home.is_absolute() || !workspace.is_absolute()
            || home.starts_with(workspace) || workspace.starts_with(home)
            || executable.revalidate()?.starts_with(workspace)
        { return Err(failure()); }
        let args = scoped_arguments(model, effort, access, home, workspace, source)?;
        let borrowed: Vec<_> = args.iter().map(|arg| arg.as_os_str()).collect();
        let mut command = crate::provider_login_gate::command(executable.revalidate()?, &borrowed, workspace)
            .map_err(|_| failure())?;
        // The person's own home and sign-in, as their terminal has them
        // (Orca-style stage 1); their personal settings, hooks, MCP and
        // plugins stay off through the arguments (decision 2A). The gate
        // clears the inherited environment; no API keys/proxies are copied.
        // The app folder is only the scratch place for temporary files.
        command.env("HOME", user_home)
            .env("TMPDIR", home.join("tmp"))
            .env("PATH", crate::cli_locator::login_path())
            .env("BROWSER", "/usr/bin/false")
            .env("DISABLE_AUTOUPDATER", "1")
            // Non-interactive sessions must not register vendor built-in agents.
            // https://code.claude.com/docs/en/sub-agents#built-in-subagents
            .env("CLAUDE_AGENT_SDK_DISABLE_BUILTIN_AGENTS", "1")
            .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1");
        let scope = Scope {workspace:workspace.into(),home:home.into(),model:model.into(),effort:effort.map(str::to_owned),access,executable};
        scope.revalidate()?;
        Ok(Self {command,scope})
    }

    pub(crate) fn launch(self, owner: &mut LoginProcess<'_>, release: impl FnOnce(&mut Child, &[elsecrew_core::proctree::ProcIdentity]) -> std::io::Result<()>) -> Result<(), SidecarError> {
        owner.launch_claude(self.command, self.scope, release)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unrelated_binary_cannot_claim_claude_launch() {
        assert!(ClaudeCommand::new(Path::new("/usr/bin/true"), Path::new("/synthetic/profile"),
            Path::new("/synthetic/snapshot"), Path::new("/synthetic/source"), "test-model", Some("medium"), ToolAccess::ReadOnly).is_err());
    }
}
