use super::*;

#[derive(Debug, Clone)]
pub struct OpenCodeRunner {
    executable: Option<PathBuf>,
    current_dir: Option<PathBuf>,
    timing: Option<Arc<crate::trace::E2eTiming>>,
}

impl Default for OpenCodeRunner {
    fn default() -> Self {
        Self {
            executable: None,
            current_dir: None,
            timing: None,
        }
    }
}

impl OpenCodeRunner {
    pub const MODEL: &'static str = "openrouter/deepseek/deepseek-v4-flash-0731";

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
                            "configured OpenCode executable is not executable: {}",
                            path.display()
                        ),
                    })
                }
            })
            .unwrap_or_else(|| discover_executable(AgentKind::OpenCode))
    }

    fn command_for(&self, request: &AgentRequest) -> Result<Command, AgentRunnerError> {
        let executable = self.executable()?;
        let mut command = Command::new(&executable);
        command.args(Self::args_for(request));
        command.stdin(Stdio::null());
        command.stdout(Stdio::piped());
        command.stderr(Stdio::piped());
        if let Some(dir) = self.current_dir.as_deref() {
            command.current_dir(dir);
        }
        configure_process_group(&mut command);
        Ok(command)
    }

    pub fn args_for(request: &AgentRequest) -> Vec<OsString> {
        let mut args = vec![
            OsString::from("run"),
            OsString::from("--format"),
            OsString::from("json"),
            OsString::from("--model"),
            OsString::from(Self::MODEL),
        ];
        if !request.read_only {
            args.push(OsString::from("--auto"));
        }
        if let Some(session) = request
            .session
            .as_ref()
            .filter(|session| !session.is_empty())
        {
            if let Some(id) = session.id.as_deref().filter(|id| !id.trim().is_empty()) {
                args.extend([OsString::from("--session"), OsString::from(id)]);
            }
        }
        let prompt = if request.read_only {
            format!("{}\n\n{}", read_only_instruction(), prompt_for_cli(request))
        } else {
            prompt_for_cli(request)
        };
        args.push(OsString::from(prompt));
        args
    }
}

impl AgentRunner for OpenCodeRunner {
    fn spawn(&self, request: AgentRequest) -> Result<AgentProcess, AgentRunnerError> {
        let executable = self.executable().ok();
        let mut command = self.command_for(&request)?;
        let child = command
            .spawn()
            .map_err(|source| AgentRunnerError::Spawn { executable, source })?;
        Ok(AgentProcess::new_with_parser(
            child,
            self.timing.clone(),
            parse_opencode_output,
            None,
            AgentKind::OpenCode.label(),
        ))
    }
}
