//! DesktopCtl-owned metadata for the agent launcher.
//!
//! Native agent sessions remain the authority for their complete transcripts.  This module
//! only stores the small amount of data needed to render the launcher and the
//! user/final-answer transcript: prompts, final answers, session identity,
//! state, and the target window bound when a run was started.

#![allow(dead_code)] // Store exposes focused operations used by tests and future adapters.

use std::{
    collections::{HashMap, HashSet},
    error::Error,
    fmt,
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    sync::{Arc, Condvar, Mutex, mpsc},
    thread,
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub(crate) const STORE_VERSION: u32 = 1;
pub(crate) const STORE_FILE_NAME: &str = "agent-sessions.json";
pub(crate) const DEFAULT_MAX_RECENT: usize = 12;
pub(crate) const TITLE_MAX_CHARS: usize = 72;
pub(crate) static TEMP_FILE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// The lifecycle state shown by the launcher.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentSessionStatus {
    Running,
    Completed,
    Failed,
    Cancelled,
}

impl AgentSessionStatus {
    pub fn is_terminal(self) -> bool {
        !matches!(self, Self::Running)
    }
}

/// The only transcript roles DesktopCtl renders.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionMessageRole {
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionMessage {
    pub role: SessionMessageRole,
    pub text: String,
    pub created_at_ms: u64,
}

impl SessionMessage {
    pub fn user(text: impl Into<String>, created_at_ms: u64) -> Self {
        Self {
            role: SessionMessageRole::User,
            text: text.into(),
            created_at_ms,
        }
    }

    pub fn assistant(text: impl Into<String>, created_at_ms: u64) -> Self {
        Self {
            role: SessionMessageRole::Assistant,
            text: text.into(),
            created_at_ms,
        }
    }
}

/// Useful identifying metadata for the window that was frontmost before the
/// launcher became key.  Native IDs are intentionally strings because the
/// public DesktopCtl window reference is opaque and platform-specific.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetWindowMetadata {
    #[serde(default)]
    pub window_ref: Option<String>,
    #[serde(default)]
    pub native_id: Option<String>,
    #[serde(default)]
    pub pid: Option<i64>,
    #[serde(default)]
    pub app: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSession {
    /// DesktopCtl's stable UUID, distinct from Pi's native session identity.
    pub id: String,
    pub agent: String,
    #[serde(default)]
    pub native_session_id: Option<String>,
    #[serde(default)]
    pub native_session_path: Option<String>,
    #[serde(default)]
    pub native_session_cwd: Option<String>,
    pub title: String,
    pub messages: Vec<SessionMessage>,
    #[serde(default)]
    pub target_window: Option<TargetWindowMetadata>,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
    pub status: AgentSessionStatus,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub unread: bool,
    #[serde(default)]
    pub visited: bool,
    /// Set only while a request is executing.  It prevents a second request
    /// from being started in this session and lets late child-process events
    /// be ignored safely.
    #[serde(default)]
    pub active_request_id: Option<String>,
}

impl AgentSession {
    pub fn first_prompt(&self) -> Option<&str> {
        self.messages
            .iter()
            .find(|message| message.role == SessionMessageRole::User)
            .map(|message| message.text.as_str())
    }

    pub fn final_answer(&self) -> Option<&str> {
        self.messages
            .iter()
            .rev()
            .find(|message| message.role == SessionMessageRole::Assistant)
            .map(|message| message.text.as_str())
    }

    pub fn answer_preview(&self, max_chars: usize) -> Option<String> {
        self.final_answer()
            .map(|answer| truncate_one_line(answer, max_chars))
    }
}

#[derive(Debug)]
pub enum SessionStoreError {
    Io(std::io::Error),
    Json(serde_json::Error),
    Invalid(String),
    NotFound(String),
    AlreadyRunning(String),
    RequestMismatch(String),
}

impl fmt::Display for SessionStoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "session store I/O error: {error}"),
            Self::Json(error) => write!(f, "session store JSON error: {error}"),
            Self::Invalid(message) => write!(f, "invalid session state: {message}"),
            Self::NotFound(id) => write!(f, "session not found: {id}"),
            Self::AlreadyRunning(id) => write!(f, "session already has a running request: {id}"),
            Self::RequestMismatch(id) => write!(f, "request does not own running session: {id}"),
        }
    }
}

impl Error for SessionStoreError {}

impl From<std::io::Error> for SessionStoreError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for SessionStoreError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

mod persistence;
mod store;
mod text;

#[cfg(test)]
mod tests;

#[allow(unused_imports)]
pub(crate) use persistence::*;
#[allow(unused_imports)]
pub(crate) use store::*;
#[allow(unused_imports)]
pub(crate) use text::*;

pub use persistence::PersistenceHandle;
pub use store::AgentSessionStore;
pub use text::{derive_title, truncate_one_line, unix_now_ms};
