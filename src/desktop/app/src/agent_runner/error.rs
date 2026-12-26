use super::*;

#[derive(Debug)]
pub enum AgentRunnerError {
    MissingExecutable {
        configured: Option<PathBuf>,
        message: String,
    },
    Spawn {
        executable: Option<PathBuf>,
        source: io::Error,
    },
    Io {
        source: io::Error,
    },
    Utf8 {
        source: std::string::FromUtf8Error,
    },
    Wait {
        source: io::Error,
    },
    Kill {
        source: io::Error,
    },
    Parse(String),
    Process(String),
    Cancelled,
}

impl fmt::Display for AgentRunnerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingExecutable { message, .. } => f.write_str(message),
            Self::Spawn { executable, source } => write!(
                f,
                "failed to start agent{}: {source}",
                executable
                    .as_ref()
                    .map(|path| format!(" ({})", path.display()))
                    .unwrap_or_default()
            ),
            Self::Io { source } => write!(f, "failed reading agent output: {source}"),
            Self::Utf8 { source } => write!(f, "agent output was not valid UTF-8: {source}"),
            Self::Wait { source } => write!(f, "failed waiting for agent: {source}"),
            Self::Kill { source } => write!(f, "failed cancelling agent: {source}"),
            Self::Parse(message) => write!(f, "invalid agent output: {message}"),
            Self::Process(message) => f.write_str(message),
            Self::Cancelled => f.write_str("agent request cancelled"),
        }
    }
}

impl std::error::Error for AgentRunnerError {}
