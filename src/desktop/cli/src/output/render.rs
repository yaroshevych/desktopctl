use super::*;

pub(crate) fn is_snake_case_key(key: &str) -> bool {
    !key.is_empty()
        && key
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_')
}

pub(crate) fn push_kv_line(lines: &mut Vec<String>, key: &str, value: impl AsRef<str>) {
    debug_assert!(
        is_snake_case_key(key),
        "markdown key must be snake_case: {key}"
    );
    lines.push(format!("- {key}: {}", value.as_ref()));
}

pub(crate) fn push_plain_field_line(lines: &mut Vec<String>, key: &str, value: impl AsRef<str>) {
    debug_assert!(
        is_snake_case_key(key),
        "markdown key must be snake_case: {key}"
    );
    lines.push(format!("{key}: {}", value.as_ref()));
}

pub(crate) fn push_section(lines: &mut Vec<String>, title: &str) {
    lines.push(String::new());
    lines.push(format!("## {title}"));
}

pub(crate) fn push_subsection(lines: &mut Vec<String>, title: &str) {
    lines.push(format!("### {title}"));
}

pub(crate) fn render_response(
    command: &Command,
    response: &ResponseEnvelope,
    passthrough_stored_response: bool,
) -> serde_json::Value {
    let is_journal_tokenize = is_journal_tokenize(command);
    let supports_active_window = command_supports_active_window(command);
    let has_explicit_active_window_id = command_has_explicit_active_window_id(command);
    let json_hints = if is_journal_tokenize {
        Vec::new()
    } else {
        command_json_hints(command)
    };

    let mut prefix_fields: Vec<(String, String)> = Vec::new();
    let mut eligible_hints: Vec<String> = Vec::new();
    if !is_journal_tokenize && supports_active_window && !has_explicit_active_window_id {
        if let Some(hint) = active_window_tip_message(response) {
            eligible_hints.push(hint);
        }
    }
    if !is_journal_tokenize && matches!(command, Command::OpenApp { .. }) {
        eligible_hints.push(open_app_hint_message(response));
    }
    if cfg!(target_os = "macos") && matches!(response, ResponseEnvelope::Success(_)) {
        match command {
            Command::OpenApp { .. }
            | Command::AppShow { .. }
            | Command::AppIsolate { .. }
            | Command::WindowFocus { .. }
            | Command::ScreenTokenize { .. } => {
                eligible_hints.push(menu_discovery_hint_message(response));
            }
            Command::MenuList { .. } => {
                eligible_hints.extend(menu_list_usage_hints(response));
            }
            Command::MenuClick { .. } => {
                if let Some(hint) = menu_click_shortcut_hint(response) {
                    eligible_hints.push(hint);
                }
            }
            _ => {}
        }
    }
    if cfg!(target_os = "macos") && is_semantic_targeting_failure(command, response) {
        eligible_hints.push(menu_discovery_hint_for_command(command));
    }
    for hint in &json_hints {
        eligible_hints.push((*hint).to_string());
    }
    if response_contains_unknown_checked(response) {
        eligible_hints.push(
            "toggle control state (checkbox/radio/switch) is unknown; verify with a small-area screenshot around that control".to_string(),
        );
    }
    if let Some(hint) = pick_random_hint(&eligible_hints) {
        prefix_fields.push(("hint".to_string(), hint));
    }
    let mut rendered =
        render_response_with_prefix_fields(response, &prefix_fields, passthrough_stored_response);
    if is_journal_tokenize {
        apply_journal_render_redaction(&mut rendered);
    }
    rendered
}

pub(crate) fn render_markdown_response(
    command: &Command,
    response: &ResponseEnvelope,
    passthrough_stored_response: bool,
) -> String {
    let rendered = render_response(command, response, passthrough_stored_response);
    if matches!(command, Command::ScreenTokenize { .. }) {
        let include_all_hint = matches!(command, Command::ScreenTokenize { all: true, .. });
        return render_tokenize_markdown(&rendered, include_all_hint);
    }
    if matches!(command, Command::MenuList { .. }) {
        return render_menu_markdown(&rendered);
    }
    render_generic_markdown(command, &rendered)
}

pub(crate) fn render_markdown_error(request_id: &str, err: &AppError) -> String {
    let mut lines: Vec<String> = vec!["# Error".to_string(), String::new()];
    push_kv_line(&mut lines, "request_id", request_id);
    push_kv_line(&mut lines, "code", format!("{:?}", err.code));
    push_kv_line(&mut lines, "message", &err.message);
    push_kv_line(&mut lines, "retryable", err.retryable.to_string());
    if let Some(command) = err.command.as_deref().filter(|v| !v.trim().is_empty()) {
        push_kv_line(&mut lines, "command", command);
    }
    if let Some(debug_ref) = err.debug_ref.as_deref().filter(|v| !v.trim().is_empty()) {
        push_kv_line(&mut lines, "debug_ref", debug_ref);
    }
    if let Some(hint) = err
        .details
        .as_ref()
        .and_then(|details| details.get("hint"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        push_kv_line(&mut lines, "hint", hint);
    }
    lines.join("\n")
}

pub(crate) fn render_response_with_prefix_fields(
    response: &ResponseEnvelope,
    prefix_fields: &[(String, String)],
    passthrough_stored_response: bool,
) -> serde_json::Value {
    let mut out = serde_json::Map::new();
    for (key, value) in prefix_fields {
        out.insert(key.clone(), serde_json::Value::String(value.clone()));
    }
    let raw = if passthrough_stored_response {
        match response {
            ResponseEnvelope::Success(success) if is_response_envelope_shape(&success.result) => {
                success.result.clone()
            }
            _ => serde_json::to_value(response).unwrap_or_else(|_| serde_json::json!({})),
        }
    } else {
        serde_json::to_value(response).unwrap_or_else(|_| serde_json::json!({}))
    };
    if let Some(obj) = raw.as_object() {
        for (k, v) in obj {
            out.insert(k.clone(), v.clone());
        }
    }
    serde_json::Value::Object(out)
}
