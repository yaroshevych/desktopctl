use super::*;

pub(crate) fn render_menu_markdown(value: &serde_json::Value) -> String {
    let ok = value
        .get("ok")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    if !ok {
        return render_error_markdown_from_value("Menu List", value);
    }
    let request_id = value
        .get("request_id")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("unknown");
    let result = value.get("result").cloned().unwrap_or_default();
    let mut lines = vec!["# Menu List".to_string(), String::new()];
    push_kv_line(&mut lines, "request_id", request_id);
    for (key, out_key) in [
        ("app", "app"),
        ("window_title", "window_title"),
        ("active_window_id", "window_id"),
    ] {
        if let Some(v) = result
            .get(key)
            .and_then(serde_json::Value::as_str)
            .filter(|v| !v.is_empty())
        {
            push_kv_line(&mut lines, out_key, v);
        }
    }
    if let Some(hint) = value
        .get("hint")
        .and_then(serde_json::Value::as_str)
        .filter(|v| !v.is_empty())
    {
        push_kv_line(&mut lines, "hint", hint);
    }
    push_kv_line(
        &mut lines,
        "disabled",
        "command is exposed by the app but unavailable in the current UI state",
    );
    push_section(&mut lines, "Menu Bar");
    let items = result
        .get("items")
        .and_then(serde_json::Value::as_array)
        .cloned()
        .unwrap_or_default();
    for item in items {
        render_menu_node(
            &mut lines,
            &item,
            0,
            true,
            result
                .get("active_window_id")
                .and_then(serde_json::Value::as_str),
        );
    }
    lines.join("\n")
}

pub(crate) fn render_menu_node(
    lines: &mut Vec<String>,
    node: &serde_json::Value,
    depth: usize,
    heading: bool,
    active_window_id: Option<&str>,
) {
    let title = node
        .get("title")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("untitled");
    let id = node
        .get("id")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("menu_untitled");
    let role = node
        .get("role")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    let kind = node
        .get("kind")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("item");
    let enabled = node
        .get("enabled")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(true);
    let separator = role == "AXMenuItem" && title.is_empty();
    let shortcut = node
        .get("shortcut")
        .and_then(serde_json::Value::as_str)
        .filter(|v| !v.is_empty());
    let mut label = if separator {
        "---".to_string()
    } else if kind == "group" {
        format!("**{title}**")
    } else {
        title.to_string()
    };
    if let Some(shortcut) = shortcut {
        label.push_str(&format!(" ({shortcut})"));
    }
    if !enabled && kind != "group" {
        label.push_str(" [disabled]");
    }
    label.push_str(&format!(" #{id}"));
    if heading && depth == 0 {
        lines.push(String::new());
        lines.push(format!("### {title} #{id}"));
    } else {
        lines.push(format!("{}{}", "  ".repeat(depth), label));
    }
    if let Some(children) = node.get("children").and_then(serde_json::Value::as_array) {
        for child in children {
            render_menu_node(lines, child, depth + 1, false, active_window_id);
        }
    }
    if node
        .get("truncated")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
    {
        let omitted = node
            .get("omitted_count")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        let window_id = active_window_id
            .unwrap_or("unknown")
            .replace('`', "'")
            .replace('\n', " ")
            .replace('\r', " ");
        lines.push(format!(
            "{}({omitted} items omitted by DesktopCtl; rerun with `desktopctl menu list --all --active-window {window_id}` to include them)",
            "  ".repeat(depth + 1)
        ));
    }
}
