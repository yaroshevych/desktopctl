use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
};

use crate::trace;
use crate::{
    agent_runner::{
        AgentKind, AgentRequest, AgentRunner, AgentSessionRef, CodexRunner, DesktopAgentRunner,
        GooseRunner, HermesRunner, OpenCodeRunner, PiRunner, TargetWindow,
        discover_agent_installations, format_hermes_review_history, hermes_skill_review_prompt,
        load_external_transcript, load_hermes_review_history, load_native_transcript,
    },
    agent_sessions::{
        AgentSession, AgentSessionStatus, AgentSessionStore, SessionMessage, SessionMessageRole,
        TargetWindowMetadata, truncate_one_line, unix_now_ms,
    },
    launcher::{
        core::{
            CompletionNotice, LauncherAction, LauncherScreen, LauncherSnapshot, SessionStatus,
            SessionSummary, TranscriptMessage,
        },
        macos::{self as launcher_ui, LauncherCallbacks},
    },
};
use desktop_core::{error::ErrorCode, protocol::TokenizePayload};

pub(crate) struct State {
    pub(crate) store: AgentSessionStore,
    pub(crate) agent: AgentKind,
    pub(crate) terminal: TerminalKind,
    pub(crate) render_keyboard_shortcuts: bool,
    pub(crate) use_native_notifications: bool,
    pub(crate) open_shortcut: launcher_ui::LauncherShortcut,
    pub(crate) pending_target: Option<TargetWindowMetadata>,
    pub(crate) restore_pid: Option<i64>,
    pub(crate) launch_generation: u64,
    pub(crate) open_session: Option<String>,
    pub(crate) cancellations: HashMap<String, Arc<AtomicBool>>,
    pub(crate) pending_preparation: Option<PreparationHandle>,
    pub(crate) snapshot_revision: u64,
    pub(crate) history_limit: usize,
    pub(crate) history_cache: HistoryCache,
    pub(crate) transcript_ack: Option<(String, u64, usize)>,
    pub(crate) native_sync_inflight: HashSet<String>,
    pub(crate) native_sync_generation: HashMap<String, u64>,
    pub(crate) idle_review_generation: HashMap<String, u64>,
}

#[derive(Default)]
pub(crate) struct HistoryCache {
    pub(crate) rows: BTreeMap<(Reverse<u64>, String), SessionSummary>,
    pub(crate) keys: HashMap<String, (Reverse<u64>, String)>,
    pub(crate) unvisited: BTreeSet<(Reverse<u64>, String)>,
}

impl HistoryCache {
    pub(crate) fn update(&mut self, store: &mut AgentSessionStore) {
        for id in store.take_dirty_session_ids() {
            if let Some(key) = self.keys.remove(&id) {
                self.rows.remove(&key);
                self.unvisited.remove(&key);
            }
            if let Some(session) = store.get(&id) {
                let key = (Reverse(session.updated_at_ms), id.clone());
                if session.status == AgentSessionStatus::Completed && !session.visited {
                    self.unvisited.insert(key.clone());
                }
                self.rows.insert(key.clone(), summary(session));
                self.keys.insert(id, key);
            }
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct PreparedTarget {
    pub(crate) target: TargetWindowMetadata,
    pub(crate) context: Result<WindowContext, String>,
}

#[derive(Clone, Debug)]
pub(crate) struct WindowContext {
    pub(crate) captured_at_ms: u64,
    pub(crate) tokenized_markdown: String,
}

pub(crate) type PreparationHandle = Arc<(Mutex<Option<Result<PreparedTarget, String>>>, Condvar)>;
pub type RunningHandler = Arc<dyn Fn(bool) + Send + Sync + 'static>;

pub(crate) static STATE: OnceLock<Arc<Mutex<State>>> = OnceLock::new();
pub(crate) static RUNNING_HANDLER: OnceLock<RunningHandler> = OnceLock::new();
pub(crate) static CONTEXT_FILE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

pub(crate) fn lock_state() -> Option<std::sync::MutexGuard<'static, State>> {
    let state = STATE.get()?;
    Some(match state.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    })
}

pub(crate) fn set_running(running: bool) {
    if let Some(handler) = RUNNING_HANDLER.get() {
        handler(running);
    }
}

pub fn initialize(
    running_handler: RunningHandler,
    startup_settings: Option<&serde_json::Value>,
) -> Result<(), desktop_core::error::AppError> {
    let _ = RUNNING_HANDLER.set(running_handler);
    let path = AgentSessionStore::default_path().ok_or_else(|| {
        desktop_core::error::AppError::backend_unavailable(
            "unable to resolve DesktopCtl workspace directory",
        )
    })?;
    let agent_support = desktop_core::paths::AppPaths::resolve()
        .map_err(|error| {
            desktop_core::error::AppError::backend_unavailable(format!(
                "unable to resolve DesktopCtl data root: {error}"
            ))
        })?
        .ensure_agent_support()
        .map_err(|error| {
            trace::log(format_args!(
                "agent_launcher:shared_agent_support_error {error}"
            ));
            desktop_core::error::AppError::backend_unavailable(format!(
                "unable to initialize shared agent instructions and skills: {error}"
            ))
        })?;
    if agent_support.instructions_created {
        trace::log("agent_launcher:default_agent_instructions_installed");
    }
    if agent_support.obsidian_skill_created {
        trace::log("agent_launcher:builtin_skill_installed skill=obsidian");
    }
    trace::log(format_args!(
        "agent_launcher:shared_agent_support_ready agent={} skills={}",
        agent_support.agent_dir.display(),
        agent_support.skills_dir.display()
    ));
    let (store, warning) = AgentSessionStore::load_or_empty_at(path, unix_now_ms());
    if let Some(warning) = warning {
        trace::log(format_args!("agent_launcher:store_warning {warning}"));
    }
    let (render_keyboard_shortcuts, use_native_notifications, open_shortcut, agent, terminal) =
        launcher_settings_from(startup_settings);
    let _ = STATE.set(Arc::new(Mutex::new(State {
        store,
        agent,
        terminal,
        render_keyboard_shortcuts,
        use_native_notifications,
        open_shortcut,
        pending_target: None,
        restore_pid: None,
        launch_generation: 0,
        open_session: None,
        cancellations: HashMap::new(),
        pending_preparation: None,
        snapshot_revision: 0,
        history_limit: 0,
        history_cache: HistoryCache::default(),
        transcript_ack: None,
        native_sync_inflight: HashSet::new(),
        native_sync_generation: HashMap::new(),
        idle_review_generation: HashMap::new(),
    })));
    crate::launcher::swift_bridge::start_settings_observer(launcher_settings_changed);
    launcher_ui::initialize(
        LauncherCallbacks {
            on_action: Arc::new(handle_action),
        },
        open_shortcut,
    )?;
    crate::launcher::swift_bridge::start_notification_action_observer(
        launcher_ui::notification_action_callback,
    );
    refresh();
    // Clean crashed-run/legacy snapshots too, without holding the UI lock
    // during directory scans. Running sessions retain their current inputs.
    thread::spawn(|| {
        loop {
            let idle_sessions = lock_state()
                .map(|state| {
                    state
                        .store
                        .sessions()
                        .iter()
                        .filter(|session| session.status != AgentSessionStatus::Running)
                        .map(|session| session.id.clone())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            if let Ok(paths) = desktop_core::paths::AppPaths::resolve() {
                for id in idle_sessions {
                    if let Ok(workspace) = paths.ensure_agent_workspace_dir(&id) {
                        if let Err(error) = prune_window_context(&workspace, unix_now_ms(), 0) {
                            trace::log(format_args!(
                                "agent_launcher:context_cleanup_error {error}"
                            ));
                        }
                    }
                }
            }
            thread::sleep(std::time::Duration::from_secs(3600));
        }
    });
    Ok(())
}

unsafe extern "C" fn launcher_settings_changed(
    key_code: i32,
    modifiers: i32,
    render_keyboard_shortcuts: i32,
    use_native_notifications: i32,
    agent: i32,
    terminal: i32,
) {
    let (Ok(key_code), Ok(modifiers)) = (u32::try_from(key_code), u32::try_from(modifiers)) else {
        return;
    };

    if let Some(mut state) = lock_state() {
        state.render_keyboard_shortcuts = render_keyboard_shortcuts != 0;
        state.use_native_notifications = use_native_notifications != 0;
        state.agent = AgentKind::from_code(agent);
        state.terminal = TerminalKind::from_code(terminal);
        state.open_shortcut = launcher_ui::LauncherShortcut {
            key_code,
            modifiers,
        };
    }
    launcher_ui::reload_hotkey(launcher_ui::LauncherShortcut {
        key_code,
        modifiers,
    });
    refresh();
}

pub fn toggle() {
    if launcher_ui::is_open_requested() {
        launcher_ui::hide();
        return;
    }
    if let Some(session_id) = launcher_ui::take_recent_notification_session() {
        launcher_ui::show();
        thread::spawn(move || open_session(session_id));
        return;
    }
    let timing = crate::trace::begin_launcher_timing();
    timing.mark("launcher_toggle", "");
    // Capture focus synchronously before activating DesktopCtl. Do not query
    // the service here: this path runs on AppKit's main thread.
    let target_hint = crate::runtime::macos::frontmost_application_pid();
    timing.mark("frontmost_app_captured", format!("pid={:?}", target_hint));
    trace::agent_context(format_args!("toggle frontmost_pid={:?}", target_hint,));
    let generation = if let Some(mut state) = lock_state() {
        state.launch_generation = state.launch_generation.wrapping_add(1);
        state.pending_target = None;
        state.restore_pid = target_hint;
        state.open_session = None;
        state.history_limit = 0;
        state.pending_preparation =
            target_hint.map(|_| Arc::new((Mutex::new(None), Condvar::new())));
        state.launch_generation
    } else {
        return;
    };
    refresh();
    launcher_ui::show();

    let Some(pid) = target_hint else {
        trace::agent_context("toggle no frontmost app; launcher shown without bound window");
        return;
    };
    trace::agent_context(format_args!(
        "toggle resolving target generation={} pid={}",
        generation, pid
    ));
    timing.mark("target_resolution_start", format!("pid={pid}"));
    let preparation = preparation_handle_for_generation(generation);
    thread::spawn(move || {
        let prepared = crate::service_client::ServiceClient
            .window_for_pid(pid)
            .map(target_metadata)
            .map_err(|error| error.to_string())
            .map(|target| {
                // Publish the target before the potentially slow context
                // capture so a request made while the launcher is open can
                // still start with a stable target.
                if let Some(mut state) = lock_state() {
                    if state.launch_generation == generation {
                        state.pending_target = Some(target.clone());
                    }
                }
                refresh();
                // Sharing is chosen in Swift at submission time. Resolve only
                // identity here; never capture window contents before consent.
                let context = Err("capture deferred until submission".to_string());
                PreparedTarget { context, target }
            });
        match &prepared {
            Ok(prepared) => timing.mark(
                "target_resolution_done",
                format!("target={}", target_log_label(&prepared.target)),
            ),
            Err(error) => timing.mark("target_resolution_error", format!("error={error}")),
        }
        if let Err(error) = &prepared {
            trace::agent_context(format_args!("target resolution failed pid={pid}: {error}"));
            trace::log(format_args!(
                "agent_launcher:target_resolution_error {error}"
            ));
        }
        if let Some(preparation) = preparation {
            let (lock, wake) = &*preparation;
            *lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(prepared);
            wake.notify_all();
        }
    });
}

pub(crate) fn preparation_handle_for_generation(generation: u64) -> Option<PreparationHandle> {
    lock_state().and_then(|state| {
        (state.launch_generation == generation)
            .then(|| state.pending_preparation.clone())
            .flatten()
    })
}

pub(crate) fn handle_action(action: LauncherAction) {
    match action {
        LauncherAction::AcknowledgeTranscript {
            session_id,
            epoch,
            count,
        } => {
            if let Some(mut state) = lock_state() {
                if state.open_session.as_deref() == Some(session_id.as_str())
                    && state.store.transcript_epoch(&session_id) == epoch
                    && state
                        .store
                        .get(&session_id)
                        .is_some_and(|session| count <= session.messages.len())
                {
                    let prior = state
                        .transcript_ack
                        .as_ref()
                        .filter(|(id, prior_epoch, _)| id == &session_id && *prior_epoch == epoch)
                        .map_or(0, |(_, _, count)| *count);
                    state.transcript_ack = Some((session_id, epoch, count.max(prior)));
                }
            }
        }
        LauncherAction::ResetTranscript => {
            if let Some(mut state) = lock_state() {
                state.transcript_ack = None;
            }
            refresh();
        }
        LauncherAction::ExpandHistory => {
            if let Some(mut state) = lock_state() {
                state.history_limit = state.history_limit.saturating_add(50);
            }
            refresh();
        }
        LauncherAction::ToggleRequested => toggle(),
        LauncherAction::Dismissed => restore_focus(),
        LauncherAction::OpenSettings => {
            if let Some(mut state) = lock_state() {
                state.restore_pid = None;
            }
            crate::runtime::settings_dialog::show(Some("launcher"));
        }
        LauncherAction::ReturnToLauncher => {
            if let Some(mut state) = lock_state() {
                state.open_session = None;
                state.history_limit = 0;
            }
            refresh();
        }
        LauncherAction::NewRequest {
            prompt,
            share_context,
            read_only,
        } => start_new(prompt, share_context, read_only),
        LauncherAction::FollowUp {
            session_id,
            prompt,
            share_context,
            read_only,
        } => follow_up(session_id, prompt, share_context, read_only),
        LauncherAction::OpenSession { session_id } => open_session(session_id),
        LauncherAction::CancelSession { session_id } => cancel(&session_id),
        LauncherAction::OpenInTerminal { session_id } => open_in_terminal(session_id),
    }
}

pub(crate) fn restore_focus() {
    let pid = lock_state().and_then(|mut state| state.restore_pid.take());
    if let Some(pid) = pid {
        let _ = crate::runtime::macos::activate_pid_immediately(pid);
    }
}

pub(crate) fn start_new(prompt: String, share_context: bool, read_only: bool) {
    let created = lock_state().and_then(|mut state| {
        let target = state.pending_target.take();
        let agent = state.agent;
        match state.store.create_running_with_agent(
            &prompt,
            agent.key(),
            target.clone(),
            unix_now_ms(),
        ) {
            Ok((session_id, request_id)) => Some((session_id, request_id, target, agent)),
            Err(error) => {
                trace::log(format_args!("agent_launcher:create_error {error}"));
                None
            }
        }
    });
    if let Some((session_id, request_id, target, agent)) = created {
        let timing =
            trace::take_launcher_timing().unwrap_or_else(|| trace::begin_launcher_timing());
        timing.mark(
            "request_submitted",
            format!(
                "session={} prompt_bytes={} share_context={share_context} read_only={read_only}",
                session_id,
                prompt.len()
            ),
        );
        trace::agent_context(format_args!(
            "new_request session={} share_context={} read_only={} target={}",
            session_id,
            share_context,
            read_only,
            target
                .as_ref()
                .map(target_log_label)
                .unwrap_or_else(|| "none".to_string())
        ));
        refresh();
        let preparation = lock_state().and_then(|state| state.pending_preparation.clone());
        let workspace = match session_workspace(&session_id) {
            Ok(workspace) => workspace,
            Err(error) => {
                trace::log(format_args!("agent_launcher:workspace_error {error}"));
                fail_request(&session_id, &request_id, error);
                return;
            }
        };
        run_agent(
            session_id,
            request_id,
            prompt,
            None,
            agent,
            target,
            share_context,
            read_only,
            preparation,
            workspace,
            timing,
        );
    }
}

pub(crate) fn follow_up(session_id: String, prompt: String, share_context: bool, read_only: bool) {
    let request = lock_state().and_then(|mut state| {
        if state.cancellations.contains_key(&session_id) {
            trace::log(format_args!(
                "agent_launcher:follow_up_busy_cleanup session={session_id}"
            ));
            return None;
        }
        invalidate_native_sync(&mut state, &session_id);
        let session = state.store.get(&session_id)?.clone();
        match state
            .store
            .begin_request(&session_id, &prompt, unix_now_ms())
        {
            Ok(request_id) => Some((request_id, session)),
            Err(error) => {
                trace::log(format_args!("agent_launcher:follow_up_error {error}"));
                None
            }
        }
    });
    if let Some((request_id, session)) = request {
        let timing = trace::E2eTiming::new("follow_up");
        timing.mark(
            "request_submitted",
            format!(
                "session={} prompt_bytes={} share_context={share_context} read_only={read_only}",
                session_id,
                prompt.len()
            ),
        );
        trace::agent_context(format_args!(
            "follow_up session={} share_context={} read_only={} stored_target={}",
            session_id,
            share_context,
            read_only,
            session
                .target_window
                .as_ref()
                .map(target_log_label)
                .unwrap_or_else(|| "none".to_string())
        ));
        let workspace = match session_workspace(&session.id) {
            Ok(workspace) => workspace,
            Err(error) => {
                trace::log(format_args!("agent_launcher:workspace_error {error}"));
                fail_request(&session.id, &request_id, error);
                return;
            }
        };
        let native = Some(AgentSessionRef {
            id: session.native_session_id,
            path: session.native_session_path.map(PathBuf::from),
            cwd: session.native_session_cwd.map(PathBuf::from),
        });
        let agent = AgentKind::from_key(&session.agent);
        run_agent(
            session_id,
            request_id,
            prompt,
            native,
            agent,
            session.target_window,
            share_context,
            read_only,
            None,
            workspace,
            timing,
        );
        refresh();
    }
}

pub(crate) fn open_session(session_id: String) {
    if let Some(mut state) = lock_state() {
        if let Err(error) = state.store.mark_visited(&session_id, unix_now_ms()) {
            trace::log(format_args!("agent_launcher:visit_error {error}"));
            return;
        }
        state.open_session = Some(session_id.clone());
        state.transcript_ack = None;
    }
    refresh();
    let sync_generation =
        lock_state().and_then(|mut state| begin_native_sync(&mut state, &session_id));
    if let Some(generation) = sync_generation {
        sync_native_session(session_id, generation);
    }
}
mod context;
mod finish;
mod presentation;
mod run;
mod sync;
mod terminal;

#[cfg(test)]
mod tests;

pub(crate) use context::*;
pub(crate) use finish::*;
pub(crate) use presentation::*;
pub(crate) use run::*;
pub(crate) use sync::*;
pub(crate) use terminal::*;

pub use presentation::{
    cancel_all, flush_pending_sessions, reload_keyboard_shortcuts_setting,
    show_fake_completion_if_requested,
};
