use desktop_core::error::AppError;

use crate::{journal, server};

pub(crate) fn run() -> Result<(), AppError> {
    let args: Vec<String> = std::env::args().collect();
    let background = args.iter().any(|a| a == "--background");
    let config = if args.iter().any(|a| a == "--on-demand") {
        server::DaemonConfig::on_demand()
    } else {
        server::DaemonConfig::resident()
    }
    .with_background_input(background);

    journal::start_from_disk();
    server::run_blocking(config)
}
