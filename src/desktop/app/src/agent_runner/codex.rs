use super::*;

#[derive(Debug, Clone)]
pub struct CodexRunner {
    executable: Option<PathBuf>,
    current_dir: Option<PathBuf>,
    timing: Option<Arc<crate::trace::E2eTiming>>,
}

impl Default for CodexRunner {
    fn default() -> Self {
        Self {
            executable: None,
            current_dir: None,
            timing: None,
        }
    }
}

impl CodexRunner {
    pub const MODEL: &'static str = "gpt-5.6-luna";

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
                            "configured Codex executable is not executable: {}",
                            path.display()
                        ),
                    })
                }
            })
            .unwrap_or_else(|| discover_executable(AgentKind::Codex))
    }

    pub fn args_for(request: &AgentRequest) -> Vec<OsString> {
        let mut args = vec![
            OsString::from("--ask-for-approval"),
            OsString::from("never"),
            OsString::from("--sandbox"),
            OsString::from(if request.read_only {
                "read-only"
            } else {
                "workspace-write"
            }),
            OsString::from("exec"),
            OsString::from("--json"),
            OsString::from("--model"),
            OsString::from(Self::MODEL),
            // Each DesktopCtl session runs in its own workspace directory,
            // which is not necessarily a Git checkout.
            OsString::from("--skip-git-repo-check"),
        ];
        if request
            .session
            .as_ref()
            .is_some_and(|session| !session.is_empty())
        {
            args.push(OsString::from("resume"));
            args.push(OsString::from(
                request
                    .session
                    .as_ref()
                    .and_then(|session| session.id.clone())
                    .unwrap_or_default(),
            ));
        }
        let prompt = if request.read_only {
            format!("{}\n\n{}", read_only_instruction(), prompt_for_cli(request))
        } else {
            prompt_for_cli(request)
        };
        args.push(OsString::from(prompt));
        args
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
}

impl AgentRunner for CodexRunner {
    fn spawn(&self, request: AgentRequest) -> Result<AgentProcess, AgentRunnerError> {
        let executable = self.executable().ok();
        let mut command = self.command_for(&request)?;
        let child = command
            .spawn()
            .map_err(|source| AgentRunnerError::Spawn { executable, source })?;
        Ok(AgentProcess::new_with_parser(
            child,
            self.timing.clone(),
            parse_codex_output,
            None,
            AgentKind::Codex.label(),
        ))
    }
}
