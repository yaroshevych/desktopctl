use std::{
    fmt::Display,
    fs::{File, OpenOptions},
    io::Write,
    path::PathBuf,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Instant, SystemTime, UNIX_EPOCH},
};

/// Correlates one launcher request across the UI, window capture, Pi, and
/// completion notification paths. The wall-clock timestamp on each trace line
/// is useful across processes; this monotonic elapsed value is useful for
/// measuring one end-to-end request without clock adjustments getting involved.
#[derive(Debug)]
pub(crate) struct E2eTiming {
    id: u64,
    started: Instant,
}

static NEXT_E2E_ID: AtomicU64 = AtomicU64::new(1);
static ACTIVE_LAUNCHER_TIMING: OnceLock<Mutex<Option<Arc<E2eTiming>>>> = OnceLock::new();
static TRACE_CONFIG: OnceLock<TraceConfig> = OnceLock::new();
static TRACE_WRITER: OnceLock<Mutex<Option<File>>> = OnceLock::new();

struct TraceConfig {
    log_enabled: bool,
    agent_context_enabled: bool,
    path: Option<PathBuf>,
}

fn flag_enabled(value: Option<&str>) -> bool {
    matches!(
        value
            .map(|value| value.trim().to_ascii_lowercase())
            .as_deref(),
        Some("1" | "true" | "yes" | "on")
    )
}

fn load_config() -> TraceConfig {
    let log_enabled = flag_enabled(std::env::var("DESKTOPCTL_TRACE").ok().as_deref())
        || std::env::var("DESKTOPCTL_TRACE_PATH")
            .ok()
            .is_some_and(|value| !value.trim().is_empty());
    let agent_context_enabled = flag_enabled(
        std::env::var("DESKTOPCTL_AGENT_CONTEXT_TRACE")
            .ok()
            .as_deref(),
    );
    let path = if log_enabled || agent_context_enabled {
        std::env::var("DESKTOPCTL_TRACE_PATH")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                let paths = desktop_core::paths::AppPaths::resolve().ok()?;
                paths.ensure_logs_dir().ok()?;
                Some(paths.daemon_log_file())
            })
    } else {
        None
    };
    TraceConfig {
        log_enabled,
        agent_context_enabled,
        path,
    }
}

fn config() -> &'static TraceConfig {
    TRACE_CONFIG.get_or_init(load_config)
}

impl E2eTiming {
    pub(crate) fn new(kind: &str) -> Arc<Self> {
        let timing = Arc::new(Self {
            id: NEXT_E2E_ID.fetch_add(1, Ordering::Relaxed),
            started: Instant::now(),
        });
        timing.mark("start", format_args!("kind={kind}"));
        timing
    }

    pub(crate) fn mark(&self, event: &str, details: impl Display) {
        if !enabled() {
            return;
        }
        log(format_args!(
            "e2e id={} elapsed_ms={} event={} {details}",
            self.id,
            self.started.elapsed().as_millis(),
            event
        ));
    }
}

pub(crate) fn begin_launcher_timing() -> Arc<E2eTiming> {
    let timing = E2eTiming::new("launcher");
    let active = ACTIVE_LAUNCHER_TIMING.get_or_init(|| Mutex::new(None));
    *active
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(Arc::clone(&timing));
    timing
}

pub(crate) fn current_launcher_timing() -> Option<Arc<E2eTiming>> {
    ACTIVE_LAUNCHER_TIMING
        .get()
        .and_then(|active| active.lock().ok().and_then(|timing| timing.clone()))
}

pub(crate) fn take_launcher_timing() -> Option<Arc<E2eTiming>> {
    ACTIVE_LAUNCHER_TIMING
        .get()
        .and_then(|active| active.lock().ok().and_then(|mut timing| timing.take()))
}

fn write_line(message: &str) {
    let config = config();
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_millis())
        .unwrap_or(0);
    let line = format!(
        "{timestamp} pid={} tid={:?} {message}\n",
        std::process::id(),
        std::thread::current().id(),
    );
    let writer = TRACE_WRITER.get_or_init(|| Mutex::new(None));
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

pub fn log(message: impl Display) {
    if !enabled() {
        return;
    }
    write_line(&message.to_string());
}

/// Default-on, low-volume diagnostics for Hermes idle review. These omit
/// prompt and transcript contents; use a separate file from the high-volume
/// DesktopCtl trace so review failures are easy to find.
pub(crate) fn hermes_review(event: &str, details: impl AsRef<str>) {
    if !hermes_review_enabled() {
        return;
    }
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_millis())
        .unwrap_or(0);
    let line = format!(
        "{timestamp} pid={} tid={:?} hermes_review:{event} {}\n",
        std::process::id(),
        std::thread::current().id(),
        details.as_ref(),
    );
    let path = std::env::var("DESKTOPCTL_HERMES_REVIEW_LOG_PATH")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| {
            let paths = desktop_core::paths::AppPaths::resolve().ok()?;
            paths.ensure_logs_dir().ok()?;
            Some(paths.logs_dir().join("hermes-idle-review.log"))
        });
    if let Some(path) = path {
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
            let _ = file.write_all(line.as_bytes());
        }
    }
}

fn hermes_review_enabled() -> bool {
    hermes_review_enabled_value(
        std::env::var("DESKTOPCTL_HERMES_REVIEW_LOG")
            .ok()
            .as_deref(),
    )
}

fn hermes_review_enabled_value(value: Option<&str>) -> bool {
    value.is_some_and(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}

pub(crate) fn enabled() -> bool {
    config().log_enabled
}

/// Opt-in diagnostics for the launcher-to-Pi DesktopCtl context handoff.
///
/// Enable with `DESKTOPCTL_AGENT_CONTEXT_TRACE=1`; output uses
/// `DESKTOPCTL_TRACE_PATH` when provided, otherwise the normal DesktopCtl log.
pub fn agent_context(message: impl Display) {
    if !config().agent_context_enabled {
        return;
    }
    write_line(&format!("agent_context: {message}"));
}

#[cfg(test)]
mod tests {
    use super::{flag_enabled, hermes_review_enabled_value};

    #[test]
    fn trace_flags_accept_standard_truthy_values() {
        assert!(!flag_enabled(None));
        assert!(!flag_enabled(Some("0")));
        assert!(!flag_enabled(Some("false")));
        assert!(flag_enabled(Some("1")));
        assert!(flag_enabled(Some("TRUE")));
        assert!(flag_enabled(Some(" yes ")));
        assert!(flag_enabled(Some("on")));
    }

    #[test]
    fn hermes_review_logging_requires_explicit_opt_in() {
        assert!(!hermes_review_enabled_value(None));
        assert!(!hermes_review_enabled_value(Some("0")));
        assert!(!hermes_review_enabled_value(Some("false")));
        assert!(hermes_review_enabled_value(Some("1")));
        assert!(hermes_review_enabled_value(Some("TRUE")));
    }
}
