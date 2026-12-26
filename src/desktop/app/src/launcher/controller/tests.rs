
use super::{
    CONTEXT_MAX_AGE_MS, MAX_CONTEXT_FILES, TerminalKind, cancel_all_in, ghostty_command,
    native_session_path_is_safe, posix_quote, prune_window_context, target_matches_window,
    terminal_shell_command, timestamped_context_file_name, wait_for_preparation,
    window_context_prompt,
};
use crate::agent_sessions::TargetWindowMetadata;
use desktop_core::protocol::{Bounds, WindowSummary};
use std::{
    fs,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

#[test]
fn ghostty_arguments_are_posix_quoted() {
    assert_eq!(posix_quote("simple"), "'simple'");
    assert_eq!(posix_quote("a b'c"), "'a b'\\''c'");
}

#[test]
fn ghostty_command_does_not_include_exec() {
    let command = ghostty_command(
        std::path::Path::new("/opt/homebrew/bin/pi"),
        "/tmp/session file.jsonl",
    );
    assert!(command.starts_with("/usr/bin/env 'PATH=/opt/homebrew/bin:"));
    assert!(command.ends_with("' '/opt/homebrew/bin/pi' '--session' '/tmp/session file.jsonl'"));
    assert!(!command.contains(" exec "));
}

#[test]
fn terminal_command_changes_directory_before_resume() {
    let command = terminal_shell_command(
        Path::new("/tmp/session workspace"),
        "'agent' '--session' 'native'",
    );
    assert_eq!(
        command,
        "cd '/tmp/session workspace' && 'agent' '--session' 'native'"
    );
}

#[test]
fn terminal_settings_have_stable_keys_and_codes() {
    assert_eq!(TerminalKind::from_key("ghostty"), TerminalKind::Ghostty);
    assert_eq!(TerminalKind::from_key("kitty"), TerminalKind::Kitty);
    assert_eq!(TerminalKind::from_key("terminal"), TerminalKind::Terminal);
    assert_eq!(TerminalKind::from_key("unknown"), TerminalKind::Ghostty);
    assert_eq!(TerminalKind::from_code(1), TerminalKind::Kitty);
    assert_eq!(TerminalKind::from_code(2), TerminalKind::Terminal);
    assert_eq!(TerminalKind::from_code(99), TerminalKind::Ghostty);
}

#[test]
fn target_lookup_matches_public_window_reference() {
    let window = WindowSummary {
        id: "123:456".into(),
        window_ref: Some("mail_cef8c8".into()),
        pid: 123,
        app: "Mail".into(),
        title: "Inbox".into(),
        document_url: None,
        bounds: Bounds {
            x: 0.0,
            y: 0.0,
            width: 800.0,
            height: 600.0,
        },
        frontmost: false,
        visible: true,
    };
    let target = TargetWindowMetadata {
        window_ref: Some("mail_cef8c8".into()),
        native_id: Some("123:456".into()),
        pid: Some(123),
        app: Some("Mail".into()),
        title: Some("Inbox".into()),
    };
    assert!(target_matches_window(&target, &window));
}

#[test]
fn context_file_names_are_timestamped_and_unique() {
    let first = timestamped_context_file_name("system_settings_0bfcbb", 1_788_466_843_858, 0);
    let second = timestamped_context_file_name("system_settings_0bfcbb", 1_788_466_843_858, 1);
    assert_eq!(first, "1788466843858_000000_system_settings_0bfcbb.md");
    assert_ne!(first, second);
    assert!(second.ends_with("_system_settings_0bfcbb.md"));
}

#[test]
fn context_prompt_points_to_snapshot_without_inline_window_data() {
    let prompt = window_context_prompt("1788466843858_000000_system_settings_0bfcbb.md");
    assert!(prompt.contains("1788466843858_000000_system_settings_0bfcbb.md"));
    assert!(!prompt.contains("System Settings"));
    assert!(!prompt.contains("Screen & System Audio Recording"));
}

#[test]
fn context_retention_preserves_unrelated_files_and_bounds_snapshots() {
    let root = std::env::temp_dir().join(format!("desktopctl-retention-{}", uuid::Uuid::now_v7()));
    fs::create_dir_all(&root).unwrap();
    let now = 1_800_000_000_000;
    let header = "# Screen Tokenize\n\n- request_id: launcher-test\n";
    let unrelated = root.join(timestamped_context_file_name("notes", now, 99));
    fs::write(&unrelated, "user notes").unwrap();
    let expired = root.join(timestamped_context_file_name(
        "window",
        now - CONTEXT_MAX_AGE_MS - 1,
        0,
    ));
    fs::write(&expired, header).unwrap();
    let oversized = root.join(timestamped_context_file_name("oversized", now, 1000));
    fs::write(&oversized, header).unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&oversized)
        .unwrap()
        .set_len((super::MAX_CONTEXT_BYTES * 9) as u64)
        .unwrap();
    for sequence in 0..12 {
        fs::write(
            root.join(timestamped_context_file_name("window", now, sequence)),
            header,
        )
        .unwrap();
    }
    let link = root.join(timestamped_context_file_name("link", now, 98));
    std::os::unix::fs::symlink(&unrelated, &link).unwrap();
    prune_window_context(&root, now, 1).unwrap();
    assert!(!expired.exists());
    assert!(!oversized.exists());
    assert_eq!(fs::read_to_string(&unrelated).unwrap(), "user notes");
    assert!(
        fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(
        fs::read_dir(&root).unwrap().count(),
        MAX_CONTEXT_FILES - 1 + 2
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn cancelled_preparation_returns_without_waiting_for_resolution() {
    let handle = std::sync::Arc::new((std::sync::Mutex::new(None), std::sync::Condvar::new()));
    let cancelled = std::sync::atomic::AtomicBool::new(true);
    let started = std::time::Instant::now();
    assert!(wait_for_preparation(&handle, &cancelled).0.is_none());
    assert!(started.elapsed() < std::time::Duration::from_millis(100));
}

#[test]
fn cancel_all_marks_every_registered_request() {
    let first = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let second = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut cancellations = std::collections::HashMap::new();
    cancellations.insert("first".to_string(), first.clone());
    cancellations.insert("second".to_string(), second.clone());

    assert_eq!(cancel_all_in(&cancellations), 2);
    assert!(first.load(std::sync::atomic::Ordering::Acquire));
    assert!(second.load(std::sync::atomic::Ordering::Acquire));
}

#[test]
fn history_snapshots_page_rows_and_refresh_after_mutations() {
    let root = std::env::temp_dir().join(format!("desktopctl-history-{}", uuid::Uuid::now_v7()));
    let mut store = crate::agent_sessions::AgentSessionStore::new(root.join("sessions.json"));
    let now = crate::agent_sessions::unix_now_ms();
    let mut latest = String::new();
    for index in 0..60 {
        latest = store
            .create_running(format!("task {index}"), None, now - 60 + index)
            .unwrap()
            .0;
    }
    let mut state = super::State {
        store,
        agent: super::AgentKind::Pi,
        terminal: super::TerminalKind::Ghostty,
        render_keyboard_shortcuts: true,
        use_native_notifications: false,
        open_shortcut: Default::default(),
        pending_target: None,
        restore_pid: None,
        launch_generation: 0,
        open_session: None,
        cancellations: Default::default(),
        pending_preparation: None,
        snapshot_revision: 0,
        history_limit: 0,
        history_cache: super::HistoryCache::default(),
        transcript_ack: None,
        native_sync_inflight: Default::default(),
        native_sync_generation: Default::default(),
        idle_review_generation: Default::default(),
    };
    let collapsed = super::snapshot(&mut state, 1);
    assert!(collapsed.all.is_empty());
    assert_eq!(collapsed.history_total, 60);
    assert_eq!(collapsed.recent.len(), 3);
    assert_eq!(collapsed.recent[0].id, latest);
    state.history_limit = 50;
    assert_eq!(super::snapshot(&mut state, 2).all.len(), 50);
    state.store.mark_unread(&latest, true).unwrap();
    state.history_limit = 100;
    let expanded = super::snapshot(&mut state, 3);
    assert_eq!(expanded.all.len(), 60);
    assert!(expanded.all[0].unread);
    // An active run never starts a native read; concurrent opens share
    // one read, and a new run invalidates its eventual completion.
    assert!(super::begin_native_sync(&mut state, &latest).is_none());
    let request = state
        .store
        .get(&latest)
        .unwrap()
        .active_request_id
        .clone()
        .unwrap();
    state
        .store
        .complete_request(&latest, &request, "done", now)
        .unwrap();
    let owned_generation = super::begin_native_sync(&mut state, &latest).unwrap();
    state.cancellations.insert(
        latest.clone(),
        std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
    );
    assert!(super::begin_native_sync(&mut state, &latest).is_none());
    assert!(!super::finish_native_sync(
        &mut state,
        &latest,
        owned_generation
    ));
    state.cancellations.remove(&latest);
    let generation = super::begin_native_sync(&mut state, &latest).unwrap();
    assert!(super::begin_native_sync(&mut state, &latest).is_none());
    super::invalidate_native_sync(&mut state, &latest);
    let request = state
        .store
        .begin_request(&latest, "follow-up", now + 1)
        .unwrap();
    state
        .store
        .complete_request(&latest, &request, "new answer", now + 2)
        .unwrap();
    assert!(!super::finish_native_sync(&mut state, &latest, generation));
    let fresh = super::begin_native_sync(&mut state, &latest).unwrap();
    assert!(super::finish_native_sync(&mut state, &latest, fresh));
    assert!(super::begin_native_sync(&mut state, &latest).is_some());
    state.store.flush().unwrap();
    drop(state);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn transcript_deltas_use_acknowledged_prefix_and_reset_on_replacement() {
    let root = std::env::temp_dir().join(format!("desktopctl-deltas-{}", uuid::Uuid::now_v7()));
    let mut store = crate::agent_sessions::AgentSessionStore::new(root.join("sessions.json"));
    let (id, request) = store.create_running("question", None, 1).unwrap();
    store.complete_request(&id, &request, "answer", 2).unwrap();
    let session = store.get(&id).unwrap();
    let first_ack = (id.clone(), 0, 1);
    let delta = super::session_screen(session, 0, Some(&first_ack), false);
    let super::LauncherScreen::Session {
        messages_from,
        messages,
        ..
    } = delta
    else {
        panic!("session")
    };
    assert_eq!(messages_from, 1);
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].text, "answer");
    // Repeated snapshots before acknowledgement resend the same suffix.
    let repeated = super::session_screen(session, 0, Some(&first_ack), false);
    let super::LauncherScreen::Session { messages, .. } = repeated else {
        panic!("session")
    };
    assert_eq!(messages.len(), 1);
    let full_ack = (id.clone(), 0, 2);
    let status_only = super::session_screen(session, 0, Some(&full_ack), false);
    let super::LauncherScreen::Session { messages, .. } = status_only else {
        panic!("session")
    };
    assert!(messages.is_empty());
    let replaced = super::session_screen(session, 1, Some(&full_ack), false);
    let super::LauncherScreen::Session {
        messages_from,
        messages,
        ..
    } = replaced
    else {
        panic!("session")
    };
    assert_eq!(messages_from, 0);
    assert_eq!(messages.len(), 2);
    store.flush().unwrap();
    drop(store);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn early_answer_stays_busy_until_cleanup_ownership_is_released() {
    let root =
        std::env::temp_dir().join(format!("desktopctl-early-answer-{}", uuid::Uuid::now_v7()));
    let mut store = crate::agent_sessions::AgentSessionStore::new(root.join("sessions.json"));
    let (id, request) = store.create_running("question", None, 1).unwrap();
    store
        .bind_native_session_in_memory(&id, Some("native-test".into()), None, None)
        .unwrap();
    store.complete_request(&id, &request, "answer", 2).unwrap();
    let session = store.get(&id).unwrap();
    let owned = super::session_screen(session, 0, None, true);
    let super::LauncherScreen::Session {
        status,
        terminal_available,
        messages,
        ..
    } = owned
    else {
        panic!("session")
    };
    assert_eq!(status, super::SessionStatus::Running);
    assert!(!terminal_available);
    assert_eq!(
        messages.last().map(|message| message.text.as_str()),
        Some("answer")
    );

    let released = super::session_screen(session, 0, None, false);
    let super::LauncherScreen::Session {
        status,
        terminal_available,
        ..
    } = released
    else {
        panic!("session")
    };
    assert_eq!(status, super::SessionStatus::Completed);
    assert!(terminal_available);
    store.flush().unwrap();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn native_session_path_must_be_outside_workspace() {
    let root = std::env::temp_dir().join(format!(
        "desktopctl-native-session-path-test-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let workspace = root.join("workspace");
    let outside = root.join("native.jsonl");
    fs::create_dir_all(&workspace).unwrap();
    fs::write(&outside, b"{}").unwrap();
    let inside = workspace.join("native.jsonl");
    fs::write(&inside, b"{}").unwrap();

    assert!(native_session_path_is_safe(&outside, &workspace).is_ok());
    assert!(native_session_path_is_safe(&inside, &workspace).is_err());
    assert!(native_session_path_is_safe(Path::new("relative.jsonl"), &workspace).is_err());

    let _ = fs::remove_dir_all(root);
}
