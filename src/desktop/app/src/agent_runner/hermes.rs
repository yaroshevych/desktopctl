use super::*;

/// Hermes CLI runner. Hermes's quiet single-query mode prints the final
/// response and a session ID, which lets the launcher continue requests
/// without depending on Hermes's JSON event stream.
#[derive(Debug, Clone, Default)]
pub struct HermesRunner {
    executable: Option<PathBuf>,
    current_dir: Option<PathBuf>,
    timing: Option<Arc<crate::trace::E2eTiming>>,
}

impl HermesRunner {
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
                            "configured Hermes executable is not executable: {}",
                            path.display()
                        ),
                    })
                }
            })
            .unwrap_or_else(|| discover_executable(AgentKind::Hermes))
    }

    fn session_name(request: &AgentRequest) -> String {
        request
            .session
            .as_ref()
            .and_then(|session| session.id.as_deref())
            .filter(|id| !id.trim().is_empty())
            .map(str::to_owned)
            .or_else(|| {
                request
                    .workspace
                    .as_deref()
                    .and_then(Path::file_name)
                    .map(|name| format!("desktopctl-{}", name.to_string_lossy()))
            })
            .unwrap_or_else(|| "desktopctl-session".to_owned())
    }

    pub fn args_for(request: &AgentRequest) -> Vec<OsString> {
        let mut args = vec![
            OsString::from("chat"),
            OsString::from("--quiet"),
            OsString::from("--toolsets"),
            OsString::from("terminal,memory"),
            OsString::from("--continue"),
            OsString::from(Self::session_name(request)),
            OsString::from("--create-if-missing"),
        ];
        args.extend([OsString::from("--query"), OsString::from(&request.prompt)]);
        args
    }

    fn command_for(&self, request: &AgentRequest) -> Result<Command, AgentRunnerError> {
        let executable = self.executable()?;
        let mut command = Command::new(&executable);
        command.args(Self::args_for(request));
        // Hermes injects this overlay at API-call time without persisting it
        // in the session transcript. Keep DesktopCtl metadata and snapshots
        // out of the user query and avoid logging them as terminal tool output.
        command.env(
            "HERMES_EPHEMERAL_SYSTEM_PROMPT",
            hermes_system_prompt(request),
        );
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

impl AgentRunner for HermesRunner {
    fn spawn(&self, request: AgentRequest) -> Result<AgentProcess, AgentRunnerError> {
        let executable = self.executable().ok();
        let mut command = self.command_for(&request)?;
        let child = command
            .spawn()
            .map_err(|source| AgentRunnerError::Spawn { executable, source })?;
        Ok(AgentProcess::new_with_parser(
            child,
            self.timing.clone(),
            parse_hermes_output,
            Some(AgentSessionRef::id(Self::session_name(&request))),
            AgentKind::Hermes.label(),
        ))
    }
}
