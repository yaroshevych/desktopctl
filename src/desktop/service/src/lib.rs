//! DesktopCtl daemon library.
//!
//! The binary entry point is a thin wrapper around [`run`]. The library target
//! also lets helper binaries and integration tests use the real module tree
//! instead of re-including source files with `#[path]`.

use desktop_core::error::AppError;

#[path = "policy/mod.rs"]
mod app_policy;
mod app_runtime;
mod automation;
mod clipboard;
#[path = "server/mod.rs"]
mod daemon;
mod journal;
mod overlay;
mod platform;
mod request_store;
mod storage;
mod trace;
pub mod vision;

pub fn run() -> Result<(), AppError> {
    storage::initialize();
    #[cfg(target_os = "macos")]
    let result = {
        app_policy::reload_current_from_disk();
        journal::start_from_disk();
        let args: Vec<String> = std::env::args().collect();
        let background = args.iter().any(|arg| arg == "--background");
        let config = if args.iter().any(|arg| arg == "--on-demand") {
            daemon::DaemonConfig::on_demand()
        } else {
            daemon::DaemonConfig::resident()
        };
        app_runtime::run(config.with_background_input(background))
    };
    #[cfg(not(target_os = "macos"))]
    let result = app_runtime::run();
    result
}
