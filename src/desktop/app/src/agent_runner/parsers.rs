use super::*;

/// Parse Desktop Agent's single final JSON response. `blocked` is deliberately
/// returned as a successful launcher result so its deterministic message is
/// rendered like any other completed response; `error` follows normal runner
/// failure handling.
pub fn parse_desktop_agent_output(output: &str) -> Result<AgentResult, AgentRunnerError> {
    let value: Value = serde_json::from_str(output.trim()).map_err(|source| {
        AgentRunnerError::Parse(format!("invalid Desktop Agent JSON: {source}"))
    })?;
    let status = value
        .get("status")
        .and_then(Value::as_str)
        .ok_or_else(|| AgentRunnerError::Parse("Desktop Agent response has no status".into()))?;
    let message = value
        .get("message")
        .and_then(Value::as_str)
        .filter(|message| !message.trim().is_empty())
        .ok_or_else(|| AgentRunnerError::Parse("Desktop Agent response has no message".into()))?;
    match status {
        "done" | "blocked" => Ok(AgentResult {
            session: AgentSessionRef {
                id: None,
                path: None,
                cwd: None,
            },
            final_answer: message.to_owned(),
        }),
        "error" => Err(AgentRunnerError::Process(message.to_owned())),
        other => Err(AgentRunnerError::Parse(format!(
            "Desktop Agent response has unknown status {other:?}"
        ))),
    }
}

/// Parse Hermes quiet-mode output. Its session is managed under a stable name,
/// so parsing does not depend on optional session information in CLI output.
pub fn parse_hermes_output(output: &str) -> Result<AgentResult, AgentRunnerError> {
    let mut answer_lines = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();
        let identity = ["session id:", "session_id:", "session:"]
            .into_iter()
            .find_map(|prefix| {
                lower
                    .starts_with(prefix)
                    .then(|| trimmed[prefix.len()..].trim())
            });
        if let Some(identity) = identity {
            let identity = identity
                .trim_matches(|character| matches!(character, '`' | '<' | '>'))
                .split_whitespace()
                .next()
                .unwrap_or_default();
            if !identity.is_empty() {
                continue;
            }
        }
        answer_lines.push(line);
    }

    let final_answer = answer_lines.join("\n").trim().to_owned();
    if final_answer.is_empty() {
        return Err(AgentRunnerError::Parse(
            "Hermes produced no final assistant answer".into(),
        ));
    }
    Ok(AgentResult {
        session: AgentSessionRef {
            id: None,
            path: None,
            cwd: None,
        },
        final_answer,
    })
}

pub(crate) fn parse_hermes_transcript(
    output: &str,
) -> Result<Vec<NativeTranscriptMessage>, AgentRunnerError> {
    let mut messages = Vec::new();
    for (line_number, line) in output.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let session: Value = serde_json::from_str(line).map_err(|source| {
            AgentRunnerError::Parse(format!(
                "invalid Hermes session export JSON on line {}: {source}",
                line_number + 1
            ))
        })?;
        let Some(records) = session.get("messages").and_then(Value::as_array) else {
            continue;
        };
        for record in records {
            let Some(role) = record.get("role").and_then(Value::as_str) else {
                continue;
            };
            let Some(text) = extract_message_text(record).filter(|text| !text.trim().is_empty())
            else {
                continue;
            };
            let Some(user) = (match role {
                "user" => Some(true),
                "assistant" => Some(false),
                _ => None,
            }) else {
                continue;
            };
            let timestamp_ms = ["timestamp_ms", "created_at_ms", "timestamp", "created_at"]
                .iter()
                .find_map(|key| record.get(*key).and_then(Value::as_u64))
                .unwrap_or_default();
            messages.push(NativeTranscriptMessage {
                user,
                text,
                timestamp_ms,
            });
        }
    }
    Ok(messages)
}

pub(crate) fn parse_hermes_review_history(
    output: &str,
) -> Result<Vec<HermesReviewEntry>, AgentRunnerError> {
    let mut entries = Vec::new();
    for (line_number, line) in output.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let session: Value = serde_json::from_str(line).map_err(|source| {
            AgentRunnerError::Parse(format!(
                "invalid Hermes session export JSON on line {}: {source}",
                line_number + 1
            ))
        })?;
        let Some(records) = session.get("messages").and_then(Value::as_array) else {
            continue;
        };
        for record in records {
            let Some(role) = record.get("role").and_then(Value::as_str) else {
                continue;
            };
            match role {
                "user" => push_review_entry(&mut entries, "User", record),
                "assistant" => {
                    if let Some(calls) = record.get("tool_calls") {
                        let parsed_calls: Option<Vec<Value>> =
                            calls.as_array().cloned().or_else(|| {
                                calls.as_str().and_then(|raw| {
                                    serde_json::from_str::<Value>(raw)
                                        .ok()
                                        .and_then(|value| value.as_array().cloned())
                                })
                            });
                        if let Some(calls) = parsed_calls {
                            for call in calls {
                                let function = call.get("function").unwrap_or(&call);
                                let name = function
                                    .get("name")
                                    .and_then(Value::as_str)
                                    .or_else(|| call.get("name").and_then(Value::as_str))
                                    .unwrap_or("tool");
                                let arguments = function
                                    .get("arguments")
                                    .or_else(|| call.get("arguments"))
                                    .map(|value| match value {
                                        Value::String(raw) => raw.clone(),
                                        value => value.to_string(),
                                    })
                                    .unwrap_or_default();
                                entries.push(HermesReviewEntry {
                                    role: "Tool call".to_owned(),
                                    text: format!("{name}({arguments})"),
                                });
                            }
                        }
                    }
                    push_review_entry(&mut entries, "Hermes", record);
                }
                "tool" => {
                    let name = record
                        .get("tool_name")
                        .or_else(|| record.get("name"))
                        .and_then(Value::as_str)
                        .unwrap_or("tool");
                    if let Some(text) =
                        extract_message_text(record).filter(|text| !text.trim().is_empty())
                    {
                        entries.push(HermesReviewEntry {
                            role: "Tool result".to_owned(),
                            text: format!("{name}: {text}"),
                        });
                    }
                }
                _ => {}
            }
        }
    }
    Ok(entries)
}

pub(crate) fn push_review_entry(entries: &mut Vec<HermesReviewEntry>, role: &str, record: &Value) {
    if let Some(text) = extract_message_text(record).filter(|text| !text.trim().is_empty()) {
        entries.push(HermesReviewEntry {
            role: role.to_owned(),
            text,
        });
    }
}

/// Parse Pi's `--mode json` JSONL stream.  Only the final assistant text is
/// retained; thinking, tools, usage, and internal events are discarded.
pub fn parse_pi_output(output: &str) -> Result<AgentResult, AgentRunnerError> {
    let mut session_id = None;
    let mut session_path = None;
    let mut session_cwd = None;
    let mut final_answer = None;
    let mut fallback_answer = None;
    let mut saw_event = false;

    for (line_number, line) in output.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let event: Value = serde_json::from_str(line).map_err(|source| {
            AgentRunnerError::Parse(format!(
                "invalid Pi JSON on line {}: {source}",
                line_number + 1
            ))
        })?;
        saw_event = true;
        if let Some(id) = string_field(&event, &["id", "sessionId", "session_id"]).filter(|_| {
            event.get("type").and_then(Value::as_str) == Some("session")
                || event.get("sessionId").is_some()
                || event.get("session_id").is_some()
        }) {
            session_id = Some(id.to_string());
        }
        if let Some(path) = string_field(
            &event,
            &["sessionFile", "session_file", "sessionPath", "session_path"],
        ) {
            session_path = Some(PathBuf::from(path));
        }
        if event.get("type").and_then(Value::as_str) == Some("session") {
            if let Some(cwd) = event.get("cwd").and_then(Value::as_str) {
                session_cwd = Some(PathBuf::from(cwd));
            }
        }

        match event.get("type").and_then(Value::as_str) {
            Some("message_end") => {
                let message = event.get("message").unwrap_or(&Value::Null);
                if message.get("role").and_then(Value::as_str) == Some("assistant") {
                    if is_failed_message(message) {
                        return Err(AgentRunnerError::Parse(
                            message
                                .get("errorMessage")
                                .and_then(Value::as_str)
                                .unwrap_or("Pi assistant turn failed")
                                .to_string(),
                        ));
                    }
                    final_answer = extract_message_text(message);
                }
            }
            Some("agent_end") => {
                if let Some(messages) = event.get("messages").and_then(Value::as_array) {
                    for message in messages {
                        if message.get("role").and_then(Value::as_str) == Some("assistant")
                            && !is_failed_message(message)
                        {
                            fallback_answer = extract_message_text(message);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    if !saw_event {
        return Err(AgentRunnerError::Parse("Pi produced no JSON events".into()));
    }
    let final_answer = final_answer.or(fallback_answer).ok_or_else(|| {
        AgentRunnerError::Parse("Pi output contained no final assistant answer".into())
    })?;
    if final_answer.trim().is_empty() {
        return Err(AgentRunnerError::Parse(
            "Pi final assistant answer was empty".into(),
        ));
    }
    Ok(AgentResult {
        session: AgentSessionRef {
            id: session_id,
            path: session_path,
            cwd: session_cwd,
        },
        final_answer,
    })
}

pub(crate) fn parse_pi_session_identity(output: &str) -> Option<AgentSessionRef> {
    let mut session_id = None;
    let mut session_path = None;
    let mut session_cwd = None;

    for line in output.lines() {
        let Ok(event) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let event_type = event.get("type").and_then(Value::as_str);
        if let Some(id) = string_field(&event, &["id", "sessionId", "session_id"]).filter(|_| {
            event_type == Some("session")
                || event.get("sessionId").is_some()
                || event.get("session_id").is_some()
        }) {
            session_id = Some(id.to_string());
        }
        if let Some(path) = string_field(
            &event,
            &["sessionFile", "session_file", "sessionPath", "session_path"],
        ) {
            session_path = Some(PathBuf::from(path));
        }
        if event_type == Some("session") {
            if let Some(cwd) = event.get("cwd").and_then(Value::as_str) {
                session_cwd = Some(PathBuf::from(cwd));
            }
        }
    }

    (session_id.is_some() || session_path.is_some()).then_some(AgentSessionRef {
        id: session_id,
        path: session_path,
        cwd: session_cwd,
    })
}

pub fn parse_codex_output(output: &str) -> Result<AgentResult, AgentRunnerError> {
    let mut session_id = None;
    let mut final_answer = None;
    let mut saw_event = false;
    for (line_number, line) in output.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let event: Value = serde_json::from_str(line).map_err(|source| {
            AgentRunnerError::Parse(format!(
                "invalid Codex JSON on line {}: {source}",
                line_number + 1
            ))
        })?;
        saw_event = true;
        if event.get("type").and_then(Value::as_str) == Some("thread.started") {
            session_id = event
                .get("thread_id")
                .and_then(Value::as_str)
                .map(str::to_owned);
        }
        if matches!(
            event.get("type").and_then(Value::as_str),
            Some("error" | "turn.failed")
        ) {
            return Err(AgentRunnerError::Parse(
                event
                    .pointer("/error/message")
                    .and_then(Value::as_str)
                    .or_else(|| event.get("message").and_then(Value::as_str))
                    .unwrap_or("Codex request failed")
                    .to_string(),
            ));
        }
        if event.get("type").and_then(Value::as_str) == Some("item.completed") {
            let item = event.get("item").unwrap_or(&Value::Null);
            if item.get("type").and_then(Value::as_str) == Some("agent_message") {
                final_answer = item.get("text").and_then(Value::as_str).map(str::to_owned);
            }
        }
    }
    if !saw_event {
        return Err(AgentRunnerError::Parse(
            "Codex produced no JSON events".into(),
        ));
    }
    let final_answer = final_answer
        .filter(|answer| !answer.trim().is_empty())
        .ok_or_else(|| AgentRunnerError::Parse("Codex output contained no final answer".into()))?;
    Ok(AgentResult {
        session: AgentSessionRef::id(session_id.unwrap_or_default()),
        final_answer,
    })
}

pub fn parse_goose_output(output: &str) -> Result<AgentResult, AgentRunnerError> {
    let value: Value = serde_json::from_str(output.trim())
        .map_err(|source| AgentRunnerError::Parse(format!("invalid Goose JSON: {source}")))?;
    if value
        .get("metadata")
        .and_then(|metadata| metadata.get("status"))
        .and_then(Value::as_str)
        .is_some_and(|status| status != "completed")
    {
        return Err(AgentRunnerError::Parse(
            value
                .pointer("/metadata/status")
                .and_then(Value::as_str)
                .unwrap_or("Goose request failed")
                .to_string(),
        ));
    }
    let final_answer = value
        .get("messages")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|message| message.get("role").and_then(Value::as_str) == Some("assistant"))
        .filter_map(|message| extract_message_text(message))
        .filter(|text| !text.trim().is_empty())
        .next_back()
        .ok_or_else(|| AgentRunnerError::Parse("Goose output contained no final answer".into()))?;
    Ok(AgentResult {
        session: AgentSessionRef {
            id: None,
            path: None,
            cwd: None,
        },
        final_answer,
    })
}

pub fn parse_opencode_output(output: &str) -> Result<AgentResult, AgentRunnerError> {
    let mut session_id = None;
    let mut final_answer = String::new();
    let mut saw_event = false;
    for (line_number, line) in output.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let event: Value = serde_json::from_str(line).map_err(|source| {
            AgentRunnerError::Parse(format!(
                "invalid OpenCode JSON on line {}: {source}",
                line_number + 1
            ))
        })?;
        saw_event = true;
        if let Some(id) = event.get("sessionID").and_then(Value::as_str) {
            session_id = Some(id.to_owned());
        }
        if event.get("type").and_then(Value::as_str) == Some("error") {
            return Err(AgentRunnerError::Parse(
                event
                    .pointer("/error/message")
                    .and_then(Value::as_str)
                    .or_else(|| event.get("message").and_then(Value::as_str))
                    .unwrap_or("OpenCode request failed")
                    .to_string(),
            ));
        }
        if event.get("type").and_then(Value::as_str) == Some("text") {
            if let Some(text) = event
                .get("text")
                .and_then(Value::as_str)
                .or_else(|| event.pointer("/part/text").and_then(Value::as_str))
            {
                final_answer.push_str(text);
            }
        }
    }
    if !saw_event {
        return Err(AgentRunnerError::Parse(
            "OpenCode produced no JSON events".into(),
        ));
    }
    if final_answer.trim().is_empty() {
        return Err(AgentRunnerError::Parse(
            "OpenCode output contained no final answer".into(),
        ));
    }
    Ok(AgentResult {
        session: AgentSessionRef::id(session_id.unwrap_or_default()),
        final_answer,
    })
}

/// Parse a completion only when the newly observed event is a valid, final
/// agent_end. In particular, do not surface an earlier message_end answer if
/// the agent_end reports an error, abort, or contains only tool messages.
pub(crate) fn is_valid_agent_end_completion(
    output: &[u8],
) -> Result<AgentResult, AgentRunnerError> {
    let text =
        String::from_utf8(output.to_vec()).map_err(|source| AgentRunnerError::Utf8 { source })?;
    let event: Value = serde_json::from_str(
        text.lines()
            .rev()
            .find(|line| !line.trim().is_empty())
            .ok_or_else(|| AgentRunnerError::Parse("Pi produced no JSON events".into()))?,
    )
    .map_err(|source| AgentRunnerError::Parse(format!("invalid Pi JSON: {source}")))?;
    if event.get("type").and_then(Value::as_str) != Some("agent_end") {
        return Err(AgentRunnerError::Parse(
            "Pi output did not end with agent_end".into(),
        ));
    }
    let messages = event
        .get("messages")
        .and_then(Value::as_array)
        .ok_or_else(|| AgentRunnerError::Parse("Pi agent_end had no messages".into()))?;
    let mut final_assistant = None;
    for message in messages {
        if message.get("role").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        if is_failed_message(message) {
            return Err(AgentRunnerError::Parse(
                message
                    .get("errorMessage")
                    .and_then(Value::as_str)
                    .unwrap_or("Pi assistant turn failed")
                    .to_string(),
            ));
        }
        final_assistant = Some(message);
    }
    let Some(final_assistant) = final_assistant else {
        return Err(AgentRunnerError::Parse(
            "Pi agent_end contained no final assistant answer".into(),
        ));
    };
    if extract_message_text(final_assistant).is_none_or(|text| text.trim().is_empty()) {
        return Err(AgentRunnerError::Parse(
            "Pi agent_end final assistant answer was empty".into(),
        ));
    }
    if !matches!(
        final_assistant.get("stopReason").and_then(Value::as_str),
        Some("stop" | "length")
    ) {
        return Err(AgentRunnerError::Parse(
            "Pi agent_end final assistant answer was not completed".into(),
        ));
    }
    let mut result = parse_pi_output(&text)?;
    result.final_answer = extract_message_text(final_assistant).expect("validated final text");
    Ok(result)
}

pub(crate) fn string_field<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|key| {
        value
            .get(*key)
            .and_then(Value::as_str)
            .filter(|v| !v.trim().is_empty())
    })
}

pub(crate) fn is_failed_message(message: &Value) -> bool {
    matches!(
        message.get("stopReason").and_then(Value::as_str),
        Some("error" | "aborted")
    )
}

pub(crate) fn extract_message_text(message: &Value) -> Option<String> {
    let content = message.get("content")?;
    if let Some(text) = content.as_str() {
        return Some(text.to_string());
    }
    let pieces = content.as_array()?.iter().filter_map(|piece| {
        if piece.get("type").and_then(Value::as_str) == Some("text") {
            piece.get("text").and_then(Value::as_str)
        } else {
            None
        }
    });
    let text = pieces.collect::<Vec<_>>().join("");
    (!text.is_empty()).then_some(text)
}
