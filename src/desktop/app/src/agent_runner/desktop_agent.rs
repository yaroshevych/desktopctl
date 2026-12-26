use super::*;

/// Stateless Jev-backed Desktop Agent runner. Each launcher prompt is an
/// independent process; DesktopCtl owns the visible launcher transcript.
#[derive(Debug, Clone, Default)]
pub struct DesktopAgentRunner {
    executable: Option<PathBuf>,
    current_dir: Option<PathBuf>,
    timing: Option<Arc<crate::trace::E2eTiming>>,
}

impl DesktopAgentRunner {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_executable(path: impl Into<PathBuf>) -> Self {
        Self {
            executable: Some(path.into()),
            ..Self::default()
        }
    }

    pub fn with_current_dir(mut self, path: impl Into<PathBuf>) -> Self {
        self.current_dir = Some(path.into());
        self
    }

    pub(crate) fn with_timing(mut self, timing: Arc<crate::trace::E2eTiming>) -> Self {
        self.timing = Some(timing);
        self
    }

    fn executable(&self) -> Result<PathBuf, AgentRunnerError> {
        self.executable
            .as_deref()
            .map(|path| {
                if is_executable_file(path) {
                    Ok(path.to_path_buf())
                } else {
                    Err(AgentRunnerError::MissingExecutable {
                        configured: Some(path.to_path_buf()),
                        message: format!(
                            "configured Desktop Agent executable is not executable: {}",
                            path.display()
                        ),
                    })
                }
            })
            .unwrap_or_else(|| discover_executable(AgentKind::DesktopAgent))
    }

    /// Build the direct argv used by the launcher. No shell interpolation is
    /// involved, and absent window/snapshot metadata is simply omitted.
    pub fn args_for(request: &AgentRequest) -> Vec<OsString> {
        let mut args = vec![OsString::from("run")];
        if let Some(target) = request.target_window.as_ref() {
            args.extend([
                OsString::from("--active-window"),
                OsString::from(&target.id),
            ]);
        }
        if let Some(path) = request.context_path.as_ref() {
            args.extend([OsString::from("--context"), path.as_os_str().to_os_string()]);
        }
        if let Some(workspace) = request.workspace.as_ref() {
            args.extend([
                OsString::from("--workspace"),
                workspace.as_os_str().to_os_string(),
            ]);
        } else if let Some(workspace) = request.context_path.as_ref().and_then(|path| path.parent())
        {
            args.extend([
                OsString::from("--workspace"),
                workspace.as_os_str().to_os_string(),
            ]);
        }
        args.extend([OsString::from("--json"), OsString::from(&request.prompt)]);
        args
    }

    fn command_for(&self, request: &AgentRequest) -> Result<Command, AgentRunnerError> {
        let executable = self.executable()?;
        let mut command = Command::new(&executable);
        command.args(Self::args_for(request));
        if env::var_os("DESKTOPCTL_PATH").is_none()
            && let Ok(current_executable) = env::current_exe()
            && let Some(directory) = current_executable.parent()
        {
            let bundled_cli = directory.join("desktopctl");
            if is_executable_file(&bundled_cli) {
                command.env("DESKTOPCTL_PATH", bundled_cli);
            }
        }
        command.stdin(Stdio::null());
        command.stdout(Stdio::piped());
        command.stderr(Stdio::piped());
        if let Some(dir) = self.current_dir.as_deref() {
            command.current_dir(dir);
        }
        configure_process_group(&mut command);
        Ok(command)
    }
}

impl AgentRunner for DesktopAgentRunner {
    fn spawn(&self, request: AgentRequest) -> Result<AgentProcess, AgentRunnerError> {
        let executable = self.executable().ok();
        let mut command = self.command_for(&request)?;
        let child = command
            .spawn()
            .map_err(|source| AgentRunnerError::Spawn { executable, source })?;
        Ok(AgentProcess::new_with_parser(
            child,
            self.timing.clone(),
            parse_desktop_agent_output,
            None,
            AgentKind::DesktopAgent.label(),
        ))
    }
}
