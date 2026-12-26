use super::*;

pub(crate) fn finish_run(
    session_id: &str,
    request_id: &str,
    workspace: &Path,
    result: Result<crate::agent_runner::AgentResult, crate::agent_runner::AgentRunnerError>,
    timing: Arc<crate::trace::E2eTiming>,
    retain_ownership: bool,
    already_completed: bool,
) -> bool {
    if already_completed {
        if let Some(mut state) = lock_state() {
            state.cancellations.remove(session_id);
            set_running(!state.cancellations.is_empty());
        }
        refresh();
        trace::log(format_args!(
            "agent_launcher:late_runner_outcome session={} outcome={}",
            session_id,
            if result.is_ok() { "ok" } else { "error" }
        ));
        if let Err(error) = result {
            trace::log(format_args!(
                "agent_launcher:cleanup_error session={session_id} error={error}"
            ));
        }
        flush_pending_sessions();
        return false;
    }
    timing.mark(
        "controller_response_handling_start",
        format!("session={session_id}"),
    );
    let mut notice = None;
    let mut save_after_refresh = false;
    let mut schedule_idle_review = false;
    let mut handled = false;
    if let Some(mut state) = lock_state() {
        if !retain_ownership {
            state.cancellations.remove(session_id);
        }
        let follow_up_shortcut = launcher_ui::shortcut_label(state.open_shortcut);
        set_running(!state.cancellations.is_empty());
        match result {
            Ok(result) => {
                handled = true;
                let native_path = result
                    .session
                    .path
                    .as_ref()
                    .map(|path| path.to_string_lossy().to_string());
                let native_cwd = result
                    .session
                    .cwd
                    .as_ref()
                    .map(|path| path.to_string_lossy().to_string());
                let native_path_error = result
                    .session
                    .path
                    .as_deref()
                    .map(|path| native_session_path_is_safe(path, workspace))
                    .transpose()
                    .err();
                if let Some(error) = native_path_error {
                    let message = format!("unsafe Pi native session path: {error}");
                    if let Err(store_error) =
                        state
                            .store
                            .fail_request(session_id, request_id, &message, unix_now_ms())
                    {
                        trace::log(format_args!(
                            "agent_launcher:native_session_failure_persist_error {store_error}"
                        ));
                    }
                    if let Some(session) = state.store.get(session_id) {
                        notice = Some(completion_notice(session, &message, &follow_up_shortcut));
                    }
                } else {
                    if let Err(error) = state.store.bind_native_session_in_memory(
                        session_id,
                        result.session.id,
                        native_path,
                        native_cwd,
                    ) {
                        trace::log(format_args!("agent_launcher:native_session_error {error}"));
                    }
                    if let Err(error) = state.store.complete_request_in_memory(
                        session_id,
                        request_id,
                        &result.final_answer,
                        unix_now_ms(),
                    ) {
                        trace::log(format_args!("agent_launcher:complete_error {error}"));
                    } else if let Some(session) = state.store.get(session_id) {
                        timing.mark(
                            "session_completed_in_memory",
                            format!(
                                "session={session_id} answer_bytes={}",
                                result.final_answer.len()
                            ),
                        );
                        timing.mark("pi_answer_published", format!("session={session_id}"));
                        notice = Some(completion_notice(
                            session,
                            &result.final_answer,
                            &follow_up_shortcut,
                        ));
                        schedule_idle_review = session.agent == AgentKind::Hermes.key();
                        save_after_refresh = true;
                    }
                }
            }
            Err(crate::agent_runner::AgentRunnerError::Cancelled) => {
                handled = true;
                let _ = state
                    .store
                    .cancel_request(session_id, request_id, unix_now_ms());
            }
            Err(error) => {
                handled = true;
                let message = error.to_string();
                let _ = state
                    .store
                    .fail_request(session_id, request_id, &message, unix_now_ms());
                if let Some(session) = state.store.get(session_id) {
                    notice = Some(completion_notice(session, &message, &follow_up_shortcut));
                }
            }
        }
        if save_after_refresh {
            state.snapshot_revision = state.snapshot_revision.wrapping_add(1);
            let revision = state.snapshot_revision;
            let snapshot = snapshot(&mut state, revision);
            launcher_ui::refresh(snapshot);
        }
    }
    if save_after_refresh {
        if let Some(mut state) = lock_state() {
            if let Err(error) = state.store.persist_session(session_id) {
                trace::log(format_args!("agent_launcher:complete_save_error {error}"));
            } else {
                timing.mark("session_persisted", format!("session={session_id}"));
            }
        }
        if schedule_idle_review {
            schedule_hermes_idle_review(session_id.to_owned());
        }
    } else {
        refresh();
    }
    flush_pending_sessions();
    if !launcher_ui::is_open_requested() {
        if let Some(notice) = notice {
            timing.mark(
                "notification_dispatch_requested",
                format!(
                    "session={} native={}",
                    notice.session_id,
                    use_native_notifications()
                ),
            );
            launcher_ui::show_completion(notice, use_native_notifications(), Some(timing));
        }
    }
    handled
}

pub(crate) const HERMES_IDLE_REVIEW_TIMEOUT: std::time::Duration =
    std::time::Duration::from_secs(30);

pub(crate) fn schedule_hermes_idle_review(session_id: String) {
    let generation = lock_state().map(|mut state| {
        let generation = state
            .idle_review_generation
            .entry(session_id.clone())
            .or_default();
        *generation = generation.wrapping_add(1);
        *generation
    });
    let Some(generation) = generation else {
        return;
    };
    thread::spawn(move || {
        thread::sleep(HERMES_IDLE_REVIEW_TIMEOUT);
        let session = lock_state().and_then(|state| {
            if state.idle_review_generation.get(&session_id) != Some(&generation)
                || state.cancellations.contains_key(&session_id)
            {
                return None;
            }
            state.store.get(&session_id).and_then(|session| {
                (session.agent == AgentKind::Hermes.key()
                    && session.status == AgentSessionStatus::Completed)
                    .then(|| session.clone())
            })
        });
        let Some(session) = session else {
            return;
        };
        trace::hermes_review("triggered", format!("session={session_id}"));
        run_hermes_idle_review(session);
    });
}

pub(crate) fn run_hermes_idle_review(session: AgentSession) {
    let native_history = match session.native_session_id.as_deref() {
        Some(id) => match load_hermes_review_history(&AgentSessionRef::id(id)) {
            Ok(entries) if !entries.is_empty() => Some(entries),
            Ok(_) => {
                trace::hermes_review("empty_history", format!("session={}", session.id));
                None
            }
            Err(error) => {
                trace::hermes_review(
                    "history_export_error",
                    format!("session={} error={error}", session.id),
                );
                None
            }
        },
        None => None,
    };
    let transcript = if let Some(entries) = native_history {
        trace::hermes_review(
            "history_loaded",
            format!(
                "session={} source=native entries={}",
                session.id,
                entries.len()
            ),
        );
        format_hermes_review_history(&entries)
    } else {
        trace::hermes_review(
            "history_fallback",
            format!("session={} source=launcher_messages", session.id),
        );
        session
            .messages
            .iter()
            .rev()
            .take(160)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .map(|message| {
                let role = match message.role {
                    SessionMessageRole::User => "User",
                    SessionMessageRole::Assistant => "Hermes",
                };
                format!("{role}: {}", truncate_one_line(&message.text, 4_000))
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    };
    let prompt = hermes_skill_review_prompt(&transcript);
    trace::hermes_review(
        "prompt_ready",
        format!(
            "session={} transcript_chars={}",
            session.id,
            transcript.chars().count()
        ),
    );
    let workspace = desktop_core::paths::AppPaths::resolve()
        .ok()
        .and_then(|paths| paths.ensure_agent_workspace_dir(&session.id).ok());
    trace::hermes_review(
        "workspace_ready",
        format!("session={} available={}", session.id, workspace.is_some()),
    );
    let mut request = AgentRequest::new(prompt);
    request.workspace = workspace.clone();
    request.session = Some(AgentSessionRef::id(format!(
        "desktopctl-review-{}",
        uuid::Uuid::now_v7()
    )));
    let runner = workspace
        .map(|workspace| HermesRunner::new().with_current_dir(workspace))
        .unwrap_or_default();
    let result = runner
        .spawn(request)
        .and_then(|process| process.wait().map(|_| ()));
    match result {
        Ok(()) => trace::hermes_review("completed", format!("session={}", session.id)),
        Err(error) => {
            trace::hermes_review("error", format!("session={} error={error}", session.id))
        }
    }
}
