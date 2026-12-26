use super::*;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct PersistedSessions {
    pub(crate) version: u32,
    pub(crate) sessions: Vec<AgentSession>,
}

/// A single writer owns disk I/O.  Callers only send the changed session;
/// serialization and fsync happen after the caller releases the launcher
/// mutex. A mailbox keeps only the latest pending value per session.
#[derive(Debug)]
pub(crate) struct Persistence {
    pub(crate) mailbox: PersistenceHandle,
}

#[derive(Debug)]
pub(crate) enum PersistCommand {
    Replace(AgentSession),
    Add(AgentSession),
    Snapshot(Vec<AgentSession>),
    Flush(mpsc::Sender<Result<(), String>>),
}

#[derive(Debug, Default)]
pub(crate) struct PendingPersistence {
    closed: bool,
    snapshot: Option<Vec<AgentSession>>,
    adds: Vec<AgentSession>,
    replaces: HashMap<String, AgentSession>,
    flushers: Vec<mpsc::Sender<Result<(), String>>>,
}

#[derive(Clone, Debug)]
pub struct PersistenceHandle {
    mailbox: Arc<(Mutex<PendingPersistence>, Condvar)>,
}

impl Persistence {
    pub(crate) fn start(path: PathBuf, sessions: Vec<AgentSession>) -> Self {
        let mailbox = PersistenceHandle {
            mailbox: Arc::new((Mutex::new(PendingPersistence::default()), Condvar::new())),
        };
        let worker_mailbox = mailbox.clone();
        thread::Builder::new()
            .name("agent-session-store".into())
            .spawn(move || {
                let mut sessions = sessions;
                let mut dirty = HashMap::<String, AgentSession>::new();
                let mut full_write = false;
                loop {
                    let pending = {
                        let (lock, wake) = &*worker_mailbox.mailbox;
                        let mut pending = lock.lock().expect("persistence mailbox poisoned");
                        while pending.is_empty() && !pending.closed {
                            pending = wake.wait(pending).expect("persistence mailbox poisoned");
                        }
                        if pending.is_empty() && pending.closed {
                            break;
                        }
                        let closed = pending.closed;
                        let mut batch = std::mem::take(&mut *pending);
                        pending.closed = closed;
                        batch.closed = closed;
                        batch
                    };
                    let should_exit = pending.closed;
                    full_write |= pending.snapshot.is_some();
                    if let Some(snapshot) = pending.snapshot {
                        sessions = snapshot;
                        dirty.clear();
                    }
                    for session in pending.adds {
                        dirty.insert(session.id.clone(), session.clone());
                        apply_persist_command(&mut sessions, PersistCommand::Add(session));
                    }
                    for session in pending.replaces.into_values() {
                        dirty.insert(session.id.clone(), session.clone());
                        apply_persist_command(&mut sessions, PersistCommand::Replace(session));
                    }
                    let result = if !full_write && dirty.is_empty() {
                        Ok(())
                    } else if full_write || !records_dir(&path).join("manifest").exists() {
                        migrate_records(&path, &sessions)
                    } else {
                        write_session_records(&path, dirty.values())
                    };
                    if let Err(error) = &result {
                        eprintln!("agent session store persistence failed: {error}");
                    } else {
                        dirty.clear();
                        full_write = false;
                    }
                    for ack in pending.flushers {
                        let _ = ack.send(result.as_ref().map(|_| ()).map_err(ToString::to_string));
                    }
                    if should_exit {
                        break;
                    }
                }
            })
            .expect("failed to start agent session persistence worker");
        Self { mailbox }
    }

    pub(crate) fn replace(&self, session: AgentSession) -> Result<(), SessionStoreError> {
        self.mailbox.enqueue(PersistCommand::Replace(session))
    }

    pub(crate) fn add(&self, session: AgentSession) -> Result<(), SessionStoreError> {
        self.mailbox.enqueue(PersistCommand::Add(session))
    }

    pub(crate) fn snapshot(&self, sessions: Vec<AgentSession>) -> Result<(), SessionStoreError> {
        self.mailbox.enqueue(PersistCommand::Snapshot(sessions))
    }
}

impl PersistenceHandle {
    fn enqueue(&self, command: PersistCommand) -> Result<(), SessionStoreError> {
        let (lock, wake) = &*self.mailbox;
        let mut pending = lock
            .lock()
            .map_err(|_| SessionStoreError::Invalid("persistence mailbox poisoned".into()))?;
        if pending.closed {
            return Err(SessionStoreError::Invalid(
                "persistence worker stopped".into(),
            ));
        }
        match command {
            PersistCommand::Snapshot(sessions) => {
                pending.snapshot = Some(sessions);
                pending.adds.clear();
                pending.replaces.clear();
            }
            PersistCommand::Add(session) => pending.adds.push(session),
            PersistCommand::Replace(session) => {
                pending.replaces.insert(session.id.clone(), session);
            }
            PersistCommand::Flush(sender) => pending.flushers.push(sender),
        }
        wake.notify_one();
        Ok(())
    }

    pub fn flush(&self) -> Result<(), SessionStoreError> {
        let (tx, rx) = mpsc::channel();
        self.enqueue(PersistCommand::Flush(tx))?;
        rx.recv()
            .map_err(|_| SessionStoreError::Invalid("persistence worker stopped".into()))?
            .map_err(SessionStoreError::Invalid)
    }
}

impl Drop for Persistence {
    fn drop(&mut self) {
        let (lock, wake) = &*self.mailbox.mailbox;
        if let Ok(mut pending) = lock.lock() {
            pending.closed = true;
            wake.notify_one();
        }
    }
}

impl PendingPersistence {
    fn is_empty(&self) -> bool {
        self.snapshot.is_none()
            && self.adds.is_empty()
            && self.replaces.is_empty()
            && self.flushers.is_empty()
    }
}

pub(crate) fn apply_persist_command(sessions: &mut Vec<AgentSession>, command: PersistCommand) {
    match command {
        PersistCommand::Snapshot(next) => *sessions = next,
        PersistCommand::Add(session) => sessions.push(session),
        PersistCommand::Replace(session) => {
            if let Some(current) = sessions.iter_mut().find(|item| item.id == session.id) {
                *current = session;
            } else {
                sessions.push(session);
            }
        }
        PersistCommand::Flush(_) => {}
    }
}

#[cfg(test)]
pub(crate) fn write_snapshot(
    path: &Path,
    sessions: &[AgentSession],
) -> Result<(), SessionStoreError> {
    let Some(parent) = path.parent() else {
        return Err(SessionStoreError::Invalid(
            "session store path has no parent directory".into(),
        ));
    };
    if AgentSessionStore::default_path().as_deref() == Some(path) {
        desktop_core::paths::AppPaths::resolve()?.ensure_workspaces_dir()?;
    } else {
        fs::create_dir_all(parent)?;
        set_private_permissions(parent)?;
    }
    let payload = PersistedSessions {
        version: STORE_VERSION,
        sessions: sessions.to_vec(),
    };
    let bytes = serde_json::to_vec_pretty(&payload)?;
    let sequence = TEMP_FILE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let temp_path = parent.join(format!(
        ".{}.tmp-{}-{}",
        STORE_FILE_NAME,
        std::process::id(),
        sequence
    ));
    let write_result = (|| -> Result<(), SessionStoreError> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)?;
        set_private_permissions_file(&file)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        fs::rename(&temp_path, path)?;
        Ok(())
    })();
    if write_result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }
    write_result
}

pub(crate) fn records_dir(path: &Path) -> PathBuf {
    path.with_extension("records")
}

pub(crate) fn write_session_records<'a>(
    path: &Path,
    sessions: impl IntoIterator<Item = &'a AgentSession>,
) -> Result<(), SessionStoreError> {
    let dir = records_dir(path);
    let mut dir_ready = false;
    let mut wrote_any = false;
    for session in sessions {
        if Uuid::parse_str(&session.id).is_err() {
            return Err(SessionStoreError::Invalid("invalid session ID".into()));
        }
        if !dir_ready {
            fs::create_dir_all(&dir)?;
            set_private_permissions(&dir)?;
            dir_ready = true;
        }
        write_session_record_in_dir(&dir, session)?;
        wrote_any = true;
    }
    if wrote_any {
        #[cfg(unix)]
        fs::File::open(&dir)?.sync_all()?;
    }
    Ok(())
}

pub(crate) fn write_session_record(
    path: &Path,
    session: &AgentSession,
) -> Result<(), SessionStoreError> {
    write_session_records(path, std::iter::once(session))
}

fn write_session_record_in_dir(
    dir: &Path,
    session: &AgentSession,
) -> Result<(), SessionStoreError> {
    let bytes = serde_json::to_vec_pretty(session)?;
    let temp = dir.join(format!(
        ".{}.tmp-{}-{}",
        session.id,
        std::process::id(),
        TEMP_FILE_SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    let target = dir.join(format!("{}.json", session.id));
    let result = (|| -> Result<(), SessionStoreError> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        set_private_permissions_file(&file)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        fs::rename(&temp, target)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

pub(crate) fn migrate_records(
    path: &Path,
    sessions: &[AgentSession],
) -> Result<(), SessionStoreError> {
    let dir = records_dir(path);
    fs::create_dir_all(&dir)?;
    set_private_permissions(&dir)?;
    write_session_records(path, sessions.iter())?;
    let marker = dir.join("manifest");
    if !marker.exists() {
        let temp = dir.join(format!(
            ".manifest.tmp-{}-{}",
            std::process::id(),
            TEMP_FILE_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        set_private_permissions_file(&file)?;
        file.write_all(b"1\n")?;
        file.sync_all()?;
        fs::rename(&temp, &marker)?;
        #[cfg(unix)]
        if let Err(error) = fs::File::open(&dir).and_then(|directory| directory.sync_all()) {
            let _ = fs::remove_file(&marker);
            return Err(error.into());
        }
    }
    Ok(())
}

pub(crate) fn load_records(path: &Path) -> Result<Vec<AgentSession>, SessionStoreError> {
    let dir = records_dir(path);
    let marker = fs::read_to_string(dir.join("manifest"))?;
    if marker.trim() != "1" {
        return Err(SessionStoreError::Invalid(
            "unsupported session records manifest".into(),
        ));
    }
    let mut sessions = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.path().extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let session: AgentSession = serde_json::from_slice(&fs::read(entry.path())?)?;
        if Uuid::parse_str(&session.id).is_err()
            || entry.file_name().to_string_lossy() != format!("{}.json", session.id)
        {
            return Err(SessionStoreError::Invalid(
                "invalid session ID in records".into(),
            ));
        }
        sessions.push(session);
    }
    sessions.sort_by(|a: &AgentSession, b: &AgentSession| a.id.cmp(&b.id));
    Ok(sessions)
}

#[cfg(unix)]
pub(crate) fn set_private_permissions(path: &Path) -> Result<(), SessionStoreError> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    Ok(())
}

#[cfg(not(unix))]
pub(crate) fn set_private_permissions(_path: &Path) -> Result<(), SessionStoreError> {
    Ok(())
}

#[cfg(unix)]
pub(crate) fn set_private_permissions_file(file: &File) -> Result<(), SessionStoreError> {
    use std::os::unix::fs::PermissionsExt;
    file.set_permissions(fs::Permissions::from_mode(0o600))?;
    Ok(())
}

#[cfg(not(unix))]
pub(crate) fn set_private_permissions_file(_file: &File) -> Result<(), SessionStoreError> {
    Ok(())
}
