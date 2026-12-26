use std::{
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
    process::Command as ProcessCommand,
    sync::Arc,
    thread,
    time::Instant,
};

use desktop_core::{
    error::AppError,
    protocol::{
        Bounds, SnapshotDisplay, SnapshotPayload, TokenEntry, TokenizeElement, TokenizeImage,
        TokenizePayload, TokenizeWindow, now_millis,
    },
};
use image::{ImageEncoder, codecs::png::PngEncoder};
use image::{ImageFormat, Rgba, imageops::crop_imm};

use crate::trace;

use super::{
    ax_merge::{AxMergeMetrics, merge_elements},
    capture::{capture_screen_png, capture_window_png},
    coord_map::CoordMap,
    diff::{diff_region, thumbnail_from_rgba, upscale_region},
    element_normalizer::{ElementBuilder, finalize_elements},
    ocr::recognize_text,
    state::with_state,
};

#[derive(Debug, Clone)]
pub struct CaptureResult {
    pub snapshot: SnapshotPayload,
    pub image_path: Option<PathBuf>,
    pub image: image::RgbaImage,
    pub event_ids: Vec<u64>,
}

#[derive(Debug, Clone)]
pub struct TokenizeWindowMeta {
    pub id: String,
    pub title: String,
    pub app: Option<String>,
    pub document_url: Option<String>,
    pub bounds: Bounds,
    pub pid: Option<i32>,
    pub native_window_id: Option<u32>,
    pub capture_bounds: Option<Bounds>,
    pub include_offscreen_ax: bool,
}

pub fn was_all_tokenized_recently(meta: &TokenizeWindowMeta) -> Result<bool, AppError> {
    if !target_key_is_stable(meta) {
        return Ok(false);
    }
    let key = tokenize_target_key(meta);
    with_state(|state| state.was_all_tokenized_recently(&key))
}

pub fn known_offscreen_id(meta: &TokenizeWindowMeta, id: &str) -> Result<bool, AppError> {
    if !target_key_is_stable(meta) {
        return Ok(false);
    }
    let key = tokenize_target_key(meta);
    with_state(|state| state.known_offscreen_id(&key, id))
}

pub(crate) const CAPTURE_BUDGET_MS: u128 = 80;
pub(crate) const OCR_BUDGET_MS: u128 = 120;
pub(crate) const TOKENIZE_BUDGET_MS: u128 = 250;
mod capture;
mod elements;
mod overlay;
mod window;

#[cfg(test)]
mod tests;

#[allow(unused_imports)]
pub(crate) use capture::*;
#[allow(unused_imports)]
pub(crate) use elements::*;
#[allow(unused_imports)]
pub(crate) use overlay::*;
#[allow(unused_imports)]
pub(crate) use window::*;

pub use capture::{
    capture_and_update, capture_and_update_active_window, capture_and_update_window,
};
pub use overlay::write_tokenize_overlay;
pub use window::collect_ax_elements_fresh;
pub use window::{latest_frame_png, latest_snapshot, tokenize_screenshot, tokenize_window};
