
use std::path::PathBuf;

use desktop_core::protocol::{
    Bounds, SnapshotDisplay, SnapshotPayload, SnapshotText, TokenizeElement, TokenizeImage,
    TokenizePayload, TokenizeWindow,
};
use image::{Rgba, RgbaImage};

use super::{
    TokenizeWindowMeta, append_offscreen_ax_elements, build_window_elements, detect_ax_elements,
    tokenize_cache_key, tokenize_target_key, window_capture_crop_rect, window_crop_rect,
    write_tokenize_overlay,
};

fn golden_fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/golden")
        .join(name)
}

#[test]
fn window_crop_rect_scales_from_logical_to_pixels() {
    let bounds = Bounds {
        x: 50.0,
        y: 30.0,
        width: 200.0,
        height: 100.0,
    };
    // Image is 2x logical dimensions.
    let rect = window_crop_rect(2000, 1200, 1000, 600, &bounds).expect("rect");
    assert_eq!(rect, (100, 60, 400, 200));
}

#[test]
fn window_crop_rect_clamps_to_image_edges() {
    let bounds = Bounds {
        x: 900.0,
        y: 500.0,
        width: 300.0,
        height: 200.0,
    };
    let rect = window_crop_rect(1000, 600, 1000, 600, &bounds).expect("rect");
    assert_eq!(rect, (900, 500, 100, 100));
}

#[test]
fn window_capture_crop_rect_maps_absolute_region_into_window_image() {
    let capture_bounds = Bounds {
        x: 300.0,
        y: 120.0,
        width: 800.0,
        height: 600.0,
    };
    let target_bounds = Bounds {
        x: 500.0,
        y: 270.0,
        width: 100.0,
        height: 80.0,
    };
    let rect = window_capture_crop_rect(1600, 1200, &capture_bounds, &target_bounds).expect("rect");
    assert_eq!(rect, (400, 300, 200, 160));
}

#[test]
fn window_capture_crop_rect_rejects_region_outside_window() {
    let capture_bounds = Bounds {
        x: 300.0,
        y: 120.0,
        width: 800.0,
        height: 600.0,
    };
    let target_bounds = Bounds {
        x: 250.0,
        y: 160.0,
        width: 100.0,
        height: 80.0,
    };
    assert!(window_capture_crop_rect(1600, 1200, &capture_bounds, &target_bounds).is_none());
}

#[test]
fn build_window_elements_emits_bordered_text_entries() {
    let image_path = std::env::temp_dir().join(format!(
        "desktopctl-tokenize-test-{}.png",
        std::process::id()
    ));
    let mut image = RgbaImage::from_pixel(220, 140, Rgba([240, 240, 240, 255]));
    for y in 40..100 {
        for x in 40..180 {
            if x == 40 || x == 179 || y == 40 || y == 99 {
                image.put_pixel(x, y, Rgba([60, 60, 60, 255]));
            }
        }
    }
    image.save(&image_path).expect("write test image");

    let snapshot = SnapshotPayload {
        snapshot_id: 1,
        timestamp: "t".to_string(),
        display: SnapshotDisplay {
            id: 1,
            width: 220,
            height: 140,
            scale: 1.0,
        },
        focused_app: Some("TestApp".to_string()),
        texts: vec![SnapshotText {
            text: "Hello".to_string(),
            bounds: Bounds {
                x: 56.0,
                y: 56.0,
                width: 48.0,
                height: 18.0,
            },
            confidence: 0.93,
        }],
    };

    let window_meta = TokenizeWindowMeta {
        include_offscreen_ax: false,
        id: "pid:7".to_string(),
        title: "Sample".to_string(),
        app: Some("TestApp".to_string()),
        document_url: None,
        bounds: Bounds {
            x: 150.0,
            y: 90.0,
            width: 220.0,
            height: 140.0,
        },
        pid: None,
        native_window_id: None,
        capture_bounds: None,
    };
    let (meta, windows) = build_window_elements(
        &snapshot,
        &image,
        Some(&image_path),
        Some(window_meta),
        None,
    )
    .expect("build windows");
    assert_eq!(meta.width, 220);
    assert_eq!(meta.height, 140);
    assert_eq!(windows.len(), 1);
    assert_eq!(windows[0].id, "pid:7");
    assert_eq!(windows[0].title, "Sample");
    assert_eq!(windows[0].app.as_deref(), Some("TestApp"));
    assert!(windows[0].os_bounds.is_some());
    let elements = &windows[0].elements;
    assert!(elements.iter().any(|e| e.text.is_some()));
    assert!(
        elements
            .iter()
            .any(|e| e.has_border == Some(true) && e.text.is_some())
    );

    let _ = std::fs::remove_file(&image_path);
}

#[test]
fn build_window_elements_is_deterministic_for_same_input() {
    let image_path = std::env::temp_dir().join(format!(
        "desktopctl-tokenize-determinism-{}.png",
        std::process::id()
    ));
    let mut image = RgbaImage::from_pixel(240, 150, Rgba([22, 22, 24, 255]));
    for y in 22..120 {
        for x in 32..208 {
            if x == 32 || x == 207 || y == 22 || y == 119 {
                image.put_pixel(x, y, Rgba([228, 228, 228, 255]));
            }
        }
    }
    image.save(&image_path).expect("write test image");

    let snapshot = SnapshotPayload {
        snapshot_id: 5,
        timestamp: "t".to_string(),
        display: SnapshotDisplay {
            id: 1,
            width: 240,
            height: 150,
            scale: 1.0,
        },
        focused_app: Some("Determinism".to_string()),
        texts: vec![SnapshotText {
            text: "Allow".to_string(),
            bounds: Bounds {
                x: 60.0,
                y: 58.0,
                width: 46.0,
                height: 16.0,
            },
            confidence: 0.97,
        }],
    };
    let window_meta = TokenizeWindowMeta {
        include_offscreen_ax: false,
        id: "abc:1".to_string(),
        title: "Determinism".to_string(),
        app: Some("Determinism".to_string()),
        document_url: None,
        bounds: Bounds {
            x: 400.0,
            y: 200.0,
            width: 240.0,
            height: 150.0,
        },
        pid: None,
        native_window_id: None,
        capture_bounds: None,
    };
    let (_, run_a) = build_window_elements(
        &snapshot,
        &image,
        Some(&image_path),
        Some(window_meta.clone()),
        None,
    )
    .expect("run a");
    let (_, run_b) = build_window_elements(
        &snapshot,
        &image,
        Some(&image_path),
        Some(window_meta),
        None,
    )
    .expect("run b");
    let a = serde_json::to_value(&run_a).expect("json a");
    let b = serde_json::to_value(&run_b).expect("json b");
    assert_eq!(a, b, "window elements must be deterministic across runs");

    let _ = std::fs::remove_file(&image_path);
}

#[test]
fn write_tokenize_overlay_writes_png() {
    let source_path = std::env::temp_dir().join(format!(
        "desktopctl-tokenize-overlay-source-{}.png",
        std::process::id()
    ));
    let overlay_path = std::env::temp_dir().join(format!(
        "desktopctl-tokenize-overlay-out-{}.png",
        std::process::id()
    ));

    let mut image = RgbaImage::from_pixel(180, 120, Rgba([240, 240, 240, 255]));
    for y in 28..92 {
        for x in 24..156 {
            if x == 24 || x == 155 || y == 28 || y == 91 {
                image.put_pixel(x, y, Rgba([30, 30, 30, 255]));
            }
        }
    }
    image.save(&source_path).expect("write source");

    let payload = TokenizePayload {
        snapshot_id: 1,
        timestamp: "1".to_string(),
        image: Some(TokenizeImage {
            path: source_path.display().to_string(),
            width: 180,
            height: 120,
        }),
        windows: vec![TokenizeWindow {
            id: "win_0001".to_string(),
            window_ref: None,
            title: "Sample".to_string(),
            app: Some("Sample".to_string()),
            document_url: None,
            selected_text: None,
            bounds: Bounds {
                x: 0.0,
                y: 0.0,
                width: 180.0,
                height: 120.0,
            },
            os_bounds: None,
            elements: vec![
                TokenizeElement {
                    id: "text_0001".to_string(),
                    kind: "text".to_string(),
                    bbox: [40.0, 40.0, 40.0, 16.0],
                    has_border: None,
                    text: Some("Hello".to_string()),
                    text_truncated: None,
                    confidence: Some(0.99),
                    scrollable: None,
                    checked: None,
                    url: None,
                    source: "vision_ocr".to_string(),
                },
                TokenizeElement {
                    id: "text_0002".to_string(),
                    kind: "text".to_string(),
                    bbox: [30.0, 34.0, 120.0, 56.0],
                    has_border: Some(true),
                    text: Some("Allow".to_string()),
                    text_truncated: None,
                    confidence: Some(1.0),
                    scrollable: None,
                    checked: None,
                    url: None,
                    source: "sat_control_v1".to_string(),
                },
            ],
        }],
        truncated: false,
    };

    write_tokenize_overlay(&payload, &overlay_path).expect("write overlay");
    assert!(overlay_path.exists(), "overlay file should exist");
    let overlay = image::open(&overlay_path).expect("open overlay");
    assert_eq!(overlay.width(), 180);
    assert_eq!(overlay.height(), 120);

    let _ = std::fs::remove_file(&source_path);
    let _ = std::fs::remove_file(&overlay_path);
}

#[test]
fn write_tokenize_overlay_suppresses_inner_text_box_when_bordered_box_exists() {
    let source_path = std::env::temp_dir().join(format!(
        "desktopctl-tokenize-overlay-suppress-source-{}.png",
        std::process::id()
    ));
    let overlay_path = std::env::temp_dir().join(format!(
        "desktopctl-tokenize-overlay-suppress-out-{}.png",
        std::process::id()
    ));
    let image = RgbaImage::from_pixel(180, 120, Rgba([240, 240, 240, 255]));
    image.save(&source_path).expect("write source");

    let payload = TokenizePayload {
        snapshot_id: 1,
        timestamp: "1".to_string(),
        image: Some(TokenizeImage {
            path: source_path.display().to_string(),
            width: 180,
            height: 120,
        }),
        windows: vec![TokenizeWindow {
            id: "win_0001".to_string(),
            window_ref: None,
            title: "Sample".to_string(),
            app: Some("Sample".to_string()),
            document_url: None,
            selected_text: None,
            bounds: Bounds {
                x: 0.0,
                y: 0.0,
                width: 180.0,
                height: 120.0,
            },
            os_bounds: None,
            elements: vec![
                TokenizeElement {
                    id: "text_0001".to_string(),
                    kind: "text".to_string(),
                    bbox: [30.0, 34.0, 120.0, 56.0],
                    has_border: Some(true),
                    text: Some("Allow".to_string()),
                    text_truncated: None,
                    confidence: Some(1.0),
                    scrollable: None,
                    checked: None,
                    url: None,
                    source: "sat_control_v1".to_string(),
                },
                TokenizeElement {
                    id: "text_0002".to_string(),
                    kind: "text".to_string(),
                    bbox: [40.0, 40.0, 40.0, 16.0],
                    has_border: None,
                    text: Some("Allow".to_string()),
                    text_truncated: None,
                    confidence: Some(1.0),
                    scrollable: None,
                    checked: None,
                    url: None,
                    source: "vision_ocr".to_string(),
                },
            ],
        }],
        truncated: false,
    };

    write_tokenize_overlay(&payload, &overlay_path).expect("write overlay");
    let overlay = image::open(&overlay_path).expect("open overlay").to_rgba8();
    // Inner OCR box top-left would be green if drawn. It should stay background.
    let px = overlay.get_pixel(40, 40);
    assert_eq!(*px, Rgba([240, 240, 240, 255]));
    // Bordered element should be red at its top-left corner.
    let red = overlay.get_pixel(30, 34);
    assert_eq!(*red, Rgba([255, 0, 0, 255]));

    let _ = std::fs::remove_file(&source_path);
    let _ = std::fs::remove_file(&overlay_path);
}

#[test]
fn tokenize_cache_key_separates_background_ax_targets() {
    let first = TokenizeWindowMeta {
        include_offscreen_ax: false,
        id: "native:1".to_string(),
        title: "Window".to_string(),
        app: Some("App".to_string()),
        document_url: None,
        bounds: Bounds {
            x: 10.0,
            y: 20.0,
            width: 300.0,
            height: 200.0,
        },
        pid: Some(100),
        native_window_id: Some(1),
        capture_bounds: Some(Bounds {
            x: 10.0,
            y: 20.0,
            width: 300.0,
            height: 200.0,
        }),
    };

    let mut different_pid = first.clone();
    different_pid.pid = Some(200);
    assert_ne!(
        tokenize_cache_key(&first),
        tokenize_cache_key(&different_pid)
    );

    let mut different_window = first.clone();
    different_window.native_window_id = Some(2);
    assert_ne!(
        tokenize_cache_key(&first),
        tokenize_cache_key(&different_window)
    );

    let mut different_capture_bounds = first.clone();
    different_capture_bounds.capture_bounds = Some(Bounds {
        x: 20.0,
        y: 30.0,
        width: 300.0,
        height: 200.0,
    });
    assert_ne!(
        tokenize_cache_key(&first),
        tokenize_cache_key(&different_capture_bounds)
    );

    let mut all_ax = first.clone();
    all_ax.include_offscreen_ax = true;
    assert_ne!(tokenize_cache_key(&first), tokenize_cache_key(&all_ax));
}

#[test]
fn append_offscreen_ax_elements_preserves_text_and_logical_bounds() {
    let window_bounds = Bounds {
        x: 100.0,
        y: 200.0,
        width: 400.0,
        height: 300.0,
    };
    let ax_elements = vec![super::super::ax::AxElement {
        role: "AXStaticText".to_string(),
        text: Some("below the fold".to_string()),
        bounds: Bounds {
            x: 120.0,
            y: 700.0,
            width: 180.0,
            height: 24.0,
        },
        ax_identifier: None,
        checked: None,
        url: None,
        truncated: false,
    }];
    let mut elements = Vec::new();

    append_offscreen_ax_elements(&mut elements, &ax_elements, &window_bounds);

    assert_eq!(elements.len(), 1);
    assert_eq!(elements[0].text.as_deref(), Some("below the fold"));
    assert_eq!(elements[0].bbox, [20.0, 500.0, 180.0, 24.0]);
    assert_eq!(elements[0].source, "accessibility_ax:AXStaticText");
}

#[test]
fn target_key_separates_frontmost_windows_by_bounds() {
    let first = TokenizeWindowMeta {
        id: "frontmost:1".to_string(),
        title: "active_window".to_string(),
        app: None,
        document_url: None,
        bounds: Bounds {
            x: 0.0,
            y: 0.0,
            width: 400.0,
            height: 300.0,
        },
        pid: None,
        native_window_id: None,
        capture_bounds: None,
        include_offscreen_ax: true,
    };
    let mut second = first.clone();
    second.bounds.x = 10.0;

    assert_ne!(tokenize_target_key(&first), tokenize_target_key(&second));
}

#[test]
fn detect_ax_elements_skips_underspecified_target_pid() {
    let window_meta = TokenizeWindowMeta {
        include_offscreen_ax: false,
        id: "target-without-native-id".to_string(),
        title: "Window".to_string(),
        app: Some("App".to_string()),
        document_url: None,
        bounds: Bounds {
            x: 10.0,
            y: 20.0,
            width: 300.0,
            height: 200.0,
        },
        pid: Some(100),
        native_window_id: None,
        capture_bounds: None,
    };
    assert!(detect_ax_elements(Some(&window_meta)).is_empty());
}

#[test]
fn golden_dictionary_dark_emits_bordered_dictionary_tab() {
    let image_path = golden_fixture_path("dictionary_default_dark.png");
    let image = image::open(&image_path)
        .expect("open golden image")
        .to_rgba8();
    let width = image.width();
    let height = image.height();
    let texts = match crate::vision::ocr::recognize_text_from_image(&image_path, width, height) {
        Ok(texts) => texts,
        Err(err) => {
            eprintln!(
                "SKIP golden_dictionary_dark_emits_bordered_dictionary_tab: OCR unavailable: {}",
                err.message
            );
            return;
        }
    };
    let snapshot = SnapshotPayload {
        snapshot_id: 1,
        timestamp: "1".to_string(),
        display: SnapshotDisplay {
            id: 1,
            width,
            height,
            scale: 1.0,
        },
        focused_app: Some("Dictionary".to_string()),
        texts,
    };
    let (_, windows) =
        build_window_elements(&snapshot, &image, Some(&image_path), None, None).expect("tokenize");
    let elements = &windows[0].elements;
    assert!(elements.iter().all(|e| e.text.is_some()));
    let tab: Vec<_> = elements
        .iter()
        .filter(|e| e.text.as_deref() == Some("Dictionary"))
        .collect();
    assert!(
        tab.iter().any(|e| e.has_border == Some(true)),
        "Dictionary tab should be bordered"
    );
}

#[test]
fn golden_dictionary_light_emits_bordered_q_search() {
    let image_path = golden_fixture_path("dictionary_default_light.png");
    let image = image::open(&image_path)
        .expect("open golden image")
        .to_rgba8();
    let width = image.width();
    let height = image.height();
    let texts = match crate::vision::ocr::recognize_text_from_image(&image_path, width, height) {
        Ok(texts) => texts,
        Err(err) => {
            eprintln!(
                "SKIP golden_dictionary_light_emits_bordered_q_search: OCR unavailable: {}",
                err.message
            );
            return;
        }
    };
    let snapshot = SnapshotPayload {
        snapshot_id: 1,
        timestamp: "1".to_string(),
        display: SnapshotDisplay {
            id: 1,
            width,
            height,
            scale: 1.0,
        },
        focused_app: Some("Dictionary".to_string()),
        texts,
    };
    let (_, windows) =
        build_window_elements(&snapshot, &image, Some(&image_path), None, None).expect("tokenize");
    let elements = &windows[0].elements;
    let search = elements
        .iter()
        .find(|e| e.text.as_deref() == Some("Q Search"))
        .expect("Q Search element");
    assert_eq!(search.has_border, Some(true), "Q Search should be bordered");
}
