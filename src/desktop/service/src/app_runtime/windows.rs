use std::cell::RefCell;
use std::sync::atomic::{AtomicU32, Ordering};

use desktop_core::error::AppError;
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};

use super::about_windows as about;
use super::journal_dialog_windows;
use crate::{journal, server, trace};

// WM_APP + 1: update toggle label. wParam = 1 (disabled) or 0 (enabled).
const WM_UPDATE_TOGGLE_LABEL: u32 = windows_sys::Win32::UI::WindowsAndMessaging::WM_APP + 1;
const WM_UPDATE_JOURNAL_LABEL: u32 = windows_sys::Win32::UI::WindowsAndMessaging::WM_APP + 2;
static MAIN_THREAD_ID: AtomicU32 = AtomicU32::new(0);

thread_local! {
    static TRAY: RefCell<Option<tray_icon::TrayIcon>> = RefCell::new(None);
    static MENU_STATE: RefCell<Option<MenuState>> = RefCell::new(None);
}

#[derive(Clone)]
struct MenuState {
    toggle_cli_gui_ops: tray_icon::menu::MenuItem,
    journal: tray_icon::menu::MenuItem,
}

fn cli_gui_toggle_menu_label(disabled: bool) -> &'static str {
    if disabled {
        "Enable Agent Access"
    } else {
        "Disable Agent Access"
    }
}

fn on_gui_ops_state_changed(disabled: bool) {
    let tid = MAIN_THREAD_ID.load(Ordering::Relaxed);
    if tid == 0 {
        return;
    }
    // Called from a background IPC thread — post to main thread's message queue.
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::PostThreadMessageW(
            tid,
            WM_UPDATE_TOGGLE_LABEL,
            disabled as usize,
            0,
        );
    }
}

fn journal_menu_label(active: bool) -> &'static str {
    if active {
        "Journal (Active)"
    } else {
        "Journal (Inactive)"
    }
}

fn on_journal_state_changed(active: bool) {
    let tid = MAIN_THREAD_ID.load(Ordering::Relaxed);
    if tid == 0 {
        return;
    }
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::PostThreadMessageW(
            tid,
            WM_UPDATE_JOURNAL_LABEL,
            active as usize,
            0,
        );
    }
}

pub(crate) fn run() -> Result<(), AppError> {
    enable_per_monitor_dpi_awareness();
    let args: Vec<String> = std::env::args().collect();
    let background = args.iter().any(|a| a == "--background");
    if args.iter().any(|a| a == "--on-demand") {
        return server::run_blocking(
            server::DaemonConfig::on_demand().with_background_input(background),
        );
    }

    use tray_icon::{
        TrayIconBuilder,
        menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
    };

    server::start_background(server::DaemonConfig::resident().with_background_input(background))?;
    journal::start_from_disk();

    let menu = Menu::new();
    let toggle_cli_gui_ops = MenuItem::new(
        cli_gui_toggle_menu_label(server::gui_ops_disabled()),
        true,
        None,
    );
    let journal_item = MenuItem::new(journal_menu_label(journal::is_active()), true, None);
    let about = MenuItem::new("About", true, None);
    let quit = MenuItem::new("Exit", true, None);

    menu.append(&toggle_cli_gui_ops)
        .map_err(|e| AppError::backend_unavailable(e.to_string()))?;
    menu.append(&journal_item)
        .map_err(|e| AppError::backend_unavailable(e.to_string()))?;
    menu.append(&about)
        .map_err(|e| AppError::backend_unavailable(e.to_string()))?;
    menu.append(&PredefinedMenuItem::separator())
        .map_err(|e| AppError::backend_unavailable(e.to_string()))?;
    menu.append(&quit)
        .map_err(|e| AppError::backend_unavailable(e.to_string()))?;

    let toggle_cli_gui_ops_id = toggle_cli_gui_ops.id().clone();
    let journal_id = journal_item.id().clone();
    let about_id = about.id().clone();
    let quit_id = quit.id().clone();

    MENU_STATE.with(|cell| {
        *cell.borrow_mut() = Some(MenuState {
            toggle_cli_gui_ops: toggle_cli_gui_ops.clone(),
            journal: journal_item.clone(),
        });
    });

    server::register_gui_ops_state_hook(on_gui_ops_state_changed);
    journal::register_state_hook(on_journal_state_changed);

    MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
        if event.id == about_id {
            about::show();
            return;
        }
        if event.id == toggle_cli_gui_ops_id {
            let disabled = !server::gui_ops_disabled();
            server::set_gui_ops_disabled(disabled);
            trace::log(format_args!("menu:toggle_cli_gui_ops disabled={disabled}"));
            return;
        }
        if event.id == journal_id {
            journal_dialog_windows::show();
            return;
        }
        if event.id == quit_id {
            std::process::exit(0);
        }
    }));

    let tray = TrayIconBuilder::new()
        .with_tooltip("DesktopCtl")
        .with_menu(Box::new(menu))
        .with_icon(icon_idle())
        .build()
        .map_err(|e| AppError::backend_unavailable(e.to_string()))?;

    TRAY.with(|cell| *cell.borrow_mut() = Some(tray));

    // Store main thread ID so on_gui_ops_state_changed can PostThreadMessage here.
    MAIN_THREAD_ID.store(
        unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() },
        Ordering::Relaxed,
    );

    // Run the Win32 message loop for the tray icon
    run_message_loop()
}

fn run_message_loop() -> Result<(), AppError> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, GetMessageW, MSG, TranslateMessage,
    };

    let mut msg: MSG = unsafe { std::mem::zeroed() };

    loop {
        // NULL hwnd = thread messages + all window messages
        let ret = unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) };
        if ret == 0 || ret == -1 {
            if ret == -1 {
                return Err(AppError::backend_unavailable("GetMessageW failed"));
            }
            break;
        }
        if msg.message == WM_UPDATE_TOGGLE_LABEL {
            let disabled = msg.wParam != 0;
            MENU_STATE.with(|cell| {
                if let Some(state) = cell.borrow().as_ref() {
                    state
                        .toggle_cli_gui_ops
                        .set_text(cli_gui_toggle_menu_label(disabled));
                }
            });
            continue;
        }
        if msg.message == WM_UPDATE_JOURNAL_LABEL {
            let active = msg.wParam != 0;
            MENU_STATE.with(|cell| {
                if let Some(state) = cell.borrow().as_ref() {
                    state.journal.set_text(journal_menu_label(active));
                }
            });
            continue;
        }
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    Ok(())
}

fn enable_per_monitor_dpi_awareness() {
    // SAFETY: process-wide DPI awareness bootstrap; failure is non-fatal and expected if already set.
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

/// Idle icon: aperture/camera iris — circle with 6 blade cutouts at 32x32
fn icon_idle() -> tray_icon::Icon {
    const SIZE: u32 = 32;
    let mut rgba = vec![0u8; (SIZE * SIZE * 4) as usize];

    let center = SIZE as i32 / 2;
    let radius = 10;

    // Draw filled circle with aperture blades
    for y in 0..SIZE {
        for x in 0..SIZE {
            let idx = ((y * SIZE + x) * 4) as usize;
            let dx = x as i32 - center;
            let dy = y as i32 - center;
            let dist_sq = dx * dx + dy * dy;
            let radius_sq = radius * radius;

            // Draw circle outline and filled blades
            if dist_sq <= radius_sq {
                let angle = (dy as f64).atan2(dx as f64);
                let normalized_angle =
                    ((angle + std::f64::consts::PI) / std::f64::consts::PI) % 2.0;

                // Create 6 aperture blades by dividing circle into sections
                let blade_index = (normalized_angle * 3.0) as i32 % 3;
                let in_blade = (normalized_angle * 3.0) % 1.0 > 0.3;

                if in_blade || dist_sq <= (radius - 3) * (radius - 3) {
                    // White/light gray aperture (RGBA)
                    rgba[idx] = 200;
                    rgba[idx + 1] = 200;
                    rgba[idx + 2] = 200;
                    rgba[idx + 3] = 255;
                } else if dist_sq > (radius - 2) * (radius - 2) {
                    // Outline
                    rgba[idx] = 100;
                    rgba[idx + 1] = 100;
                    rgba[idx + 2] = 100;
                    rgba[idx + 3] = 255;
                }
            }
        }
    }

    tray_icon::Icon::from_rgba(rgba, SIZE, SIZE).expect("idle icon")
}

/// Active icon: viewfinder frame with centered aperture — 32x32
fn icon_active() -> tray_icon::Icon {
    const SIZE: u32 = 32;
    let mut rgba = vec![0u8; (SIZE * SIZE * 4) as usize];

    let center = SIZE as i32 / 2;

    // Draw outer frame (viewfinder square)
    let frame_half = 14;
    for y in 0..SIZE {
        for x in 0..SIZE {
            let idx = ((y * SIZE + x) * 4) as usize;
            let dx = (x as i32 - center).abs();
            let dy = (y as i32 - center).abs();

            // Outer frame edges
            if (dx == frame_half || dy == frame_half) && dx <= frame_half && dy <= frame_half {
                rgba[idx] = 150;
                rgba[idx + 1] = 150;
                rgba[idx + 2] = 150;
                rgba[idx + 3] = 255;
            } else if (dx == frame_half - 1 || dy == frame_half - 1)
                && dx <= frame_half - 1
                && dy <= frame_half - 1
            {
                // Double line for visibility
                rgba[idx] = 120;
                rgba[idx + 1] = 120;
                rgba[idx + 2] = 120;
                rgba[idx + 3] = 255;
            }

            // Inner aperture circle (70% of idle radius)
            let inner_radius = 7;
            let px = x as i32 - center;
            let py = y as i32 - center;
            let dist_sq = px * px + py * py;
            let radius_sq = inner_radius * inner_radius;

            if dist_sq <= radius_sq {
                let angle = (py as f64).atan2(px as f64);
                let normalized_angle =
                    ((angle + std::f64::consts::PI) / std::f64::consts::PI) % 2.0;
                let in_blade = (normalized_angle * 3.0) % 1.0 > 0.3;

                if in_blade || dist_sq <= (inner_radius - 2) * (inner_radius - 2) {
                    rgba[idx] = 220;
                    rgba[idx + 1] = 220;
                    rgba[idx + 2] = 220;
                    rgba[idx + 3] = 255;
                } else if dist_sq > (inner_radius - 1) * (inner_radius - 1) {
                    rgba[idx] = 100;
                    rgba[idx + 1] = 100;
                    rgba[idx + 2] = 100;
                    rgba[idx + 3] = 255;
                }
            }
        }
    }

    tray_icon::Icon::from_rgba(rgba, SIZE, SIZE).expect("active icon")
}
