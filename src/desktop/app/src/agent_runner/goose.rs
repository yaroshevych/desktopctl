use super::*;

#[derive(Debug, Clone)]
pub struct GooseRunner {
    executable: Option<PathBuf>,
    current_dir: Option<PathBuf>,
    timing: Option<Arc<crate::trace::E2eTiming>>,
}

impl Default for GooseRunner {
    fn default() -> Self {
        Self {
            executable: None,
            current_dir: None,
            timing: None,
        }
    }
}

impl GooseRunner {
    pub const MODEL: &'static str = "deepseek/deepseek-v4-flash-0731";

    pub fn new() -> Self {
        Self::default()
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
                            "configured Goose executable is not executable: {}",
                            path.display()
                        ),
                    })
                }
            })
            .unwrap_or_else(|| discover_executable(AgentKind::Goose))
    }

    fn session_name(request: &AgentRequest) -> String {
        request
            .session
            .as_ref()
            .and_then(|session| session.id.clone())
            .filter(|id| !id.trim().is_empty())
            .unwrap_or_else(|| format!("desktopctl-{}", uuid::Uuid::now_v7()))
    }

    fn command_for(
        &self,
        request: &AgentRequest,
        session_name: &str,
    ) -> Result<Command, AgentRunnerError> {
        let executable = self.executable()?;
        let mut command = Command::new(&executable);
        command.args(Self::args_for(request, session_name));
        command.stdin(Stdio::null());
        command.stdout(Stdio::piped());
        command.stderr(Stdio::piped());
        if let Some(dir) = self.current_dir.as_deref() {
            command.current_dir(dir);
        }
        configure_process_group(&mut command);
        Ok(command)
    }

    pub fn args_for(request: &AgentRequest, session_name: &str) -> Vec<OsString> {
        let mut args = vec![
            OsString::from("run"),
            OsString::from("--output-format"),
            OsString::from("json"),
            OsString::from("--provider"),
            OsString::from("openrouter"),
            OsString::from("--model"),
            OsString::from(Self::MODEL),
            OsString::from("--max-turns"),
            OsString::from("1000"),
            OsString::from("--quiet"),
            OsString::from("--name"),
            OsString::from(session_name),
        ];
        if request.read_only {
            args.extend([
                OsString::from("--system"),
                OsString::from(read_only_instruction()),
            ]);
        }
        if request
            .session
            .as_ref()
            .is_some_and(|session| !session.is_empty())
        {
            args.push(OsString::from("--resume"));
        }
        args.extend([
            OsString::from("--text"),
            OsString::from(prompt_for_cli(request)),
        ]);
        args
    }
}

impl AgentRunner for GooseRunner {
    fn spawn(&self, request: AgentRequest) -> Result<AgentProcess, AgentRunnerError> {
        let session_name = Self::session_name(&request);
        let executable = self.executable().ok();
        let mut command = self.command_for(&request, &session_name)?;
        let child = command
            .spawn()
            .map_err(|source| AgentRunnerError::Spawn { executable, source })?;
        Ok(AgentProcess::new_with_parser(
            child,
            self.timing.clone(),
            parse_goose_output,
            Some(AgentSessionRef::id(session_name)),
            AgentKind::Goose.label(),
        ))
    }
}
