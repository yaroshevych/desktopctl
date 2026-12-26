use super::*;

pub fn write_tokenize_overlay(
    payload: &TokenizePayload,
    out_path: &std::path::Path,
) -> Result<(), AppError> {
    let image_meta = payload.image.as_ref().ok_or_else(|| {
        AppError::invalid_argument("token payload does not include image metadata")
    })?;
    if image_meta.path == "<memory>" {
        return Err(AppError::invalid_argument(
            "token payload image is in-memory; re-run with --screenshot or --overlay source path",
        ));
    }
    let source_path = std::path::Path::new(&image_meta.path);
    let base = image::open(source_path).map_err(|err| {
        AppError::backend_unavailable(format!(
            "failed to open tokenize source image {}: {err}",
            source_path.display()
        ))
    })?;
    let mut canvas = base.to_rgba8();

    for window in &payload.windows {
        let window_outline = overlay_bounds_to_image_space(
            Bounds {
                x: 0.0,
                y: 0.0,
                width: window
                    .os_bounds
                    .as_ref()
                    .map(|b| b.width)
                    .unwrap_or(window.bounds.width),
                height: window
                    .os_bounds
                    .as_ref()
                    .map(|b| b.height)
                    .unwrap_or(window.bounds.height),
            },
            window,
            image_meta,
        );
        draw_bounds_outline(&mut canvas, &window_outline, Rgba([255, 255, 255, 255]), 2);
        let bordered: Vec<Bounds> = window
            .elements
            .iter()
            .filter(|e| e.has_border.unwrap_or(false))
            .map(|e| {
                overlay_bounds_to_image_space(
                    Bounds {
                        x: e.bbox[0],
                        y: e.bbox[1],
                        width: e.bbox[2],
                        height: e.bbox[3],
                    },
                    window,
                    image_meta,
                )
            })
            .collect();
        for element in &window.elements {
            let bounds = overlay_bounds_to_image_space(
                Bounds {
                    x: element.bbox[0],
                    y: element.bbox[1],
                    width: element.bbox[2],
                    height: element.bbox[3],
                },
                window,
                image_meta,
            );
            if !element.has_border.unwrap_or(false)
                && (element.kind.is_empty() || element.kind == "text" || element.text.is_some())
                && bordered
                    .iter()
                    .any(|outer| should_suppress_inner_text_overlay(&bounds, outer))
            {
                continue;
            }
            let color = if element.source.starts_with("accessibility_ax:") {
                Rgba([0, 255, 255, 255])
            } else if element.has_border.unwrap_or(false) {
                Rgba([255, 0, 0, 255])
            } else {
                match element.kind.as_str() {
                    "" | "text" => Rgba([0, 190, 0, 255]),
                    "box" => Rgba([40, 120, 255, 255]),
                    "glyph" => Rgba([255, 220, 0, 255]),
                    _ if element.text.is_some() => Rgba([0, 190, 0, 255]),
                    _ => Rgba([220, 220, 220, 255]),
                }
            };
            draw_bounds_outline(&mut canvas, &bounds, color, 1);
        }
    }

    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent).map_err(|err| {
            AppError::backend_unavailable(format!(
                "failed to create tokenize overlay dir {}: {err}",
                parent.display()
            ))
        })?;
    }
    canvas
        .save_with_format(out_path, ImageFormat::Png)
        .map_err(|err| {
            AppError::backend_unavailable(format!(
                "failed to write tokenize overlay {}: {err}",
                out_path.display()
            ))
        })?;
    Ok(())
}

pub(crate) fn overlay_bounds_to_image_space(
    bounds: Bounds,
    window: &TokenizeWindow,
    image_meta: &TokenizeImage,
) -> Bounds {
    let Some(os) = window.os_bounds.as_ref() else {
        return bounds;
    };
    let sx = image_meta.width as f64 / os.width.max(1.0);
    let sy = image_meta.height as f64 / os.height.max(1.0);
    Bounds {
        x: bounds.x * sx,
        y: bounds.y * sy,
        width: bounds.width * sx,
        height: bounds.height * sy,
    }
}

pub(crate) fn draw_bounds_outline(
    image: &mut image::RgbaImage,
    bounds: &Bounds,
    color: Rgba<u8>,
    thickness: u32,
) {
    if bounds.width <= 0.0 || bounds.height <= 0.0 {
        return;
    }
    let w = image.width() as i32;
    let h = image.height() as i32;
    let x0 = bounds.x.floor() as i32;
    let y0 = bounds.y.floor() as i32;
    let x1 = (bounds.x + bounds.width).ceil() as i32 - 1;
    let y1 = (bounds.y + bounds.height).ceil() as i32 - 1;
    if x1 < 0 || y1 < 0 || x0 >= w || y0 >= h {
        return;
    }

    let t = thickness.max(1) as i32;
    for offset in 0..t {
        let lx = (x0 + offset).clamp(0, w - 1);
        let rx = (x1 - offset).clamp(0, w - 1);
        let ty = (y0 + offset).clamp(0, h - 1);
        let by = (y1 - offset).clamp(0, h - 1);
        if lx > rx || ty > by {
            continue;
        }
        for x in lx..=rx {
            image.put_pixel(x as u32, ty as u32, color);
            image.put_pixel(x as u32, by as u32, color);
        }
        for y in ty..=by {
            image.put_pixel(lx as u32, y as u32, color);
            image.put_pixel(rx as u32, y as u32, color);
        }
    }
}

pub(crate) fn should_suppress_inner_text_overlay(inner: &Bounds, outer: &Bounds) -> bool {
    let inner_area = (inner.width * inner.height).max(1.0);
    let overlap = overlap_area(inner, outer);
    let center_in = center_inside(inner, outer);
    let mostly_inside = overlap / inner_area >= 0.75;
    let clearly_smaller = outer.width >= inner.width + 8.0 && outer.height >= inner.height + 8.0;
    center_in && mostly_inside && clearly_smaller
}

pub(crate) fn focused_app_name() -> Option<String> {
    let script =
        r#"tell application "System Events" to get name of first process whose frontmost is true"#;
    let output = ProcessCommand::new("osascript")
        .arg("-e")
        .arg(script)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let value = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if value.is_empty() { None } else { Some(value) }
}
