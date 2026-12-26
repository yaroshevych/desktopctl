use super::*;

/// Pi command runner.  The optional executable and cwd are useful for tests
/// and for callers that expose explicit configuration.
#[derive(Debug, Clone, Default)]
pub struct PiRunner {
    executable: Option<PathBuf>,
    current_dir: Option<PathBuf>,
    timing: Option<Arc<crate::trace::E2eTiming>>,
}

impl PiRunner {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_executable(path: impl Into<PathBuf>) -> Self {
        Self {
            executable: Some(path.into()),
            current_dir: None,
            timing: None,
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

    pub fn executable(&self) -> Result<PathBuf, AgentRunnerError> {
        if let Some(path) = self.executable.as_deref() {
            if is_executable_file(path) {
                return Ok(path.to_path_buf());
            }
            return Err(AgentRunnerError::MissingExecutable {
                configured: Some(path.to_path_buf()),
                message: format!(
                    "configured Pi executable does not exist or is not executable: {}",
                    path.display()
                ),
            });
        }
        discover_executable(AgentKind::Pi)
    }

    /// Build the exact argv passed to Pi.  This is intentionally separate from
    /// process creation so callers/tests can verify no shell is involved.
    pub fn args_for(request: &AgentRequest) -> Vec<OsString> {
        let mut args = vec![
            OsString::from("--mode"),
            OsString::from("json"),
            OsString::from("--print"),
        ];
        if request.read_only {
            args.splice(
                0..0,
                [
                    OsString::from("--tools"),
                    OsString::from("read,grep,find,ls"),
                ],
            );
        }
        let workspace_bootstrap = workspace_bootstrap_instruction(request.workspace.as_deref());
        args.push(OsString::from("--append-system-prompt"));
        args.push(OsString::from(workspace_bootstrap.as_str()));
        if let Some(session) = request.session.as_ref().filter(|s| !s.is_empty()) {
            if let Some(path) = session.path.as_ref() {
                args.push(OsString::from("--session"));
                args.push(path.as_os_str().to_os_string());
            } else if let Some(id) = session.id.as_deref().filter(|id| !id.trim().is_empty()) {
                args.push(OsString::from("--session-id"));
                args.push(OsString::from(id));
            }
        }
        if let Some(target) = request.target_window.as_ref() {
            args.push(OsString::from("--append-system-prompt"));
            args.push(OsString::from(target_window_instruction(target)));
        }
        if let Some(context) = request.window_context.as_deref() {
            args.push(OsString::from("--append-system-prompt"));
            args.push(OsString::from(context));
        }
        // `--` protects prompts beginning with a dash while keeping user text
        // an argv element rather than shell source.
        args.push(OsString::from("--"));
        // Keep workspace bootstrap in the system prompt so it does not become
        // part of the user's persisted conversation history.
        args.push(OsString::from(&request.prompt));
        crate::trace::agent_context(format_args!(
            "pi_args target_arg={} window_context_arg={} append_system_prompts={} session_arg={} prompt_bytes={}",
            request
                .target_window
                .as_ref()
                .map(|target| target.id.as_str())
                .unwrap_or("none"),
            request.window_context.is_some(),
            args.iter()
                .filter(|arg| *arg == "--append-system-prompt")
                .count(),
            request.session.is_some(),
            request.prompt.len()
        ));
        args
    }

    pub(crate) fn command_for(&self, request: &AgentRequest) -> Result<Command, AgentRunnerError> {
        let executable = self.executable()?;
        let mut command = Command::new(executable);
        command.args(Self::args_for(request));
        command.stdin(Stdio::null());
        command.stdout(Stdio::piped());
        // Drain stderr concurrently in AgentProcess::wait.  It is never
        // merged into the structured stdout stream.
        command.stderr(Stdio::piped());
        if let Some(dir) = self.current_dir.as_deref() {
            command.current_dir(dir);
        }
        configure_process_group(&mut command);
        Ok(command)
    }
}

impl AgentRunner for PiRunner {
    fn spawn(&self, request: AgentRequest) -> Result<AgentProcess, AgentRunnerError> {
        let mut command = self.command_for(&request)?;
        let child = command.spawn().map_err(|source| AgentRunnerError::Spawn {
            executable: self.executable().ok(),
            source,
        })?;
        let process = AgentProcess::new(child, self.timing.clone());
        if let Some(timing) = process.timing.as_ref() {
            timing.mark("pi_spawned", "");
        }
        Ok(process)
    }
}
