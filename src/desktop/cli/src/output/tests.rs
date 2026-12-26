
use super::{
    is_semantic_targeting_failure, menu_click_shortcut_hint, menu_discovery_hint_for_command,
    menu_discovery_hint_message, menu_list_usage_hints, render_markdown_response, render_response,
};
use desktop_core::{
    error::AppError,
    protocol::{Command, ObserveOptions, PointerButton, ResponseEnvelope},
};
use serde_json::json;

#[test]
fn menu_markdown_renders_groups_as_labels() {
    let command = Command::MenuList {
        active_window: true,
        active_window_id: Some("ghostty_1".to_string()),
        system: false,
        all: false,
    };
    let response = ResponseEnvelope::success(
        "r1",
        json!({
            "active_window_id": "ghostty_1",
            "app": "Ghostty",
            "window_title": "Terminal",
            "items": [{
                "id": "menu_window_move_resize",
                "title": "Move & Resize",
                "role": "AXMenuItem",
                "enabled": true,
                "action_supported": true,
                "shortcut": null,
                "mark": null,
                "kind": "submenu",
                "truncated": true,
                "omitted_count": 6,
                "children": [{
                    "id": "menu_window_move_resize_halves",
                    "title": "Halves",
                    "role": "AXMenuItem",
                    "enabled": false,
                    "action_supported": false,
                    "shortcut": null,
                    "mark": null,
                    "kind": "group",
                    "children": []
                }]
            }]
        }),
    );
    let markdown = render_markdown_response(&command, &response, false);
    assert!(markdown.contains("**Halves** #menu_window_move_resize_halves"));
    assert!(!markdown.contains("Halves [disabled]"));
    assert!(markdown.contains(
        "- disabled: command is exposed by the app but unavailable in the current UI state"
    ));
    assert!(markdown.contains(
            "(6 items omitted by DesktopCtl; rerun with `desktopctl menu list --all --active-window ghostty_1` to include them)"
        ));
    assert!(!markdown.contains("omitted by DesktopCtl #"));
}

#[test]
fn request_response_passthrough_uses_embedded_envelope_shape() {
    let command = Command::RequestResponse {
        request_id: "stored-1".to_string(),
    };
    let response = ResponseEnvelope::success(
        "outer-req",
        json!({
            "ok": true,
            "api_version": "1",
            "request_id": "inner-req",
            "result": { "message": "from-store" }
        }),
    );

    let rendered = render_response(&command, &response, true);
    assert_eq!(rendered["request_id"], "inner-req");
    assert_eq!(rendered["result"]["message"], "from-store");
    assert!(rendered.get("hint").is_none());
}

#[test]
fn window_list_renders_static_hint() {
    let command = Command::WindowList;
    let response = ResponseEnvelope::success("r1", json!({ "windows": [] }));

    let rendered = render_response(&command, &response, false);
    assert_eq!(
        rendered["hint"],
        "window list markdown prints one section per window titled by window_title"
    );
    assert_eq!(rendered["ok"], true);
    assert_eq!(rendered["result"]["windows"], json!([]));
}

#[test]
fn active_window_hint_uses_observe_active_window_id_when_available() {
    let command = Command::PointerClick {
        x: 1,
        y: 1,
        absolute: false,
        button: PointerButton::Left,
        observe: ObserveOptions::default(),
        active_window: false,
        active_window_id: None,
    };
    let response = ResponseEnvelope::success(
        "r1",
        json!({
            "observe": {
                "active_window_id": "notes_123abc"
            }
        }),
    );

    let rendered = render_response(&command, &response, false);
    assert_eq!(
        rendered["hint"],
        "use --active-window notes_123abc to avoid acting in the wrong window"
    );
}

#[test]
fn active_window_hint_omitted_when_window_id_unavailable() {
    let command = Command::PointerClick {
        x: 1,
        y: 1,
        absolute: false,
        button: PointerButton::Left,
        observe: ObserveOptions::default(),
        active_window: false,
        active_window_id: None,
    };
    let response = ResponseEnvelope::success("r1", json!({}));

    let rendered = render_response(&command, &response, false);
    assert!(rendered.get("hint").is_none());
}

#[test]
fn open_app_renders_window_hint_with_window_id() {
    let command = Command::OpenApp {
        name: "Notes".to_string(),
        args: vec![],
        wait: false,
        timeout_ms: None,
        background: false,
    };
    let response = ResponseEnvelope::success("r1", json!({ "window_id": "notes_859606" }));

    let rendered = render_response(&command, &response, false);
    let hint = rendered["hint"].as_str().expect("hint should be a string");
    assert!(
            [
                "use --active-window notes_859606 in follow-up commands to target this app window",
                "discover app commands and keyboard shortcuts with desktopctl menu list --active-window notes_859606",
            ]
            .contains(&hint)
        );
    assert_eq!(
        menu_discovery_hint_message(&response),
        "discover app commands and keyboard shortcuts with desktopctl menu list --active-window notes_859606"
    );
}

#[test]
fn screen_tokenize_suggests_menu_discovery() {
    let command = Command::ScreenTokenize {
        all: false,
        overlay_out_path: None,
        window_query: None,
        screenshot_path: None,
        journal: false,
        list_all_windows: false,
        active_window: true,
        active_window_id: Some("notes_859606".to_string()),
        region: None,
    };
    let response = ResponseEnvelope::success(
        "r1",
        json!({
            "windows": [{
                "id": "notes_859606",
                "title": "Notes",
                "app": "Notes",
                "elements": []
            }]
        }),
    );

    let rendered = render_response(&command, &response, false);
    let hint = rendered["hint"].as_str().expect("hint should be a string");
    assert!(
            [
                "tokenize response includes request_id in JSON output; reuse it with desktopctl request response <request_id>",
                "discover app commands and keyboard shortcuts with desktopctl menu list --active-window notes_859606",
            ]
            .contains(&hint)
        );
}

#[test]
fn screen_tokenize_all_markdown_hints_how_to_act_on_offscreen_ids() {
    let command = Command::ScreenTokenize {
        all: true,
        overlay_out_path: None,
        window_query: None,
        screenshot_path: None,
        journal: false,
        list_all_windows: false,
        active_window: true,
        active_window_id: Some("notes_859606".to_string()),
        region: None,
    };
    let response = ResponseEnvelope::success(
        "r1",
        json!({
            "windows": [{
                "id": "notes_859606",
                "title": "Notes",
                "bounds": {"x": 0, "y": 0, "width": 400, "height": 300},
                "elements": [{
                    "id": "axid_offscreen",
                    "bbox": [20, 500, 180, 24],
                    "text": "below the fold",
                    "source": "accessibility_ax:AXStaticText"
                }]
            }]
        }),
    );

    let markdown = render_markdown_response(&command, &response, false);
    assert!(markdown.contains(
            "off-screen element IDs came from --all; use pointer scroll deltas with the cursor in the target scroll area, then re-run screen tokenize --all"
        ));
}

#[test]
fn menu_list_rotates_click_and_keyboard_usage_hints() {
    let response = ResponseEnvelope::success(
        "r1",
        json!({ "active_window_id": "notes_859606", "items": [] }),
    );
    assert_eq!(
        menu_list_usage_hints(&response),
        vec![
            "returned menu IDs identify commands; use desktopctl menu click --id <menu_id> --active-window notes_859606 only when you intend to invoke one",
            "shortcuts shown in parentheses can be sent with desktopctl keyboard press <shortcut> --active-window notes_859606",
            "listed menus describe application commands; use screen tokenize only for visible content and controls",
        ]
    );
}

#[test]
fn menu_click_teaches_resolved_shortcut() {
    let response = ResponseEnvelope::success(
        "r1",
        json!({
            "active_window_id": "safari_e51aeb",
            "id": "menu_history_show_all_history",
            "shortcut": "cmd+y"
        }),
    );
    assert_eq!(
        menu_click_shortcut_hint(&response).as_deref(),
        Some("next time use desktopctl keyboard press cmd+y --active-window safari_e51aeb")
    );
}

#[test]
fn local_markdown_errors_render_usage_hint() {
    let error = AppError::invalid_argument("bad command")
        .with_details(json!({ "hint": "start with desktopctl window list" }));
    let markdown = super::render_markdown_error("r1", &error);
    assert!(markdown.contains("- hint: start with desktopctl window list"));
}

#[test]
fn failed_semantic_targeting_suggests_menu_fallback() {
    let command = Command::PointerClickText {
        text: "Show All History".to_string(),
        button: PointerButton::Left,
        active_window: true,
        active_window_id: Some("safari_e51aeb".to_string()),
        observe: ObserveOptions::default(),
    };
    let response = ResponseEnvelope::from_error(
        "r1",
        command.name(),
        desktop_core::error::AppError::target_not_found("missing"),
    );
    assert!(is_semantic_targeting_failure(&command, &response));
    assert_eq!(
        menu_discovery_hint_for_command(&command),
        "target may be available as an app command; inspect desktopctl menu list --active-window safari_e51aeb"
    );
}

#[test]
fn open_app_markdown_promotes_window_id_to_top_section() {
    let command = Command::OpenApp {
        name: "Notes".to_string(),
        args: vec![],
        wait: false,
        timeout_ms: None,
        background: false,
    };
    let response = ResponseEnvelope::success("r1", json!({ "window_id": "notes_859606" }));

    let markdown = render_markdown_response(&command, &response, false);
    assert!(markdown.contains("- request_id: r1"));
    assert!(markdown.contains("- hint: use --active-window notes_859606"));
    assert!(markdown.contains("- window_id: notes_859606"));
    assert!(!markdown.contains("## Result"));
}

#[test]
fn app_hide_markdown_omits_app_state_result_block() {
    let command = Command::AppHide {
        name: "Notes".to_string(),
    };
    let response = ResponseEnvelope::success(
        "r1",
        json!({
            "app": "Notes",
            "state": "hidden"
        }),
    );

    let markdown = render_markdown_response(&command, &response, false);
    assert!(markdown.contains("- request_id: r1"));
    assert!(!markdown.contains("## Result"));
    assert!(!markdown.contains("- app: Notes"));
    assert!(!markdown.contains("- state: hidden"));
}

#[test]
fn app_show_markdown_omits_app_state_result_block() {
    let command = Command::AppShow {
        name: "Notes".to_string(),
    };
    let response = ResponseEnvelope::success(
        "r1",
        json!({
            "app": "Notes",
            "state": "shown",
            "window_id": "notes_859606"
        }),
    );

    let markdown = render_markdown_response(&command, &response, false);
    assert!(markdown.contains("- request_id: r1"));
    assert!(markdown.contains("- window_id: notes_859606"));
    assert!(!markdown.contains("## Result"));
    assert!(!markdown.contains("- app: Notes"));
    assert!(!markdown.contains("- state: shown"));
}

#[test]
fn app_isolate_promotes_hidden_apps_and_omits_app_state_result_block() {
    let command = Command::AppIsolate {
        name: "Notes".to_string(),
    };
    let response = ResponseEnvelope::success(
        "r1",
        json!({
            "app": "Notes",
            "hidden_apps": 1,
            "state": "isolated",
            "window_id": "notes_859606"
        }),
    );

    let markdown = render_markdown_response(&command, &response, false);
    assert!(markdown.contains("- request_id: r1"));
    assert!(markdown.contains("- window_id: notes_859606"));
    assert!(markdown.contains("- hidden_apps: 1"));
    assert!(!markdown.contains("## Result"));
    assert!(!markdown.contains("- app: Notes"));
    assert!(!markdown.contains("- state: isolated"));
}

#[test]
fn clipboard_read_promotes_text_and_omits_result_block() {
    let command = Command::ClipboardRead;
    let response = ResponseEnvelope::success("r1", json!({ "text": "clp" }));

    let markdown = render_markdown_response(&command, &response, false);
    assert!(markdown.contains("- request_id: r1"));
    assert!(markdown.contains("- text: clp"));
    assert!(!markdown.contains("## Result"));
}

#[test]
fn tokenize_markdown_omits_positions_and_keeps_ids() {
    let command = Command::ScreenTokenize {
        all: false,
        overlay_out_path: None,
        window_query: None,
        screenshot_path: None,
        journal: false,
        list_all_windows: false,
        active_window: false,
        active_window_id: None,
        region: None,
    };
    let response = ResponseEnvelope::success(
        "r1",
        json!({
            "windows": [{
                "id": "system_settings_1aca92",
                "title": "Permissions",
                "app": "System Settings",
                "elements": [
                    {
                        "id": "button_search",
                        "role": "button",
                        "text": "Search",
                        "bbox": [12, 34, 56, 20]
                    },
                    {
                        "id": "text_sidebar",
                        "role": "text",
                        "text": "Control Centre\nDesktop & Dock\nDisplays",
                        "bbox": [20, 80, 200, 40]
                    },
                    {
                        "id": "axid_toggle_recording",
                        "role": "checkbox",
                        "text": "Recording",
                        "checked": "true",
                        "bbox": [260, 120, 100, 20]
                    }
                ]
            }]
        }),
    );

    let markdown = render_markdown_response(&command, &response, false);
    assert!(markdown.contains("- window_title: Permissions"));
    assert!(markdown.contains("- window_id: system_settings_1aca92"));
    assert!(markdown.contains("## Window"));
    assert!(markdown.contains("### Left Column"));
    assert!(markdown.contains("### Right Column"));
    assert!(markdown.contains("Search #button_search"));
    assert!(markdown.contains("Control Centre\\nDesktop & Dock\\nDisplays #text_sidebar"));
    assert!(markdown.contains("Recording #axid_toggle_recording [checked=true]"));
    assert!(!markdown.contains("12"));
    assert!(!markdown.contains("34"));
    assert!(!markdown.contains("bbox"));
    assert!(!markdown.contains("## Windows"));
    assert!(!markdown.lines().any(|line| line == "## Text"));
    assert!(!markdown.contains("```text"));
}

#[test]
fn tokenize_markdown_merges_overlapping_element_and_ocr_entries() {
    let command = Command::ScreenTokenize {
        all: false,
        overlay_out_path: None,
        window_query: None,
        screenshot_path: None,
        journal: false,
        list_all_windows: false,
        active_window: false,
        active_window_id: None,
        region: None,
    };
    let response = ResponseEnvelope::success(
        "r1",
        json!({
            "windows": [{
                "id": "settings_01",
                "title": "Settings",
                "app": "System Settings",
                "elements": [
                    { "id": "ocr_wifi", "role": "text", "text": "Wi-Fi", "bbox": [10, 10, 80, 16] },
                    { "id": "element_wifi", "role": "button", "text": "Wi-Fi", "bbox": [11, 12, 82, 18] },
                    { "id": "element_bluetooth", "role": "button", "text": "Bluetooth", "bbox": [10, 40, 100, 16] }
                ]
            }]
        }),
    );

    let markdown = render_markdown_response(&command, &response, false);
    assert!(markdown.contains("Wi-Fi #element_wifi"));
    assert!(!markdown.contains("Wi-Fi #ocr_wifi"));
    assert!(markdown.contains("Bluetooth #element_bluetooth"));
}

#[test]
fn journal_tokenize_redacts_ids_and_request_metadata() {
    let command = Command::ScreenTokenize {
        all: false,
        overlay_out_path: None,
        window_query: None,
        screenshot_path: None,
        journal: true,
        list_all_windows: false,
        active_window: false,
        active_window_id: None,
        region: None,
    };
    let response = ResponseEnvelope::success(
        "r1",
        json!({
            "window_id": "settings_01",
            "hint": "sample hint",
            "windows": [{
                "id": "settings_01",
                "title": "Permissions",
                "app": "System Settings",
                "elements": [{
                    "id": "axid_toggle_recording",
                    "role": "checkbox",
                    "text": "Recording"
                }]
            }],
            "all_windows": [{
                "id": "settings_01",
                "title": "Permissions",
                "app": "System Settings"
            }]
        }),
    );

    let rendered = render_response(&command, &response, false);
    assert!(rendered.get("request_id").is_none());
    assert!(rendered.get("hint").is_none());
    let result = rendered.get("result").expect("result");
    assert!(result.get("window_id").is_none());
    assert!(result.get("hint").is_none());
    let windows = result
        .get("windows")
        .and_then(serde_json::Value::as_array)
        .expect("windows array");
    let first = windows.first().expect("first window");
    assert!(first.get("id").is_none());
    let first_element = first
        .get("elements")
        .and_then(serde_json::Value::as_array)
        .and_then(|v| v.first())
        .expect("first element");
    assert!(first_element.get("id").is_none());
    let all_windows = result
        .get("all_windows")
        .and_then(serde_json::Value::as_array)
        .expect("all_windows array");
    let listed = all_windows.first().expect("first listed window");
    assert!(listed.get("id").is_none());
}

#[test]
fn tokenize_markdown_includes_all_windows_section_when_present() {
    let command = Command::ScreenTokenize {
        all: false,
        overlay_out_path: None,
        window_query: None,
        screenshot_path: None,
        journal: false,
        list_all_windows: true,
        active_window: false,
        active_window_id: None,
        region: None,
    };
    let response = ResponseEnvelope::success(
        "r1",
        json!({
            "windows": [{
                "id": "notes_01",
                "title": "Notes",
                "app": "Notes",
                "elements": []
            }],
            "all_windows": [
                {
                    "id": "notes_01",
                    "title": "Notes",
                    "app": "Notes",
                    "bounds": {"x": 10, "y": 20, "width": 1200, "height": 800}
                },
                {
                    "id": "term_02",
                    "title": "Terminal",
                    "app": "Terminal",
                    "bounds": {"x": 30, "y": 40, "width": 900, "height": 700}
                }
            ]
        }),
    );

    let markdown = render_markdown_response(&command, &response, false);
    assert!(markdown.contains("## All Windows"));
    assert!(markdown.contains("- Notes: Notes"));
    assert!(markdown.contains("- Terminal: Terminal"));
}

#[test]
fn permissions_markdown_shows_granted_bools() {
    let command = Command::PermissionsCheck;
    let response = ResponseEnvelope::success(
        "r1",
        json!({
            "accessibility": { "granted": true },
            "screen_recording": { "granted": false }
        }),
    );

    let markdown = render_markdown_response(&command, &response, false);
    assert!(markdown.contains("- accessibility: true"));
    assert!(markdown.contains("- screen_recording: false"));
    assert!(!markdown.contains("fields"));
}

#[test]
fn window_focus_markdown_summarizes_window_and_plain_bool() {
    let command = Command::WindowFocus {
        title: "Notes".to_string(),
    };
    let response = ResponseEnvelope::success(
        "r1",
        json!({
            "focused": true,
            "window": {
                "id": "notes_8bec33",
                "app": "Notes",
                "title": "Shopping list",
                "bounds": {
                    "x": 1430,
                    "y": 175,
                    "width": 1048,
                    "height": 680
                },
                "frontmost": true,
                "visible": true
            }
        }),
    );

    let markdown = render_markdown_response(&command, &response, false);
    assert!(markdown.contains("- window_app: Notes"));
    assert!(markdown.contains("- window_id: notes_8bec33"));
    assert!(markdown.contains("- window_title: Shopping list"));
    assert!(markdown.contains("- window_size: 1048x680"));
    assert!(!markdown.contains("`true`"));
    assert!(!markdown.contains("- window.app:"));
    assert!(!markdown.contains("## Result"));
}

#[test]
fn window_bounds_markdown_summarizes_window_and_bounds() {
    let command = Command::WindowBounds {
        title: "Notes".to_string(),
    };
    let response = ResponseEnvelope::success(
        "r1",
        json!({
            "window": {
                "id": "notes_8bec33",
                "app": "Notes",
                "title": "Shopping list",
                "bounds": {
                    "x": 1430,
                    "y": 175,
                    "width": 1048,
                    "height": 680
                },
                "frontmost": true,
                "visible": true
            }
        }),
    );

    let markdown = render_markdown_response(&command, &response, false);
    assert!(markdown.contains("- window_id: notes_8bec33"));
    assert!(markdown.contains("- window_title: Shopping list"));
    assert!(markdown.contains("- window_size: 1048x680"));
    assert!(!markdown.contains("## Result"));
}

#[test]
fn window_list_markdown_renders_windows_section() {
    let command = Command::WindowList;
    let response = ResponseEnvelope::success(
        "r1",
        json!({
            "windows": [
                {
                    "id": "notes_95b2a1",
                    "app": "Notes",
                    "title": "Notes",
                    "bounds": { "x": 1430, "y": 175, "width": 1048, "height": 680 },
                    "frontmost": true,
                    "visible": true
                },
                {
                    "id": "settings_01",
                    "app": "System Settings",
                    "title": "Screen & System Audio Recording",
                    "bounds": { "x": 120, "y": 70, "width": 1100, "height": 780 },
                    "frontmost": false,
                    "visible": true
                }
            ]
        }),
    );

    let markdown = render_markdown_response(&command, &response, false);
    assert!(markdown.contains("## Windows"));
    assert!(markdown.contains("### Notes"));
    assert!(markdown.contains("window_id: notes_95b2a1"));
    assert!(markdown.contains("app: Notes"));
    assert!(markdown.contains("window_size: 1048x680"));
    assert!(markdown.contains("### Screen & System Audio Recording"));
    assert!(markdown.contains("window_id: settings_01"));
    assert!(markdown.contains("app: System Settings"));
    assert!(markdown.contains("window_size: 1100x780"));
    assert!(!markdown.contains("- windows: 2 items"));
}

#[test]
fn pointer_click_markdown_includes_observe_delta_sections() {
    let command = Command::PointerClickId {
        id: "ocr_13".to_string(),
        button: PointerButton::Left,
        active_window: false,
        active_window_id: Some("news_bb9921".to_string()),
        observe: ObserveOptions::default(),
    };
    let response = ResponseEnvelope::success(
        "r1",
        json!({
            "click_target": {
                "id": "ocr_13",
                "source": "vision_ocr",
                "text": "House ballroom project",
                "x": 765,
                "y": 387
            },
            "observe": {
                "stability": "timeout",
                "changed": true,
                "elapsed_ms": 3487,
                "settle_ms": 3487,
                "active_window_id": "news_bb9921",
                "active_window_changed": false,
                "focus_changed": false,
                "focused_element_id": "ax_axstatictext",
                "tokens_delta": {
                    "added": [
                        {
                            "source": "vision_ocr",
                            "text": "halt to White House ballroom project",
                            "confidence": 1.0,
                            "bbox": [361, 122, 725, 46]
                        }
                    ],
                    "changed": [],
                    "removed": [
                        {
                            "source": "vision_ocr",
                            "text": "House ballroom project",
                            "confidence": 1.0,
                            "bbox": [451, 283, 145, 14]
                        }
                    ]
                }
            }
        }),
    );

    let markdown = render_markdown_response(&command, &response, false);
    assert!(markdown.contains("## Click Target"));
    assert!(markdown.contains("- request_id: r1"));
    assert!(markdown.contains("- id: ocr_13"));
    assert!(markdown.contains("## Observe"));
    assert!(markdown.contains("- stability: timeout"));
    assert!(markdown.contains("## Added"));
    assert!(markdown.contains("halt to White House ballroom project"));
    assert!(markdown.contains("## Removed"));
    assert!(markdown.contains("House ballroom project"));
}

#[test]
fn pointer_click_markdown_renders_changed_before_after() {
    let command = Command::PointerClickId {
        id: "ocr_13".to_string(),
        button: PointerButton::Left,
        active_window: false,
        active_window_id: Some("news_bb9921".to_string()),
        observe: ObserveOptions::default(),
    };
    let response = ResponseEnvelope::success(
        "r1",
        json!({
            "click_target": { "id": "ocr_13" },
            "observe": {
                "tokens_delta": {
                    "added": [],
                    "removed": [],
                    "changed": [
                        {
                            "before": {
                                "source": "vision_ocr",
                                "text": "old value",
                                "bbox": [10, 20, 30, 40]
                            },
                            "after": {
                                "source": "vision_ocr",
                                "text": "new value",
                                "bbox": [11, 21, 30, 40]
                            }
                        }
                    ]
                }
            }
        }),
    );
    let markdown = render_markdown_response(&command, &response, false);
    assert!(markdown.contains("## Changed"));
    assert!(markdown.contains("old value"));
    assert!(markdown.contains("new value"));
    assert!(markdown.contains("->"));
}
