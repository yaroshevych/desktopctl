#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::{
    collections::{HashMap, HashSet},
    fs,
    sync::{
        Arc, Mutex, MutexGuard, OnceLock,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use crate::{automation::Point, platform::input::new_backend};
#[cfg(windows)]
use desktop_core::ipc::pipe_name;
#[cfg(unix)]
use desktop_core::ipc::socket_path;
use desktop_core::{
    error::AppError,
    ipc::{read_framed_json, write_framed_json},
    protocol::{
        Command, HumanOptions, ObserveOptions, ObserveUntil, PointerButton, RequestEnvelope,
        ResponseEnvelope,
    },
};
#[cfg(unix)]
use interprocess::local_socket::{GenericFilePath, ToFsName};
#[cfg(windows)]
use interprocess::local_socket::{GenericNamespaced, ToNsName};
use interprocess::local_socket::{
    Listener, ListenerNonblockingMode, ListenerOptions, Stream, prelude::*,
};
use serde_json::{Value, json};

mod background_verification;
mod click_ops;
mod commands;
mod geometry;
mod guards;
mod human;
mod observe_pipeline;
mod platform_runtime;
mod query_ops;
mod recording;
mod replay;
mod screen_image;
mod text_match;
mod window_context;
mod window_refs;
mod window_target;

#[allow(unused_imports)]
use click_ops::{
    center_point, click_element_id_target, click_scope_window_bounds, click_text_target,
    resolve_element_id_target, tokenize_payload_elements_for_click,
    tokenize_payload_texts_for_click,
};
use geometry::{bounds_intersect, inflate_bounds, iou, merge_bounds};
use observe_pipeline::{
    append_observe_payload, capture_observe_start_state, observe_after_action,
    observe_seed_tokens_from_tokenize_payload,
};
#[cfg(test)]
use query_ops::infer_panels_from_texts;
use query_ops::{find_text_targets, wait_for_text};
#[cfg(test)]
use screen_image::overlay_path_for_capture;
#[cfg(test)]
use screen_image::{estimate_toggle_state, logical_point_to_image_point};
use screen_image::{logical_bounds_to_image_rect, write_capture_overlay};
use text_match::{compact_for_log, ranked_text_candidates, select_text_candidate};
use window_context::{
    append_tokenize_new_window_hint, assert_active_window_id_matches, attach_window_ref_to_payload,
    backfill_tokenize_window_positions, background_input_target_for_window,
    collect_tokenize_new_window_hint_snapshot,
    collect_tokenize_new_window_hint_snapshot_from_windows, enrich_window_refs,
    explicit_background_capture_window_id, remap_tokenize_window_id_field,
    resolve_active_window_for_guard, resolve_active_window_target, resolve_menu_list_target,
};

#[cfg(target_os = "macos")]
use crate::overlay;
use crate::platform::permissions;
use crate::{platform, policy, request_store, trace, vision};

pub(crate) const MAX_CONCURRENT_CLIENTS: usize = 16;
pub(crate) const COMMAND_QUEUE_TIMEOUT: Duration = Duration::from_secs(5);
pub(crate) const COMMAND_QUEUE_POLL_INTERVAL: Duration = Duration::from_millis(10);
#[cfg(target_os = "macos")]
pub(crate) static PRIVACY_OVERLAY_ACTIVE: AtomicBool = AtomicBool::new(false);

pub(crate) static COMMAND_EXECUTION_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
pub(crate) static BACKGROUND_INPUT_ENABLED: AtomicBool = AtomicBool::new(false);
pub(crate) static SHUTDOWN_REQUESTED: AtomicBool = AtomicBool::new(false);
// Last known mouse position packed as (x << 32) | y, updated after every move.
pub(crate) static LAST_MOUSE_POS: AtomicU64 = AtomicU64::new(0);

pub(crate) struct CommandExecutionGuard<'a> {
    _guard: MutexGuard<'a, ()>,
}

pub(crate) struct BackgroundInputModeGuard {
    pub(crate) previous: bool,
}

impl BackgroundInputModeGuard {
    fn set(enabled: bool) -> Self {
        let previous = BACKGROUND_INPUT_ENABLED.swap(enabled, Ordering::SeqCst);
        #[cfg(target_os = "macos")]
        crate::automation::set_nsevent_background_mouse_events(enabled);
        Self { previous }
    }
}

impl Drop for BackgroundInputModeGuard {
    fn drop(&mut self) {
        BACKGROUND_INPUT_ENABLED.store(self.previous, Ordering::SeqCst);
        #[cfg(target_os = "macos")]
        crate::automation::set_nsevent_background_mouse_events(self.previous);
    }
}

pub(crate) fn command_execution_lock() -> &'static Mutex<()> {
    COMMAND_EXECUTION_LOCK.get_or_init(|| Mutex::new(()))
}

pub(crate) fn acquire_command_execution_slot(
    request_id: &str,
    command_name: &str,
) -> Result<CommandExecutionGuard<'static>, AppError> {
    let lock = command_execution_lock();
    let queued_at = Instant::now();
    let mut logged_wait = false;
    loop {
        match lock.try_lock() {
            Ok(guard) => {
                if logged_wait {
                    trace::log(format_args!(
                        "client:command_slot_acquired request_id={} command={} queue_wait_ms={}",
                        request_id,
                        command_name,
                        queued_at.elapsed().as_millis()
                    ));
                }
                return Ok(CommandExecutionGuard { _guard: guard });
            }
            Err(std::sync::TryLockError::Poisoned(_)) => {
                return Err(AppError::internal("command execution lock poisoned"));
            }
            Err(std::sync::TryLockError::WouldBlock) => {
                if !logged_wait {
                    logged_wait = true;
                    trace::log(format_args!(
                        "client:command_slot_wait request_id={} command={}",
                        request_id, command_name
                    ));
                }
                if queued_at.elapsed() >= COMMAND_QUEUE_TIMEOUT {
                    return Err(AppError::timeout(format!(
                        "command queue timeout after {} ms; another command is still running",
                        COMMAND_QUEUE_TIMEOUT.as_millis()
                    )));
                }
                thread::sleep(COMMAND_QUEUE_POLL_INTERVAL);
            }
        }
    }
}

pub(crate) fn background_input_enabled() -> bool {
    BACKGROUND_INPUT_ENABLED.load(Ordering::SeqCst)
}

pub(crate) fn load_mouse_pos() -> Point {
    let v = LAST_MOUSE_POS.load(Ordering::Relaxed);
    Point::new((v >> 32) as u32, (v & 0xFFFF_FFFF) as u32)
}

pub(crate) fn store_mouse_pos(p: Point) {
    let v = ((p.x as u64) << 32) | (p.y as u64);
    LAST_MOUSE_POS.store(v, Ordering::Relaxed);
}

pub(crate) fn background_input_unsupported(command_name: &str) -> AppError {
    AppError::backend_unavailable(format!(
        "background input does not support {command_name}; switch to frontmost mode"
    ))
}
pub(crate) const OBSERVE_SAMPLE_INTERVAL_MS: u64 = 40;
pub(crate) const OBSERVE_QUIET_FRAMES: u32 = 2;
pub(crate) const OBSERVE_DIFF_THRESHOLD: u8 = 8;
pub(crate) const OBSERVE_THUMB_WIDTH: u32 = 96;
pub(crate) const OBSERVE_THUMB_HEIGHT: u32 = 54;
pub(crate) const OBSERVE_REGION_PAD_PX: f64 = 14.0;
pub(crate) const OBSERVE_MIN_THUMB_COMPONENT_AREA: u32 = 4;
pub(crate) const OBSERVE_FINAL_REGION_PAD_PX: f64 = 4.0;
pub(crate) const OBSERVE_FINAL_MIN_COMPONENT_AREA: u32 = 96;
pub(crate) const OBSERVE_OCR_PAD_PX: f64 = 40.0;
pub(crate) const OBSERVE_FINAL_MERGE_GAP_PX: f64 = 48.0;
pub(crate) const OBSERVE_HIGH_CHANGE_RATIO: f64 = 0.18;
pub(crate) const OBSERVE_COARSE_MERGE_GAP_PX: f64 = 120.0;
pub(crate) const OBSERVE_COARSE_REGION_PAD_PX: f64 = 20.0;
pub(crate) const OBSERVE_COARSE_MAX_REGIONS: usize = 4;
pub(crate) const OBSERVE_MAX_FINAL_REGIONS: usize = 8;
pub(crate) const OBSERVE_MAX_OCR_REGIONS: usize = 24;
pub(crate) static GUI_OPS_DISABLED: AtomicBool = AtomicBool::new(false);
pub(crate) static GUI_OPS_STATE_HOOK: OnceLock<fn(bool)> = OnceLock::new();
pub(crate) static TOKENIZE_WINDOW_HINT_STATE: OnceLock<Mutex<HashMap<String, HashSet<String>>>> =
    OnceLock::new();
pub(crate) type IpcListener = Listener;
pub(crate) type IpcStream = Stream;

pub(crate) type TokenizeHintWindow = (String, String, bool, Option<String>);

#[derive(Debug, Clone)]
pub(crate) struct TokenizeHintSnapshot {
    pub(crate) context: Option<String>,
    pub(crate) state_key: String,
    pub(crate) current_windows: Vec<TokenizeHintWindow>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct RequestContext {
    pub(crate) frontmost: Option<window_target::FrontmostSnapshot>,
    // Menu list is a read-only command, but it still requires an active-window
    // binding. Resolve that binding once during request setup and reuse it at
    // execution time instead of enumerating the frontmost app twice.
    pub(crate) menu_list_target: Option<platform::windowing::WindowInfo>,
    pub(crate) human: Option<HumanOptions>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ObserveStartState {
    pub(crate) active_window_id: Option<String>,
    pub(crate) active_window_bounds: Option<desktop_core::protocol::Bounds>,
    pub(crate) focused_element_id: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ObserveEndState {
    pub(crate) focus_changed: bool,
    pub(crate) focused_element_id: Option<String>,
    pub(crate) active_window_changed: bool,
    pub(crate) active_window_id: Option<String>,
    pub(crate) active_window_bounds: Option<desktop_core::protocol::Bounds>,
}

#[derive(Debug, Clone, Copy)]
pub struct DaemonConfig {
    pub idle_timeout: Option<Duration>,
    pub background_input: bool,
}

impl DaemonConfig {
    pub fn resident() -> Self {
        Self {
            idle_timeout: None,
            background_input: false,
        }
    }

    pub fn on_demand() -> Self {
        Self {
            idle_timeout: Some(Duration::from_secs(8)),
            background_input: false,
        }
    }

    pub fn with_background_input(mut self, enabled: bool) -> Self {
        self.background_input = enabled;
        self
    }
}
mod dispatch;
mod enforcement;
mod transport;

#[cfg(test)]
mod tests;

#[allow(unused_imports)]
pub(crate) use dispatch::*;
#[allow(unused_imports)]
use enforcement::*;
#[allow(unused_imports)]
pub(crate) use transport::*;
