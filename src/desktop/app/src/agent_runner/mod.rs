// Headless agent execution for the launcher.
//
// The runner deliberately owns no UI or persistence. It returns the native
// session identity reported by the adapter, leaving DesktopCtl's session store
// to persist that identity and the short transcript shown by the UI.

#![allow(dead_code)] // Adapter API includes cancellation/configuration seams used by future UI.

use std::{
    collections::{HashMap, HashSet},
    env,
    ffi::OsString,
    fmt, fs,
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

use serde_json::Value;

use crate::agent_sessions::truncate_one_line;

/// Agent CLIs supported by the launcher.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentKind {
    Pi,
    Codex,
    Goose,
    OpenCode,
    DesktopAgent,
    Hermes,
}

impl AgentKind {
    pub const ALL: [Self; 6] = [
        Self::Pi,
        Self::Codex,
        Self::Goose,
        Self::OpenCode,
        Self::DesktopAgent,
        Self::Hermes,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Pi => "pi",
            Self::Codex => "codex",
            Self::Goose => "goose",
            Self::OpenCode => "opencode",
            Self::DesktopAgent => "desktopagent",
            Self::Hermes => "hermes",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Pi => "Pi",
            Self::Codex => "Codex",
            Self::Goose => "Goose",
            Self::OpenCode => "OpenCode",
            Self::DesktopAgent => "Desktop Agent",
            Self::Hermes => "Hermes",
        }
    }

    pub fn from_key(key: &str) -> Self {
        match key {
            "codex" => Self::Codex,
            "goose" => Self::Goose,
            "opencode" => Self::OpenCode,
            "desktopagent" => Self::DesktopAgent,
            "hermes" => Self::Hermes,
            _ => Self::Pi,
        }
    }

    pub fn from_code(code: i32) -> Self {
        match code {
            1 => Self::Codex,
            2 => Self::Goose,
            3 => Self::OpenCode,
            4 => Self::DesktopAgent,
            5 => Self::Hermes,
            _ => Self::Pi,
        }
    }

    fn executable_name(self) -> &'static str {
        self.key()
    }

    fn environment_override(self) -> &'static str {
        match self {
            Self::Pi => "DESKTOPCTL_PI_PATH",
            Self::Codex => "DESKTOPCTL_CODEX_PATH",
            Self::Goose => "DESKTOPCTL_GOOSE_PATH",
            Self::OpenCode => "DESKTOPCTL_OPENCODE_PATH",
            Self::DesktopAgent => "DESKTOPCTL_DESKTOP_AGENT_PATH",
            Self::Hermes => "DESKTOPCTL_HERMES_PATH",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentInstallation {
    pub kind: AgentKind,
    pub executable: PathBuf,
}

/// Adapter-neutral request passed to an agent runner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentRequest {
    pub prompt: String,
    pub session: Option<AgentSessionRef>,
    pub target_window: Option<TargetWindow>,
    pub window_context: Option<String>,
    /// Absolute path to the launcher-created tokenized snapshot, when one was
    /// captured. Desktop Agent receives this as its explicit --context arg.
    pub context_path: Option<PathBuf>,
    /// Session workspace passed to adapters that require an explicit path.
    pub workspace: Option<PathBuf>,
    pub read_only: bool,
}

impl AgentRequest {
    pub fn new(prompt: impl Into<String>) -> Self {
        Self {
            prompt: prompt.into(),
            session: None,
            target_window: None,
            window_context: None,
            context_path: None,
            workspace: None,
            read_only: false,
        }
    }
}

/// The native identity that an adapter can use to continue a conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentSessionRef {
    pub id: Option<String>,
    pub path: Option<PathBuf>,
    pub cwd: Option<PathBuf>,
}

impl AgentSessionRef {
    pub fn id(id: impl Into<String>) -> Self {
        Self {
            id: Some(id.into()),
            path: None,
            cwd: None,
        }
    }

    pub fn path(path: impl Into<PathBuf>) -> Self {
        Self {
            id: None,
            path: Some(path.into()),
            cwd: None,
        }
    }

    fn is_empty(&self) -> bool {
        self.id.as_deref().is_none_or(str::is_empty) && self.path.is_none()
    }
}

/// Enough target metadata for Pi to use DesktopCtl's existing active-window
/// identity mechanism.  `id` is normally the opaque `window_ref` issued by
/// the daemon (for example, `mail_abc123`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetWindow {
    pub id: String,
    pub app: Option<String>,
    pub title: Option<String>,
}

/// Adapter-neutral result.  The UI should display only `final_answer`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentResult {
    pub session: AgentSessionRef,
    pub final_answer: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeTranscriptMessage {
    pub user: bool,
    pub text: String,
    pub timestamp_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HermesReviewEntry {
    pub role: String,
    pub text: String,
}

const MAX_STDOUT_BYTES: usize = 8 * 1024 * 1024;
const MAX_STDERR_BYTES: usize = 256 * 1024;
const PIPE_DRAIN_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_TRANSCRIPT_CACHE_ENTRIES: usize = 64;
const MAX_TRANSCRIPT_CACHE_BYTES: usize = 4 * 1024 * 1024;
const TRANSCRIPT_CACHE_ENTRY_OVERHEAD: usize = 128;

/// A small abstraction so another CLI adapter can be added without changing
/// launcher/session UI code.
pub trait AgentRunner: Send + Sync {
    fn spawn(&self, request: AgentRequest) -> Result<AgentProcess, AgentRunnerError>;
}

mod codex;
mod desktop_agent;
mod error;
mod executable;
mod goose;
mod hermes;
mod opencode;
mod parsers;
mod pi;
mod process;
mod prompts;
mod transcript;

#[cfg(test)]
mod tests;

pub(crate) use codex::*;
pub(crate) use desktop_agent::*;
pub(crate) use executable::*;
pub(crate) use goose::*;
pub(crate) use hermes::*;
pub(crate) use opencode::*;
pub(crate) use parsers::*;
pub(crate) use pi::*;
pub(crate) use process::*;
pub(crate) use prompts::*;
#[allow(unused_imports)]
pub(crate) use transcript::*;

pub use error::AgentRunnerError;
pub use executable::{discover_agent_installations, discover_pi_executable};
pub use parsers::{
    parse_codex_output, parse_desktop_agent_output, parse_goose_output, parse_hermes_output,
    parse_opencode_output, parse_pi_output,
};
pub use process::AgentProcess;
pub use transcript::{
    format_hermes_review_history, hermes_skill_review_prompt, load_external_transcript,
    load_hermes_review_history, load_native_transcript,
};
