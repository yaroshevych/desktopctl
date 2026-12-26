//! DesktopCtl daemon library.
//!
//! The binary entry point is a thin wrapper around [`run`]. The library target
//! also lets helper binaries and integration tests use the real module tree
//! instead of re-including source files with `#[path]`.

use desktop_core::error::AppError;

mod app_runtime;
mod automation;
mod clipboard;
mod journal;
mod overlay;
mod platform;
mod policy;
mod request_store;
mod server;
mod storage;
mod trace;
pub mod vision;

pub fn run() -> Result<(), AppError> {
    storage::initialize();
    #[cfg(target_os = "macos")]
    let result = {
        policy::reload_current_from_disk();
        journal::start_from_disk();
        let args: Vec<String> = std::env::args().collect();
        let background = args.iter().any(|arg| arg == "--background");
        let config = if args.iter().any(|arg| arg == "--on-demand") {
            server::DaemonConfig::on_demand()
        } else {
            server::DaemonConfig::resident()
        };
        app_runtime::run(config.with_background_input(background))
    };
    #[cfg(not(target_os = "macos"))]
    let result = app_runtime::run();
    result
}
