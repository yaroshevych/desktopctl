use super::*;
use std::{
    ffi::OsString,
    fs,
    time::{SystemTime, UNIX_EPOCH},
};

#[test]
fn parses_final_assistant_text_and_session_header() {
    let output = concat!(
        "{\"type\":\"session\",\"version\":3,\"id\":\"pi-123\",\"timestamp\":\"now\",\"cwd\":\"/project\"}\n",
        "{\"type\":\"message_end\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"thinking\",\"thinking\":\"hidden\"},{\"type\":\"text\",\"text\":\"Hello\"}],\"stopReason\":\"stop\"}}\n"
    );
    let result = parse_pi_output(output).expect("valid output");
    assert_eq!(result.session.id.as_deref(), Some("pi-123"));
    assert_eq!(result.session.cwd.as_deref(), Some(Path::new("/project")));
    assert_eq!(result.final_answer, "Hello");
}

#[test]
fn parser_uses_latest_message_end_and_ignores_tools() {
    let output = concat!(
        "{\"type\":\"session\",\"id\":\"s\"}\n",
        "{\"type\":\"tool_execution_end\",\"result\":{\"secret\":true}}\n",
        "{\"type\":\"message_end\",\"message\":{\"role\":\"assistant\",\"content\":\"first\",\"stopReason\":\"stop\"}}\n",
        "{\"type\":\"message_end\",\"message\":{\"role\":\"assistant\",\"content\":\"last\",\"stopReason\":\"stop\"}}\n"
    );
    assert_eq!(parse_pi_output(output).unwrap().final_answer, "last");
}

#[test]
fn partial_pi_output_preserves_session_identity() {
    let output = concat!(
        "{\"type\":\"session\",\"id\":\"pi-cancelled\",\"cwd\":\"/project\"}\n",
        "{\"type\":\"message_start\"}\n",
        "{\"type\":\"incomplete\"",
    );
    let session = parse_pi_session_identity(output).expect("session identity");
    assert_eq!(session.id.as_deref(), Some("pi-cancelled"));
    assert_eq!(session.cwd.as_deref(), Some(Path::new("/project")));
}

#[test]
fn timing_event_extractors_ignore_payloads_and_detect_phases() {
    let delta: Value = serde_json::json!({
        "type": "message_update",
        "assistantMessageEvent": {"type": "text_delta", "delta": "hello"},
        "prompt": "must not be logged"
    });
    let complete: Value = serde_json::json!({
        "type": "message_end",
        "message": {"role": "assistant", "content": "done", "stopReason": "stop"}
    });
    let tool: Value = serde_json::json!({
        "type": "tool_execution_end",
        "result": {"secret": "must not be logged"}
    });
    let tool_message_end: Value = serde_json::json!({
        "type": "message_end",
        "message": {"role": "assistant", "stopReason": "toolUse", "content": []}
    });
    assert!(is_assistant_text_delta(&delta));
    assert!(is_assistant_completion(&complete));
    assert!(!is_assistant_text_delta(&tool));
    assert!(!is_assistant_completion(&tool));
    assert!(!is_assistant_completion(&tool_message_end));
}

#[test]
fn malformed_json_is_rejected() {
    let error = parse_pi_output("{\"type\":\"session\"}\nnot-json\n").unwrap_err();
    assert!(matches!(error, AgentRunnerError::Parse(_)));
}

#[test]
fn parses_codex_jsonl_agent_message() {
    let output = concat!(
        "{\"type\":\"thread.started\",\"thread_id\":\"codex-123\"}\n",
        "{\"type\":\"item.completed\",\"item\":{\"type\":\"agent_message\",\"text\":\"Hello\"}}\n",
        "{\"type\":\"turn.completed\"}\n",
    );
    let result = parse_codex_output(output).expect("valid Codex output");
    assert_eq!(result.session.id.as_deref(), Some("codex-123"));
    assert_eq!(result.final_answer, "Hello");
}

#[test]
fn parses_codex_native_transcript_messages() {
    let output = concat!(
        "{\"type\":\"event_msg\",\"payload\":{\"type\":\"item_completed\",\"item\":{\"type\":\"UserMessage\",\"content\":[{\"type\":\"text\",\"text\":\"question\"}]},\"completed_at_ms\":1000}}\n",
        "{\"type\":\"event_msg\",\"payload\":{\"type\":\"item_completed\",\"item\":{\"type\":\"AgentMessage\",\"phase\":\"commentary\",\"content\":[{\"type\":\"Text\",\"text\":\"hidden\"}]},\"completed_at_ms\":2001}}\n",
        "{\"type\":\"event_msg\",\"payload\":{\"type\":\"item_completed\",\"item\":{\"type\":\"AgentMessage\",\"phase\":\"final_answer\",\"content\":[{\"type\":\"Text\",\"text\":\"answer\"}]},\"completed_at_ms\":3000}}\n",
    );
    let messages = parse_codex_transcript(output).expect("valid Codex transcript");
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0].text, "question");
    assert!(messages[0].user);
    assert_eq!(messages[0].timestamp_ms, 1000);
    assert_eq!(messages[1].text, "answer");
    assert!(!messages[1].user);
}

#[test]
fn codex_args_allow_non_git_session_workspaces() {
    let args = CodexRunner::args_for(&AgentRequest::new("hello"));
    assert!(args.iter().any(|arg| arg == "--skip-git-repo-check"));
}

#[test]
fn codex_args_use_read_only_sandbox_when_requested() {
    let mut request = AgentRequest::new("review");
    request.read_only = true;
    let args = CodexRunner::args_for(&request);
    assert!(
        args.windows(2)
            .any(|pair| { pair == [OsString::from("--sandbox"), OsString::from("read-only")] })
    );
}

#[test]
fn pi_args_limit_tools_in_read_only_mode() {
    let mut request = AgentRequest::new("review");
    request.read_only = true;
    let args = PiRunner::args_for(&request);
    assert!(args.windows(2).any(|pair| {
        pair == [
            OsString::from("--tools"),
            OsString::from("read,grep,find,ls"),
        ]
    }));
    assert!(
        !PiRunner::args_for(&AgentRequest::new("review"))
            .iter()
            .any(|arg| arg == "--tools")
    );
}

#[test]
fn agent_prompts_require_workspace_instruction_and_skill_bootstrap() {
    let request = AgentRequest::new("add this to obsidian");
    let pi_args = PiRunner::args_for(&request);
    let pi_prompt = pi_args
        .iter()
        .find(|arg| arg.to_string_lossy().contains("Read `./AGENTS.md`"))
        .expect("Pi workspace bootstrap prompt")
        .to_string_lossy();
    assert!(pi_prompt.contains("Read `./AGENTS.md`"));
    assert!(pi_prompt.contains("read its matching `SKILL.md`"));
    assert!(pi_prompt.contains("check whether it documents the exact requested operation"));
    assert!(pi_prompt.contains("Use these workspace-relative paths"));
    assert!(pi_prompt.contains("before any other tool call"));
    assert!(pi_prompt.contains("explore only for a missing capability"));
    let pi_user_prompt = pi_args.last().expect("Pi user prompt").to_string_lossy();
    assert!(!pi_user_prompt.contains("Read `./AGENTS.md`"));
    assert!(pi_user_prompt.ends_with("add this to obsidian"));

    let goose_args = GooseRunner::args_for(&request, "session");
    let goose_prompt = goose_args
        .last()
        .expect("Goose prompt argument")
        .to_string_lossy();
    assert!(goose_prompt.contains("Read `./AGENTS.md`"));

    let opencode_args = OpenCodeRunner::args_for(&request);
    let opencode_prompt = opencode_args
        .last()
        .expect("OpenCode prompt argument")
        .to_string_lossy();
    assert!(opencode_prompt.contains("read its matching `SKILL.md`"));

    let hermes_args = HermesRunner::args_for(&request);
    let hermes_prompt = hermes_args
        .last()
        .expect("Hermes prompt argument")
        .to_string_lossy();
    assert!(!hermes_prompt.contains("Read `./AGENTS.md`"));
    let hermes_system = hermes_system_prompt(&request);
    assert!(hermes_system.contains("before exploring that application's UI"));
    assert!(hermes_system.contains("check whether it documents the exact requested operation"));
    assert!(hermes_system.contains("explore only for a missing capability"));
    assert!(hermes_system.contains("Do not repeat discovery already captured in the skill"));
}

#[test]
fn workspace_bootstrap_lists_workspace_skills_without_absolute_paths() {
    let workspace = env::temp_dir().join(format!(
        "desktopctl-agent-prompt-skills-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(workspace.join("skills/obsidian")).expect("create Obsidian skill dir");
    fs::create_dir_all(workspace.join("skills/things")).expect("create Things skill dir");
    fs::write(workspace.join("skills/obsidian/SKILL.md"), "obsidian").expect("write skill");
    fs::write(workspace.join("skills/things/SKILL.md"), "things").expect("write skill");

    let prompt = workspace_bootstrap_instruction(Some(&workspace));
    assert!(prompt.contains("- ./skills/obsidian/SKILL.md"));
    assert!(prompt.contains("- ./skills/things/SKILL.md"));
    assert!(prompt.contains("Reuse documented procedures and selectors"));
    assert!(prompt.contains("explore only for a missing capability"));
    assert!(prompt.contains("invoke that procedure directly"));
    assert!(prompt.contains("do not run `--help`, tokenize the UI"));
    assert!(!prompt.contains(workspace.to_string_lossy().as_ref()));

    let _ = fs::remove_dir_all(workspace);
}

#[test]
fn hermes_review_history_keeps_tool_calls_and_results() {
    let output = r#"{"id":"s","messages":[{"role":"system","content":"ignore me"},{"role":"user","content":"Add a reminder"},{"role":"assistant","content":"","tool_calls":[{"function":{"name":"terminal","arguments":"{\"command\":\"desktopctl app open Reminders\"}"}}]},{"role":"tool","tool_name":"terminal","content":"Opened Reminders window"},{"role":"assistant","content":[{"type":"text","text":"Reminder created and verified"}]}]}"#;
    let entries = parse_hermes_review_history(output).expect("valid Hermes export");
    assert_eq!(entries.len(), 4);
    assert_eq!(entries[0].role, "User");
    assert_eq!(entries[1].role, "Tool call");
    assert!(entries[1].text.contains("desktopctl app open Reminders"));
    assert_eq!(entries[2].role, "Tool result");
    assert!(entries[2].text.contains("Opened Reminders window"));
    assert_eq!(entries[3].role, "Hermes");
    assert!(entries[3].text.contains("Reminder created and verified"));
    assert!(
        entries
            .iter()
            .all(|entry| !entry.text.contains("ignore me"))
    );
}

#[test]
fn hermes_review_session_snapshots_format_like_live_history() {
    let snapshots = [
        (
            include_str!("../../testdata/hermes-review/notes-add.jsonl"),
            include_str!("../../testdata/hermes-review/notes-add.transcript"),
        ),
        (
            include_str!("../../testdata/hermes-review/reminders-add.jsonl"),
            include_str!("../../testdata/hermes-review/reminders-add.transcript"),
        ),
    ];
    for (export, expected_transcript) in snapshots {
        let entries = parse_hermes_review_history(export).expect("valid session snapshot");
        let transcript = format_hermes_review_history(&entries);
        assert_eq!(transcript, expected_transcript.trim_end());
        let prompt = hermes_skill_review_prompt(&transcript);
        assert!(prompt.contains(expected_transcript.trim_end()));
        assert!(prompt.contains("UI operations that the preceding agent successfully completed"));
        assert!(prompt.contains("generalize user-specific values into argparse inputs"));
    }
}

#[test]
fn hermes_skill_review_prompt_compares_skills_and_excludes_task_content() {
    let prompt = hermes_skill_review_prompt("Tool call: terminal(desktopctl app open Reminders)");
    assert!(prompt.contains("completed conversation and its DesktopCtl tool calls/results"));
    assert!(prompt.contains(
        "Before writing, inspect the closest existing application skill and its scripts"
    ));
    assert!(prompt.contains("Preserve supported operations when extending a skill"));
    assert!(prompt.contains("./procedure_sdk/desktopctl.py"));
    assert!(prompt.contains("meaningful checkpoints only"));
    assert!(prompt.contains("Never repeat a mutating UI operation"));
    assert!(prompt.contains("shortest successful procedure"));
    assert!(prompt.contains("Do not save task-specific contents"));
    assert!(prompt.contains("or update profile memory"));
    assert!(prompt.contains("<session-history>"));
}

#[test]
fn parses_goose_json_messages_and_ignores_thinking() {
    let output = r#"{"messages":[{"role":"assistant","content":[{"type":"thinking","thinking":"hidden"},{"type":"text","text":"Hello"}]}],"metadata":{"status":"completed"}}"#;
    let result = parse_goose_output(output).expect("valid Goose output");
    assert_eq!(result.final_answer, "Hello");
}

#[test]
fn parses_goose_export_and_ignores_hidden_turn_context() {
    let output = r#"{"conversation":[{"role":"user","created":1,"metadata":{"userVisible":true},"content":[{"type":"text","text":"question"}]},{"role":"user","created":1,"metadata":{"userVisible":false},"content":[{"type":"text","text":"hidden"}]},{"role":"assistant","created":2,"metadata":{"userVisible":true},"content":[{"type":"thinking","thinking":"hidden"},{"type":"text","text":"answer"}]}]}"#;
    let messages = parse_goose_transcript(output).expect("valid Goose transcript");
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0].text, "question");
    assert_eq!(messages[0].timestamp_ms, 1000);
    assert_eq!(messages[1].text, "answer");
    assert!(!messages[1].user);
}

#[test]
fn goose_args_resume_named_session_with_requested_model() {
    let mut request = AgentRequest::new("follow up");
    request.session = Some(AgentSessionRef::id("desktopctl-session"));
    let args = GooseRunner::args_for(&request, "desktopctl-session");
    assert!(args.windows(2).any(|pair| {
        pair == [
            OsString::from("--model"),
            OsString::from(GooseRunner::MODEL),
        ]
    }));
    assert!(args.windows(2).any(|pair| {
        pair == [
            OsString::from("--name"),
            OsString::from("desktopctl-session"),
        ]
    }));
    assert!(args.iter().any(|arg| arg == "--resume"));
    assert!(args.iter().any(|arg| arg == "--quiet"));
}

#[test]
fn goose_args_include_read_only_system_instruction() {
    let mut request = AgentRequest::new("review");
    request.read_only = true;
    let args = GooseRunner::args_for(&request, "desktopctl-session");
    assert!(args.windows(2).any(|pair| {
        pair[0] == OsString::from("--system")
            && pair[1]
                .to_string_lossy()
                .contains("Read-only mode is enabled")
    }));
}

#[test]
fn parses_opencode_json_events() {
    let output = concat!(
        "{\"type\":\"step_start\",\"sessionID\":\"opencode-123\"}\n",
        "{\"type\":\"text\",\"sessionID\":\"opencode-123\",\"part\":{\"text\":\"Hello\"}}\n",
        "{\"type\":\"step_finish\",\"sessionID\":\"opencode-123\"}\n",
    );
    let result = parse_opencode_output(output).expect("valid OpenCode output");
    assert_eq!(result.session.id.as_deref(), Some("opencode-123"));
    assert_eq!(result.final_answer, "Hello");
}

#[test]
fn parses_opencode_export_text_parts() {
    let output = r#"{"messages":[{"info":{"role":"user","time":{"created":1000}},"parts":[{"type":"text","text":"question"}]},{"info":{"role":"assistant","time":{"created":2000}},"parts":[{"type":"reasoning","text":"hidden"},{"type":"text","text":"answer"}]}]}"#;
    let messages = parse_opencode_transcript(output).expect("valid OpenCode transcript");
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0].text, "question");
    assert_eq!(messages[1].text, "answer");
    assert_eq!(messages[1].timestamp_ms, 2000);
}

#[test]
fn opencode_args_resume_with_openrouter_model() {
    let mut request = AgentRequest::new("follow up");
    request.session = Some(AgentSessionRef::id("opencode-session"));
    let args = OpenCodeRunner::args_for(&request);
    assert!(args.windows(2).any(|pair| {
        pair == [
            OsString::from("--model"),
            OsString::from(OpenCodeRunner::MODEL),
        ]
    }));
    assert!(args.windows(2).any(|pair| {
        pair == [
            OsString::from("--session"),
            OsString::from("opencode-session"),
        ]
    }));
    assert!(args.iter().any(|arg| arg == "--auto"));
}

#[test]
fn opencode_args_do_not_auto_approve_read_only_requests() {
    let mut request = AgentRequest::new("review");
    request.read_only = true;
    let args = OpenCodeRunner::args_for(&request);
    assert!(!args.iter().any(|arg| arg == "--auto"));
    assert!(
        args.last()
            .is_some_and(|arg| arg.to_string_lossy().contains("Read-only mode is enabled"))
    );
}

#[test]
fn failed_assistant_message_is_rejected() {
    let output = r#"{"type":"message_end","message":{"role":"assistant","content":[],"stopReason":"aborted"}}"#;
    assert!(parse_pi_output(output).is_err());
}

#[test]
fn agent_end_completion_validation_rejects_non_final_answers() {
    let cases = [
        (
            "valid",
            r#"{"type":"agent_end","messages":[{"role":"assistant","content":"final","stopReason":"stop"}]}"#,
            true,
        ),
        (
            "error",
            r#"{"type":"agent_end","messages":[{"role":"assistant","content":"x","stopReason":"error"}]}"#,
            false,
        ),
        (
            "aborted",
            r#"{"type":"agent_end","messages":[{"role":"assistant","content":"x","stopReason":"aborted"}]}"#,
            false,
        ),
        (
            "tool use",
            r#"{"type":"agent_end","messages":[{"role":"assistant","content":"x","stopReason":"toolUse"}]}"#,
            false,
        ),
        (
            "empty",
            r#"{"type":"agent_end","messages":[{"role":"assistant","content":"","stopReason":"stop"}]}"#,
            false,
        ),
        ("malformed", "{not-json}", false),
    ];
    for (name, event, valid) in cases {
        assert_eq!(
            is_valid_agent_end_completion(event.as_bytes()).is_ok(),
            valid,
            "{name}"
        );
    }
}

#[test]
fn agent_end_text_overrides_earlier_message_end() {
    let output = concat!(
        r#"{"type":"message_end","message":{"role":"assistant","content":"stale","stopReason":"stop"}}"#,
        "\n",
        r#"{"type":"agent_end","messages":[{"role":"assistant","content":"final","stopReason":"stop"}]}"#,
    );
    assert_eq!(
        is_valid_agent_end_completion(output.as_bytes())
            .unwrap()
            .final_answer,
        "final"
    );
}

#[test]
fn args_use_direct_session_arguments_and_target_instruction() {
    let mut request = AgentRequest::new("- summarize this");
    request.session = Some(AgentSessionRef::id("native-id"));
    request.target_window = Some(TargetWindow {
        id: "mail_abc123".into(),
        app: Some("Mail".into()),
        title: Some("Inbox".into()),
    });
    let args = PiRunner::args_for(&request);
    assert_eq!(args[0], OsString::from("--mode"));
    assert!(
        args.windows(2)
            .any(|pair| pair == [OsString::from("--session-id"), OsString::from("native-id")])
    );
    assert!(args.iter().any(|arg| arg == &OsString::from("--")));
    assert!(
        args.last()
            .is_some_and(|arg| arg.to_string_lossy().ends_with("- summarize this"))
    );
    let context_index = args
        .windows(2)
        .position(|pair| {
            pair[0] == "--append-system-prompt"
                && pair[1]
                    .to_string_lossy()
                    .contains("screen tokenize --active-window mail_abc123")
        })
        .expect("system prompt flag");
    assert!(
        args[context_index + 1]
            .to_string_lossy()
            .contains("screen tokenize --active-window mail_abc123")
    );
    assert!(
        args[context_index + 1]
            .to_string_lossy()
            .contains("never before the subcommand")
    );
}

#[test]
fn args_include_window_context_when_present() {
    let mut request = AgentRequest::new("summarize");
    request.target_window = Some(TargetWindow {
        id: "mail_cef8c8".into(),
        app: Some("Mail".into()),
        title: Some("Inbox".into()),
    });
    request.window_context = Some("Initial environment context ( JSON ): {\"os\":{}}".into());
    let args = PiRunner::args_for(&request);
    let prompt_flags = args
        .iter()
        .filter(|arg| *arg == "--append-system-prompt")
        .count();
    assert_eq!(prompt_flags, 3);
    assert!(args.iter().any(|arg| {
        arg.to_string_lossy()
            .contains("Initial environment context")
    }));
    assert!(
        args.last()
            .is_some_and(|arg| arg.to_string_lossy().ends_with("summarize"))
    );
}

#[test]
fn args_omit_desktop_context_when_not_requested() {
    let request = AgentRequest::new("summarize");
    let args = PiRunner::args_for(&request);
    assert_eq!(
        args.iter()
            .filter(|arg| *arg == "--append-system-prompt")
            .count(),
        1
    );
    assert!(
        args.iter()
            .any(|arg| { arg.to_string_lossy().contains("Read `./AGENTS.md`") })
    );
    assert!(
        args.last()
            .is_some_and(|arg| arg.to_string_lossy().ends_with("summarize"))
    );
}

#[test]
fn desktop_agent_args_use_explicit_window_context_and_workspace() {
    let mut request = AgentRequest::new("find the setting");
    request.target_window = Some(TargetWindow {
        id: "settings_abc123".into(),
        app: Some("System Settings".into()),
        title: Some("General".into()),
    });
    request.context_path = Some(PathBuf::from("/tmp/workspace/snapshot.md"));
    request.workspace = Some(PathBuf::from("/tmp/workspace"));
    let args = DesktopAgentRunner::args_for(&request);
    assert_eq!(
        args,
        vec![
            OsString::from("run"),
            OsString::from("--active-window"),
            OsString::from("settings_abc123"),
            OsString::from("--context"),
            OsString::from("/tmp/workspace/snapshot.md"),
            OsString::from("--workspace"),
            OsString::from("/tmp/workspace"),
            OsString::from("--json"),
            OsString::from("find the setting"),
        ]
    );
}

#[test]
fn desktop_agent_parser_accepts_done_and_blocked_messages() {
    assert_eq!(
        parse_desktop_agent_output(r#"{"status":"done","message":"Clicked it"}"#)
            .unwrap()
            .final_answer,
        "Clicked it"
    );
    assert_eq!(
        parse_desktop_agent_output(r#"{"status":"blocked","message":"Need confirmation"}"#)
            .unwrap()
            .final_answer,
        "Need confirmation"
    );
    assert!(parse_desktop_agent_output(r#"{"status":"error","message":"boom"}"#).is_err());
}

#[test]
fn path_takes_precedence_over_session_id() {
    let mut request = AgentRequest::new("follow up");
    request.session = Some(AgentSessionRef {
        id: Some("id".into()),
        path: Some(PathBuf::from("/tmp/native.jsonl")),
        cwd: None,
    });
    let args = PiRunner::args_for(&request);
    assert!(args.iter().any(|arg| arg == &OsString::from("--session")));
    assert!(
        !args
            .iter()
            .any(|arg| arg == &OsString::from("--session-id"))
    );
}

#[test]
fn discovery_prefers_explicit_override() {
    let current = env::current_exe().expect("test executable");
    let result = resolve_pi_executable(
        Some(current.as_os_str()),
        Some(OsString::from("/definitely/missing").as_os_str()),
        None,
    )
    .expect("override should win");
    assert_eq!(result, current);
}

#[test]
fn discovery_reports_missing_override_usefully() {
    let error = resolve_pi_executable(
        Some(OsString::from("/definitely/missing/pi").as_os_str()),
        None,
        None,
    )
    .unwrap_err();
    assert!(error.to_string().contains("DESKTOPCTL_PI_PATH"));
}

#[test]
fn configured_runner_rejects_non_executable_path() {
    let path = env::temp_dir().join(format!(
        "desktopctl-pi-runner-test-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::write(&path, b"not executable").expect("write test file");
    let error = PiRunner::with_executable(&path).executable().unwrap_err();
    let _ = fs::remove_file(path);
    assert!(matches!(error, AgentRunnerError::MissingExecutable { .. }));
}

#[test]
fn configured_runner_applies_current_dir_to_command() {
    let directory = env::temp_dir().join(format!(
        "desktopctl-pi-runner-cwd-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&directory).expect("create cwd");

    let runner = PiRunner::with_executable(env::current_exe().expect("test executable"))
        .with_current_dir(&directory);
    let command = runner
        .command_for(&AgentRequest::new("summarize"))
        .expect("build command");
    assert_eq!(command.get_current_dir(), Some(directory.as_path()));

    let _ = fs::remove_dir(directory);
}

#[test]
fn native_transcript_follows_active_branch_and_hides_internal_content() {
    let path = env::temp_dir().join(format!(
        "desktopctl-pi-session-test-{}.jsonl",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let jsonl = concat!(
        "{\"type\":\"session\",\"version\":3,\"id\":\"pi-native\",\"cwd\":\"/tmp\"}\n",
        "{\"type\":\"model_change\",\"id\":\"model\",\"parentId\":null}\n",
        "{\"type\":\"message\",\"id\":\"user\",\"parentId\":\"model\",\"message\":{\"role\":\"user\",\"content\":\"question\\n\\n[DesktopCtl target-window context]\\nlegacy details\",\"timestamp\":10}}\n",
        "{\"type\":\"message\",\"id\":\"tool-use\",\"parentId\":\"user\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"thinking\",\"thinking\":\"hidden\"},{\"type\":\"toolCall\",\"name\":\"bash\"}],\"stopReason\":\"toolUse\",\"timestamp\":11}}\n",
        "{\"type\":\"message\",\"id\":\"tool-result\",\"parentId\":\"tool-use\",\"message\":{\"role\":\"toolResult\",\"content\":\"hidden\",\"timestamp\":12}}\n",
        "{\"type\":\"message\",\"id\":\"answer\",\"parentId\":\"tool-result\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"final answer\"}],\"stopReason\":\"stop\",\"timestamp\":13}}\n"
    );
    fs::write(&path, jsonl).expect("write native session");

    let (_, messages) = load_native_transcript(&AgentSessionRef::path(&path)).unwrap();
    let _ = fs::remove_file(path);
    assert_eq!(
        messages,
        vec![
            NativeTranscriptMessage {
                user: true,
                text: "question".into(),
                timestamp_ms: 10,
            },
            NativeTranscriptMessage {
                user: false,
                text: "final answer".into(),
                timestamp_ms: 13,
            },
        ]
    );
}

#[test]
fn native_transcript_rejects_parent_cycles() {
    let path = env::temp_dir().join(format!(
        "desktopctl-pi-session-cycle-test-{}.jsonl",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::write(
        &path,
        concat!(
            "{\"type\":\"session\",\"id\":\"pi-cycle\"}\n",
            "{\"type\":\"message\",\"id\":\"a\",\"parentId\":\"b\",\"message\":{\"role\":\"user\",\"content\":\"a\"}}\n",
            "{\"type\":\"message\",\"id\":\"b\",\"parentId\":\"a\",\"message\":{\"role\":\"assistant\",\"content\":\"b\",\"stopReason\":\"stop\"}}\n"
        ),
    )
    .expect("write native session");

    let error = load_native_transcript(&AgentSessionRef::path(&path)).unwrap_err();
    let _ = fs::remove_file(path);
    assert!(error.to_string().contains("parent cycle"));
}

#[test]
fn native_transcript_cache_invalidates_when_file_changes() {
    let path = env::temp_dir().join(format!(
        "desktopctl-pi-session-cache-test-{}.jsonl",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let header = "{\"type\":\"session\",\"id\":\"pi-cache\"}\n";
    fs::write(
        &path,
        format!(
            "{header}{{\"type\":\"message\",\"id\":\"u\",\"message\":{{\"role\":\"user\",\"content\":\"first\"}}}}\n"
        ),
    )
    .expect("write native session");
    let (_, first) = load_native_transcript(&AgentSessionRef::path(&path)).unwrap();
    assert_eq!(first[0].text, "first");

    fs::write(
        &path,
        format!(
            "{header}{{\"type\":\"message\",\"id\":\"u\",\"message\":{{\"role\":\"user\",\"content\":\"changed content\"}}}}\n"
        ),
    )
    .expect("rewrite native session");
    let (_, second) = load_native_transcript(&AgentSessionRef::path(&path)).unwrap();
    let _ = fs::remove_file(path);
    assert_eq!(second[0].text, "changed content");
}

#[test]
fn native_transcript_append_updates_active_branch_incrementally() {
    let path = env::temp_dir().join(format!(
        "desktopctl-pi-session-append-test-{}.jsonl",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::write(
        &path,
        concat!(
            "{\"type\":\"session\",\"id\":\"pi-append\"}\n",
            "{\"type\":\"message\",\"id\":\"u1\",\"message\":{\"role\":\"user\",\"content\":\"first\"}}\n",
            "{\"type\":\"message\",\"id\":\"a1\",\"parentId\":\"u1\",\"message\":{\"role\":\"assistant\",\"content\":\"old\",\"stopReason\":\"stop\"}}\n"
        ),
    )
    .unwrap();
    let _ = load_native_transcript(&AgentSessionRef::path(&path)).unwrap();
    use std::io::Write;
    let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
    writeln!(
        file,
        "{{\"type\":\"message\",\"id\":\"a2\",\"parentId\":\"u1\",\"message\":{{\"role\":\"assistant\",\"content\":\"new branch\",\"stopReason\":\"stop\"}}}}"
    )
    .unwrap();
    let barrier = Arc::new(std::sync::Barrier::new(4));
    let readers: Vec<_> = (0..4)
        .map(|_| {
            let path = path.clone();
            let barrier = barrier.clone();
            thread::spawn(move || {
                barrier.wait();
                let (_, messages) = load_native_transcript(&AgentSessionRef::path(&path)).unwrap();
                assert_eq!(messages.len(), 2);
                assert_eq!(messages[0].text, "first");
                assert_eq!(messages[1].text, "new branch");
            })
        })
        .collect();
    for reader in readers {
        reader.join().unwrap();
    }
    let (_, messages) = load_native_transcript(&AgentSessionRef::path(&path)).unwrap();
    let _ = fs::remove_file(path);
    assert_eq!(
        messages
            .iter()
            .map(|message| message.text.as_str())
            .collect::<Vec<_>>(),
        ["first", "new branch"]
    );
}

#[test]
fn native_transcript_waits_for_partial_tail_then_parses_completion() {
    let path = env::temp_dir().join(format!(
        "desktopctl-pi-session-partial-test-{}.jsonl",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::write(&path, "{\"type\":\"session\",\"id\":\"pi-partial\"}\n{\"type\":\"message\",\"id\":\"u\",\"message\":{\"role\":\"user\",\"content\":\"").unwrap();
    let (_, before) = load_native_transcript(&AgentSessionRef::path(&path)).unwrap();
    assert!(before.is_empty());
    use std::io::Write;
    let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
    file.write_all(b"partial\"}}\n").unwrap();
    let (_, after) = load_native_transcript(&AgentSessionRef::path(&path)).unwrap();
    let _ = fs::remove_file(path);
    assert_eq!(after[0].text, "partial");
}

#[test]
fn native_transcript_rebuilds_after_truncation() {
    let path = env::temp_dir().join(format!(
        "desktopctl-pi-session-truncate-test-{}.jsonl",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::write(&path, "{\"type\":\"session\",\"id\":\"pi-truncate\"}\n{\"type\":\"message\",\"id\":\"u\",\"message\":{\"role\":\"user\",\"content\":\"before\"}}\n").unwrap();
    let _ = load_native_transcript(&AgentSessionRef::path(&path)).unwrap();
    fs::write(&path, "{\"type\":\"session\",\"id\":\"pi-truncate\"}\n{\"type\":\"message\",\"id\":\"u\",\"message\":{\"role\":\"user\",\"content\":\"after\"}}\n").unwrap();
    let (_, messages) = load_native_transcript(&AgentSessionRef::path(&path)).unwrap();
    let _ = fs::remove_file(path);
    assert_eq!(messages[0].text, "after");
}

#[cfg(unix)]
#[test]
fn native_transcript_rebuilds_after_atomic_replacement() {
    let path = env::temp_dir().join(format!(
        "desktopctl-pi-session-replace-test-{}.jsonl",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let replacement = path.with_extension("replacement.jsonl");
    fs::write(
        &path,
        "{\"type\":\"session\",\"id\":\"pi-replace\"}\n{\"type\":\"message\",\"id\":\"u\",\"message\":{\"role\":\"user\",\"content\":\"before\"}}\n",
    )
    .unwrap();
    let _ = load_native_transcript(&AgentSessionRef::path(&path)).unwrap();
    fs::write(
        &replacement,
        "{\"type\":\"session\",\"id\":\"pi-replace\"}\n{\"type\":\"message\",\"id\":\"u\",\"message\":{\"role\":\"user\",\"content\":\"after replacement\"}}\n",
    )
    .unwrap();
    fs::rename(&replacement, &path).unwrap();
    let (_, messages) = load_native_transcript(&AgentSessionRef::path(&path)).unwrap();
    let _ = fs::remove_file(path);
    assert_eq!(messages[0].text, "after replacement");
}

#[cfg(unix)]
#[test]
fn pipe_reader_accepts_exact_limit_and_rejects_over_limit() {
    for (payload, expected_error) in [("abc", false), ("abcd", true)] {
        let mut child = Command::new("sh")
            .args(["-c", &format!("printf {payload}")])
            .stdout(Stdio::piped())
            .spawn()
            .expect("spawn shell");
        let stdout = child.stdout.take().expect("stdout pipe");
        let (receiver, reader) = spawn_pipe_reader(
            stdout,
            3,
            "stdout",
            Arc::new(AtomicBool::new(false)),
            None,
            None,
        );
        child.wait().expect("wait shell");
        let result = collect_pipe(receiver, reader);
        assert_eq!(result.is_err(), expected_error, "payload={payload}");
        if !expected_error {
            assert_eq!(result.unwrap(), payload);
        }
    }
}

#[cfg(unix)]
#[test]
fn cancellation_kills_process_group_with_descendant() {
    let mut command = Command::new("sh");
    command.args([
        "-c",
        "printf '%s\\n' '{\"type\":\"session\",\"id\":\"pi-cancelled\",\"cwd\":\"/project\"}'; sleep 30 & wait",
    ]);
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    configure_process_group(&mut command);
    let child = command.spawn().expect("spawn shell");
    let mut process = AgentProcess::new(child, None);
    let cancellation = Arc::new(AtomicBool::new(false));
    let cancellation_trigger = Arc::clone(&cancellation);
    let trigger = thread::spawn(move || {
        thread::sleep(Duration::from_millis(100));
        cancellation_trigger.store(true, Ordering::Release);
    });
    let session = Arc::new(Mutex::new(None));
    let observed_session = Arc::clone(&session);
    let started = std::time::Instant::now();
    let error = process
        .wait_with_cancellation_and_session(
            &cancellation,
            move |session| *observed_session.lock().unwrap() = Some(session),
            |_| {},
        )
        .expect_err("cancelled process");
    trigger.join().expect("cancellation trigger");
    assert!(matches!(error, AgentRunnerError::Cancelled));
    assert_eq!(
        session
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|session| session.id.as_deref()),
        Some("pi-cancelled")
    );
    assert!(started.elapsed() < PIPE_DRAIN_TIMEOUT + Duration::from_secs(1));
}

#[cfg(unix)]
#[test]
fn oversized_completion_prefix_never_publishes() {
    let mut child = Command::new("sh")
        .args(["-c", r#"printf '%s\n' '{"type":"agent_end","messages":[{"role":"assistant","content":"done","stopReason":"stop"}]}'"#])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let (completion_tx, completion_rx) = mpsc::sync_channel(1);
    let (receiver, reader) = spawn_pipe_reader(
        child.stdout.take().unwrap(),
        16,
        "stdout",
        Arc::new(AtomicBool::new(false)),
        None,
        Some(completion_tx),
    );
    child.wait().unwrap();
    assert!(collect_pipe(receiver, reader).is_err());
    assert!(completion_rx.try_recv().is_err());
}

#[cfg(unix)]
#[test]
fn completion_callback_arrives_before_delayed_process_exit_without_trace() {
    let mut command = Command::new("sh");
    command.args(["-c", "printf '%s\\n' '{\"type\":\"session\",\"id\":\"early\"}' '{\"type\":\"agent_end\",\"messages\":[{\"role\":\"assistant\",\"content\":\"done\",\"stopReason\":\"stop\"}]}' '{\"type\":\"agent_end\",\"messages\":[{\"role\":\"assistant\",\"content\":\"done\",\"stopReason\":\"stop\"}]}' ; sleep 2"]);
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    configure_process_group(&mut command);
    let child = command.spawn().expect("spawn shell");
    let mut process = AgentProcess::new(child, None);
    let callback = Arc::new(Mutex::new(Vec::new()));
    let observed = Arc::clone(&callback);
    let callback_at = Arc::new(Mutex::new(None));
    let observed_at = Arc::clone(&callback_at);
    let started = Instant::now();
    let result = process
        .wait_with_cancellation_and_completion(&AtomicBool::new(false), move |result| {
            observed.lock().unwrap().push(result);
            *observed_at.lock().unwrap() = Some(started.elapsed());
        })
        .expect("agent result");
    assert_eq!(result.final_answer, "done");
    assert_eq!(callback.lock().unwrap().len(), 1);
    assert!(callback_at.lock().unwrap().unwrap() < Duration::from_secs(1));
    assert!(started.elapsed() >= Duration::from_secs(2));
}

#[cfg(unix)]
#[test]
fn completion_callback_precedes_late_nonzero_exit() {
    let mut command = Command::new("sh");
    command.args(["-c", "printf '%s\\n' '{\"type\":\"agent_end\",\"messages\":[{\"role\":\"assistant\",\"content\":\"done\",\"stopReason\":\"stop\"}]}' ; sleep 1; exit 7"]);
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    configure_process_group(&mut command);
    let child = command.spawn().unwrap();
    let mut process = AgentProcess::new(child, None);
    let count = Arc::new(Mutex::new(0));
    let observed = Arc::clone(&count);
    let error = process
        .wait_with_cancellation_and_completion(&AtomicBool::new(false), move |_| {
            *observed.lock().unwrap() += 1;
        })
        .unwrap_err();
    assert!(matches!(error, AgentRunnerError::Process(_)));
    assert_eq!(*count.lock().unwrap(), 1);
}

#[cfg(unix)]
#[test]
fn completion_callback_can_cancel_running_process() {
    let mut command = Command::new("sh");
    command.args(["-c", "printf '%s\\n' '{\"type\":\"agent_end\",\"messages\":[{\"role\":\"assistant\",\"content\":\"done\",\"stopReason\":\"stop\"}]}' ; sleep 30"]);
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    configure_process_group(&mut command);
    let child = command.spawn().unwrap();
    let mut process = AgentProcess::new(child, None);
    let cancellation = Arc::new(AtomicBool::new(false));
    let observed_cancel = Arc::clone(&cancellation);
    let count = Arc::new(Mutex::new(0));
    let observed_count = Arc::clone(&count);
    let error = process
        .wait_with_cancellation_and_completion(&cancellation, move |_| {
            *observed_count.lock().unwrap() += 1;
            observed_cancel.store(true, Ordering::Release);
        })
        .unwrap_err();
    assert!(matches!(error, AgentRunnerError::Cancelled));
    assert_eq!(*count.lock().unwrap(), 1);
}

#[cfg(unix)]
#[test]
fn pre_cancelled_process_never_calls_completion() {
    let mut command = Command::new("sh");
    command.args(["-c", "sleep 30"]);
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    configure_process_group(&mut command);
    let child = command.spawn().unwrap();
    let mut process = AgentProcess::new(child, None);
    let count = Arc::new(Mutex::new(0));
    let observed = Arc::clone(&count);
    let cancellation = AtomicBool::new(true);
    assert!(matches!(
        process.wait_with_cancellation_and_completion(&cancellation, move |_| {
            *observed.lock().unwrap() += 1;
        }),
        Err(AgentRunnerError::Cancelled)
    ));
    assert_eq!(*count.lock().unwrap(), 0);
}
