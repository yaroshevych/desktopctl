use super::*;

pub(crate) fn execute_resident_command(command: Command) -> Result<Value, AppError> {
    execute_with_context(command, true, &RequestContext::default())
}

#[cfg(target_os = "macos")]
pub(crate) fn active_window_description() -> Result<Value, AppError> {
    use desktop_core::protocol::{ActiveWindowPayload, WindowSummary};

    let frontmost_pid = capture_active_window_for_agent_launcher();
    let target = frontmost_pid
        .map(resolve_agent_launcher_target)
        .transpose()?
        .map(|window| WindowSummary {
            id: window.id,
            window_ref: window.window_ref,
            pid: window.pid,
            app: window.app,
            title: window.title,
            document_url: window.document_url,
            bounds: window.bounds,
            frontmost: window.frontmost,
            visible: window.visible,
        });
    serde_json::to_value(ActiveWindowPayload {
        frontmost_pid,
        target,
    })
    .map_err(|error| AppError::internal(format!("encode active window failed: {error}")))
}

pub(crate) fn settings_get() -> Result<Value, AppError> {
    let journal = crate::journal::load_current_from_disk().config;
    let policy = crate::policy::load_with_diagnostics();
    let launcher = crate::storage::load_launcher()
        .map_err(AppError::internal)?
        .unwrap_or_default();
    Ok(json!({
        "journal": journal,
        "app_policy": policy.config,
        "app_policy_warning": policy.warning,
        "launcher": launcher,
    }))
}

pub(crate) fn settings_update(
    journal: Option<Value>,
    app_policy: Option<Value>,
    launcher: Option<Value>,
) -> Result<Value, AppError> {
    if let Some(value) = journal {
        let config: crate::journal::JournalConfig =
            serde_json::from_value(value).map_err(|error| {
                AppError::invalid_argument(format!("invalid journal settings: {error}"))
            })?;
        crate::journal::apply(config).map_err(AppError::internal)?;
    }
    if let Some(value) = app_policy {
        let mut config: crate::policy::AppPolicyConfig =
            serde_json::from_value(value).map_err(|error| {
                AppError::invalid_argument(format!("invalid app policy settings: {error}"))
            })?;
        config.agent_access_disabled = crate::policy::current().agent_access_disabled;
        crate::policy::save(&config).map_err(AppError::internal)?;
        crate::policy::set_current(&config);
    }
    if let Some(value) = launcher {
        let config: crate::storage::LauncherConfig =
            serde_json::from_value(value).map_err(|error| {
                AppError::invalid_argument(format!("invalid launcher settings: {error}"))
            })?;
        crate::storage::save_launcher(&config).map_err(AppError::internal)?;
    }
    Ok(json!({ "saved": true }))
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn active_window_description() -> Result<Value, AppError> {
    Err(AppError::new(
        desktop_core::error::ErrorCode::UnsupportedPlatform,
        "active window description is currently supported only on macOS",
    ))
}

#[cfg(target_os = "macos")]
pub(crate) fn capture_active_window_for_agent_launcher() -> Option<i64> {
    platform::ax::frontmost_app_pid()
}

#[cfg(target_os = "macos")]
pub(crate) fn resolve_agent_launcher_target(
    pid: i64,
) -> Result<platform::windowing::WindowInfo, AppError> {
    let bounds = platform::ax::focused_window_bounds_for_pid(pid);
    window_context::resolve_window_target_for_pid(pid, bounds.as_ref())
}

#[cfg(test)]
pub(crate) fn execute(command: Command) -> Result<Value, AppError> {
    execute_resident_command(command)
}

pub(crate) fn is_input_command(command: &Command) -> bool {
    matches!(
        command,
        Command::PointerMove { .. }
            | Command::PointerDown { .. }
            | Command::PointerUp { .. }
            | Command::PointerClick { .. }
            | Command::PointerClickText { .. }
            | Command::PointerClickId { .. }
            | Command::PointerScroll { .. }
            | Command::PointerDrag { .. }
            | Command::UiType { .. }
            | Command::KeyHotkey { .. }
            | Command::KeyEnter { .. }
            | Command::KeyEscape { .. }
    )
}

pub(crate) fn execute_with_context(
    command: Command,
    overlay_token_updates_enabled: bool,
    request_context: &RequestContext,
) -> Result<Value, AppError> {
    if let Some(h) = request_context.human {
        if is_input_command(&command) {
            human::jitter_sleep(h.jitter_ms[0], h.jitter_ms[1]);
        }
    }
    match command {
        Command::Ping => Ok(json!({ "message": "pong" })),
        Command::ServiceStatus => {
            serde_json::to_value(desktop_core::protocol::ServiceStatusPayload {
                service_version: env!("CARGO_PKG_VERSION").to_string(),
                protocol_min: desktop_core::protocol::MIN_PROTOCOL_VERSION,
                protocol_max: desktop_core::protocol::PROTOCOL_VERSION,
                capabilities: vec![
                    "automation".to_string(),
                    "permissions".to_string(),
                    "windowing".to_string(),
                ],
                agent_access_enabled: !gui_ops_disabled(),
                overlay_running: crate::overlay::is_active(),
            })
            .map_err(|error| AppError::internal(format!("encode service status failed: {error}")))
        }
        Command::Shutdown => {
            SHUTDOWN_REQUESTED.store(true, Ordering::SeqCst);
            Ok(json!({ "shutting_down": true }))
        }
        Command::ActiveWindowDescribe => active_window_description(),
        Command::ActiveAppPid => serde_json::to_value(capture_active_window_for_agent_launcher())
            .map_err(|error| AppError::internal(format!("encode active app PID failed: {error}"))),
        Command::WindowDescribeForPid { pid } => {
            use desktop_core::protocol::WindowSummary;

            let window = resolve_agent_launcher_target(pid)?;
            serde_json::to_value(WindowSummary {
                id: window.id,
                window_ref: window.window_ref,
                pid: window.pid,
                app: window.app,
                title: window.title,
                document_url: window.document_url,
                bounds: window.bounds,
                frontmost: window.frontmost,
                visible: window.visible,
            })
            .map_err(|error| AppError::internal(format!("encode window failed: {error}")))
        }
        Command::AgentAccessSet { enabled } => {
            set_gui_ops_disabled(!enabled);
            if !enabled && crate::overlay::is_active() {
                crate::overlay::stop_overlay()?;
            }
            Ok(json!({ "enabled": enabled }))
        }
        Command::SettingsGet => settings_get(),
        Command::SettingsUpdate {
            journal,
            app_policy,
            launcher,
        } => settings_update(journal, app_policy, launcher),
        Command::DisableGui => {
            set_gui_ops_disabled(true);
            Ok(json!({}))
        }
        Command::AppHide { name } => commands::app::hide(name),
        Command::AppShow { name } => commands::app::show(name),
        Command::AppIsolate { name } => commands::app::isolate(name),
        Command::WindowList => commands::window::list(),
        Command::WindowBounds { title } => commands::window::bounds(title),
        Command::WindowFocus { title } => commands::window::focus(title),
        Command::OpenApp {
            name,
            args,
            wait,
            timeout_ms,
            background,
        } => commands::app::open(name, args, wait, timeout_ms, background),
        Command::PointerMove {
            x,
            y,
            absolute,
            active_window,
            active_window_id,
        } => commands::input::pointer_move(
            x,
            y,
            absolute,
            active_window,
            active_window_id,
            request_context,
        ),
        Command::PointerDown {
            x,
            y,
            button,
            active_window,
            active_window_id,
        } => commands::input::pointer_down(x, y, button, active_window, active_window_id),
        Command::PointerUp {
            x,
            y,
            button,
            active_window,
            active_window_id,
        } => commands::input::pointer_up(x, y, button, active_window, active_window_id),
        Command::PointerClick {
            x,
            y,
            absolute,
            button,
            observe,
            active_window,
            active_window_id,
        } => commands::input::pointer_click(
            x,
            y,
            absolute,
            button,
            observe,
            active_window,
            active_window_id,
            request_context,
        ),
        Command::PointerScroll {
            id,
            dx,
            dy,
            observe,
            active_window,
            active_window_id,
        } => commands::input::pointer_scroll(
            id,
            dx,
            dy,
            observe,
            active_window,
            active_window_id,
            request_context,
        ),
        Command::PointerDrag {
            x1,
            y1,
            x2,
            y2,
            hold_ms,
            active_window,
            active_window_id,
        } => {
            commands::input::pointer_drag(x1, y1, x2, y2, hold_ms, active_window, active_window_id)
        }
        Command::UiType {
            text,
            observe,
            active_window,
            active_window_id,
        } => commands::input::key_type(
            text,
            observe,
            active_window,
            active_window_id,
            request_context,
        ),
        Command::KeyHotkey {
            hotkey,
            observe,
            active_window,
            active_window_id,
        } => commands::input::key_hotkey(hotkey, observe, active_window, active_window_id),
        Command::KeyEnter {
            observe,
            active_window,
            active_window_id,
        } => commands::input::key_enter(observe, active_window, active_window_id),
        Command::KeyEscape {
            observe,
            active_window,
            active_window_id,
        } => commands::input::key_escape(observe, active_window, active_window_id),
        Command::ScreenCapture {
            out_path,
            overlay,
            active_window,
            active_window_id,
            region,
        } => {
            commands::screen::screenshot(out_path, overlay, active_window, active_window_id, region)
        }
        Command::ScreenTokenize {
            overlay_out_path,
            window_query,
            screenshot_path,
            journal,
            list_all_windows,
            all,
            active_window,
            active_window_id,
            region,
        } => commands::screen::tokenize(
            overlay_out_path,
            window_query,
            screenshot_path,
            journal,
            list_all_windows,
            all,
            active_window,
            active_window_id,
            region,
            overlay_token_updates_enabled,
        ),
        Command::ScreenFindText { text, all } => commands::screen::find_text(text, all),
        Command::MenuList {
            active_window,
            active_window_id,
            system,
            all,
        } => commands::menu::list(
            active_window,
            active_window_id,
            system,
            all,
            request_context.menu_list_target.as_ref(),
        ),
        Command::MenuClick {
            id,
            path,
            active_window,
            active_window_id,
        } => commands::menu::click(id, path, active_window, active_window_id),
        Command::OverlayStart { duration_ms } => commands::overlay::start(duration_ms),
        Command::OverlayStop => commands::overlay::stop(),
        Command::WaitText {
            text,
            timeout_ms,
            interval_ms,
            disappear,
        } => commands::screen::wait_text(text, timeout_ms, interval_ms, disappear),
        Command::PointerClickText {
            text,
            button,
            active_window,
            active_window_id,
            observe,
        } => commands::pointer::click_text(
            text,
            button,
            active_window,
            active_window_id,
            observe,
            request_context,
        ),
        Command::PointerClickId {
            id,
            button,
            active_window,
            active_window_id,
            observe,
        } => commands::pointer::click_id(
            id,
            button,
            active_window,
            active_window_id,
            observe,
            request_context,
        ),
        Command::ClipboardRead => commands::misc::clipboard_read(),
        Command::ClipboardWrite { text } => commands::misc::clipboard_write(text),
        Command::PermissionsCheck => commands::misc::permissions_check(),
        Command::DebugSnapshot => commands::misc::debug_snapshot(),
        Command::RequestShow { request_id } => commands::misc::request_show(request_id),
        Command::RequestList { limit } => commands::misc::request_list(limit),
        Command::RequestScreenshot {
            request_id,
            out_path,
        } => commands::misc::request_screenshot(request_id, out_path),
        Command::RequestResponse { request_id } => commands::misc::request_response(request_id),
        Command::RequestSearch {
            text,
            limit,
            command,
        } => commands::misc::request_search(text, limit, command),
        Command::ReplayRecord { duration_ms, stop } => {
            commands::misc::replay_record(duration_ms, stop)
        }
        Command::ReplayLoad { session_dir } => commands::misc::replay_load(session_dir),
    }
}

pub(crate) fn resolve_pointer_click_point(
    x: u32,
    y: u32,
    absolute: bool,
    active_window: bool,
    active_window_id: Option<&str>,
    request_context: &RequestContext,
) -> Result<Point, AppError> {
    if absolute {
        return Ok(Point::new(x, y));
    }
    let bounds = if active_window {
        let target = if let Some(reference) = active_window_id {
            assert_active_window_id_matches(reference)?
        } else {
            resolve_active_window_target()?
        };
        target.bounds
    } else {
        click_scope_window_bounds(request_context).ok_or_else(|| {
            AppError::target_not_found(
                "frontmost window bounds unavailable for relative pointer action; use --absolute",
            )
        })?
    };
    let abs_x = (bounds.x + x as f64).round().max(0.0) as u32;
    let abs_y = (bounds.y + y as f64).round().max(0.0) as u32;
    Ok(Point::new(abs_x, abs_y))
}

pub(crate) fn resolve_tokenize_region_bounds(
    base: desktop_core::protocol::Bounds,
    region: Option<&desktop_core::protocol::Bounds>,
) -> Result<desktop_core::protocol::Bounds, AppError> {
    resolve_relative_region_bounds("tokenize", base, region)
}

pub(crate) fn resolve_capture_region_bounds(
    base: desktop_core::protocol::Bounds,
    region: Option<&desktop_core::protocol::Bounds>,
) -> Result<desktop_core::protocol::Bounds, AppError> {
    resolve_relative_region_bounds("screenshot", base, region)
}

pub(crate) fn resolve_relative_region_bounds(
    command_name: &str,
    base: desktop_core::protocol::Bounds,
    region: Option<&desktop_core::protocol::Bounds>,
) -> Result<desktop_core::protocol::Bounds, AppError> {
    let Some(region) = region else {
        return Ok(base);
    };
    if region.width <= 0.0 || region.height <= 0.0 {
        return Err(AppError::invalid_argument(format!(
            "{command_name} --region width/height must be > 0"
        )));
    }
    if region.x < 0.0 || region.y < 0.0 {
        return Err(AppError::invalid_argument(format!(
            "{command_name} --region x/y must be >= 0"
        )));
    }

    let x = base.x + region.x;
    let y = base.y + region.y;
    let right = x + region.width;
    let bottom = y + region.height;
    let base_right = base.x + base.width;
    let base_bottom = base.y + base.height;

    if x < base.x || y < base.y || right > base_right || bottom > base_bottom {
        return Err(AppError::invalid_argument(format!(
            "{command_name} --region ({:.0},{:.0},{:.0},{:.0}) exceeds target bounds ({:.0},{:.0},{:.0},{:.0})",
            region.x,
            region.y,
            region.width,
            region.height,
            base.x,
            base.y,
            base.width,
            base.height
        )));
    }

    Ok(desktop_core::protocol::Bounds {
        x,
        y,
        width: region.width,
        height: region.height,
    })
}

pub(super) fn wait_for_open_app(app_name: &str, timeout_ms: u64) -> Result<(), AppError> {
    let needle = app_name.to_lowercase();
    let start = Instant::now();
    loop {
        if let Some(frontmost) = window_target::frontmost_app_name() {
            if frontmost.to_lowercase().contains(&needle) {
                return Ok(());
            }
        }
        if start.elapsed().as_millis() as u64 >= timeout_ms {
            return Err(AppError::timeout(format!(
                "timed out waiting for app \"{app_name}\" to become frontmost"
            )));
        }
        thread::sleep(Duration::from_millis(150));
    }
}
