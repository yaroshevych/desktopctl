use super::*;

pub(crate) fn element_label(element: &serde_json::Value) -> String {
    for key in ["text", "label", "name", "value"] {
        if let Some(v) = element.get(key).and_then(serde_json::Value::as_str) {
            let cleaned = normalize_single_line(v);
            if !cleaned.is_empty() {
                return cleaned;
            }
        }
    }
    "element".to_string()
}

pub(crate) fn normalize_single_line(value: &str) -> String {
    let normalized = value.replace("\r\n", "\n").replace('\r', "\n");
    if normalized.contains('\n') {
        return normalized
            .split('\n')
            .map(|line| line.split_whitespace().collect::<Vec<&str>>().join(" "))
            .map(|line| line.trim().to_string())
            .filter(|line| !line.is_empty())
            .collect::<Vec<String>>()
            .join("\\n");
    }
    normalized
        .split_whitespace()
        .collect::<Vec<&str>>()
        .join(" ")
        .trim()
        .to_string()
}

pub(crate) fn element_role(element: &serde_json::Value) -> Option<String> {
    element
        .get("role")
        .or_else(|| element.get("kind"))
        .or_else(|| element.get("type"))
        .and_then(serde_json::Value::as_str)
        .map(|v| v.trim().to_ascii_lowercase())
        .filter(|v| !v.is_empty())
}

#[derive(Debug, Clone)]
pub(crate) struct MarkdownEntry {
    pub(crate) label: String,
    pub(crate) id: Option<String>,
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) width: f64,
    pub(crate) height: f64,
    pub(crate) scrollable: bool,
    pub(crate) checked: Option<String>,
    pub(crate) visible: bool,
}

pub(crate) fn markdown_entry_from_element(element: &serde_json::Value) -> Option<MarkdownEntry> {
    let label = element_label(element);
    if label.trim().is_empty() {
        return None;
    }
    let bbox = element.get("bbox")?.as_array()?;
    if bbox.len() != 4 {
        return None;
    }
    let x = bbox[0].as_f64().unwrap_or(0.0);
    let y = bbox[1].as_f64().unwrap_or(0.0);
    let width = bbox[2].as_f64().unwrap_or(0.0);
    let height = bbox[3].as_f64().unwrap_or(0.0);
    let role = element_role(element);
    let id = element
        .get("id")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string);
    let checked = element
        .get("checked")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string);
    let mut scrollable = element
        .get("scrollable")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let source = element
        .get("source")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let role_text = role.as_deref().unwrap_or_default();
    if source.contains("axvalueindicator")
        || source.contains("axscrollbar")
        || source.contains("axscrollarea")
        || role_text.contains("scroll")
    {
        scrollable = true;
    }
    let visible = !(label.eq_ignore_ascii_case("element") && checked.is_none());
    Some(MarkdownEntry {
        label,
        id,
        x,
        y,
        width,
        height,
        scrollable,
        checked,
        visible,
    })
}

pub(crate) fn markdown_entry_from_token_delta(token: &serde_json::Value) -> Option<MarkdownEntry> {
    let text = token
        .get("text")
        .and_then(serde_json::Value::as_str)
        .map(normalize_single_line)
        .filter(|v| !v.trim().is_empty())?;
    let bbox = token.get("bbox")?.as_array()?;
    if bbox.len() != 4 {
        return None;
    }
    let x = bbox[0].as_f64().unwrap_or(0.0);
    let y = bbox[1].as_f64().unwrap_or(0.0);
    let width = bbox[2].as_f64().unwrap_or(0.0);
    let height = bbox[3].as_f64().unwrap_or(0.0);
    let id = token
        .get("id")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string);
    Some(MarkdownEntry {
        label: text,
        id,
        x,
        y,
        width,
        height,
        scrollable: false,
        checked: None,
        visible: true,
    })
}

pub(crate) fn compact_value_summary(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::Null => None,
        serde_json::Value::Bool(v) => Some(v.to_string()),
        serde_json::Value::Number(v) => Some(v.to_string()),
        serde_json::Value::String(v) => {
            if v.trim().is_empty() {
                None
            } else {
                Some(v.clone())
            }
        }
        serde_json::Value::Array(items) => Some(format!("{} items", items.len())),
        serde_json::Value::Object(map) => Some(format!("{} fields", map.len())),
    }
}

pub(crate) fn is_ocr_id(id: Option<&str>) -> bool {
    id.map(str::trim)
        .filter(|v| !v.is_empty())
        .is_some_and(|v| v.starts_with("ocr_"))
}

pub(crate) fn entries_dedupe_match(a: &MarkdownEntry, b: &MarkdownEntry) -> bool {
    if normalize_single_line(&a.label).to_ascii_lowercase()
        != normalize_single_line(&b.label).to_ascii_lowercase()
    {
        return false;
    }
    if a.checked.as_deref().unwrap_or_default() != b.checked.as_deref().unwrap_or_default() {
        return false;
    }
    bounds_overlap_enough(a, b)
}

pub(crate) fn bounds_overlap_enough(a: &MarkdownEntry, b: &MarkdownEntry) -> bool {
    let ax2 = a.x + a.width.max(0.0);
    let ay2 = a.y + a.height.max(0.0);
    let bx2 = b.x + b.width.max(0.0);
    let by2 = b.y + b.height.max(0.0);
    let ix = (ax2.min(bx2) - a.x.max(b.x)).max(0.0);
    let iy = (ay2.min(by2) - a.y.max(b.y)).max(0.0);
    if ix <= 0.0 || iy <= 0.0 {
        return false;
    }
    let intersection = ix * iy;
    let area_a = (a.width.max(0.0) * a.height.max(0.0)).max(1.0);
    let area_b = (b.width.max(0.0) * b.height.max(0.0)).max(1.0);
    let overlap_vs_smaller = intersection / area_a.min(area_b);
    overlap_vs_smaller >= 0.5
}

pub(crate) fn permission_state_summary(value: &serde_json::Value) -> Option<String> {
    let obj = value.as_object()?;
    let granted = obj.get("granted")?.as_bool()?;
    Some(granted.to_string())
}

pub(crate) fn append_window_result_lines(
    value: &serde_json::Value,
    lines: &mut Vec<String>,
) -> bool {
    let Some(window) = value.as_object() else {
        return false;
    };
    let mut added = false;
    if let Some(v) = window
        .get("title")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        push_kv_line(lines, "window_title", v);
        added = true;
    }
    if let Some(v) = window
        .get("id")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        push_kv_line(lines, "window_id", v);
        added = true;
    }
    if let Some(v) = window
        .get("app")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        push_kv_line(lines, "window_app", v);
        added = true;
    }
    if let Some(size_summary) = window
        .get("bounds")
        .and_then(summarize_bounds_size)
        .filter(|v| !v.is_empty())
    {
        push_kv_line(lines, "window_size", size_summary);
        added = true;
    }
    added
}

pub(crate) fn summarize_bounds_value(value: &serde_json::Value) -> Option<String> {
    let bounds = value.as_object()?;
    let x = bounds.get("x").and_then(serde_json::Value::as_f64)?;
    let y = bounds.get("y").and_then(serde_json::Value::as_f64)?;
    let width = bounds.get("width").and_then(serde_json::Value::as_f64)?;
    let height = bounds.get("height").and_then(serde_json::Value::as_f64)?;
    Some(format!("{width:.0}x{height:.0} @ {x:.0},{y:.0}"))
}

pub(crate) fn summarize_bounds_size(value: &serde_json::Value) -> Option<String> {
    let bounds = value.as_object()?;
    let width = bounds.get("width").and_then(serde_json::Value::as_f64)?;
    let height = bounds.get("height").and_then(serde_json::Value::as_f64)?;
    Some(format!("{width:.0}x{height:.0}"))
}

pub(crate) fn append_windows_section(lines: &mut Vec<String>, windows: &[serde_json::Value]) {
    append_windows_section_with_title(lines, "Windows", windows);
}

pub(crate) fn append_windows_section_with_title(
    lines: &mut Vec<String>,
    title: &str,
    windows: &[serde_json::Value],
) {
    push_section(lines, title);
    if windows.is_empty() {
        lines.push("None".to_string());
        return;
    }
    for window in windows {
        let Some(obj) = window.as_object() else {
            continue;
        };
        let app = obj
            .get("app")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or("unknown");
        let id = obj
            .get("id")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or("unknown");
        let title = obj
            .get("title")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or("(untitled)");
        let size = obj
            .get("bounds")
            .and_then(summarize_bounds_size)
            .unwrap_or_else(|| "unknown".to_string());
        push_subsection(lines, title);
        push_plain_field_line(lines, "window_id", id);
        push_plain_field_line(lines, "app", app);
        push_plain_field_line(lines, "window_size", size);
    }
}

pub(crate) fn append_compact_windows_section_with_title(
    lines: &mut Vec<String>,
    title: &str,
    windows: &[serde_json::Value],
) {
    push_section(lines, title);
    if windows.is_empty() {
        lines.push("None".to_string());
        return;
    }
    for window in windows {
        let Some(obj) = window.as_object() else {
            continue;
        };
        let app = obj
            .get("app")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or("unknown");
        let title = obj
            .get("title")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or("(untitled)");
        lines.push(format!("- {app}: {title}"));
    }
}

pub(crate) fn to_title_case(value: &str) -> String {
    value
        .split_whitespace()
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<String>>()
        .join(" ")
}
