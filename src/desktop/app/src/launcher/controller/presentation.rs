use super::*;

pub fn flush_pending_sessions() {
    let handle = lock_state().map(|state| state.store.flush_handle());
    if let Some(handle) = handle {
        if let Err(error) = handle.flush() {
            trace::log(format_args!("agent_launcher:flush_error {error}"));
        }
    }
}

#[allow(dead_code)]
pub fn cancel(session_id: &str) {
    if let Some(state) = lock_state() {
        if let Some(cancellation) = state.cancellations.get(session_id) {
            cancellation.store(true, std::sync::atomic::Ordering::Release);
        }
    }
}

pub(crate) fn cancel_all_in(cancellations: &HashMap<String, Arc<AtomicBool>>) -> usize {
    for cancellation in cancellations.values() {
        cancellation.store(true, Ordering::Release);
    }
    cancellations.len()
}

pub fn cancel_all() {
    let count = lock_state().map(|state| cancel_all_in(&state.cancellations));
    if let Some(count) = count {
        trace::log(format_args!("agent_launcher:cancel_all count={count}"));
    }
}

pub(crate) fn refresh() {
    let snapshot = lock_state().map(|mut state| {
        state.snapshot_revision = state.snapshot_revision.wrapping_add(1);
        let revision = state.snapshot_revision;
        snapshot(&mut state, revision)
    });
    if let Some(snapshot) = snapshot {
        launcher_ui::refresh(snapshot);
    }
}

pub(crate) fn launcher_settings() -> (
    bool,
    bool,
    launcher_ui::LauncherShortcut,
    AgentKind,
    TerminalKind,
) {
    let settings = crate::service_client::ServiceClient.settings().ok();
    launcher_settings_from(settings.as_ref())
}

pub(crate) fn launcher_settings_from(
    settings: Option<&serde_json::Value>,
) -> (
    bool,
    bool,
    launcher_ui::LauncherShortcut,
    AgentKind,
    TerminalKind,
) {
    settings
        .and_then(|value| {
            let launcher = value.get("launcher")?;
            let render = launcher
                .get("render_keyboard_shortcuts")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(true);
            let use_native_notifications = launcher
                .get("use_native_notifications")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            let shortcut = launcher
                .get("open_shortcut")
                .cloned()
                .and_then(|value| serde_json::from_value(value).ok())
                .unwrap_or_default();
            let agent = launcher
                .get("agent")
                .and_then(serde_json::Value::as_str)
                .map(AgentKind::from_key)
                .unwrap_or(AgentKind::Hermes);
            let terminal = launcher
                .get("terminal")
                .and_then(serde_json::Value::as_str)
                .map(TerminalKind::from_key)
                .unwrap_or(TerminalKind::Ghostty);
            Some((
                render,
                use_native_notifications,
                shortcut,
                agent,
                preferred_terminal(terminal),
            ))
        })
        .unwrap_or_else(|| {
            (
                true,
                false,
                launcher_ui::LauncherShortcut::default(),
                AgentKind::Hermes,
                preferred_terminal(TerminalKind::Ghostty),
            )
        })
}

pub(crate) fn use_native_notifications() -> bool {
    lock_state()
        .map(|state| state.use_native_notifications)
        .unwrap_or(false)
}

pub fn reload_keyboard_shortcuts_setting() {
    let (render_keyboard_shortcuts, use_native_notifications, open_shortcut, agent, terminal) =
        launcher_settings();
    if let Some(mut state) = lock_state() {
        state.render_keyboard_shortcuts = render_keyboard_shortcuts;
        state.use_native_notifications = use_native_notifications;
        state.open_shortcut = open_shortcut;
        state.agent = agent;
        state.terminal = terminal;
    }
    launcher_ui::reload_hotkey(open_shortcut);
    refresh();
}

pub fn show_fake_completion_if_requested() {
    let Ok(value) = std::env::var("DESKTOPCTL_FAKE_TOAST") else {
        return;
    };
    let target_app = match value.trim() {
        "" | "1" | "true" => Some("Finder".to_owned()),
        "none" | "no-context" => None,
        app => Some(app.to_owned()),
    };
    let (follow_up_shortcut, use_native_notifications) = lock_state()
        .map(|state| {
            (
                launcher_ui::shortcut_label(state.open_shortcut),
                state.use_native_notifications,
            )
        })
        .unwrap_or_else(|| {
            (
                launcher_ui::shortcut_label(launcher_ui::LauncherShortcut::default()),
                false,
            )
        });
    launcher_ui::show_completion_immediately(
        CompletionNotice {
            session_id: String::new(),
            prompt: "hi finder".to_owned(),
            answer_preview: "Hi! What can I help you find?".to_owned(),
            target_app,
            follow_up_shortcut,
        },
        use_native_notifications,
    );
}

pub(crate) fn completion_notice(
    session: &AgentSession,
    answer: &str,
    follow_up_shortcut: &str,
) -> CompletionNotice {
    let prompt = session
        .messages
        .iter()
        .rev()
        .find(|message| message.role == SessionMessageRole::User)
        .map(|message| truncate_one_line(&message.text, 120))
        .filter(|prompt| !prompt.is_empty())
        .unwrap_or_else(|| session.title.clone());
    let target_app = session
        .target_window
        .as_ref()
        .and_then(|target| target.app.clone())
        .filter(|app| !app.trim().is_empty());
    CompletionNotice {
        session_id: session.id.clone(),
        prompt,
        answer_preview: truncate_one_line(answer, 120),
        target_app,
        follow_up_shortcut: follow_up_shortcut.to_owned(),
    }
}

pub(crate) fn snapshot(state: &mut State, revision: u64) -> LauncherSnapshot {
    const RECENT_WINDOW_MS: u64 = 30 * 60 * 1_000;
    let cutoff = unix_now_ms().saturating_sub(RECENT_WINDOW_MS);
    state.history_cache.update(&mut state.store);
    let history = &state.history_cache.rows;
    let all = if state.open_session.is_none() {
        history
            .iter()
            .take(state.history_limit)
            .map(|(_, row)| row.clone())
            .collect()
    } else {
        Vec::new()
    };
    let mut recent: Vec<SessionSummary> = history
        .iter()
        .take_while(|((Reverse(updated), _), _)| *updated >= cutoff)
        .take(3)
        .map(|(_, row)| row.clone())
        .collect();
    let pinned = state.history_cache.unvisited.first().map(|(_, id)| id);
    if let Some(index) = recent
        .iter()
        .position(|session| Some(&session.id) == pinned)
    {
        let session = recent.remove(index);
        recent.insert(0, session);
    }
    let screen = state
        .open_session
        .as_deref()
        .and_then(|id| state.store.get(id))
        .map(|session| {
            session_screen(
                session,
                state.store.transcript_epoch(&session.id),
                state.transcript_ack.as_ref(),
                state.cancellations.contains_key(&session.id),
            )
        })
        .unwrap_or(LauncherScreen::Launcher);
    LauncherSnapshot {
        revision,
        screen,
        active_app: state
            .pending_target
            .as_ref()
            .and_then(|target| target.app.clone())
            .filter(|app| !app.is_empty()),
        render_keyboard_shortcuts: state.render_keyboard_shortcuts,
        recent,
        all,
        history_total: history.len(),
    }
}

pub(crate) fn summary(session: &AgentSession) -> SessionSummary {
    SessionSummary {
        id: session.id.clone(),
        title: session.title.clone(),
        preview: session
            .answer_preview(140)
            .or_else(|| session.error.clone())
            .unwrap_or_default(),
        status: match session.status {
            AgentSessionStatus::Running => SessionStatus::Running,
            AgentSessionStatus::Completed => SessionStatus::Completed,
            AgentSessionStatus::Failed => SessionStatus::Failed,
            AgentSessionStatus::Cancelled => SessionStatus::Cancelled,
        },
        unread: session.unread,
    }
}

pub(crate) fn session_screen(
    session: &AgentSession,
    epoch: u64,
    ack: Option<&(String, u64, usize)>,
    owned_until_cleanup: bool,
) -> LauncherScreen {
    let from = ack
        .filter(|(id, prior_epoch, count)| {
            id == &session.id && *prior_epoch == epoch && *count <= session.messages.len()
        })
        .map_or(0, |(_, _, count)| *count);
    LauncherScreen::Session {
        id: session.id.clone(),
        title: session.title.clone(),
        status: if owned_until_cleanup {
            SessionStatus::Running
        } else {
            match session.status {
                AgentSessionStatus::Running => SessionStatus::Running,
                AgentSessionStatus::Completed => SessionStatus::Completed,
                AgentSessionStatus::Failed => SessionStatus::Failed,
                AgentSessionStatus::Cancelled => SessionStatus::Cancelled,
            }
        },
        terminal_available: !owned_until_cleanup
            && session.status != AgentSessionStatus::Running
            && session_can_continue_in_terminal(session, AgentKind::from_key(&session.agent)),
        continue_label: AgentKind::from_key(&session.agent).label().to_string(),
        messages: session
            .messages
            .iter()
            .skip(from)
            .map(|message| TranscriptMessage {
                user: message.role == SessionMessageRole::User,
                text: message.text.clone(),
            })
            .collect(),
        messages_from: from,
        transcript_epoch: epoch,
    }
}

pub(crate) fn target_metadata(
    window: desktop_core::protocol::WindowSummary,
) -> TargetWindowMetadata {
    TargetWindowMetadata {
        window_ref: window.window_ref,
        native_id: Some(window.id),
        pid: Some(window.pid),
        app: Some(window.app),
        title: Some(window.title),
    }
}

pub(crate) fn target_log_label(target: &TargetWindowMetadata) -> String {
    format!(
        "window_ref={} native_id={} pid={} app={} title={}",
        target.window_ref.as_deref().unwrap_or("none"),
        target.native_id.as_deref().unwrap_or("none"),
        target
            .pid
            .map(|pid| pid.to_string())
            .unwrap_or_else(|| "none".to_string()),
        target.app.as_deref().unwrap_or("none"),
        target.title.as_deref().unwrap_or("none"),
    )
}

pub(crate) fn runner_target(target: &TargetWindowMetadata) -> Option<TargetWindow> {
    let id = target
        .window_ref
        .clone()
        .or_else(|| target.native_id.clone())?;
    Some(TargetWindow {
        id,
        app: target.app.clone(),
        title: target.title.clone(),
    })
}
