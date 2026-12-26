use std::sync::atomic::Ordering;

use std::sync::{Mutex, MutexGuard, OnceLock};

use super::execute;
use desktop_core::{
    error::ErrorCode,
    protocol::{
        Bounds, RequestEnvelope, ResponseEnvelope, SnapshotText, TokenizeElement, TokenizeImage,
        TokenizePayload, TokenizeWindow,
    },
};
use image::{Rgba, RgbaImage};

fn gui_ops_disabled_guard() -> MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    let guard = LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .expect("gui ops test lock");
    super::GUI_OPS_DISABLED.store(false, std::sync::atomic::Ordering::SeqCst);
    guard
}

#[test]
fn ping_returns_message() {
    let _guard = gui_ops_disabled_guard();
    let result = execute(desktop_core::protocol::Command::Ping).expect("ping");
    assert_eq!(result["message"], "pong");
}

#[test]
fn service_status_describes_compatible_boundary() {
    let _guard = gui_ops_disabled_guard();
    let result = execute(desktop_core::protocol::Command::ServiceStatus).expect("service status");
    let status: desktop_core::protocol::ServiceStatusPayload =
        serde_json::from_value(result).expect("decode service status");
    assert_eq!(status.service_version, env!("CARGO_PKG_VERSION"));
    assert_eq!(
        status.protocol_min,
        desktop_core::protocol::PROTOCOL_VERSION
    );
    assert_eq!(
        status.protocol_max,
        desktop_core::protocol::PROTOCOL_VERSION
    );
    assert!(
        status
            .capabilities
            .iter()
            .any(|value| value == "automation")
    );
}

#[test]
fn disable_gui_sets_daemon_gate() {
    let _guard = gui_ops_disabled_guard();
    let result = execute(desktop_core::protocol::Command::DisableGui).expect("disable");
    assert_eq!(result, serde_json::json!({}));
    assert!(super::GUI_OPS_DISABLED.load(std::sync::atomic::Ordering::SeqCst));
    super::GUI_OPS_DISABLED.store(false, std::sync::atomic::Ordering::SeqCst);
}

#[test]
fn shutdown_requests_listener_exit() {
    super::SHUTDOWN_REQUESTED.store(false, Ordering::SeqCst);
    let result = execute(desktop_core::protocol::Command::Shutdown).expect("shutdown");
    assert_eq!(result, serde_json::json!({ "shutting_down": true }));
    assert!(super::SHUTDOWN_REQUESTED.load(Ordering::SeqCst));
    super::SHUTDOWN_REQUESTED.store(false, Ordering::SeqCst);
}

#[test]
fn gui_commands_blocked_when_disabled() {
    let _guard = gui_ops_disabled_guard();
    super::GUI_OPS_DISABLED.store(true, std::sync::atomic::Ordering::SeqCst);
    let err = super::enforce_gui_ops_enabled(&desktop_core::protocol::Command::ScreenCapture {
        out_path: None,
        overlay: false,
        active_window: false,
        active_window_id: None,
        region: None,
    })
    .expect_err("screen capture should be blocked");
    assert_eq!(err.code, ErrorCode::PermissionDenied);

    let ping = super::enforce_gui_ops_enabled(&desktop_core::protocol::Command::Ping);
    assert!(ping.is_ok(), "ping must remain allowed");

    let clipboard_err =
        super::enforce_gui_ops_enabled(&desktop_core::protocol::Command::ClipboardRead)
            .expect_err("clipboard should be blocked");
    assert_eq!(clipboard_err.code, ErrorCode::PermissionDenied);

    super::GUI_OPS_DISABLED.store(false, std::sync::atomic::Ordering::SeqCst);
}

#[test]
fn app_name_policy_blocks_open_target_when_listed_in_deny_mode() {
    let cfg = crate::policy::AppPolicyConfig {
        policy_mode: crate::policy::PolicyMode::AllowAllExcept,
        apps: vec!["Notes".to_string()],
        allow_full_screen_capture: true,
        agent_access_disabled: false,
        clipboard_allowed: true,
    };
    let err = super::enforce_app_name_policy(&cfg, "Notes", "target app", "target_app")
        .expect_err("target app should be blocked");
    assert_eq!(err.code, ErrorCode::PermissionDenied);
    assert!(err.message.contains("target app \"Notes\" is blocked"));
}

#[test]
fn tokenize_region_resolves_inside_target_bounds() {
    let base = Bounds {
        x: 100.0,
        y: 200.0,
        width: 800.0,
        height: 600.0,
    };
    let region = Bounds {
        x: 50.0,
        y: 60.0,
        width: 300.0,
        height: 250.0,
    };
    let resolved = super::resolve_tokenize_region_bounds(base.clone(), Some(&region))
        .expect("region should resolve");
    assert_eq!(resolved.x, 150.0);
    assert_eq!(resolved.y, 260.0);
    assert_eq!(resolved.width, 300.0);
    assert_eq!(resolved.height, 250.0);
}

#[test]
fn tokenize_region_rejects_outside_target_bounds() {
    let base = Bounds {
        x: 100.0,
        y: 200.0,
        width: 320.0,
        height: 240.0,
    };
    let region = Bounds {
        x: 200.0,
        y: 120.0,
        width: 200.0,
        height: 200.0,
    };
    let err =
        super::resolve_tokenize_region_bounds(base, Some(&region)).expect_err("region should fail");
    assert_eq!(err.code, ErrorCode::InvalidArgument);
}

#[test]
fn tokenize_region_without_override_uses_base_bounds() {
    let base = Bounds {
        x: 10.0,
        y: 20.0,
        width: 300.0,
        height: 200.0,
    };
    let resolved = super::resolve_tokenize_region_bounds(base.clone(), None)
        .expect("region should default to base");
    assert_eq!(resolved.x, base.x);
    assert_eq!(resolved.y, base.y);
    assert_eq!(resolved.width, base.width);
    assert_eq!(resolved.height, base.height);
}

#[test]
fn screenshot_region_resolves_inside_target_bounds() {
    let base = Bounds {
        x: 100.0,
        y: 200.0,
        width: 800.0,
        height: 600.0,
    };
    let region = Bounds {
        x: 50.0,
        y: 60.0,
        width: 300.0,
        height: 250.0,
    };
    let resolved = super::resolve_capture_region_bounds(base.clone(), Some(&region))
        .expect("region should resolve");
    assert_eq!(resolved.x, 150.0);
    assert_eq!(resolved.y, 260.0);
    assert_eq!(resolved.width, 300.0);
    assert_eq!(resolved.height, 250.0);
}

#[test]
fn screenshot_region_rejects_outside_target_bounds() {
    let base = Bounds {
        x: 100.0,
        y: 200.0,
        width: 320.0,
        height: 240.0,
    };
    let region = Bounds {
        x: 200.0,
        y: 120.0,
        width: 200.0,
        height: 200.0,
    };
    let err =
        super::resolve_capture_region_bounds(base, Some(&region)).expect_err("region should fail");
    assert_eq!(err.code, ErrorCode::InvalidArgument);
    assert!(err.message.contains("screenshot --region"));
}

#[test]
fn tokenize_payload_texts_maps_ax_element_bounds_to_display() {
    let payload = TokenizePayload {
        snapshot_id: 1,
        timestamp: "1".to_string(),
        image: Some(TokenizeImage {
            path: "<memory>".to_string(),
            width: 200,
            height: 100,
        }),
        windows: vec![TokenizeWindow {
            id: "frontmost:1".to_string(),
            window_ref: None,
            title: "Calculator".to_string(),
            app: Some("Calculator".to_string()),
            document_url: None,
            selected_text: None,
            bounds: Bounds {
                x: 0.0,
                y: 0.0,
                width: 200.0,
                height: 100.0,
            },
            os_bounds: Some(Bounds {
                x: 500.0,
                y: 300.0,
                width: 400.0,
                height: 200.0,
            }),
            elements: vec![TokenizeElement {
                id: "text_0001".to_string(),
                kind: "".to_string(),
                bbox: [20.0, 30.0, 50.0, 20.0],
                has_border: None,
                text: Some("7".to_string()),
                text_truncated: None,
                confidence: None,
                scrollable: None,
                checked: None,
                url: None,
                source: "accessibility_ax:AXButton".to_string(),
            }],
        }],
        truncated: false,
    };

    let texts = super::tokenize_payload_texts_for_click(&payload);
    assert_eq!(texts.len(), 1);
    let t = &texts[0];
    assert_eq!(t.text, "7");
    assert!((t.bounds.x - 520.0).abs() < 0.001);
    assert!((t.bounds.y - 330.0).abs() < 0.001);
    assert!((t.bounds.width - 50.0).abs() < 0.001);
    assert!((t.bounds.height - 20.0).abs() < 0.001);
    assert!((t.confidence - 0.92).abs() < 0.0001);
}

#[test]
fn tokenize_payload_elements_maps_ids_and_bounds_to_display() {
    let payload = TokenizePayload {
        snapshot_id: 1,
        timestamp: "1".to_string(),
        image: Some(TokenizeImage {
            path: "<memory>".to_string(),
            width: 100,
            height: 100,
        }),
        windows: vec![TokenizeWindow {
            id: "frontmost:1".to_string(),
            window_ref: None,
            title: "Calculator".to_string(),
            app: Some("Calculator".to_string()),
            document_url: None,
            selected_text: None,
            bounds: Bounds {
                x: 0.0,
                y: 0.0,
                width: 100.0,
                height: 100.0,
            },
            os_bounds: Some(Bounds {
                x: 800.0,
                y: 200.0,
                width: 200.0,
                height: 200.0,
            }),
            elements: vec![TokenizeElement {
                id: "button_7".to_string(),
                kind: "".to_string(),
                bbox: [10.0, 20.0, 40.0, 30.0],
                has_border: None,
                text: Some("7".to_string()),
                text_truncated: None,
                confidence: Some(0.9),
                scrollable: None,
                checked: None,
                url: None,
                source: "accessibility_ax:AXButton".to_string(),
            }],
        }],
        truncated: false,
    };

    let elements = super::tokenize_payload_elements_for_click(&payload);
    assert_eq!(elements.len(), 1);
    let el = &elements[0];
    assert_eq!(el.id, "button_7");
    assert_eq!(el.text.as_deref(), Some("7"));
    assert_eq!(el.source, "accessibility_ax:AXButton");
    assert!((el.bounds.x - 810.0).abs() < 0.001);
    assert!((el.bounds.y - 220.0).abs() < 0.001);
    assert!((el.bounds.width - 40.0).abs() < 0.001);
    assert!((el.bounds.height - 30.0).abs() < 0.001);
}

#[test]
fn tokenize_payload_contract_omits_legacy_tokens_field() {
    let payload = TokenizePayload {
        snapshot_id: 99,
        timestamp: "99".to_string(),
        image: Some(TokenizeImage {
            path: "<memory>".to_string(),
            width: 200,
            height: 100,
        }),
        windows: vec![TokenizeWindow {
            id: "frontmost:1".to_string(),
            window_ref: None,
            title: "Notes".to_string(),
            app: Some("Notes".to_string()),
            document_url: None,
            selected_text: None,
            bounds: Bounds {
                x: 0.0,
                y: 0.0,
                width: 200.0,
                height: 100.0,
            },
            os_bounds: None,
            elements: vec![TokenizeElement {
                id: "text_note".to_string(),
                kind: "text".to_string(),
                bbox: [10.0, 10.0, 100.0, 30.0],
                has_border: None,
                text: Some("Hello".to_string()),
                text_truncated: None,
                confidence: Some(0.99),
                scrollable: None,
                checked: None,
                url: None,
                source: "vision_ocr".to_string(),
            }],
        }],
        truncated: false,
    };
    let value = serde_json::to_value(&payload).expect("serialize payload");
    assert!(value.get("tokens").is_none(), "tokens field must be absent");
}

#[test]
fn error_roundtrip_shape() {
    let req = RequestEnvelope::new(
        "r1".to_string(),
        desktop_core::protocol::Command::ReplayLoad {
            session_dir: "/tmp/missing".to_string(),
        },
    );
    let response = match execute(req.command.clone()) {
        Ok(v) => ResponseEnvelope::success(req.request_id, v),
        Err(err) => ResponseEnvelope::from_error(req.request_id, req.command.name(), err),
    };
    let bytes = serde_json::to_vec(&response).expect("encode");
    let decoded: ResponseEnvelope = serde_json::from_slice(&bytes).expect("decode");
    match decoded {
        ResponseEnvelope::Error(err) => assert_eq!(err.error.code, ErrorCode::InvalidArgument),
        ResponseEnvelope::Success(_) => panic!("expected error response"),
    }
}

#[test]
fn on_demand_config_has_idle_timeout() {
    let cfg = super::DaemonConfig::on_demand();
    assert_eq!(cfg.idle_timeout.map(|d| d.as_secs()), Some(8));
}

#[test]
fn daemon_config_defaults_to_foreground() {
    assert!(!super::DaemonConfig::resident().background_input);
    assert!(!super::DaemonConfig::on_demand().background_input);
}

#[test]
fn daemon_config_can_enable_background_input() {
    let cfg = super::DaemonConfig::on_demand().with_background_input(true);
    assert!(cfg.background_input);
    assert_eq!(cfg.idle_timeout.map(|d| d.as_secs()), Some(8));
}

#[test]
fn background_input_mode_guard_overrides_and_restores() {
    super::BACKGROUND_INPUT_ENABLED.store(false, Ordering::SeqCst);
    {
        let _guard = super::BackgroundInputModeGuard::set(true);
        assert!(super::background_input_enabled());
    }
    assert!(!super::background_input_enabled());
}

#[test]
fn select_text_candidate_returns_not_found() {
    let result = super::select_text_candidate(&[], "Send");
    assert_eq!(
        result.expect_err("should fail").code,
        ErrorCode::TargetNotFound
    );
}

#[test]
fn select_text_candidate_returns_ambiguous() {
    let texts = vec![
        SnapshotText {
            text: "Send".to_string(),
            bounds: Bounds {
                x: 10.0,
                y: 10.0,
                width: 40.0,
                height: 16.0,
            },
            confidence: 0.8,
        },
        SnapshotText {
            text: "Send".to_string(),
            bounds: Bounds {
                x: 90.0,
                y: 10.0,
                width: 40.0,
                height: 16.0,
            },
            confidence: 0.79,
        },
    ];
    let result = super::select_text_candidate(&texts, "Send");
    assert_eq!(
        result.expect_err("should fail").code,
        ErrorCode::AmbiguousTarget
    );
}

#[test]
fn ranked_text_candidates_filters_long_noise_lines() {
    let texts = vec![
        SnapshotText {
            text: r#"./dist/desktopctl pointer click --text "New Document""#.to_string(),
            bounds: Bounds {
                x: 250.0,
                y: 40.0,
                width: 650.0,
                height: 16.0,
            },
            confidence: 0.6,
        },
        SnapshotText {
            text: "New Document".to_string(),
            bounds: Bounds {
                x: 500.0,
                y: 560.0,
                width: 96.0,
                height: 18.0,
            },
            confidence: 0.5,
        },
    ];
    let ranked = super::ranked_text_candidates(&texts, "New Document").expect("ranked candidates");
    assert_eq!(ranked.len(), 1);
    assert_eq!(ranked[0].1.text, "New Document");
}

#[test]
fn ranked_text_candidates_match_confusable_characters() {
    let texts = vec![SnapshotText {
        text: "DesktopCtI".to_string(),
        bounds: Bounds {
            x: 500.0,
            y: 560.0,
            width: 96.0,
            height: 18.0,
        },
        confidence: 0.86,
    }];
    let ranked =
        super::ranked_text_candidates(&texts, "DesktopCtl").expect("ranked confusable candidates");
    assert_eq!(ranked.len(), 1);
    assert_eq!(ranked[0].1.text, "DesktopCtI");
}

#[test]
fn select_text_candidate_prefers_exact_over_confusable_match() {
    let texts = vec![
        SnapshotText {
            text: "DesktopCtI".to_string(),
            bounds: Bounds {
                x: 500.0,
                y: 560.0,
                width: 96.0,
                height: 18.0,
            },
            confidence: 0.9,
        },
        SnapshotText {
            text: "DesktopCtl".to_string(),
            bounds: Bounds {
                x: 500.0,
                y: 590.0,
                width: 96.0,
                height: 18.0,
            },
            confidence: 0.9,
        },
    ];
    let selected = super::select_text_candidate(&texts, "DesktopCtl").expect("select exact match");
    assert_eq!(selected.text, "DesktopCtl");
}

#[test]
fn infer_panels_splits_left_and_right_clusters() {
    let texts = vec![
        SnapshotText {
            text: "Accessibility".to_string(),
            bounds: Bounds {
                x: 340.0,
                y: 350.0,
                width: 90.0,
                height: 14.0,
            },
            confidence: 0.9,
        },
        SnapshotText {
            text: "Screen & System Audio Recording".to_string(),
            bounds: Bounds {
                x: 570.0,
                y: 100.0,
                width: 260.0,
                height: 20.0,
            },
            confidence: 0.9,
        },
    ];
    let panels = super::infer_panels_from_texts(&texts);
    assert!(panels.len() >= 2);
}

#[test]
fn logical_bounds_map_to_retina_image_rect() {
    let rect = super::logical_bounds_to_image_rect(
        &Bounds {
            x: 100.0,
            y: 50.0,
            width: 24.0,
            height: 10.0,
        },
        2940,
        1912,
        1470,
        956,
    )
    .expect("mapped rect");
    assert_eq!(rect, (200, 100, 248, 120));
}

#[test]
fn logical_point_maps_to_retina_pixels() {
    let mapped = super::logical_point_to_image_point(355, 268, 2940, 1912, 1470, 956)
        .expect("point should map");
    assert_eq!(mapped, (710, 536));
}

#[test]
fn overlay_path_uses_overlay_suffix() {
    let path = std::path::Path::new("/tmp/capture.png");
    let overlay = super::overlay_path_for_capture(path);
    assert_eq!(
        overlay,
        std::path::PathBuf::from("/tmp/capture.overlay.png")
    );
}

#[test]
fn toggle_state_sampling_respects_retina_mapping() {
    let mut img = RgbaImage::from_pixel(2940, 1912, Rgba([160, 160, 160, 255]));
    for y in 100..120 {
        for x in 200..248 {
            img.put_pixel(x, y, Rgba([40, 110, 220, 255]));
        }
    }
    let state = super::estimate_toggle_state(
        Some(&img),
        &Bounds {
            x: 100.0,
            y: 50.0,
            width: 24.0,
            height: 10.0,
        },
        1470,
        956,
    );
    assert_eq!(state, "on");
}
