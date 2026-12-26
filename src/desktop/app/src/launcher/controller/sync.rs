use super::*;

pub(crate) fn invalidate_native_sync(state: &mut State, session_id: &str) -> u64 {
    let generation = state
        .native_sync_generation
        .entry(session_id.to_owned())
        .or_default();
    *generation = generation.wrapping_add(1);
    *generation
}

pub(crate) fn begin_native_sync(state: &mut State, session_id: &str) -> Option<u64> {
    let session = state.store.get(session_id)?;
    if session.status == AgentSessionStatus::Running
        || session.active_request_id.is_some()
        || state.cancellations.contains_key(session_id)
        || !state.native_sync_inflight.insert(session_id.to_owned())
    {
        return None;
    }
    Some(invalidate_native_sync(state, session_id))
}

pub(crate) fn finish_native_sync(state: &mut State, session_id: &str, generation: u64) -> bool {
    state.native_sync_inflight.remove(session_id);
    state.native_sync_generation.get(session_id) == Some(&generation)
        && !state.cancellations.contains_key(session_id)
        && state.store.get(session_id).is_some_and(|session| {
            session.status != AgentSessionStatus::Running && session.active_request_id.is_none()
        })
}

pub(crate) fn sync_native_session(session_id: String, generation: u64) {
    let native = lock_state().and_then(|state| {
        let session = state.store.get(&session_id)?;
        if session.native_session_id.is_none() && session.native_session_path.is_none() {
            return None;
        }
        Some((
            AgentKind::from_key(&session.agent),
            AgentSessionRef {
                id: session.native_session_id.clone(),
                path: session.native_session_path.as_deref().map(PathBuf::from),
                cwd: session.native_session_cwd.as_deref().map(PathBuf::from),
            },
        ))
    });
    let Some((agent, native)) = native else {
        if let Some(mut state) = lock_state() {
            state.native_sync_inflight.remove(&session_id);
        }
        return;
    };
    thread::spawn(move || {
        let load = || match agent {
            AgentKind::Pi => {
                load_native_transcript(&native).map(|(path, messages)| (Some(path), messages))
            }
            AgentKind::DesktopAgent => Err(crate::agent_runner::AgentRunnerError::Process(
                "Desktop Agent does not expose native transcripts".into(),
            )),
            _ => load_external_transcript(agent, &native),
        };
        match std::panic::catch_unwind(load).unwrap_or_else(|_| {
            Err(crate::agent_runner::AgentRunnerError::Process(
                "native transcript reader panicked".into(),
            ))
        }) {
            Ok((path, messages)) => {
                let messages = messages
                    .into_iter()
                    .map(|message| SessionMessage {
                        role: if message.user {
                            SessionMessageRole::User
                        } else {
                            SessionMessageRole::Assistant
                        },
                        text: message.text,
                        created_at_ms: message.timestamp_ms,
                    })
                    .collect();
                let changed = if let Some(mut state) = lock_state() {
                    if !finish_native_sync(&mut state, &session_id, generation) {
                        return;
                    }
                    match state.store.sync_native_transcript(
                        &session_id,
                        messages,
                        path.map(|path| path.to_string_lossy().into_owned()),
                    ) {
                        Ok(changed) => changed,
                        Err(error) => {
                            trace::log(format_args!("agent_launcher:native_sync_error {error}"));
                            false
                        }
                    }
                } else {
                    false
                };
                if changed {
                    refresh();
                }
            }
            Err(error) => {
                if let Some(mut state) = lock_state() {
                    state.native_sync_inflight.remove(&session_id);
                }
                trace::log(format_args!("agent_launcher:native_read_error {error}"));
            }
        }
    });
}
