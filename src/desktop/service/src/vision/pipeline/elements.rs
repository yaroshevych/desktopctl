use super::*;

pub(crate) fn build_window_elements(
    snapshot: &SnapshotPayload,
    rgba: &image::RgbaImage,
    image_path: Option<&Path>,
    window_meta: Option<TokenizeWindowMeta>,
    ax_elements_prefetched: Option<Vec<crate::vision::ax::AxElement>>,
) -> Result<(TokenizeImage, Vec<TokenizeWindow>), AppError> {
    let width = rgba.width();
    let height = rgba.height();
    let mut elements = detect_vision_elements(snapshot, rgba);
    let ax_elements =
        ax_elements_prefetched.unwrap_or_else(|| detect_ax_elements(window_meta.as_ref()));
    let ax_metrics = merge_elements_stage(
        &mut elements,
        window_meta.as_ref(),
        &ax_elements,
        width,
        height,
    );
    finalize_elements_stage(&mut elements);
    if let Some(meta) = window_meta.as_ref() {
        let coord_map = CoordMap::new(meta.bounds.clone(), width, height);
        elements = elements
            .into_iter()
            .filter_map(|mut element| {
                let image_bounds = Bounds {
                    x: element.bbox[0],
                    y: element.bbox[1],
                    width: element.bbox[2],
                    height: element.bbox[3],
                };
                let logical = coord_map.image_to_logical_local_bounds_clamped(&image_bounds)?;
                element.bbox = [logical.x, logical.y, logical.width, logical.height];
                Some(element)
            })
            .collect();
        if meta.include_offscreen_ax {
            append_offscreen_ax_elements(&mut elements, &ax_elements, &meta.bounds);
        }
    }
    trace::log(format_args!(
        "pipeline:tokenize:ax_metrics seen={} added={} replaced={} dropped_bounds={} text_filled={}",
        ax_metrics.ax_seen,
        ax_metrics.ax_added,
        ax_metrics.ax_replaced,
        ax_metrics.ax_dropped_bounds,
        ax_metrics.ax_text_filled
    ));

    let title = window_meta
        .as_ref()
        .and_then(|meta| {
            if meta.title.trim().is_empty() {
                None
            } else {
                Some(meta.title.clone())
            }
        })
        .or_else(|| snapshot.focused_app.clone())
        .unwrap_or_else(|| "active_window".to_string());
    let app = window_meta
        .as_ref()
        .and_then(|meta| meta.app.clone())
        .or_else(|| snapshot.focused_app.clone());
    let os_bounds = window_meta.as_ref().map(|meta| meta.bounds.clone());
    let bounds = os_bounds.clone().unwrap_or(Bounds {
        x: 0.0,
        y: 0.0,
        width: width as f64,
        height: height as f64,
    });
    let window = TokenizeWindow {
        id: window_meta
            .as_ref()
            .map(|meta| meta.id.clone())
            .unwrap_or_else(|| "win_0001".to_string()),
        window_ref: None,
        title,
        app,
        document_url: window_meta
            .as_ref()
            .and_then(|meta| meta.document_url.clone()),
        selected_text: None,
        bounds,
        os_bounds,
        elements,
    };
    let image_meta = TokenizeImage {
        path: image_path
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "<memory>".to_string()),
        width,
        height,
    };
    Ok((image_meta, vec![window]))
}

pub(crate) fn append_offscreen_ax_elements(
    elements: &mut Vec<TokenizeElement>,
    ax_elements: &[crate::vision::ax::AxElement],
    window_bounds: &Bounds,
) {
    let mut offscreen_id_counts = std::collections::HashMap::new();
    let offscreen_ids = ax_elements
        .iter()
        .map(|ax| {
            let actionable = ax
                .text
                .as_deref()
                .map(str::trim)
                .is_some_and(|text| !text.is_empty())
                || ax.checked.is_some()
                || ax.url.is_some();
            actionable.then(|| {
                crate::vision::ax_merge::stable_offscreen_id_for_ax(
                    ax,
                    &ax.bounds,
                    &mut offscreen_id_counts,
                )
            })
        })
        .collect::<Vec<_>>();
    for (index, ax) in ax_elements.iter().enumerate() {
        if rectangles_intersect(&ax.bounds, window_bounds) {
            continue;
        }
        let text = ax
            .text
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty());
        if text.is_none() && ax.checked.is_none() && ax.url.is_none() {
            continue;
        }
        let actionable = ax
            .text
            .as_deref()
            .map(str::trim)
            .is_some_and(|text| !text.is_empty())
            || ax.checked.is_some()
            || ax.url.is_some();
        if !actionable {
            continue;
        }
        let Some(id) = offscreen_ids[index].clone() else {
            continue;
        };
        elements.push(TokenizeElement {
            id,
            kind: String::new(),
            bbox: [
                ax.bounds.x - window_bounds.x,
                ax.bounds.y - window_bounds.y,
                ax.bounds.width,
                ax.bounds.height,
            ],
            has_border: None,
            text: text.map(str::to_string),
            text_truncated: None,
            confidence: None,
            scrollable: matches!(ax.role.as_str(), "AXScrollArea" | "AXScrollBar").then_some(true),
            checked: ax.checked,
            url: ax.url.clone(),
            source: format!("accessibility_ax:{}", ax.role),
        });
    }
}

pub(crate) fn rectangles_intersect(a: &Bounds, b: &Bounds) -> bool {
    a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height
}

pub(crate) fn detect_vision_elements(
    snapshot: &SnapshotPayload,
    rgba: &image::RgbaImage,
) -> Vec<TokenizeElement> {
    let frame = crate::vision::metal_pipeline::process_cpu(rgba);
    let words = crate::vision::text_group::build_words_from_ocr(&snapshot.texts, &frame);
    let lines = crate::vision::text_group::group_words_into_lines(&words);
    let paragraphs = crate::vision::text_group::group_lines_into_paragraphs(&lines);
    let final_fields = crate::vision::text_group::final_text_fields(&lines, &paragraphs);
    let line_bounds: Vec<Bounds> = lines.iter().map(|line| line.bounds.clone()).collect();
    let detected_controls = crate::vision::tokenize_boxes::detect_controls(&frame, &line_bounds);
    build_unified_text_elements(&lines, &final_fields, &detected_controls)
}

pub(crate) fn detect_ax_elements(
    window_meta: Option<&TokenizeWindowMeta>,
) -> Vec<crate::vision::ax::AxElement> {
    let Some(meta) = window_meta else {
        trace::log("pipeline:tokenize:ax_skip reason=missing_window_meta");
        return Vec::new();
    };
    let result = match (meta.pid, meta.native_window_id) {
        (Some(pid), Some(native_window_id)) => {
            trace::log(format_args!(
                "pipeline:tokenize:ax_collect mode=pid_native pid={pid} native_window_id={native_window_id} app={} title=\"{}\" id={}",
                meta.app.as_deref().unwrap_or_default(),
                meta.title,
                meta.id
            ));
            crate::vision::ax::collect_window_elements(
                pid,
                native_window_id,
                meta.capture_bounds.as_ref().or(Some(&meta.bounds)),
                Some(&meta.title),
                meta.include_offscreen_ax,
            )
        }
        #[cfg(target_os = "linux")]
        (Some(pid), None) => {
            trace::log(format_args!(
                "pipeline:tokenize:ax_collect mode=linux_pid_title pid={pid} app={} title=\"{}\" id={}",
                meta.app.as_deref().unwrap_or_default(),
                meta.title,
                meta.id
            ));
            crate::vision::ax::collect_window_elements(
                pid,
                0,
                meta.capture_bounds.as_ref().or(Some(&meta.bounds)),
                Some(&meta.title),
                meta.include_offscreen_ax,
            )
        }
        #[cfg(not(target_os = "linux"))]
        (Some(pid), None) => {
            trace::log(format_args!(
                "pipeline:tokenize:ax_skip reason=target_window_missing_native_id pid={pid} app={} title=\"{}\" id={}",
                meta.app.as_deref().unwrap_or_default(),
                meta.title,
                meta.id
            ));
            return Vec::new();
        }
        (None, Some(native_window_id)) => {
            trace::log(format_args!(
                "pipeline:tokenize:ax_skip reason=background_window_missing_pid window_id={native_window_id} app={} title=\"{}\" id={}",
                meta.app.as_deref().unwrap_or_default(),
                meta.title,
                meta.id
            ));
            return Vec::new();
        }
        _ => crate::vision::ax::collect_frontmost_window_elements(meta.include_offscreen_ax),
    };
    match result {
        Ok(items) => {
            trace::log(format_args!(
                "pipeline:tokenize:ax_collect_ok {}",
                summarize_ax_elements(&items)
            ));
            items
        }
        Err(err) => {
            trace::log(format_args!("pipeline:tokenize:ax_warn {err}"));
            Vec::new()
        }
    }
}

pub(crate) fn summarize_ax_elements(items: &[crate::vision::ax::AxElement]) -> String {
    let mut with_text = 0usize;
    let mut with_bounds = 0usize;
    let mut roles = std::collections::BTreeMap::<&str, usize>::new();
    for item in items {
        if item
            .text
            .as_deref()
            .map(|text| !text.trim().is_empty())
            .unwrap_or(false)
        {
            with_text += 1;
        }
        if item.bounds.width > 0.0 && item.bounds.height > 0.0 {
            with_bounds += 1;
        }
        *roles.entry(item.role.as_str()).or_insert(0) += 1;
    }
    let roles = roles
        .into_iter()
        .take(16)
        .map(|(role, count)| format!("{role}:{count}"))
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "count={} with_text={} with_bounds={} roles=[{}]",
        items.len(),
        with_text,
        with_bounds,
        roles
    )
}

pub(crate) fn merge_elements_stage(
    elements: &mut Vec<TokenizeElement>,
    window_meta: Option<&TokenizeWindowMeta>,
    ax_elements: &[crate::vision::ax::AxElement],
    image_width: u32,
    image_height: u32,
) -> AxMergeMetrics {
    let Some(meta) = window_meta else {
        return AxMergeMetrics::default();
    };
    if ax_elements.is_empty() {
        return AxMergeMetrics::default();
    }
    let coord_map = CoordMap::new(meta.bounds.clone(), image_width, image_height);
    merge_elements(elements, ax_elements, &coord_map)
}

pub(crate) fn finalize_elements_stage(elements: &mut Vec<TokenizeElement>) {
    finalize_elements(elements);
}

pub(crate) fn overlap_area(a: &Bounds, b: &Bounds) -> f64 {
    let ax2 = a.x + a.width;
    let ay2 = a.y + a.height;
    let bx2 = b.x + b.width;
    let by2 = b.y + b.height;
    let ix1 = a.x.max(b.x);
    let iy1 = a.y.max(b.y);
    let ix2 = ax2.min(bx2);
    let iy2 = ay2.min(by2);
    let iw = (ix2 - ix1).max(0.0);
    let ih = (iy2 - iy1).max(0.0);
    iw * ih
}

pub(crate) fn center_inside(inner: &Bounds, outer: &Bounds) -> bool {
    let cx = inner.x + inner.width * 0.5;
    let cy = inner.y + inner.height * 0.5;
    cx >= outer.x && cx <= outer.x + outer.width && cy >= outer.y && cy <= outer.y + outer.height
}

pub(crate) fn build_unified_text_elements(
    lines: &[crate::vision::text_group::TextBox],
    final_fields: &[crate::vision::text_group::TextBox],
    controls: &[crate::vision::tokenize_boxes::DetectedControl],
) -> Vec<TokenizeElement> {
    let mut used_line = vec![false; lines.len()];
    let mut elements: Vec<TokenizeElement> = Vec::new();

    for control in controls {
        let mut best_idx: Option<usize> = None;
        let mut best_score = 0.0f64;
        for (idx, line) in lines.iter().enumerate() {
            if used_line[idx] || line.text.trim().is_empty() {
                continue;
            }
            let line_area = (line.bounds.width * line.bounds.height).max(1.0);
            let overlap_ratio = overlap_area(&line.bounds, &control.bounds) / line_area;
            let in_box = center_inside(&line.bounds, &control.bounds);
            let score = overlap_ratio + if in_box { 0.35 } else { 0.0 };
            if score > best_score {
                best_score = score;
                best_idx = Some(idx);
            }
        }
        if let Some(idx) = best_idx {
            if best_score < 0.30 {
                continue;
            }
            used_line[idx] = true;
            let text = lines[idx].text.trim();
            if text.is_empty() {
                continue;
            }
            elements.push(
                ElementBuilder::new()
                    .kind("")
                    .bbox(control.bounds.clone())
                    .has_border(Some(true))
                    .text(Some(text.to_string()))
                    .confidence(None)
                    .source("sat_control_v1")
                    .build(),
            );
        }
    }

    for field in final_fields {
        let mut overlaps_consumed = false;
        for (idx, line) in lines.iter().enumerate() {
            if !used_line[idx] {
                continue;
            }
            let area = (line.bounds.width * line.bounds.height).max(1.0);
            let ratio = overlap_area(&field.bounds, &line.bounds) / area;
            if ratio >= 0.60 || center_inside(&line.bounds, &field.bounds) {
                overlaps_consumed = true;
                break;
            }
        }
        if overlaps_consumed {
            continue;
        }
        elements.push(
            ElementBuilder::new()
                .kind("")
                .bbox(field.bounds.clone())
                .has_border(None)
                .text(Some(field.text.clone()))
                .confidence(None)
                .source("vision_ocr")
                .build(),
        );
    }
    elements
}
