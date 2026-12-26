use super::*;

/// Persistent collection of DesktopCtl launcher sessions.
#[derive(Debug)]
pub struct AgentSessionStore {
    path: PathBuf,
    sessions: Vec<AgentSession>,
    persistence: Persistence,
    revision: u64,
    dirty_sessions: HashSet<String>,
    transcript_epochs: HashMap<String, u64>,
    session_index: HashMap<String, usize>,
}

impl AgentSessionStore {
    /// Resolve the unified per-user workspace directory.
    pub fn data_dir() -> Option<PathBuf> {
        Self::default_path()?.parent().map(Path::to_path_buf)
    }

    pub fn default_path() -> Option<PathBuf> {
        desktop_core::paths::AppPaths::resolve()
            .ok()
            .map(|paths| paths.agent_sessions_file())
    }

    /// Load the default store and recover sessions left running by a crashed
    /// DesktopCtl process.
    pub fn load() -> Result<Self, SessionStoreError> {
        let path = Self::default_path()
            .ok_or_else(|| SessionStoreError::Invalid("unable to resolve data directory".into()))?;
        Self::load_at(path, unix_now_ms())
    }

    pub fn load_at(path: impl Into<PathBuf>, now_ms: u64) -> Result<Self, SessionStoreError> {
        let path = path.into();
        if !path.exists() && !records_dir(&path).join("manifest").exists() {
            return Ok(Self {
                persistence: Persistence::start(path.clone(), Vec::new()),
                path,
                sessions: Vec::new(),
                revision: 0,
                dirty_sessions: HashSet::new(),
                transcript_epochs: HashMap::new(),
                session_index: HashMap::new(),
            });
        }

        let sessions = if records_dir(&path).join("manifest").exists() {
            load_records(&path)?
        } else {
            let bytes = fs::read(&path)?;
            let persisted: PersistedSessions = serde_json::from_slice(&bytes)?;
            if persisted.version != STORE_VERSION {
                return Err(SessionStoreError::Invalid(format!(
                    "unsupported store version {}; expected {STORE_VERSION}",
                    persisted.version
                )));
            }
            persisted.sessions
        };
        let dirty_sessions = sessions.iter().map(|s| s.id.clone()).collect();
        let transcript_epochs = sessions.iter().map(|s| (s.id.clone(), 0)).collect();
        let session_index = sessions
            .iter()
            .enumerate()
            .map(|(i, s)| (s.id.clone(), i))
            .collect();
        let mut store = Self {
            persistence: Persistence::start(path.clone(), sessions.clone()),
            path,
            sessions,
            revision: 0,
            dirty_sessions,
            transcript_epochs,
            session_index,
        };
        if store.recover_stale_running_at(now_ms) > 0 {
            store.save()?;
        }
        Ok(store)
    }

    /// Best-effort startup loading for the menu-bar process.  A malformed
    /// file is left untouched and reported to the caller; the UI can continue
    /// with an empty store and offer a useful diagnostic.
    pub fn load_or_empty_at(path: impl Into<PathBuf>, now_ms: u64) -> (Self, Option<String>) {
        let path = path.into();
        match Self::load_at(path.clone(), now_ms) {
            Ok(store) => (store, None),
            Err(error) => (
                Self {
                    persistence: Persistence::start(path.clone(), Vec::new()),
                    path,
                    sessions: Vec::new(),
                    revision: 0,
                    dirty_sessions: HashSet::new(),
                    transcript_epochs: HashMap::new(),
                    session_index: HashMap::new(),
                },
                Some(error.to_string()),
            ),
        }
    }

    pub fn new(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        Self {
            persistence: Persistence::start(path.clone(), Vec::new()),
            path,
            sessions: Vec::new(),
            revision: 0,
            dirty_sessions: HashSet::new(),
            transcript_epochs: HashMap::new(),
            session_index: HashMap::new(),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn sessions(&self) -> &[AgentSession] {
        &self.sessions
    }

    /// Monotonically increases whenever a mutating store operation is
    /// persisted or an in-memory completion is published.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Return and clear session IDs changed since the previous drain. Startup
    /// marks every loaded session so caches can initialize incrementally.
    pub fn take_dirty_session_ids(&mut self) -> Vec<String> {
        std::mem::take(&mut self.dirty_sessions)
            .into_iter()
            .collect()
    }

    /// Epoch changes only when native transcript contents are replaced by a
    /// newer snapshot. Consumers can pair this with their acknowledged count
    /// and safely request cumulative deltas after skipped UI refreshes.
    pub fn transcript_epoch(&self, session_id: &str) -> u64 {
        self.transcript_epochs.get(session_id).copied().unwrap_or(0)
    }

    fn mark_dirty(&mut self, id: &str) {
        self.dirty_sessions.insert(id.to_string());
    }

    pub fn get(&self, id: &str) -> Option<&AgentSession> {
        self.session_index
            .get(id)
            .and_then(|index| self.sessions.get(*index))
    }

    pub fn get_mut(&mut self, id: &str) -> Option<&mut AgentSession> {
        self.mark_dirty(id);
        self.session_index
            .get(id)
            .copied()
            .and_then(|index| self.sessions.get_mut(index))
    }

    /// Persist the current state atomically.  The temporary file is created
    /// beside the destination so rename is on the same filesystem.
    pub fn save(&self) -> Result<(), SessionStoreError> {
        self.persistence.snapshot(self.sessions.clone())
    }

    /// Wait until all queued mutations are durably written. Call after the
    /// launcher state mutex is released (shutdown and tests).
    pub fn flush(&self) -> Result<(), SessionStoreError> {
        self.persistence.mailbox.flush()
    }

    pub fn flush_handle(&self) -> PersistenceHandle {
        self.persistence.mailbox.clone()
    }

    /// Enqueue one changed session. Cloning one session is bounded by that
    /// session, while the expensive whole-store serialization is off-thread.
    /// Enqueue the current value of one session for durable persistence.
    /// Call after any `*_in_memory` batch is complete.
    pub fn persist_session(&mut self, session_id: &str) -> Result<(), SessionStoreError> {
        let session = self
            .get(session_id)
            .ok_or_else(|| SessionStoreError::NotFound(session_id.to_string()))?
            .clone();
        self.revision = self.revision.wrapping_add(1);
        self.mark_dirty(&session.id);
        self.persistence.replace(session)
    }

    /// Start a new Pi request and create its DesktopCtl session metadata.
    pub fn create_running(
        &mut self,
        prompt: impl Into<String>,
        target_window: Option<TargetWindowMetadata>,
        now_ms: u64,
    ) -> Result<(String, String), SessionStoreError> {
        self.create_running_with_agent(prompt, "pi", target_window, now_ms)
    }

    pub fn create_running_with_agent(
        &mut self,
        prompt: impl Into<String>,
        agent: impl Into<String>,
        target_window: Option<TargetWindowMetadata>,
        now_ms: u64,
    ) -> Result<(String, String), SessionStoreError> {
        let prompt = prompt.into();
        if prompt.trim().is_empty() {
            return Err(SessionStoreError::Invalid(
                "prompt must not be empty".into(),
            ));
        }
        let id = Uuid::now_v7().to_string();
        let request_id = Uuid::now_v7().to_string();
        let session = AgentSession {
            id: id.clone(),
            agent: agent.into(),
            native_session_id: None,
            native_session_path: None,
            native_session_cwd: None,
            title: derive_title(&prompt),
            messages: vec![SessionMessage::user(prompt, now_ms)],
            target_window,
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
            status: AgentSessionStatus::Running,
            error: None,
            unread: false,
            visited: false,
            active_request_id: Some(request_id.clone()),
        };
        self.sessions.push(session);
        self.session_index
            .insert(id.clone(), self.sessions.len() - 1);
        self.revision = self.revision.wrapping_add(1);
        self.mark_dirty(&id);
        self.persistence
            .add(self.sessions.last().expect("just pushed").clone())?;
        Ok((id, request_id))
    }

    /// Start a follow-up in an existing terminal session.
    pub fn begin_request(
        &mut self,
        session_id: &str,
        prompt: impl Into<String>,
        now_ms: u64,
    ) -> Result<String, SessionStoreError> {
        let prompt = prompt.into();
        if prompt.trim().is_empty() {
            return Err(SessionStoreError::Invalid(
                "prompt must not be empty".into(),
            ));
        }
        let session = self
            .get_mut(session_id)
            .ok_or_else(|| SessionStoreError::NotFound(session_id.to_string()))?;
        if session.status == AgentSessionStatus::Running || session.active_request_id.is_some() {
            return Err(SessionStoreError::AlreadyRunning(session_id.to_string()));
        }
        let request_id = Uuid::now_v7().to_string();
        session.messages.push(SessionMessage::user(prompt, now_ms));
        session.status = AgentSessionStatus::Running;
        session.error = None;
        session.updated_at_ms = now_ms;
        session.active_request_id = Some(request_id.clone());
        self.persist_session(session_id)?;
        Ok(request_id)
    }

    pub fn set_target_window(
        &mut self,
        session_id: &str,
        target_window: TargetWindowMetadata,
    ) -> Result<(), SessionStoreError> {
        let session = self
            .get_mut(session_id)
            .ok_or_else(|| SessionStoreError::NotFound(session_id.to_string()))?;
        if session.target_window.is_none() {
            session.target_window = Some(target_window);
            self.persist_session(session_id)?;
        }
        Ok(())
    }

    pub fn bind_native_session(
        &mut self,
        session_id: &str,
        native_session_id: Option<String>,
        native_session_path: Option<String>,
        native_session_cwd: Option<String>,
    ) -> Result<(), SessionStoreError> {
        self.bind_native_session_in_memory(
            session_id,
            native_session_id,
            native_session_path,
            native_session_cwd,
        )?;
        self.persist_session(session_id)
    }

    /// Update native session identity without persisting immediately. Callers
    /// that are completing a request can persist the identity together with
    /// the final answer in one atomic save.
    pub fn bind_native_session_in_memory(
        &mut self,
        session_id: &str,
        native_session_id: Option<String>,
        native_session_path: Option<String>,
        native_session_cwd: Option<String>,
    ) -> Result<(), SessionStoreError> {
        let session = self
            .get_mut(session_id)
            .ok_or_else(|| SessionStoreError::NotFound(session_id.to_string()))?;
        session.native_session_id = native_session_id;
        session.native_session_path = native_session_path;
        session.native_session_cwd = native_session_cwd;
        Ok(())
    }

    pub fn complete_request(
        &mut self,
        session_id: &str,
        request_id: &str,
        answer: impl Into<String>,
        now_ms: u64,
    ) -> Result<(), SessionStoreError> {
        self.complete_request_in_memory(session_id, request_id, answer, now_ms)?;
        self.persist_session(session_id)
    }

    /// Complete a request in memory so a caller can publish the new state
    /// before performing the durable save. The caller must save the store
    /// before allowing the process to exit.
    pub fn complete_request_in_memory(
        &mut self,
        session_id: &str,
        request_id: &str,
        answer: impl Into<String>,
        now_ms: u64,
    ) -> Result<(), SessionStoreError> {
        let answer = answer.into();
        if answer.trim().is_empty() {
            return Err(SessionStoreError::Invalid(
                "assistant answer must not be empty".into(),
            ));
        }
        let session = self.running_request(session_id, request_id)?;
        session
            .messages
            .push(SessionMessage::assistant(answer, now_ms));
        session.status = AgentSessionStatus::Completed;
        session.error = None;
        session.updated_at_ms = now_ms;
        session.active_request_id = None;
        session.unread = true;
        session.visited = false;
        self.revision = self.revision.wrapping_add(1);
        Ok(())
    }

    pub fn fail_request(
        &mut self,
        session_id: &str,
        request_id: &str,
        error: impl Into<String>,
        now_ms: u64,
    ) -> Result<(), SessionStoreError> {
        self.finish_without_answer(
            session_id,
            request_id,
            AgentSessionStatus::Failed,
            error.into(),
            now_ms,
        )
    }

    pub fn cancel_request(
        &mut self,
        session_id: &str,
        request_id: &str,
        now_ms: u64,
    ) -> Result<(), SessionStoreError> {
        self.finish_without_answer(
            session_id,
            request_id,
            AgentSessionStatus::Cancelled,
            "request cancelled".to_string(),
            now_ms,
        )
    }

    pub fn mark_visited(&mut self, session_id: &str, now_ms: u64) -> Result<(), SessionStoreError> {
        let session = self
            .get_mut(session_id)
            .ok_or_else(|| SessionStoreError::NotFound(session_id.to_string()))?;
        session.visited = true;
        session.unread = false;
        session.updated_at_ms = now_ms;
        self.persist_session(session_id)
    }

    pub fn mark_unread(&mut self, session_id: &str, unread: bool) -> Result<(), SessionStoreError> {
        let session = self
            .get_mut(session_id)
            .ok_or_else(|| SessionStoreError::NotFound(session_id.to_string()))?;
        session.unread = unread;
        self.persist_session(session_id)
    }

    pub fn sync_native_transcript(
        &mut self,
        session_id: &str,
        messages: Vec<SessionMessage>,
        native_session_path: Option<String>,
    ) -> Result<bool, SessionStoreError> {
        if messages.is_empty() {
            return Ok(false);
        }
        let session = self
            .get_mut(session_id)
            .ok_or_else(|| SessionStoreError::NotFound(session_id.to_string()))?;
        // A native-file refresh is a snapshot taken on a worker thread. Never
        // let a stale snapshot overwrite a prompt just appended for an active
        // launcher request; the next open will sync after that run completes.
        if session.status == AgentSessionStatus::Running || session.active_request_id.is_some() {
            return Ok(false);
        }
        let changed = session.messages != messages
            || (native_session_path.is_some()
                && session.native_session_path != native_session_path);
        if !changed {
            return Ok(false);
        }
        if let Some(last_timestamp) = messages
            .iter()
            .map(|message| message.created_at_ms)
            .filter(|timestamp| *timestamp > 0)
            .max()
        {
            session.updated_at_ms = session.updated_at_ms.max(last_timestamp);
        }
        session.messages = messages;
        if native_session_path.is_some() {
            session.native_session_path = native_session_path;
        }
        let _ = session;
        let epoch = self
            .transcript_epochs
            .entry(session_id.to_string())
            .or_default();
        *epoch = epoch.wrapping_add(1);
        self.persist_session(session_id)?;
        Ok(true)
    }

    /// Recover requests that were running when the process disappeared.  This
    /// is intentionally explicit and deterministic for tests; `load_at` calls
    /// it automatically during normal startup.
    pub fn recover_stale_running_at(&mut self, now_ms: u64) -> usize {
        let mut recovered = 0;
        let mut dirty = Vec::new();
        for session in &mut self.sessions {
            if session.status == AgentSessionStatus::Running || session.active_request_id.is_some()
            {
                session.status = AgentSessionStatus::Failed;
                session.error = Some("DesktopCtl restarted before this request completed".into());
                session.active_request_id = None;
                session.updated_at_ms = now_ms;
                session.unread = true;
                dirty.push(session.id.clone());
                recovered += 1;
            }
        }
        for id in dirty {
            self.mark_dirty(&id);
        }
        recovered
    }

    pub fn recent(&self, limit: usize) -> Vec<&AgentSession> {
        let mut sessions: Vec<&AgentSession> = self.sessions.iter().collect();
        sessions.sort_by(|a, b| {
            b.updated_at_ms
                .cmp(&a.updated_at_ms)
                .then_with(|| b.created_at_ms.cmp(&a.created_at_ms))
                .then_with(|| b.id.cmp(&a.id))
        });
        sessions.truncate(limit);
        sessions
    }

    pub fn recent_default(&self) -> Vec<&AgentSession> {
        self.recent(DEFAULT_MAX_RECENT)
    }

    pub fn latest_completed_unvisited(&self) -> Option<&AgentSession> {
        self.sessions
            .iter()
            .filter(|session| session.status == AgentSessionStatus::Completed && !session.visited)
            .max_by(|a, b| {
                a.updated_at_ms
                    .cmp(&b.updated_at_ms)
                    .then_with(|| a.id.cmp(&b.id))
            })
    }

    fn running_request(
        &mut self,
        session_id: &str,
        request_id: &str,
    ) -> Result<&mut AgentSession, SessionStoreError> {
        let session = self
            .get_mut(session_id)
            .ok_or_else(|| SessionStoreError::NotFound(session_id.to_string()))?;
        if session.status != AgentSessionStatus::Running {
            return Err(SessionStoreError::RequestMismatch(session_id.to_string()));
        }
        if session.active_request_id.as_deref() != Some(request_id) {
            return Err(SessionStoreError::RequestMismatch(session_id.to_string()));
        }
        Ok(session)
    }

    fn finish_without_answer(
        &mut self,
        session_id: &str,
        request_id: &str,
        status: AgentSessionStatus,
        error: String,
        now_ms: u64,
    ) -> Result<(), SessionStoreError> {
        let session = self.running_request(session_id, request_id)?;
        session.status = status;
        session.error = Some(error);
        session.updated_at_ms = now_ms;
        session.active_request_id = None;
        session.unread = true;
        self.persist_session(session_id)
    }
}
