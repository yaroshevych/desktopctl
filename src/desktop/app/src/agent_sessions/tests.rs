use super::*;
use std::fs;

fn test_path(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "desktopctl-agent-sessions-test-{}-{name}",
        std::process::id()
    ))
}

fn clean(path: &Path) {
    if let Some(parent) = path.parent() {
        let _ = fs::remove_dir_all(parent);
    }
}

#[test]
fn persists_round_trip_and_uses_only_short_transcript() {
    let path = test_path("round-trip").join("sessions.json");
    clean(&path);
    let mut store = AgentSessionStore::new(&path);
    let target = TargetWindowMetadata {
        window_ref: Some("mail_abc123".into()),
        native_id: Some("42:99".into()),
        pid: Some(42),
        app: Some("Mail".into()),
        title: Some("Inbox".into()),
    };
    let (id, request) = store
        .create_running("  Summarise\n this email ", Some(target.clone()), 100)
        .expect("create");
    store
        .bind_native_session(
            &id,
            Some("pi-session".into()),
            None,
            Some("/Users/test/project".into()),
        )
        .expect("bind native session");
    store
        .complete_request(&id, &request, "A concise answer", 200)
        .expect("complete");

    store.flush().expect("flush");
    let loaded = AgentSessionStore::load_at(&path, 300).expect("load");
    let session = loaded.get(&id).expect("session");
    assert_eq!(session.agent, "pi");
    assert_eq!(session.title, "Summarise this email");
    assert_eq!(session.target_window, Some(target));
    assert_eq!(session.status, AgentSessionStatus::Completed);
    assert_eq!(session.messages.len(), 2);
    assert_eq!(session.final_answer(), Some("A concise answer"));
    assert_eq!(session.native_session_id.as_deref(), Some("pi-session"));
    assert_eq!(
        session.native_session_cwd.as_deref(),
        Some("/Users/test/project")
    );
    assert!(session.unread);
    clean(&path);
}

#[test]
fn transitions_enforce_one_request_and_owner() {
    let path = test_path("transitions").join("sessions.json");
    clean(&path);
    let mut store = AgentSessionStore::new(&path);
    let (id, request) = store.create_running("first", None, 1).expect("create");
    assert!(matches!(
        store.begin_request(&id, "second", 2),
        Err(SessionStoreError::AlreadyRunning(_))
    ));
    assert!(matches!(
        store.complete_request(&id, "wrong", "answer", 3),
        Err(SessionStoreError::RequestMismatch(_))
    ));
    store.fail_request(&id, &request, "no pi", 4).expect("fail");
    assert_eq!(store.get(&id).unwrap().status, AgentSessionStatus::Failed);
    let followup = store.begin_request(&id, "second", 5).expect("followup");
    store.cancel_request(&id, &followup, 6).expect("cancel");
    assert_eq!(
        store.get(&id).unwrap().status,
        AgentSessionStatus::Cancelled
    );
    clean(&path);
}

#[test]
fn recent_and_latest_order_by_activity() {
    let path = test_path("ordering").join("sessions.json");
    clean(&path);
    let mut store = AgentSessionStore::new(&path);
    let (first, req) = store.create_running("first", None, 1).expect("first");
    store
        .complete_request(&first, &req, "one", 10)
        .expect("first done");
    let (second, req) = store.create_running("second", None, 2).expect("second");
    store
        .complete_request(&second, &req, "two", 30)
        .expect("second done");
    let _third = store.create_running("third", None, 40).expect("third").0;
    let recent: Vec<&str> = store.recent(3).iter().map(|s| s.title.as_str()).collect();
    assert_eq!(recent, vec!["third", "second", "first"]);
    assert_eq!(store.latest_completed_unvisited().unwrap().id, second);
    store.mark_visited(&second, 50).expect("visit");
    assert_eq!(store.latest_completed_unvisited().unwrap().id, first);
    clean(&path);
}

#[test]
fn unread_is_set_on_completion_and_cleared_on_visit() {
    let path = test_path("unread").join("sessions.json");
    clean(&path);
    let mut store = AgentSessionStore::new(&path);
    let (id, request) = store.create_running("prompt", None, 1).expect("create");
    assert!(!store.get(&id).unwrap().unread);
    store
        .complete_request(&id, &request, "answer", 2)
        .expect("complete");
    assert!(store.get(&id).unwrap().unread);
    store.mark_visited(&id, 3).expect("visit");
    assert!(store.get(&id).unwrap().visited);
    assert!(!store.get(&id).unwrap().unread);
    clean(&path);
}

#[test]
fn malformed_store_is_reported_without_overwriting_file() {
    let path = test_path("malformed").join("sessions.json");
    clean(&path);
    fs::create_dir_all(path.parent().unwrap()).expect("directory");
    fs::write(&path, b"not json").expect("malformed file");
    assert!(matches!(
        AgentSessionStore::load_at(&path, 1),
        Err(SessionStoreError::Json(_))
    ));
    assert_eq!(fs::read(&path).unwrap(), b"not json");
    let (empty, warning) = AgentSessionStore::load_or_empty_at(&path, 1);
    assert!(warning.is_some());
    assert!(empty.sessions().is_empty());
    assert_eq!(fs::read(&path).unwrap(), b"not json");
    clean(&path);
}

#[test]
fn startup_recovers_running_sessions_as_unread_failed() {
    let path = test_path("stale").join("sessions.json");
    clean(&path);
    let mut store = AgentSessionStore::new(&path);
    let (id, _) = store
        .create_running("interrupted", None, 100)
        .expect("create");
    store.flush().expect("flush");
    let loaded = AgentSessionStore::load_at(&path, 200).expect("load");
    let session = loaded.get(&id).expect("session");
    assert_eq!(session.status, AgentSessionStatus::Failed);
    assert!(session.unread);
    assert_eq!(session.active_request_id, None);
    assert_eq!(session.updated_at_ms, 200);
    loaded.flush().expect("flush");
    let reloaded = AgentSessionStore::load_at(&path, 300).expect("reload");
    assert_eq!(reloaded.get(&id).unwrap().updated_at_ms, 200);
    clean(&path);
}

#[test]
fn native_transcript_sync_replaces_short_transcript_and_persists_path() {
    let path = test_path("native-sync").join("sessions.json");
    clean(&path);
    let mut store = AgentSessionStore::new(&path);
    let (id, request) = store.create_running("launcher prompt", None, 1).unwrap();
    store
        .complete_request(&id, &request, "launcher answer", 2)
        .unwrap();
    let messages = vec![
        SessionMessage {
            role: SessionMessageRole::User,
            text: "launcher prompt".into(),
            created_at_ms: 10,
        },
        SessionMessage {
            role: SessionMessageRole::Assistant,
            text: "launcher answer".into(),
            created_at_ms: 11,
        },
        SessionMessage {
            role: SessionMessageRole::User,
            text: "terminal follow-up".into(),
            created_at_ms: 12,
        },
        SessionMessage {
            role: SessionMessageRole::Assistant,
            text: "terminal answer".into(),
            created_at_ms: 13,
        },
    ];

    assert!(
        store
            .sync_native_transcript(&id, messages.clone(), Some("/tmp/pi.jsonl".into()))
            .unwrap()
    );
    assert!(
        !store
            .sync_native_transcript(&id, messages.clone(), Some("/tmp/pi.jsonl".into()))
            .unwrap()
    );
    store.flush().expect("flush");
    let loaded = AgentSessionStore::load_at(&path, 20).unwrap();
    let session = loaded.get(&id).unwrap();
    assert_eq!(session.messages, messages);
    assert_eq!(
        session.native_session_path.as_deref(),
        Some("/tmp/pi.jsonl")
    );
    assert_eq!(session.updated_at_ms, 13);
    clean(&path);
}

#[test]
fn native_transcript_sync_does_not_overwrite_an_active_follow_up() {
    let path = test_path("native-sync-running").join("sessions.json");
    clean(&path);
    let mut store = AgentSessionStore::new(&path);
    let (id, request) = store.create_running("first", None, 1).unwrap();
    store
        .complete_request(&id, &request, "first answer", 2)
        .unwrap();
    let _follow_up = store.begin_request(&id, "new follow-up", 3).unwrap();
    let stale_messages = vec![SessionMessage {
        role: SessionMessageRole::User,
        text: "first".into(),
        created_at_ms: 1,
    }];

    assert!(
        !store
            .sync_native_transcript(&id, stale_messages, None)
            .unwrap()
    );
    assert_eq!(
        store.get(&id).unwrap().messages.last().unwrap().text,
        "new follow-up"
    );
    clean(&path);
}

#[test]
fn truncation_does_not_materialize_unbounded_input() {
    let input = format!("{} tail", "x".repeat(2_000_000));
    assert_eq!(truncate_one_line(&input, 12), "xxxxxxxxxxx…");
    assert_eq!(truncate_one_line("  héllo\n\tworld  ", 20), "héllo world");
    assert_eq!(truncate_one_line("abc  ", 3), "abc");
    assert_eq!(truncate_one_line("abc d", 3), "ab…");
    assert_eq!(truncate_one_line("abc", 0), "");
}

#[test]
fn flush_batches_multiple_dirty_session_records() {
    let path = test_path("batch-records").join("sessions.json");
    clean(&path);
    let mut store = AgentSessionStore::new(&path);
    let (first, _) = store
        .create_running("first prompt", None, 100)
        .expect("first session");
    let (second, _) = store
        .create_running("second prompt", None, 200)
        .expect("second session");
    store.flush().expect("flush batch");
    let loaded = load_records(&path).expect("load records");
    assert_eq!(loaded.len(), 2);
    assert!(loaded.iter().any(|session| session.id == first));
    assert!(loaded.iter().any(|session| session.id == second));
    drop(store);
    clean(&path);
}

#[test]
fn concurrent_flush_barriers_persist_latest_coalesced_update() {
    let path = test_path("flush-barriers").join("sessions.json");
    let mut store = AgentSessionStore::new(&path);
    let (id, request) = store.create_running("hello", None, 1).unwrap();
    for _ in 0..100 {
        store.mark_unread(&id, true).unwrap();
        store.mark_unread(&id, false).unwrap();
    }
    store.complete_request(&id, &request, "done", 2).unwrap();
    let waiters: Vec<_> = (0..4)
        .map(|_| {
            let handle = store.flush_handle();
            std::thread::spawn(move || handle.flush())
        })
        .collect();
    for waiter in waiters {
        waiter.join().unwrap().unwrap();
    }
    let loaded = AgentSessionStore::load_at(&path, 3).unwrap();
    assert_eq!(loaded.get(&id).unwrap().final_answer(), Some("done"));
    assert_eq!(loaded.sessions().len(), 1);
    let handle = store.flush_handle();
    drop(store);
    assert!(handle.flush().is_err());
    drop(loaded);
    clean(&path);
}

#[test]
fn flush_reports_disk_write_failure() {
    let root = test_path("flush-failure");
    fs::create_dir_all(&root).unwrap();
    let obstruction = root.join("file");
    fs::write(&obstruction, "not a directory").unwrap();
    let mut store = AgentSessionStore::new(obstruction.join("sessions.json"));
    store.create_running("hello", None, 1).unwrap();
    assert!(store.flush().is_err());
    drop(store);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn legacy_migration_preserves_backup_and_only_rewrites_changed_record() {
    let path = test_path("record-migration").join("sessions.json");
    let mut seed = AgentSessionStore::new(&path);
    let (first, request) = seed.create_running("one", None, 1).unwrap();
    seed.complete_request(&first, &request, "first", 2).unwrap();
    let (second, request) = seed.create_running("two", None, 3).unwrap();
    seed.complete_request(&second, &request, "second", 4)
        .unwrap();
    seed.flush().unwrap();
    let sessions = seed.sessions().to_vec();
    drop(seed);
    fs::remove_dir_all(records_dir(&path)).unwrap();
    write_snapshot(&path, &sessions).unwrap();
    let legacy = fs::read(&path).unwrap();
    let mut store = AgentSessionStore::load_at(&path, 5).unwrap();
    assert!(!records_dir(&path).join("manifest").exists());
    store.mark_unread(&first, false).unwrap();
    store.flush().unwrap();
    assert_eq!(fs::read(&path).unwrap(), legacy);
    let untouched = records_dir(&path).join(format!("{second}.json"));
    #[cfg(unix)]
    let inode = {
        use std::os::unix::fs::MetadataExt;
        fs::metadata(&untouched).unwrap().ino()
    };
    store.mark_unread(&first, true).unwrap();
    store.flush().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        assert_eq!(fs::metadata(&untouched).unwrap().ino(), inode);
    }
    drop(store);
    let loaded = AgentSessionStore::load_at(&path, 6).unwrap();
    assert_eq!(loaded.sessions().len(), 2);
    assert!(loaded.get(&first).unwrap().unread);
    drop(loaded);
    fs::write(&untouched, "corrupt").unwrap();
    assert!(AgentSessionStore::load_at(&path, 7).is_err());
    clean(&path);
}

#[test]
fn failed_record_write_is_retried_by_flush() {
    let path = test_path("record-retry").join("sessions.json");
    let mut store = AgentSessionStore::new(&path);
    let (id, request) = store.create_running("one", None, 1).unwrap();
    store.complete_request(&id, &request, "answer", 2).unwrap();
    store.flush().unwrap();
    let record = records_dir(&path).join(format!("{id}.json"));
    fs::remove_file(&record).unwrap();
    fs::create_dir(&record).unwrap();
    store.mark_unread(&id, false).unwrap();
    assert!(store.flush().is_err());
    assert!(store.flush().is_err(), "failed update must remain dirty");
    fs::remove_dir(&record).unwrap();
    store.flush().unwrap();
    let persisted: AgentSession = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
    assert!(!persisted.unread);
    drop(store);
    clean(&path);
}

#[test]
fn empty_flush_does_not_create_a_migration_marker() {
    let path = test_path("empty-flush").join("sessions.json");
    let store = AgentSessionStore::new(&path);
    store.flush().unwrap();
    assert!(!records_dir(&path).exists());
}
