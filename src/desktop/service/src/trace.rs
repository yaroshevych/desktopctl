use std::{
    fmt::Display,
    fs::{File, OpenOptions},
    io::Write,
    path::PathBuf,
    sync::{Mutex, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};

struct TraceConfig {
    enabled: bool,
    path: Option<PathBuf>,
}

static CONFIG: OnceLock<TraceConfig> = OnceLock::new();
static WRITER: OnceLock<Mutex<Option<File>>> = OnceLock::new();

fn flag_enabled(value: Option<&str>) -> bool {
    matches!(
        value
            .map(|value| value.trim().to_ascii_lowercase())
            .as_deref(),
        Some("1" | "true" | "yes" | "on")
    )
}

fn load_config() -> TraceConfig {
    let trace_enabled = flag_enabled(std::env::var("DESKTOPCTL_TRACE").ok().as_deref());
    let custom_path = std::env::var("DESKTOPCTL_TRACE_PATH")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .map(PathBuf::from);
    let enabled = trace_enabled || custom_path.is_some();
    let path = if enabled {
        custom_path.or_else(|| {
            let paths = desktop_core::paths::AppPaths::resolve().ok()?;
            paths.ensure_logs_dir().ok()?;
            Some(paths.daemon_log_file())
        })
    } else {
        None
    };
    TraceConfig { enabled, path }
}

fn config() -> &'static TraceConfig {
    CONFIG.get_or_init(load_config)
}

pub fn is_enabled() -> bool {
    config().enabled
}

pub fn log(message: impl Display) {
    let config = config();
    if !config.enabled {
        return;
    }
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let pid = std::process::id();
    let tid = format!("{:?}", std::thread::current().id());
    let line = format!("{ts} pid={pid} tid={tid} {message}\n");
    let writer = WRITER.get_or_init(|| Mutex::new(None));
    let mut guard = writer
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if guard.is_none() {
        if let Some(path) = config.path.as_deref() {
            *guard = OpenOptions::new().create(true).append(true).open(path).ok();
        }
    }
    if let Some(file) = guard.as_mut() {
        let _ = file.write_all(line.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::flag_enabled;

    #[test]
    fn trace_flag_accepts_standard_truthy_values() {
        assert!(!flag_enabled(None));
        assert!(!flag_enabled(Some("0")));
        assert!(!flag_enabled(Some("false")));
        assert!(flag_enabled(Some("1")));
        assert!(flag_enabled(Some("TRUE")));
        assert!(flag_enabled(Some(" yes ")));
        assert!(flag_enabled(Some("on")));
    }
}
