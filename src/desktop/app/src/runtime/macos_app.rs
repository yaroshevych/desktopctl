use std::{
    sync::{
        OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use desktop_core::{
    error::AppError,
    ipc,
    protocol::{Command, RequestEnvelope, ResponseEnvelope, now_millis},
};

use super::{about, settings_dialog};
use crate::{
    launcher::controller as agent_launcher, service_client::ServiceClient, service_manager, trace,
};

const OVERLAY_LIVE_INTERVAL_MS: u64 = 200;
const OVERLAY_LIVE_DURATION_MS: u64 = 30_000;
const OVERLAY_ICON_RECHECK_DELAY_MS: u64 = 2_500;
const TRAY_ICON_RECONCILE_INTERVAL_MS: u64 = 1_000;
static OVERLAY_LIVE_ENABLED: AtomicBool = AtomicBool::new(false);
static OVERLAY_LIVE_SEQ: AtomicU64 = AtomicU64::new(1);
static OVERLAY_LIVE_GENERATION: AtomicU64 = AtomicU64::new(0);
static AGENT_ICON_RUNNING: AtomicBool = AtomicBool::new(false);
static AGENT_ICON_GENERATION: AtomicU64 = AtomicU64::new(0);
static TRAY_ICON_GENERATION: AtomicU64 = AtomicU64::new(0);

fn cli_gui_toggle_menu_label(disabled: bool) -> &'static str {
    if disabled {
        "Enable Agent Access"
    } else {
        "Disable Agent Access"
    }
}

// TrayIcon is !Send+!Sync; keep it in a thread-local so we never need to
// move it across threads. Icon updates are dispatched to the main thread via
// exec_async, so TRAY is always accessed from the same thread it was created on.
thread_local! {
    static TRAY: std::cell::RefCell<Option<tray_icon::TrayIcon>> = std::cell::RefCell::new(None);
    static MENU_STATE: std::cell::RefCell<Option<MenuState>> = std::cell::RefCell::new(None);
}

static ICON_IDLE: OnceLock<tray_icon::Icon> = OnceLock::new();
static ICON_ACTIVE: OnceLock<tray_icon::Icon> = OnceLock::new();
static ICON_AGENT_FRAMES: OnceLock<Vec<tray_icon::Icon>> = OnceLock::new();

#[derive(Clone)]
struct MenuState {
    toggle_cli_gui_ops: tray_icon::menu::MenuItem,
    stop_all_active_agents: tray_icon::menu::MenuItem,
}

fn on_gui_ops_state_changed(disabled: bool) {
    dispatch2::DispatchQueue::main().exec_async(move || {
        MENU_STATE.with(|cell| {
            if let Some(state) = cell.borrow().as_ref() {
                state
                    .toggle_cli_gui_ops
                    .set_text(cli_gui_toggle_menu_label(disabled));
            }
        });
    });
}

pub(crate) fn set_agent_running(running: bool) {
    let generation = AGENT_ICON_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    let tray_generation = TRAY_ICON_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    AGENT_ICON_RUNNING.store(running, Ordering::SeqCst);
    dispatch2::DispatchQueue::main().exec_async(move || {
        MENU_STATE.with(|cell| {
            if let Some(state) = cell.borrow().as_ref() {
                state.stop_all_active_agents.set_enabled(running);
            }
        });
    });
    if !running {
        reconcile_tray_icon(tray_generation);
        return;
    }
    thread::spawn(move || {
        let mut frame = 0usize;
        while AGENT_ICON_RUNNING.load(Ordering::SeqCst)
            && AGENT_ICON_GENERATION.load(Ordering::SeqCst) == generation
        {
            dispatch2::DispatchQueue::main().exec_async(move || {
                if !AGENT_ICON_RUNNING.load(Ordering::SeqCst)
                    || AGENT_ICON_GENERATION.load(Ordering::SeqCst) != generation
                {
                    return;
                }
                let icon = ICON_AGENT_FRAMES
                    .get()
                    .and_then(|frames| frames.get(frame % frames.len().max(1)))
                    .cloned();
                if let Some(icon) = icon {
                    TRAY.with(|cell| {
                        if let Some(tray) = cell.borrow().as_ref() {
                            let _ = tray.set_icon_with_as_template(Some(icon), true);
                        }
                    });
                }
            });
            frame = frame.wrapping_add(1);
            thread::sleep(Duration::from_millis(120));
        }
    });
}

fn reconcile_tray_icon(generation: u64) {
    thread::spawn(move || {
        for attempt in 0..2 {
            if attempt > 0 {
                thread::sleep(Duration::from_millis(OVERLAY_ICON_RECHECK_DELAY_MS));
            }
            let overlay_running = ServiceClient
                .status()
                .map(|status| status.overlay_running)
                .unwrap_or(false);
            dispatch2::DispatchQueue::main().exec_async(move || {
                if AGENT_ICON_RUNNING.load(Ordering::SeqCst)
                    || TRAY_ICON_GENERATION.load(Ordering::SeqCst) != generation
                {
                    return;
                }
                let icon = if overlay_running {
                    ICON_ACTIVE.get().cloned()
                } else {
                    ICON_IDLE.get().cloned()
                };
                TRAY.with(|cell| {
                    if let Some(tray) = cell.borrow().as_ref() {
                        let _ = tray.set_icon_with_as_template(icon, true);
                    }
                });
            });
            if !overlay_running {
                break;
            }
        }
    });
}

fn set_non_agent_tray_icon(active: bool) {
    let generation = TRAY_ICON_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    dispatch2::DispatchQueue::main().exec_async(move || {
        if AGENT_ICON_RUNNING.load(Ordering::SeqCst)
            || TRAY_ICON_GENERATION.load(Ordering::SeqCst) != generation
        {
            return;
        }
        let icon = if active {
            ICON_ACTIVE.get().cloned()
        } else {
            ICON_IDLE.get().cloned()
        };
        TRAY.with(|cell| {
            if let Some(tray) = cell.borrow().as_ref() {
                let _ = tray.set_icon_with_as_template(icon, true);
            }
        });
    });
}

fn start_tray_icon_reconciler() {
    thread::spawn(|| {
        loop {
            thread::sleep(Duration::from_millis(TRAY_ICON_RECONCILE_INTERVAL_MS));
            if AGENT_ICON_RUNNING.load(Ordering::SeqCst) {
                continue;
            }
            let active = ServiceClient
                .status()
                .map(|status| status.overlay_running)
                .unwrap_or(false);
            set_non_agent_tray_icon(active);
        }
    });
}

pub fn run() -> Result<(), AppError> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
    use tray_icon::{
        TrayIconBuilder, TrayIconEvent,
        menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
    };

    let mtm = MainThreadMarker::new()
        .ok_or_else(|| AppError::backend_unavailable("must run on main thread"))?;
    let ns_app = NSApplication::sharedApplication(mtm);
    let _ = ns_app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

    let status = service_manager::ensure_running()?;
    let client = ServiceClient;
    let permissions: desktop_core::protocol::PermissionsPayload =
        client.send_typed(Command::PermissionsCheck)?;
    let missing_permissions =
        !permissions.accessibility.granted || !permissions.screen_recording.granted;
    // One startup settings snapshot serves both launcher and tray setup.
    // Subsequent settings reloads continue to query the service normally.
    let startup_settings = client.settings().ok();
    agent_launcher::initialize(
        std::sync::Arc::new(set_agent_running),
        startup_settings.as_ref(),
    )?;
    agent_launcher::show_fake_completion_if_requested();

    let journal_enabled = startup_settings
        .as_ref()
        .and_then(|value| value.pointer("/journal/enabled").and_then(|v| v.as_bool()))
        .unwrap_or(false);
    if journal_enabled && !permissions.screen_recording.granted {
        notify_journal_needs_screen_recording();
    }

    let menu = Menu::new();
    let toggle_cli_gui_ops = MenuItem::new(
        cli_gui_toggle_menu_label(!status.agent_access_enabled),
        true,
        None,
    );
    let stop_all_active_agents = MenuItem::new("Stop All Active Agents", false, None);
    let settings_item = MenuItem::new("Settings…", true, None);
    let agent_launcher_item = MenuItem::new("Agent Launcher…", true, None);
    let toggle_overlay = MenuItem::new("Toggle Overlay", true, None);
    let about = MenuItem::new("About", true, None);
    let quit = MenuItem::new("Exit", true, None);
    let overlay_enabled = std::env::var("DESKTOPCTL_OVERLAY_MENU").is_ok();
    menu.append(&agent_launcher_item)
        .map_err(|e| AppError::backend_unavailable(e.to_string()))?;
    menu.append(&stop_all_active_agents)
        .map_err(|e| AppError::backend_unavailable(e.to_string()))?;
    menu.append(&PredefinedMenuItem::separator())
        .map_err(|e| AppError::backend_unavailable(e.to_string()))?;
    menu.append(&toggle_cli_gui_ops)
        .map_err(|e| AppError::backend_unavailable(e.to_string()))?;
    menu.append(&settings_item)
        .map_err(|e| AppError::backend_unavailable(e.to_string()))?;
    if overlay_enabled {
        menu.append(&PredefinedMenuItem::separator())
            .map_err(|e| AppError::backend_unavailable(e.to_string()))?;
        menu.append(&toggle_overlay)
            .map_err(|e| AppError::backend_unavailable(e.to_string()))?;
    }
    menu.append(&about)
        .map_err(|e| AppError::backend_unavailable(e.to_string()))?;
    menu.append(&PredefinedMenuItem::separator())
        .map_err(|e| AppError::backend_unavailable(e.to_string()))?;
    menu.append(&quit)
        .map_err(|e| AppError::backend_unavailable(e.to_string()))?;

    let toggle_cli_gui_ops_id = toggle_cli_gui_ops.id().clone();
    let toggle_overlay_id = toggle_overlay.id().clone();
    let settings_id = settings_item.id().clone();
    let agent_launcher_id = agent_launcher_item.id().clone();
    let stop_all_active_agents_id = stop_all_active_agents.id().clone();
    let about_id = about.id().clone();
    let quit_id = quit.id().clone();
    MENU_STATE.with(|cell| {
        *cell.borrow_mut() = Some(MenuState {
            toggle_cli_gui_ops: toggle_cli_gui_ops.clone(),
            stop_all_active_agents: stop_all_active_agents.clone(),
        });
    });
    MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
        if event.id == about_id {
            about::show();
            return;
        }
        if event.id == settings_id {
            settings_dialog::show(Some("launcher"));
            return;
        }
        if event.id == agent_launcher_id {
            // Let AppKit finish dismissing the status-item menu before showing
            // the launcher. Otherwise the menu's deactivation can immediately
            // hide the panel, leaving REQUESTED_VISIBLE set until the next
            // click.
            dispatch2::DispatchQueue::main().exec_async(agent_launcher::toggle);
            return;
        }
        if event.id == stop_all_active_agents_id {
            agent_launcher::cancel_all();
            return;
        }
        if event.id == toggle_cli_gui_ops_id {
            thread::spawn(|| {
                let current = ServiceClient.status().ok();
                let enabled = !current
                    .as_ref()
                    .map(|status| status.agent_access_enabled)
                    .unwrap_or(false);
                let disabled = !enabled;
                let result = ServiceClient.set_agent_access(enabled);
                trace::log(format_args!(
                    "menubar:toggle_cli_gui_ops disabled={disabled}"
                ));

                if result.is_ok() {
                    on_gui_ops_state_changed(disabled);
                }
                if disabled && current.is_some_and(|status| status.overlay_running) {
                    stop_overlay_live_loop();
                    set_non_agent_tray_icon(false);
                }
            });
            return;
        }
        if event.id == toggle_overlay_id {
            thread::spawn(|| {
                trace::log("menubar:toggle_overlay click");
                let was_active = ServiceClient
                    .status()
                    .map(|status| status.overlay_running)
                    .unwrap_or(false);
                let result = if was_active {
                    let result = ServiceClient.send(Command::OverlayStop);
                    if result.is_ok() {
                        stop_overlay_live_loop();
                    }
                    result
                } else {
                    let result = ServiceClient.send(Command::OverlayStart {
                        duration_ms: Some(OVERLAY_LIVE_DURATION_MS),
                    });
                    if result.is_ok() {
                        start_overlay_live_loop();
                    }
                    result
                };
                if let Err(err) = result {
                    trace::log(format_args!("menubar:toggle_overlay err {err}"));
                    eprintln!("overlay toggle failed: {err}");
                } else {
                    let is_active = ServiceClient
                        .status()
                        .map(|status| status.overlay_running)
                        .unwrap_or(!was_active);
                    trace::log(format_args!("menubar:toggle_overlay ok active={is_active}"));
                    set_non_agent_tray_icon(is_active);
                }
            });
            return;
        }
        if event.id == quit_id {
            settings_dialog::terminate_active();
            crate::launcher::controller::flush_pending_sessions();
            if let Err(error) = ServiceClient.shutdown() {
                trace::log(format_args!("menubar:shutdown_daemon_failed {error}"));
            }
            std::process::exit(0);
        }
    }));

    // DesktopCtl does not consume tray mouse events. Register a no-op handler
    // so tray-icon drops Enter/Move/Leave events instead of retaining them in
    // its unbounded default channel while the pointer is over the status item.
    TrayIconEvent::set_event_handler(Some(|_| {}));

    // Pre-render both icons; fall back gracefully if SF symbol rendering fails.
    let idle = icon_idle().unwrap_or_else(|e| {
        eprintln!("icon_idle failed ({e}), using placeholder");
        placeholder_icon()
    });
    let active = icon_active().unwrap_or_else(|e| {
        eprintln!("icon_active failed ({e}), using placeholder");
        placeholder_icon()
    });
    let _ = ICON_IDLE.set(idle.clone());
    let _ = ICON_ACTIVE.set(active);
    let _ = ICON_AGENT_FRAMES.set(icon_agent_frames().unwrap_or_default());

    let tray = TrayIconBuilder::new()
        .with_tooltip("DesktopCtl")
        .with_menu(Box::new(menu))
        .with_icon(idle)
        .with_icon_as_template(true)
        .build()
        .map_err(|e| AppError::backend_unavailable(e.to_string()))?;
    TRAY.with(|cell| *cell.borrow_mut() = Some(tray));
    start_tray_icon_reconciler();
    if missing_permissions {
        settings_dialog::show_with_settings(Some("permissions"), startup_settings);
    }

    ns_app.run();
    Ok(())
}

fn notify_journal_needs_screen_recording() {
    use objc2::{class, msg_send, runtime::AnyObject};
    use objc2_foundation::NSString;
    unsafe {
        let notif: *mut AnyObject = msg_send![class!(NSUserNotification), new];
        if notif.is_null() {
            return;
        }
        let title = NSString::from_str("DesktopCtl: Journal Paused");
        let body = NSString::from_str(
            "Grant Screen Recording in System Settings → Privacy & Security to enable Journal.",
        );
        let _: () = msg_send![notif, setTitle: &*title];
        let _: () = msg_send![notif, setInformativeText: &*body];
        let center: *mut AnyObject = msg_send![
            class!(NSUserNotificationCenter),
            defaultUserNotificationCenter
        ];
        if !center.is_null() {
            let _: () = msg_send![center, deliverNotification: notif];
        }
    }
}

/// Idle icon: just the aperture shutter, no frame.
fn icon_idle() -> Result<tray_icon::Icon, AppError> {
    use objc2_foundation::{NSPoint, NSRect, NSSize};
    const W: isize = 36;
    // Draw aperture at 90% so it has a little breathing room.
    let scale = 0.90_f64;
    let size = NSSize::new(W as f64 * scale, W as f64 * scale);
    let offset = ((W as f64 - size.width) / 2.0).round();
    let rect = NSRect {
        origin: NSPoint {
            x: offset,
            y: offset,
        },
        size,
    };
    render_sf_icon(W, &[("camera.aperture", rect)])
}

/// Active icon: viewfinder frame + aperture shutter inside it.
fn icon_active() -> Result<tray_icon::Icon, AppError> {
    use objc2_foundation::{NSPoint, NSRect, NSSize};
    const W: isize = 36;
    let full = NSRect {
        origin: NSPoint { x: 0.0, y: 0.0 },
        size: NSSize::new(W as f64, W as f64),
    };
    let ap_scale = 0.72_f64;
    let ap_size = NSSize::new(W as f64 * ap_scale, W as f64 * ap_scale);
    let ap_off = ((W as f64 - ap_size.width) / 2.0).round();
    let aperture = NSRect {
        origin: NSPoint {
            x: ap_off,
            y: ap_off,
        },
        size: ap_size,
    };
    render_sf_icon(W, &[("viewfinder", full), ("camera.aperture", aperture)])
}

fn icon_agent_frames() -> Result<Vec<tray_icon::Icon>, AppError> {
    use objc2_foundation::{NSPoint, NSRect, NSSize};
    const W: isize = 36;
    let scale = 0.90_f64;
    let size = NSSize::new(W as f64 * scale, W as f64 * scale);
    let offset = ((W as f64 - size.width) / 2.0).round();
    let rect = NSRect {
        origin: NSPoint {
            x: offset,
            y: offset,
        },
        size,
    };
    (0..12)
        .map(|phase| render_sf_icon_rotated(W, &[("camera.aperture", rect)], phase as f64 * 30.0))
        .collect()
}

/// Renders the given SF symbols at the specified rects into a single W×W RGBA icon.
/// Symbols are drawn in order (painter's algorithm: first = bottom).
fn render_sf_icon(
    w: isize,
    symbols: &[(&str, objc2_foundation::NSRect)],
) -> Result<tray_icon::Icon, AppError> {
    render_sf_icon_rotated(w, symbols, 0.0)
}

fn render_sf_icon_rotated(
    w: isize,
    symbols: &[(&str, objc2_foundation::NSRect)],
    angle_degrees: f64,
) -> Result<tray_icon::Icon, AppError> {
    use objc2::{class, msg_send, runtime::AnyObject};
    use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};

    let err = |s: &str| AppError::backend_unavailable(s);
    const SOURCE_OVER: usize = 2; // NSCompositingOperationSourceOver
    let zero_rect = NSRect {
        origin: NSPoint { x: 0.0, y: 0.0 },
        size: NSSize::new(0.0, 0.0),
    };

    unsafe {
        let device_rgb = NSString::from_str("NSDeviceRGBColorSpace");
        let rep_alloc: *mut AnyObject = msg_send![class!(NSBitmapImageRep), alloc];
        let rep: *mut AnyObject = msg_send![
            rep_alloc,
            initWithBitmapDataPlanes: std::ptr::null_mut::<*mut u8>(),
            pixelsWide: w,
            pixelsHigh: w,
            bitsPerSample: 8isize,
            samplesPerPixel: 4isize,
            hasAlpha: true,
            isPlanar: false,
            colorSpaceName: &*device_rgb,
            bytesPerRow: 0isize,
            bitsPerPixel: 32isize
        ];
        if rep.is_null() {
            return Err(err("NSBitmapImageRep init failed"));
        }

        let ctx: *mut AnyObject = msg_send![
            class!(NSGraphicsContext),
            graphicsContextWithBitmapImageRep: rep
        ];
        if ctx.is_null() {
            return Err(err("NSGraphicsContext from bitmap failed"));
        }

        let _: () = msg_send![class!(NSGraphicsContext), saveGraphicsState];
        let _: () = msg_send![class!(NSGraphicsContext), setCurrentContext: ctx];

        if angle_degrees != 0.0 {
            let transform: *mut AnyObject = msg_send![class!(NSAffineTransform), transform];
            let half = w as f64 / 2.0;
            let _: () = msg_send![transform, translateXBy: half, yBy: half];
            let _: () = msg_send![transform, rotateByDegrees: angle_degrees];
            let _: () = msg_send![transform, translateXBy: -half, yBy: -half];
            let _: () = msg_send![transform, concat];
        }

        // Black on transparent - template flag inverts to white on dark menu bars.
        let black: *mut AnyObject = msg_send![class!(NSColor), blackColor];
        let _: () = msg_send![black, set];

        for (name, rect) in symbols {
            let ns_name = NSString::from_str(name);
            let sym: *mut AnyObject = msg_send![
                class!(NSImage),
                imageWithSystemSymbolName: &*ns_name,
                accessibilityDescription: std::ptr::null::<AnyObject>()
            ];
            if !sym.is_null() {
                let _: () = msg_send![
                    sym,
                    drawInRect: *rect,
                    fromRect: zero_rect,
                    operation: SOURCE_OVER,
                    fraction: 1.0f64
                ];
            }
        }

        let _: () = msg_send![class!(NSGraphicsContext), restoreGraphicsState];

        let bpr: isize = msg_send![rep, bytesPerRow];
        let data: *const u8 = msg_send![rep, bitmapData];
        if data.is_null() {
            return Err(err("bitmapData is null"));
        }
        let bpr = bpr as usize;
        let mut rgba = Vec::with_capacity(w as usize * w as usize * 4);
        for row in 0..w as usize {
            let src = std::slice::from_raw_parts(data.add(row * bpr), w as usize * 4);
            rgba.extend_from_slice(src);
        }

        tray_icon::Icon::from_rgba(rgba, w as u32, w as u32).map_err(|e| err(&e.to_string()))
    }
}

/// Minimal placeholder used only if SF symbol rendering fails.
fn placeholder_icon() -> tray_icon::Icon {
    let w = 18u32;
    let rgba = vec![0xffu8; (w * w * 4) as usize]; // solid white square
    tray_icon::Icon::from_rgba(rgba, w, w).expect("placeholder icon")
}

fn stop_overlay_live_loop_after_expiry(generation: u64) {
    if OVERLAY_LIVE_GENERATION.load(Ordering::SeqCst) != generation {
        return;
    }
    OVERLAY_LIVE_GENERATION.fetch_add(1, Ordering::SeqCst);
    OVERLAY_LIVE_ENABLED.store(false, Ordering::SeqCst);
    let _ = ServiceClient.send(Command::OverlayStop);
    set_non_agent_tray_icon(false);
    trace::log("overlay:live_loop auto_stop");
}

fn start_overlay_live_loop() {
    if OVERLAY_LIVE_ENABLED
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        trace::log("overlay:live_loop already_running");
        return;
    }
    let generation = OVERLAY_LIVE_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    if !OVERLAY_LIVE_ENABLED.load(Ordering::SeqCst) {
        return;
    }
    trace::log("overlay:live_loop start");
    thread::spawn(move || {
        let mut consecutive_errors: usize = 0;
        let deadline = Instant::now() + Duration::from_millis(OVERLAY_LIVE_DURATION_MS);
        while OVERLAY_LIVE_ENABLED.load(Ordering::SeqCst)
            && OVERLAY_LIVE_GENERATION.load(Ordering::SeqCst) == generation
        {
            if Instant::now() >= deadline {
                stop_overlay_live_loop_after_expiry(generation);
                return;
            }
            let tick_start = Instant::now();
            let request_id = format!(
                "overlay-live-{}-{}",
                now_millis(),
                OVERLAY_LIVE_SEQ.fetch_add(1, Ordering::SeqCst)
            );
            let request = RequestEnvelope::new(
                request_id,
                Command::ScreenTokenize {
                    all: false,
                    overlay_out_path: None,
                    window_query: None,
                    screenshot_path: None,
                    journal: false,
                    list_all_windows: false,
                    active_window: true,
                    active_window_id: None,
                    region: None,
                },
            );
            let mut tick_status = "ok";
            match ipc::send_request(&request) {
                Ok(ResponseEnvelope::Success(_)) => {
                    if consecutive_errors > 0 {
                        trace::log("overlay:live_loop recovered");
                        consecutive_errors = 0;
                    }
                }
                Ok(ResponseEnvelope::Error(err)) => {
                    tick_status = "tick_error";
                    consecutive_errors += 1;
                    if consecutive_errors == 1 || consecutive_errors % 25 == 0 {
                        trace::log(format_args!(
                            "overlay:live_loop tick_error code={:?} msg={}",
                            err.error.code, err.error.message
                        ));
                    }
                }
                Err(err) => {
                    tick_status = "ipc_error";
                    consecutive_errors += 1;
                    if consecutive_errors == 1 || consecutive_errors % 25 == 0 {
                        trace::log(format_args!("overlay:live_loop ipc_error {err}"));
                    }
                }
            }
            trace::log(format_args!(
                "overlay:live_loop timing_ms={} status={}",
                tick_start.elapsed().as_millis(),
                tick_status
            ));
            thread::sleep(Duration::from_millis(OVERLAY_LIVE_INTERVAL_MS));
        }
        if OVERLAY_LIVE_GENERATION.load(Ordering::SeqCst) == generation {
            trace::log("overlay:live_loop stop");
        }
    });
}

fn stop_overlay_live_loop() {
    OVERLAY_LIVE_GENERATION.fetch_add(1, Ordering::SeqCst);
    if OVERLAY_LIVE_ENABLED.swap(false, Ordering::SeqCst) {
        trace::log("overlay:live_loop stop_requested");
    } else {
        trace::log("overlay:live_loop already_stopped");
    }
}
