use super::*;

pub(crate) fn append_observe_sections(lines: &mut Vec<String>, result: &serde_json::Value) {
    let Some(observe) = result.get("observe").and_then(serde_json::Value::as_object) else {
        return;
    };
    push_section(lines, "Observe");
    for key in [
        "stability",
        "changed",
        "elapsed_ms",
        "settle_ms",
        "active_window_id",
        "active_window_changed",
        "focus_changed",
        "focused_element_id",
    ] {
        if let Some(summary) = observe.get(key).and_then(compact_value_summary) {
            push_kv_line(lines, key, summary);
        }
    }
    let Some(tokens_delta) = observe
        .get("tokens_delta")
        .and_then(serde_json::Value::as_object)
    else {
        return;
    };
    append_tokens_delta_section(lines, "Added", tokens_delta.get("added"));
    append_tokens_delta_section(lines, "Changed", tokens_delta.get("changed"));
    append_tokens_delta_section(lines, "Removed", tokens_delta.get("removed"));
}

pub(crate) fn append_tokens_delta_section(
    lines: &mut Vec<String>,
    title: &str,
    tokens: Option<&serde_json::Value>,
) {
    let Some(items) = tokens.and_then(serde_json::Value::as_array) else {
        return;
    };
    if items.is_empty() {
        return;
    }
    push_section(lines, title);
    if title == "Removed" || title == "Added" {
        append_tokens_delta_columns(lines, items);
        return;
    }
    for item in items {
        if title == "Changed" {
            let before = item.get("before").unwrap_or(item);
            let after = item.get("after").unwrap_or(item);
            lines.push(format!(
                "{} -> {}",
                format_token_delta_side(before),
                format_token_delta_side(after)
            ));
            continue;
        }
        lines.push(format_token_delta_side(item));
    }
}

pub(crate) fn append_tokens_delta_columns(lines: &mut Vec<String>, items: &[serde_json::Value]) {
    #[derive(Debug, Default)]
    struct DeltaColumn {
        anchor_x: f64,
        entries: Vec<MarkdownEntry>,
    }

    let mut entries: Vec<MarkdownEntry> = items
        .iter()
        .filter_map(markdown_entry_from_token_delta)
        .collect();
    if entries.is_empty() {
        for item in items {
            lines.push(format_token_delta_side(item));
        }
        return;
    }
    entries.sort_by(|a, b| a.x.total_cmp(&b.x).then_with(|| a.y.total_cmp(&b.y)));
    let mut columns: Vec<DeltaColumn> = Vec::new();
    let column_split = 140.0_f64;
    for entry in entries {
        if !columns.is_empty() {
            let idx = columns.len() - 1;
            let anchor_x = columns[idx].anchor_x;
            if (entry.x - anchor_x).abs() <= column_split {
                columns[idx].entries.push(entry);
                continue;
            }
        }
        columns.push(DeltaColumn {
            anchor_x: entry.x,
            entries: vec![entry],
        });
    }
    for (idx, column) in columns.into_iter().enumerate() {
        let mut column = column.entries;
        column.sort_by(|a, b| a.y.total_cmp(&b.y).then_with(|| a.x.total_cmp(&b.x)));
        let title = match idx {
            0 => "Left Column".to_string(),
            1 => "Right Column".to_string(),
            _ => format!("Column {}", idx + 1),
        };
        push_subsection(lines, &title);
        let mut last_render_entry: Option<MarkdownEntry> = None;
        for entry in column {
            if last_render_entry
                .as_ref()
                .is_some_and(|prev| entries_dedupe_match(prev, &entry))
            {
                continue;
            }
            let mut line = entry.label.clone();
            if let Some(id) = entry.id.as_deref().filter(|v| !v.trim().is_empty()) {
                line.push_str(&format!(" #{id}"));
            }
            lines.push(line);
            last_render_entry = Some(entry);
        }
    }
}

pub(crate) fn format_token_delta_side(token: &serde_json::Value) -> String {
    let text = token
        .get("text")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("element");
    let id_suffix = token
        .get("id")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(|id| format!(" #{id}"))
        .unwrap_or_default();
    format!("{text}{id_suffix}")
}
