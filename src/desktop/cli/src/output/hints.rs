use super::*;

pub(crate) fn command_supports_active_window(command: &Command) -> bool {
    matches!(
        command,
        Command::PointerMove { .. }
            | Command::PointerDown { .. }
            | Command::PointerUp { .. }
            | Command::PointerClick { .. }
            | Command::PointerClickText { .. }
            | Command::PointerClickId { .. }
            | Command::PointerScroll { .. }
            | Command::PointerDrag { .. }
            | Command::UiType { .. }
            | Command::KeyHotkey { .. }
            | Command::KeyEnter { .. }
            | Command::KeyEscape { .. }
            | Command::ScreenCapture { .. }
            | Command::ScreenTokenize { .. }
            | Command::MenuList { .. }
            | Command::MenuClick { .. }
    )
}

pub(crate) fn is_journal_tokenize(command: &Command) -> bool {
    matches!(command, Command::ScreenTokenize { journal: true, .. })
}

pub(crate) fn command_has_explicit_active_window_id(command: &Command) -> bool {
    match command {
        Command::PointerMove {
            active_window_id, ..
        }
        | Command::PointerDown {
            active_window_id, ..
        }
        | Command::PointerUp {
            active_window_id, ..
        }
        | Command::PointerClick {
            active_window_id, ..
        }
        | Command::PointerClickText {
            active_window_id, ..
        }
        | Command::PointerClickId {
            active_window_id, ..
        }
        | Command::PointerScroll {
            active_window_id, ..
        }
        | Command::PointerDrag {
            active_window_id, ..
        }
        | Command::UiType {
            active_window_id, ..
        }
        | Command::KeyHotkey {
            active_window_id, ..
        }
        | Command::KeyEnter {
            active_window_id, ..
        }
        | Command::KeyEscape {
            active_window_id, ..
        }
        | Command::ScreenCapture {
            active_window_id, ..
        }
        | Command::ScreenTokenize {
            active_window_id, ..
        } => active_window_id
            .as_deref()
            .map(|id| !id.trim().is_empty())
            .unwrap_or(false),
        Command::MenuList {
            active_window_id, ..
        }
        | Command::MenuClick {
            active_window_id, ..
        } => active_window_id
            .as_deref()
            .map(|id| !id.trim().is_empty())
            .unwrap_or(false),
        _ => false,
    }
}

pub(crate) fn apply_journal_render_redaction(value: &mut serde_json::Value) {
    let Some(obj) = value.as_object_mut() else {
        return;
    };
    obj.remove("request_id");
    obj.remove("hint");
    if let Some(result) = obj
        .get_mut("result")
        .and_then(serde_json::Value::as_object_mut)
    {
        result.remove("window_id");
        result.remove("hint");
        if let Some(windows) = result
            .get_mut("windows")
            .and_then(serde_json::Value::as_array_mut)
        {
            for window in windows {
                let Some(window_obj) = window.as_object_mut() else {
                    continue;
                };
                window_obj.remove("id");
                if let Some(elements) = window_obj
                    .get_mut("elements")
                    .and_then(serde_json::Value::as_array_mut)
                {
                    for element in elements {
                        if let Some(element_obj) = element.as_object_mut() {
                            element_obj.remove("id");
                        }
                    }
                }
            }
        }
        if let Some(windows) = result
            .get_mut("all_windows")
            .and_then(serde_json::Value::as_array_mut)
        {
            for window in windows {
                if let Some(window_obj) = window.as_object_mut() {
                    window_obj.remove("id");
                }
            }
        }
    }
}

pub(crate) fn active_window_tip_message(response: &ResponseEnvelope) -> Option<String> {
    let id = resolve_window_id_from_response(response)?;
    Some(format!(
        "use --active-window {id} to avoid acting in the wrong window"
    ))
}

pub(crate) fn command_json_hints(command: &Command) -> Vec<&'static str> {
    match command {
        Command::WindowList => {
            vec!["window list markdown prints one section per window titled by window_title"]
        }
        Command::ScreenCapture { .. } => vec![
            "prefer screen tokenize for automation flows; use screenshot as last resort for visual artifacts/debug",
        ],
        Command::ScreenTokenize { .. } => {
            const TOKENIZE_HINTS: [&str; 1] = [
                "tokenize response includes request_id in JSON output; reuse it with desktopctl request response <request_id>",
            ];
            let idx = (SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos() as usize)
                % TOKENIZE_HINTS.len();
            vec![TOKENIZE_HINTS[idx]]
        }
        Command::PointerScroll { .. } => {
            vec!["before scroll, move pointer into the target scroll area"]
        }
        Command::UiType { .. } => vec![
            "to replace existing field content, send desktopctl keyboard press cmd+a before typing",
        ],
        _ => Vec::new(),
    }
}

pub(crate) fn open_app_hint_message(response: &ResponseEnvelope) -> String {
    let window_id = match response {
        ResponseEnvelope::Success(success) => success
            .result
            .get("window_id")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or("unknown"),
        ResponseEnvelope::Error(_) => "unknown",
    };
    format!("use --active-window {window_id} in follow-up commands to target this app window")
}

pub(crate) fn menu_discovery_hint_message(response: &ResponseEnvelope) -> String {
    let suffix = resolve_window_id_from_response(response)
        .map(|id| format!(" {id}"))
        .unwrap_or_default();
    format!(
        "discover app commands and keyboard shortcuts with desktopctl menu list --active-window{suffix}"
    )
}

pub(crate) fn menu_discovery_hint_for_command(command: &Command) -> String {
    let suffix = explicit_active_window_id(command)
        .map(|id| format!(" {id}"))
        .unwrap_or_default();
    format!(
        "target may be available as an app command; inspect desktopctl menu list --active-window{suffix}"
    )
}

pub(crate) fn menu_list_usage_hints(response: &ResponseEnvelope) -> Vec<String> {
    let suffix = resolve_window_id_from_response(response)
        .map(|id| format!(" --active-window {id}"))
        .unwrap_or_default();
    vec![
        format!(
            "returned menu IDs identify commands; use desktopctl menu click --id <menu_id>{suffix} only when you intend to invoke one"
        ),
        format!(
            "shortcuts shown in parentheses can be sent with desktopctl keyboard press <shortcut>{suffix}"
        ),
        "listed menus describe application commands; use screen tokenize only for visible content and controls"
            .to_string(),
    ]
}

pub(crate) fn menu_click_shortcut_hint(response: &ResponseEnvelope) -> Option<String> {
    let success = match response {
        ResponseEnvelope::Success(success) => success,
        ResponseEnvelope::Error(_) => return None,
    };
    let shortcut = success
        .result
        .get("shortcut")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())?;
    let suffix = resolve_window_id_from_response(response)
        .map(|id| format!(" --active-window {id}"))
        .unwrap_or_default();
    Some(format!(
        "next time use desktopctl keyboard press {shortcut}{suffix}"
    ))
}

pub(crate) fn explicit_active_window_id(command: &Command) -> Option<&str> {
    let id = match command {
        Command::PointerClickText {
            active_window_id, ..
        }
        | Command::PointerClickId {
            active_window_id, ..
        } => active_window_id.as_deref(),
        _ => None,
    }?;
    let id = id.trim();
    (!id.is_empty()).then_some(id)
}

pub(crate) fn is_semantic_targeting_failure(
    command: &Command,
    response: &ResponseEnvelope,
) -> bool {
    if !matches!(
        command,
        Command::PointerClickText { .. }
            | Command::PointerClickId { .. }
            | Command::ScreenFindText { .. }
    ) {
        return false;
    }
    matches!(
        response,
        ResponseEnvelope::Error(error)
            if matches!(
                error.error.code,
                desktop_core::error::ErrorCode::TargetNotFound
                    | desktop_core::error::ErrorCode::AmbiguousTarget
            )
    )
}

pub(crate) fn resolve_window_id_from_response(response: &ResponseEnvelope) -> Option<String> {
    let success = match response {
        ResponseEnvelope::Success(success) => success,
        ResponseEnvelope::Error(_) => return None,
    };
    if let Some(id) = success
        .result
        .get("active_window_id")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        return Some(id.to_string());
    }
    if let Some(id) = success
        .result
        .get("observe")
        .and_then(|v| v.get("active_window_id"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        return Some(id.to_string());
    }
    if let Some(id) = success
        .result
        .get("window_id")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        return Some(id.to_string());
    }
    if let Some(id) = success
        .result
        .get("window")
        .and_then(|v| v.get("id"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        return Some(id.to_string());
    }
    let windows = success.result.get("windows")?.as_array()?;
    for window in windows {
        if let Some(id) = window.get("id").and_then(serde_json::Value::as_str) {
            let trimmed = id.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

pub(crate) fn response_contains_unknown_checked(response: &ResponseEnvelope) -> bool {
    let value = match response {
        ResponseEnvelope::Success(success) => &success.result,
        ResponseEnvelope::Error(error) => &error.error.details.clone().unwrap_or_default(),
    };
    value_contains_unknown_checked(value)
}

pub(crate) fn pick_random_hint(hints: &[String]) -> Option<String> {
    if hints.is_empty() {
        return None;
    }
    let idx = (SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as usize)
        % hints.len();
    Some(hints[idx].clone())
}

pub(crate) fn value_contains_unknown_checked(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Object(map) => {
            if map
                .get("checked")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|s| s.eq_ignore_ascii_case("unknown"))
            {
                return true;
            }
            map.values().any(value_contains_unknown_checked)
        }
        serde_json::Value::Array(items) => items.iter().any(value_contains_unknown_checked),
        _ => false,
    }
}

pub(crate) fn is_response_envelope_shape(value: &serde_json::Value) -> bool {
    let Some(obj) = value.as_object() else {
        return false;
    };
    obj.get("ok").and_then(serde_json::Value::as_bool).is_some()
        && (obj.contains_key("result") || obj.contains_key("error"))
}
