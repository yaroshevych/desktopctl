use super::*;

pub fn capture_and_update(out_path: Option<PathBuf>) -> Result<CaptureResult, AppError> {
    capture_and_update_internal(out_path, None, None, true)
}

pub fn capture_and_update_active_window(
    out_path: Option<PathBuf>,
    bounds: Bounds,
    focused_app_override: Option<String>,
    lookup_focused_app: bool,
) -> Result<CaptureResult, AppError> {
    capture_and_update_internal(
        out_path,
        Some(bounds),
        focused_app_override,
        lookup_focused_app,
    )
}

pub fn capture_and_update_window(
    out_path: Option<PathBuf>,
    window_id: u32,
    window_bounds: Bounds,
    crop_bounds: Option<Bounds>,
    focused_app_override: Option<String>,
) -> Result<CaptureResult, AppError> {
    trace::log("pipeline:capture_and_update_window:start");
    let capture_started = Instant::now();
    let mut captured = capture_window_png(out_path, window_id, Some(&window_bounds))?;
    let capture_elapsed = capture_started.elapsed().as_millis();
    if capture_elapsed > CAPTURE_BUDGET_MS {
        trace::log(format_args!(
            "perf:warn capture_and_update_window capture_ms={} budget_ms={}",
            capture_elapsed, CAPTURE_BUDGET_MS
        ));
    }
    if let Some(bounds) = crop_bounds.as_ref() {
        crop_window_capture_to_bounds(&mut captured, &window_bounds, bounds)?;
        trace::log(format_args!(
            "pipeline:capture_and_update_window:crop_ok size={}x{}",
            captured.frame.width, captured.frame.height
        ));
    }
    let texts = recognize_text(&captured.image)?;
    let frame = captured.frame;
    let image_path = frame.image_path.clone();
    let image = captured.image;
    let frame_png = Some(Arc::<[u8]>::from(encode_png(&image)?));
    with_state(move |state| {
        let update = state.record_capture_without_diff_baseline(
            frame,
            frame_png,
            focused_app_override,
            texts,
        );
        let event_ids = state.event_ids(update.snapshot.snapshot_id);
        CaptureResult {
            snapshot: update.snapshot,
            image_path,
            image,
            event_ids,
        }
    })
}

pub(crate) fn capture_and_update_internal(
    out_path: Option<PathBuf>,
    crop_bounds: Option<Bounds>,
    focused_app_override: Option<String>,
    lookup_focused_app: bool,
) -> Result<CaptureResult, AppError> {
    trace::log("pipeline:capture_and_update:start");
    let capture_started = Instant::now();
    let mut captured = capture_screen_png(out_path)?;
    let capture_elapsed = capture_started.elapsed().as_millis();
    if capture_elapsed > CAPTURE_BUDGET_MS {
        trace::log(format_args!(
            "perf:warn capture_and_update capture_ms={} budget_ms={}",
            capture_elapsed, CAPTURE_BUDGET_MS
        ));
    }
    if let Some(bounds) = crop_bounds.as_ref() {
        crop_capture_to_bounds(&mut captured, bounds)?;
        trace::log(format_args!(
            "pipeline:capture_and_update:active_window_crop_ok size={}x{}",
            captured.frame.width, captured.frame.height
        ));
    }
    if let Some(path) = captured.frame.image_path.as_ref() {
        trace::log(format_args!(
            "pipeline:capture_and_update:capture_ok path={} size={}x{}",
            path.display(),
            captured.frame.width,
            captured.frame.height
        ));
    } else {
        trace::log(format_args!(
            "pipeline:capture_and_update:capture_ok path=<memory> size={}x{}",
            captured.frame.width, captured.frame.height
        ));
    }
    let thumb = thumbnail_from_rgba(&captured.image, 96, 54);
    trace::log("pipeline:capture_and_update:thumb_ok");
    let ocr_started = Instant::now();
    let texts = recognize_text(&captured.image)?;
    let ocr_elapsed = ocr_started.elapsed().as_millis();
    if ocr_elapsed > OCR_BUDGET_MS {
        trace::log(format_args!(
            "perf:warn capture_and_update ocr_ms={} budget_ms={}",
            ocr_elapsed, OCR_BUDGET_MS
        ));
    }
    trace::log(format_args!(
        "pipeline:capture_and_update:ocr_ok texts={}",
        texts.len()
    ));
    let focused_app = if lookup_focused_app {
        focused_app_override.or_else(focused_app_name)
    } else {
        focused_app_override
    };
    let frame = captured.frame;
    let image_path = frame.image_path.clone();
    let image = captured.image;
    let frame_png = Some(Arc::<[u8]>::from(encode_png(&image)?));

    with_state(move |state| {
        let roi = state
            .latest_thumbnail()
            .and_then(|prev| diff_region(prev, &thumb, 8))
            .map(|region| {
                upscale_region(region, frame.width, frame.height, thumb.width, thumb.height)
            });

        let update = state.record_capture(frame, frame_png, thumb, focused_app, texts, roi);
        trace::log(format_args!(
            "pipeline:capture_and_update:recorded snapshot_id={} event_id={}",
            update.snapshot.snapshot_id, update.event_id
        ));
        let event_ids = state.event_ids(update.snapshot.snapshot_id);

        CaptureResult {
            snapshot: update.snapshot,
            image_path,
            image,
            event_ids,
        }
    })
}

pub(crate) fn crop_capture_to_bounds(
    captured: &mut crate::vision::types::CapturedImage,
    bounds: &Bounds,
) -> Result<(), AppError> {
    let image_width = captured.image.width();
    let image_height = captured.image.height();
    let (x, y, width, height) = window_crop_rect(
        image_width,
        image_height,
        captured.frame.width,
        captured.frame.height,
        bounds,
    )
    .ok_or_else(|| {
        AppError::target_not_found("active window bounds are outside the captured display area")
    })?;
    let cropped = crop_imm(&captured.image, x, y, width, height).to_image();
    captured.image = cropped;
    captured.frame.width = width;
    captured.frame.height = height;
    if let Some(path) = captured.frame.image_path.as_ref() {
        captured
            .image
            .save_with_format(path, ImageFormat::Png)
            .map_err(|err| {
                AppError::backend_unavailable(format!(
                    "failed to write active-window capture image: {err}"
                ))
            })?;
    }
    Ok(())
}

pub(crate) fn crop_window_capture_to_bounds(
    captured: &mut crate::vision::types::CapturedImage,
    capture_bounds: &Bounds,
    target_bounds: &Bounds,
) -> Result<(), AppError> {
    let image_width = captured.image.width();
    let image_height = captured.image.height();
    let (x, y, width, height) =
        window_capture_crop_rect(image_width, image_height, capture_bounds, target_bounds)
            .ok_or_else(|| {
                AppError::target_not_found(
                    "target region bounds are outside the captured window area",
                )
            })?;
    let cropped = crop_imm(&captured.image, x, y, width, height).to_image();
    captured.image = cropped;
    captured.frame.width = width;
    captured.frame.height = height;
    if let Some(path) = captured.frame.image_path.as_ref() {
        captured
            .image
            .save_with_format(path, ImageFormat::Png)
            .map_err(|err| {
                AppError::backend_unavailable(format!(
                    "failed to write cropped window capture image: {err}"
                ))
            })?;
    }
    Ok(())
}

pub(crate) fn window_capture_crop_rect(
    image_width: u32,
    image_height: u32,
    capture_bounds: &Bounds,
    target_bounds: &Bounds,
) -> Option<(u32, u32, u32, u32)> {
    if capture_bounds.width <= 0.0
        || capture_bounds.height <= 0.0
        || target_bounds.width <= 0.0
        || target_bounds.height <= 0.0
    {
        return None;
    }
    let target_right = target_bounds.x + target_bounds.width;
    let target_bottom = target_bounds.y + target_bounds.height;
    let capture_right = capture_bounds.x + capture_bounds.width;
    let capture_bottom = capture_bounds.y + capture_bounds.height;
    if target_bounds.x < capture_bounds.x
        || target_bounds.y < capture_bounds.y
        || target_right > capture_right
        || target_bottom > capture_bottom
    {
        return None;
    }
    let local_bounds = Bounds {
        x: target_bounds.x - capture_bounds.x,
        y: target_bounds.y - capture_bounds.y,
        width: target_bounds.width,
        height: target_bounds.height,
    };
    let mapper = CoordMap::new(
        Bounds {
            x: 0.0,
            y: 0.0,
            width: capture_bounds.width,
            height: capture_bounds.height,
        },
        image_width,
        image_height,
    );
    mapper.logical_to_image_rect_u32(&local_bounds)
}

pub(crate) fn window_crop_rect(
    image_width: u32,
    image_height: u32,
    logical_width: u32,
    logical_height: u32,
    bounds: &Bounds,
) -> Option<(u32, u32, u32, u32)> {
    if logical_width == 0 || logical_height == 0 {
        return None;
    }
    let mapper = CoordMap::new(
        Bounds {
            x: 0.0,
            y: 0.0,
            width: logical_width as f64,
            height: logical_height as f64,
        },
        image_width,
        image_height,
    );
    mapper.logical_to_image_rect_u32(bounds)
}
