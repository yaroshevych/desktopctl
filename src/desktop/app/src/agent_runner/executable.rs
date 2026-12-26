use super::*;

/// Resolve every supported CLI using both the GUI process PATH and the common
/// package-manager locations used on macOS.
pub fn discover_agent_installations() -> Vec<AgentInstallation> {
    AgentKind::ALL
        .into_iter()
        .filter_map(|kind| {
            discover_executable(kind)
                .ok()
                .map(|executable| AgentInstallation { kind, executable })
        })
        .collect()
}

pub(crate) fn discover_executable(kind: AgentKind) -> Result<PathBuf, AgentRunnerError> {
    let configured = env::var_os(kind.environment_override());
    let path = env::var_os("PATH");
    let home = env::var_os("HOME").map(PathBuf::from);
    resolve_executable(
        kind,
        configured.as_deref(),
        path.as_deref(),
        home.as_deref(),
    )
}

pub(crate) fn resolve_executable(
    kind: AgentKind,
    configured: Option<&std::ffi::OsStr>,
    path: Option<&std::ffi::OsStr>,
    home: Option<&Path>,
) -> Result<PathBuf, AgentRunnerError> {
    if let Some(configured) = configured.filter(|value| !value.is_empty()) {
        let configured = PathBuf::from(configured);
        if is_executable_file(&configured) {
            return Ok(configured);
        }
        return Err(AgentRunnerError::MissingExecutable {
            configured: Some(configured.clone()),
            message: format!(
                "{} was not found at {}={}; install {}, or configure {} to its executable",
                kind.label(),
                kind.environment_override(),
                configured.display(),
                kind.label(),
                kind.environment_override()
            ),
        });
    }

    let mut candidates = Vec::new();
    if let Some(path) = path {
        candidates.extend(env::split_paths(path).map(|dir| dir.join(kind.executable_name())));
    }
    candidates.extend([
        PathBuf::from("/opt/homebrew/bin").join(kind.executable_name()),
        PathBuf::from("/usr/local/bin").join(kind.executable_name()),
        PathBuf::from("/usr/bin").join(kind.executable_name()),
    ]);
    if let Some(home) = home {
        candidates.extend([
            home.join(".local/bin").join(kind.executable_name()),
            home.join(".npm-global/bin").join(kind.executable_name()),
            home.join(".bun/bin").join(kind.executable_name()),
            home.join(".volta/bin").join(kind.executable_name()),
            home.join(".asdf/shims").join(kind.executable_name()),
            home.join("bin").join(kind.executable_name()),
        ]);
    }
    candidates.dedup();
    candidates
        .into_iter()
        .find(|candidate| is_executable_file(candidate))
        .ok_or_else(|| AgentRunnerError::MissingExecutable {
            configured: None,
            message: format!(
                "{} executable not found. Install {}, or set {} to its full executable path",
                kind.label(),
                kind.label(),
                kind.environment_override()
            ),
        })
}

/// Resolve Pi without relying on the interactive shell's PATH.  The explicit
/// environment override is suitable for GUI app deployments and diagnostics.
pub fn discover_pi_executable() -> Result<PathBuf, AgentRunnerError> {
    let configured = env::var_os("DESKTOPCTL_PI_PATH");
    let path = env::var_os("PATH");
    let home = env::var_os("HOME").map(PathBuf::from);
    resolve_pi_executable(configured.as_deref(), path.as_deref(), home.as_deref())
}

pub(crate) fn resolve_pi_executable(
    configured: Option<&std::ffi::OsStr>,
    path: Option<&std::ffi::OsStr>,
    home: Option<&Path>,
) -> Result<PathBuf, AgentRunnerError> {
    if let Some(configured) = configured.filter(|value| !value.is_empty()) {
        let configured = PathBuf::from(configured);
        if is_executable_file(&configured) {
            return Ok(configured);
        }
        return Err(AgentRunnerError::MissingExecutable {
            configured: Some(configured.clone()),
            message: format!(
                "Pi was not found at DESKTOPCTL_PI_PATH={}; install Pi or configure DESKTOPCTL_PI_PATH to its executable",
                configured.display()
            ),
        });
    }

    let mut candidates = Vec::new();
    if let Some(path) = path {
        candidates.extend(env::split_paths(path).map(|dir| dir.join("pi")));
    }
    candidates.extend([
        PathBuf::from("/opt/homebrew/bin/pi"),
        PathBuf::from("/usr/local/bin/pi"),
        PathBuf::from("/usr/bin/pi"),
    ]);
    if let Some(home) = home {
        candidates.extend([
            home.join(".local/bin/pi"),
            home.join(".npm-global/bin/pi"),
            home.join(".bun/bin/pi"),
            home.join(".volta/bin/pi"),
            home.join(".asdf/shims/pi"),
            home.join("bin/pi"),
        ]);
    }
    candidates.dedup();
    candidates
        .into_iter()
        .find(|candidate| is_executable_file(candidate))
        .ok_or_else(|| AgentRunnerError::MissingExecutable {
            configured: None,
            message: "Pi executable not found. Install Pi, or set DESKTOPCTL_PI_PATH to the full path of the pi executable (GUI apps may not inherit your shell PATH).".into(),
        })
}

pub(crate) fn is_executable_file(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        return path
            .metadata()
            .map(|metadata| metadata.permissions().mode() & 0o111 != 0)
            .unwrap_or(false);
    }
    #[cfg(not(unix))]
    true
}
