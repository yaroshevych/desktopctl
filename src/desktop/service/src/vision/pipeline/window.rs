use super::*;

pub fn latest_snapshot() -> Result<Option<SnapshotPayload>, AppError> {
    with_state(|state| state.latest_snapshot())
}

pub fn latest_frame_png() -> Result<Option<Arc<[u8]>>, AppError> {
    with_state(|state| state.latest_frame_png())
}

pub fn tokenize_window(window_meta: TokenizeWindowMeta) -> Result<TokenizePayload, AppError> {
    tokenize_window_internal(window_meta, true)
}

pub fn collect_ax_elements_fresh(
    window_meta: &TokenizeWindowMeta,
) -> Vec<crate::vision::ax::AxElement> {
    detect_ax_elements(Some(window_meta))
}

pub(crate) fn tokenize_window_internal(
    window_meta: TokenizeWindowMeta,
    allow_cache: bool,
) -> Result<TokenizePayload, AppError> {
    let tokenize_started = Instant::now();
    trace::log(format_args!(
        "pipeline:tokenize:start target_id={} native_window_id={:?} include_offscreen_ax={} allow_cache={}",
        window_meta.id, window_meta.native_window_id, window_meta.include_offscreen_ax, allow_cache
    ));
    let cache_key = tokenize_cache_key(&window_meta);
    let capture_started = Instant::now();
    let captured = if let (Some(native_window_id), Some(capture_bounds)) = (
        window_meta.native_window_id,
        window_meta.capture_bounds.as_ref(),
    ) {
        trace::log(format_args!(
            "pipeline:tokenize:capture_start mode=window native_window_id={native_window_id}"
        ));
        let mut captured = capture_window_png(None, native_window_id, Some(capture_bounds))?;
        crop_window_capture_to_bounds(&mut captured, capture_bounds, &window_meta.bounds)?;
        trace::log(format_args!(
            "pipeline:tokenize:capture_done mode=window width={} height={}",
            captured.image.width(),
            captured.image.height()
        ));
        captured
    } else {
        trace::log("pipeline:tokenize:capture_start mode=screen");
        let mut captured = capture_screen_png(None)?;
        trace::log(format_args!(
            "pipeline:tokenize:capture_done mode=screen width={} height={}",
            captured.image.width(),
            captured.image.height()
        ));
        trace::log("pipeline:tokenize:crop_start mode=screen");
        crop_capture_to_bounds(&mut captured, &window_meta.bounds)?;
        trace::log(format_args!(
            "pipeline:tokenize:crop_done mode=screen width={} height={}",
            captured.image.width(),
            captured.image.height()
        ));
        captured
    };
    let capture_elapsed = capture_started.elapsed().as_millis();
    if capture_elapsed > CAPTURE_BUDGET_MS {
        trace::log(format_args!(
            "perf:warn tokenize_window capture_ms={} budget_ms={}",
            capture_elapsed, CAPTURE_BUDGET_MS
        ));
    }
    let thumb = thumbnail_from_rgba(&captured.image, 96, 54);
    let fingerprint = frame_fingerprint(&captured.image);

    if allow_cache && !window_meta.include_offscreen_ax {
        if let Some(cached_payload) = with_state(|state| {
            state.cached_tokenize_payload_if_fingerprint(&cache_key, fingerprint)
        })? {
            trace::log(format_args!(
                "pipeline:tokenize:cache_hit target_id={} elapsed_ms={}",
                window_meta.id,
                tokenize_started.elapsed().as_millis()
            ));
            return Ok((*cached_payload).clone());
        }
    }
    trace::log(format_args!(
        "pipeline:tokenize:cache_miss target_id={} elapsed_ms={}",
        window_meta.id,
        tokenize_started.elapsed().as_millis()
    ));

    let ax_meta = window_meta.clone();
    let ax_started = Instant::now();
    trace::log(format_args!(
        "pipeline:tokenize:ax_spawn_start target_id={}",
        window_meta.id
    ));
    let ax_handle = thread::spawn(move || detect_ax_elements(Some(&ax_meta)));
    trace::log(format_args!(
        "pipeline:tokenize:ax_spawned target_id={} elapsed_ms={}",
        window_meta.id,
        ax_started.elapsed().as_millis()
    ));
    let ocr_started = Instant::now();
    trace::log(format_args!(
        "pipeline:tokenize:ocr_start target_id={}",
        window_meta.id
    ));
    let texts = recognize_text(&captured.image)?;
    let ocr_elapsed = ocr_started.elapsed().as_millis();
    trace::log(format_args!(
        "pipeline:tokenize:ocr_done target_id={} elapsed_ms={} texts={}",
        window_meta.id,
        ocr_elapsed,
        texts.len()
    ));
    if ocr_elapsed > OCR_BUDGET_MS {
        trace::log(format_args!(
            "perf:warn tokenize_window ocr_ms={} budget_ms={}",
            ocr_elapsed, OCR_BUDGET_MS
        ));
    }
    let ax_join_started = Instant::now();
    trace::log(format_args!(
        "pipeline:tokenize:ax_join_start target_id={} worker_elapsed_ms={}",
        window_meta.id,
        ax_started.elapsed().as_millis()
    ));
    let ax_elements = ax_handle.join().unwrap_or_else(|panic| {
        let reason = panic
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| panic.downcast_ref::<String>().map(String::as_str))
            .unwrap_or("<non-string panic>");
        trace::log(format_args!(
            "pipeline:tokenize:ax_thread_panic reason={reason}"
        ));
        Vec::new()
    });
    trace::log(format_args!(
        "pipeline:tokenize:ax_join_done target_id={} elapsed_ms={} elements={}",
        window_meta.id,
        ax_join_started.elapsed().as_millis(),
        ax_elements.len()
    ));
    let frame = captured.frame;
    let image = captured.image;
    let image_path = frame.image_path.clone();
    let focused_app = window_meta.app.clone();
    let update_diff_baseline = window_meta.native_window_id.is_none();
    let thumb_for_record = thumb.clone();
    let frame_png = Some(Arc::<[u8]>::from(encode_png(&image)?));
    let capture = with_state(move |state| {
        let roi = state
            .latest_thumbnail()
            .and_then(|prev| diff_region(prev, &thumb_for_record, 8))
            .map(|region| {
                upscale_region(
                    region,
                    frame.width,
                    frame.height,
                    thumb_for_record.width,
                    thumb_for_record.height,
                )
            });

        let update = if update_diff_baseline {
            state.record_capture(frame, frame_png, thumb_for_record, focused_app, texts, roi)
        } else {
            state.record_capture_without_diff_baseline(frame, frame_png, focused_app, texts)
        };
        trace::log(format_args!(
            "pipeline:tokenize:window_recorded snapshot_id={} event_id={}",
            update.snapshot.snapshot_id, update.event_id
        ));
        let event_ids = state.event_ids(update.snapshot.snapshot_id);

        CaptureResult {
            snapshot: update.snapshot,
            image_path,
            image,
            event_ids,
        }
    })?;

    let payload = tokenize_from_snapshot(
        capture.snapshot,
        &capture.image,
        capture.image_path.as_deref(),
        Some(window_meta.clone()),
        Some(ax_elements),
    )?;
    let payload_arc = std::sync::Arc::new(payload);
    remember_all_tokenization(&window_meta, &payload_arc)?;
    if allow_cache && !window_meta.include_offscreen_ax {
        with_state(|state| {
            state.update_tokenize_cache(cache_key, fingerprint, std::sync::Arc::clone(&payload_arc))
        })?;
    }
    let payload = std::sync::Arc::try_unwrap(payload_arc).unwrap_or_else(|arc| (*arc).clone());
    let total_elapsed = tokenize_started.elapsed().as_millis();
    trace::log(format_args!(
        "pipeline:tokenize:done target_id={} total_ms={} elements={}",
        window_meta.id,
        total_elapsed,
        payload
            .windows
            .iter()
            .map(|window| window.elements.len())
            .sum::<usize>()
    ));
    if total_elapsed > TOKENIZE_BUDGET_MS {
        trace::log(format_args!(
            "perf:warn tokenize_window total_ms={} budget_ms={}",
            total_elapsed, TOKENIZE_BUDGET_MS
        ));
    }
    Ok(payload)
}

pub(crate) fn frame_fingerprint(image: &image::RgbaImage) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    image.width().hash(&mut hasher);
    image.height().hash(&mut hasher);
    image.as_raw().hash(&mut hasher);
    hasher.finish()
}

pub(crate) fn tokenize_cache_key(meta: &TokenizeWindowMeta) -> String {
    let capture_bounds = meta
        .capture_bounds
        .as_ref()
        .map(format_bounds_for_cache_key)
        .unwrap_or_else(|| "-".to_string());
    format!(
        "{}|{}|{}|document={}|pid={}|bounds={}|capture_bounds={}|native={:?}|all={}",
        meta.id,
        meta.title,
        meta.app.as_deref().unwrap_or_default(),
        meta.document_url.as_deref().unwrap_or_default(),
        meta.pid
            .map(|pid| pid.to_string())
            .unwrap_or_else(|| "-".to_string()),
        format_bounds_for_cache_key(&meta.bounds),
        capture_bounds,
        meta.native_window_id,
        meta.include_offscreen_ax
    )
}

pub(crate) fn tokenize_target_key(meta: &TokenizeWindowMeta) -> String {
    format!(
        "{}|pid={}|native={:?}|document={}|bounds={}",
        meta.id,
        meta.pid
            .map(|pid| pid.to_string())
            .unwrap_or_else(|| "-".to_string()),
        meta.native_window_id,
        meta.document_url.as_deref().unwrap_or_default(),
        format_bounds_for_cache_key(&meta.bounds)
    )
}

pub(crate) fn remember_all_tokenization(
    meta: &TokenizeWindowMeta,
    payload: &TokenizePayload,
) -> Result<(), AppError> {
    if !meta.include_offscreen_ax {
        return Ok(());
    }
    if !target_key_is_stable(meta) {
        return Ok(());
    }
    let offscreen_ids = payload
        .windows
        .iter()
        .flat_map(|window| window.elements.iter())
        .filter(|element| element.source.starts_with("accessibility_ax:"))
        .filter(|element| {
            let [x, y, width, height] = element.bbox;
            !(x < meta.bounds.width
                && 0.0 < x + width
                && y < meta.bounds.height
                && 0.0 < y + height)
        })
        .map(|element| element.id.clone())
        .collect();
    with_state(|state| state.remember_all_tokenization(tokenize_target_key(meta), offscreen_ids))
}

pub(crate) fn target_key_is_stable(meta: &TokenizeWindowMeta) -> bool {
    meta.id != "frontmost:1" || meta.pid.is_some() || meta.native_window_id.is_some()
}

pub(crate) fn format_bounds_for_cache_key(bounds: &Bounds) -> String {
    format!(
        "{:.0}:{:.0}:{:.0}:{:.0}",
        bounds.x, bounds.y, bounds.width, bounds.height
    )
}

pub fn tokenize_screenshot(
    screenshot_path: &Path,
    window_meta: Option<TokenizeWindowMeta>,
    region: Option<&Bounds>,
) -> Result<TokenizePayload, AppError> {
    let tokenize_started = Instant::now();
    let mut rgba = image::open(screenshot_path)
        .map_err(|err| {
            AppError::invalid_argument(format!(
                "failed to open screenshot {}: {err}",
                screenshot_path.display()
            ))
        })?
        .to_rgba8();
    if let Some(region) = region {
        let (x, y, width, height) =
            screenshot_region_crop_rect(rgba.width(), rgba.height(), region).ok_or_else(|| {
                AppError::invalid_argument(format!(
                    "tokenize --region ({:.0},{:.0},{:.0},{:.0}) exceeds screenshot bounds {}x{}",
                    region.x,
                    region.y,
                    region.width,
                    region.height,
                    rgba.width(),
                    rgba.height()
                ))
            })?;
        rgba = crop_imm(&rgba, x, y, width, height).to_image();
    }
    let width = rgba.width();
    let height = rgba.height();
    let ocr_started = Instant::now();
    let texts = recognize_text(&rgba)?;
    let ocr_elapsed = ocr_started.elapsed().as_millis();
    if ocr_elapsed > OCR_BUDGET_MS {
        trace::log(format_args!(
            "perf:warn tokenize_screenshot ocr_ms={} budget_ms={}",
            ocr_elapsed, OCR_BUDGET_MS
        ));
    }
    let snapshot = SnapshotPayload {
        snapshot_id: now_millis() as u64,
        timestamp: now_millis().to_string(),
        display: SnapshotDisplay {
            id: 1,
            width,
            height,
            scale: 1.0,
        },
        focused_app: window_meta.as_ref().and_then(|meta| meta.app.clone()),
        texts,
    };
    let payload =
        tokenize_from_snapshot(snapshot, &rgba, Some(screenshot_path), window_meta, None)?;
    let total_elapsed = tokenize_started.elapsed().as_millis();
    if total_elapsed > TOKENIZE_BUDGET_MS {
        trace::log(format_args!(
            "perf:warn tokenize_screenshot total_ms={} budget_ms={}",
            total_elapsed, TOKENIZE_BUDGET_MS
        ));
    }
    Ok(payload)
}

pub(crate) fn screenshot_region_crop_rect(
    image_width: u32,
    image_height: u32,
    region: &Bounds,
) -> Option<(u32, u32, u32, u32)> {
    if region.width <= 0.0 || region.height <= 0.0 || region.x < 0.0 || region.y < 0.0 {
        return None;
    }
    let x = region.x.round() as u32;
    let y = region.y.round() as u32;
    let width = region.width.round() as u32;
    let height = region.height.round() as u32;
    if width == 0 || height == 0 {
        return None;
    }
    let right = x.checked_add(width)?;
    let bottom = y.checked_add(height)?;
    if right > image_width || bottom > image_height {
        return None;
    }
    Some((x, y, width, height))
}

pub(crate) fn encode_png(image: &image::RgbaImage) -> Result<Vec<u8>, AppError> {
    let mut out = Vec::new();
    PngEncoder::new(&mut out)
        .write_image(
            image.as_raw(),
            image.width(),
            image.height(),
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|err| AppError::internal(format!("failed to encode frame png: {err}")))?;
    Ok(out)
}

pub(crate) fn tokenize_from_snapshot(
    snapshot: SnapshotPayload,
    rgba: &image::RgbaImage,
    image_path: Option<&Path>,
    window_meta: Option<TokenizeWindowMeta>,
    ax_elements: Option<Vec<crate::vision::ax::AxElement>>,
) -> Result<TokenizePayload, AppError> {
    let raw_tokens: Vec<TokenEntry> = snapshot
        .texts
        .iter()
        .enumerate()
        .map(|(idx, text)| TokenEntry {
            n: (idx + 1) as u32,
            text: text.text.clone(),
            bounds: text.bounds.clone(),
            confidence: text.confidence,
        })
        .collect();
    let snapshot_id = snapshot.snapshot_id;
    let timestamp = snapshot.timestamp.clone();
    let truncated = ax_elements
        .as_ref()
        .is_some_and(|elements| elements.iter().any(|element| element.truncated));
    let (image_meta, windows) =
        build_window_elements(&snapshot, rgba, image_path, window_meta, ax_elements)?;
    let token_count = raw_tokens.len();
    with_state(|state| state.replace_token_map(raw_tokens))?;
    trace::log(format_args!(
        "pipeline:tokenize:ok snapshot_id={} tokens={}",
        snapshot_id, token_count
    ));
    Ok(TokenizePayload {
        snapshot_id,
        timestamp,
        image: Some(image_meta),
        windows,
        truncated,
    })
}
