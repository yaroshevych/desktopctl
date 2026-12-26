use super::*;

pub(crate) fn render_generic_markdown(command: &Command, value: &serde_json::Value) -> String {
    let profile = GenericMarkdownProfile::for_command(command);
    let title = command.name().replace('_', " ");
    let ok = value
        .get("ok")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    if !ok {
        return render_error_markdown_from_value(&title, value);
    }
    let request_id = value
        .get("request_id")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("unknown");
    let mut lines = vec![format!("# {}", to_title_case(&title)), String::new()];
    push_kv_line(&mut lines, "request_id", request_id);
    if let Some(hint) = value
        .get("hint")
        .and_then(serde_json::Value::as_str)
        .filter(|v| !v.trim().is_empty())
    {
        push_kv_line(&mut lines, "hint", hint);
    }

    let result = value.get("result").cloned().unwrap_or_default();
    if profile.promote_window_id {
        if let Some(window_id) = result
            .get("window_id")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            push_kv_line(&mut lines, "window_id", window_id);
        }
    }
    if profile.promote_clipboard_text {
        if let Some(text) = result
            .get("text")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            push_kv_line(&mut lines, "text", text);
        }
    }
    if let Some(message) = result.get("message").and_then(serde_json::Value::as_str) {
        push_section(&mut lines, "Result");
        lines.push(message.to_string());
        return lines.join("\n");
    }

    if let Some(obj) = result.as_object() {
        let mut scalar_lines: Vec<String> = Vec::new();
        let mut windows_for_section: Option<Vec<serde_json::Value>> = None;
        let mut keys: Vec<&str> = obj.keys().map(String::as_str).collect();
        keys.sort_unstable();
        for k in keys {
            let Some(v) = obj.get(k) else {
                continue;
            };
            if k == "observe" || k == "click_target" {
                continue;
            }
            if profile.promote_hidden_apps && k == "hidden_apps" {
                if let Some(summary) = compact_value_summary(v) {
                    push_kv_line(&mut lines, "hidden_apps", summary);
                }
                continue;
            }
            if profile.skip_result_key(k) {
                continue;
            }
            if k == "windows" {
                if let Some(items) = v.as_array() {
                    windows_for_section = Some(items.clone());
                }
                continue;
            }
            if k == "window" {
                if append_window_result_lines(v, &mut scalar_lines) {
                    continue;
                }
            }
            if let Some(bounds_summary) = summarize_bounds_value(v) {
                push_kv_line(&mut scalar_lines, k, bounds_summary);
                continue;
            }
            if let Some(summary) = permission_state_summary(v).or_else(|| compact_value_summary(v))
            {
                push_kv_line(&mut scalar_lines, k, summary);
            }
        }
        if !scalar_lines.is_empty() {
            if profile.promote_result_to_top {
                lines.extend(scalar_lines);
            } else {
                push_section(&mut lines, "Result");
                lines.extend(scalar_lines);
            }
        }
        if let Some(windows) = windows_for_section {
            append_windows_section(&mut lines, &windows);
        }
    }

    if let Some(target) = result
        .get("click_target")
        .and_then(serde_json::Value::as_object)
    {
        push_section(&mut lines, "Click Target");
        if let Some(id) = target
            .get("id")
            .and_then(serde_json::Value::as_str)
            .filter(|v| !v.trim().is_empty())
        {
            push_kv_line(&mut lines, "id", id);
        }
        if let Some(text) = target
            .get("text")
            .and_then(serde_json::Value::as_str)
            .filter(|v| !v.trim().is_empty())
        {
            push_kv_line(&mut lines, "text", text);
        }
    }

    append_observe_sections(&mut lines, &result);
    lines.join("\n")
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct GenericMarkdownProfile {
    pub(crate) promote_result_to_top: bool,
    pub(crate) promote_window_id: bool,
    pub(crate) promote_clipboard_text: bool,
    pub(crate) promote_hidden_apps: bool,
    pub(crate) suppress_app_state: bool,
    pub(crate) suppress_focused: bool,
}

impl GenericMarkdownProfile {
    fn for_command(command: &Command) -> Self {
        let mut profile = Self::default();
        match command {
            Command::WindowFocus { .. } => {
                profile.promote_result_to_top = true;
                profile.suppress_focused = true;
            }
            Command::WindowBounds { .. } => {
                profile.promote_result_to_top = true;
            }
            Command::OpenApp { .. } => {
                profile.promote_window_id = true;
            }
            Command::AppShow { .. } => {
                profile.promote_window_id = true;
                profile.suppress_app_state = true;
            }
            Command::AppHide { .. } => {
                profile.suppress_app_state = true;
            }
            Command::AppIsolate { .. } => {
                profile.promote_window_id = true;
                profile.promote_hidden_apps = true;
                profile.suppress_app_state = true;
            }
            Command::ClipboardRead => {
                profile.promote_clipboard_text = true;
            }
            _ => {}
        }
        profile
    }

    fn skip_result_key(&self, key: &str) -> bool {
        if self.suppress_app_state && (key == "app" || key == "state") {
            return true;
        }
        if self.promote_window_id && key == "window_id" {
            return true;
        }
        if self.promote_clipboard_text && key == "text" {
            return true;
        }
        if self.suppress_focused && key == "focused" {
            return true;
        }
        false
    }
}

pub(crate) fn render_error_markdown_from_value(title: &str, value: &serde_json::Value) -> String {
    let request_id = value
        .get("request_id")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("unknown");
    let error = value.get("error").cloned().unwrap_or_default();
    let code = error
        .get("code")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("internal");
    let message = error
        .get("message")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("unknown error");
    let retryable = error
        .get("retryable")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let mut lines = vec![format!("# {}", to_title_case(title)), String::new()];
    push_kv_line(&mut lines, "request_id", request_id);
    push_kv_line(&mut lines, "code", code);
    push_kv_line(&mut lines, "message", message);
    push_kv_line(&mut lines, "retryable", retryable.to_string());
    lines.join("\n")
}
