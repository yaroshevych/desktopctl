use super::*;

pub(crate) fn render_tokenize_markdown(
    value: &serde_json::Value,
    include_all_hint: bool,
) -> String {
    desktop_core::tokenize_markdown::render_tokenize_markdown(value, include_all_hint)
}

#[allow(dead_code)]
pub(crate) fn render_tokenize_markdown_legacy(
    value: &serde_json::Value,
    include_all_hint: bool,
) -> String {
    let ok = value
        .get("ok")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    if !ok {
        return render_error_markdown_from_value("Screen Tokenize", value);
    }
    let request_id = value
        .get("request_id")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("unknown");
    let hint = value.get("hint").and_then(serde_json::Value::as_str);
    let result = value.get("result");
    let truncated = include_all_hint
        && result
            .and_then(|v| v.get("truncated"))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
    let windows = result
        .and_then(|v| v.get("windows"))
        .and_then(serde_json::Value::as_array)
        .cloned()
        .unwrap_or_default();
    let has_all_windows = result.and_then(|v| v.get("all_windows")).is_some();
    let all_windows = result
        .and_then(|v| v.get("all_windows"))
        .and_then(serde_json::Value::as_array)
        .cloned()
        .unwrap_or_default();
    let has_offscreen_elements = include_all_hint
        && windows.iter().any(|window| {
            let Some(bounds) = window.get("bounds") else {
                return false;
            };
            let width = bounds
                .get("width")
                .and_then(serde_json::Value::as_f64)
                .unwrap_or(0.0);
            let height = bounds
                .get("height")
                .and_then(serde_json::Value::as_f64)
                .unwrap_or(0.0);
            window
                .get("elements")
                .and_then(serde_json::Value::as_array)
                .is_some_and(|elements| {
                    elements.iter().any(|element| {
                        let source = element
                            .get("source")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or("");
                        let Some(bbox) = element.get("bbox").and_then(serde_json::Value::as_array)
                        else {
                            return false;
                        };
                        if !source.starts_with("accessibility_ax:") || bbox.len() != 4 {
                            return false;
                        }
                        let x = bbox[0].as_f64().unwrap_or(0.0);
                        let y = bbox[1].as_f64().unwrap_or(0.0);
                        let element_width = bbox[2].as_f64().unwrap_or(0.0);
                        let element_height = bbox[3].as_f64().unwrap_or(0.0);
                        !(x < width
                            && 0.0 < x + element_width
                            && y < height
                            && 0.0 < y + element_height)
                    })
                })
        });
    let top_app = windows
        .first()
        .and_then(|w| w.get("app"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string);
    let top_size = windows.first().and_then(|w| {
        let bounds = w.get("bounds")?;
        let width = bounds.get("width")?.as_f64()?;
        let height = bounds.get("height")?.as_f64()?;
        Some(format!("{:.0}x{:.0}", width, height))
    });
    let top_window_title = windows
        .first()
        .and_then(|w| w.get("title"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string);
    let top_window_id = windows
        .first()
        .and_then(|w| w.get("id"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string);

    let mut lines: Vec<String> = vec!["# Screen Tokenize".to_string(), String::new()];
    push_kv_line(&mut lines, "request_id", request_id);
    if let Some(app) = top_app {
        push_kv_line(&mut lines, "app", app);
    }
    if let Some(size) = top_size {
        push_kv_line(&mut lines, "window_size", size);
    }
    if let Some(title) = top_window_title {
        push_kv_line(&mut lines, "window_title", title);
    }
    if let Some(id) = top_window_id {
        push_kv_line(&mut lines, "window_id", id);
    }
    if truncated {
        push_kv_line(
            &mut lines,
            "warning",
            "--all result was truncated by AX traversal limits; some elements may be missing",
        );
    } else if has_offscreen_elements {
        push_kv_line(
            &mut lines,
            "hint",
            "off-screen element IDs came from --all; use pointer scroll deltas with the cursor in the target scroll area, then re-run screen tokenize --all",
        );
    } else if let Some(hint_text) = hint.filter(|v| !v.trim().is_empty()) {
        push_kv_line(&mut lines, "hint", hint_text);
    }
    if windows.is_empty() {
        push_section(&mut lines, "Window (unknown)");
        lines.push("None".to_string());
    }
    let single_window = windows.len() == 1;
    for (window_idx, window) in windows.into_iter().enumerate() {
        let id = window
            .get("id")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("unknown");
        let title = window
            .get("title")
            .and_then(serde_json::Value::as_str)
            .filter(|v| !v.trim().is_empty())
            .unwrap_or("untitled");
        if single_window {
            push_section(&mut lines, "Window");
        } else {
            push_section(&mut lines, &format!("Window {}", window_idx + 1));
            push_kv_line(&mut lines, "window_title", title);
            push_kv_line(&mut lines, "window_id", id);
        }
        let elements = window
            .get("elements")
            .and_then(serde_json::Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut entries: Vec<MarkdownEntry> = elements
            .iter()
            .filter_map(markdown_entry_from_element)
            .collect();
        if entries.is_empty() {
            lines.push("No elements".to_string());
            continue;
        }
        entries.sort_by(|a, b| a.x.total_cmp(&b.x).then_with(|| a.y.total_cmp(&b.y)));

        let mut columns: Vec<Vec<MarkdownEntry>> = Vec::new();
        let mut column_scrollable: Vec<bool> = Vec::new();
        let column_split = 140.0_f64;
        for entry in entries {
            if !columns.is_empty() {
                let idx = columns.len() - 1;
                let last_x = columns[idx].last().map(|e| e.x).unwrap_or(entry.x);
                if (entry.x - last_x).abs() <= column_split {
                    column_scrollable[idx] = column_scrollable[idx] || entry.scrollable;
                    columns[idx].push(entry);
                    continue;
                }
            }
            column_scrollable.push(entry.scrollable);
            columns.push(vec![entry]);
        }

        for (idx, column) in columns.into_iter().enumerate() {
            let mut column = column;
            column.sort_by(|a, b| {
                a.y.total_cmp(&b.y)
                    .then_with(|| a.x.total_cmp(&b.x))
                    // Prefer non-OCR ids when duplicate labels overlap.
                    .then_with(|| is_ocr_id(a.id.as_deref()).cmp(&is_ocr_id(b.id.as_deref())))
            });
            let title = match idx {
                0 => "Left Column".to_string(),
                1 => "Right Column".to_string(),
                _ => format!("Column {}", idx + 1),
            };
            if column_scrollable.get(idx).copied().unwrap_or(false) {
                push_subsection(&mut lines, &format!("{} (Scrollable)", title));
            } else {
                push_subsection(&mut lines, &title);
            }
            let mut last_render_entry: Option<MarkdownEntry> = None;
            let mut last_line_index: Option<usize> = None;
            for entry in column {
                if !entry.visible {
                    continue;
                }
                if last_render_entry
                    .as_ref()
                    .is_some_and(|prev| entries_dedupe_match(prev, &entry))
                {
                    if last_render_entry
                        .as_ref()
                        .is_some_and(|prev| is_ocr_id(prev.id.as_deref()))
                        && !is_ocr_id(entry.id.as_deref())
                    {
                        let mut replacement = entry.label.clone();
                        if let Some(id) = entry.id.as_deref().filter(|v| !v.trim().is_empty()) {
                            replacement.push_str(&format!(" #{id}"));
                        }
                        if let Some(checked) =
                            entry.checked.as_deref().filter(|v| !v.trim().is_empty())
                        {
                            replacement.push_str(&format!(" [checked={checked}]"));
                        }
                        if let Some(idx) = last_line_index {
                            if let Some(line) = lines.get_mut(idx) {
                                *line = replacement;
                            }
                            last_render_entry = Some(entry.clone());
                        }
                    }
                    continue;
                }
                let mut line = entry.label.clone();
                if let Some(id) = entry.id.as_deref().filter(|v| !v.trim().is_empty()) {
                    line.push_str(&format!(" #{id}"));
                }
                if let Some(checked) = entry.checked.as_deref().filter(|v| !v.trim().is_empty()) {
                    line.push_str(&format!(" [checked={checked}]"));
                }
                lines.push(line);
                last_render_entry = Some(entry);
                last_line_index = Some(lines.len().saturating_sub(1));
            }
        }
    }
    if has_all_windows {
        append_compact_windows_section_with_title(&mut lines, "All Windows", &all_windows);
    }
    lines.join("\n")
}
