use super::*;

/// A running adapter process.  `wait_with_cancellation` drains both output
/// streams while polling the child, allowing cancellation without leaving a
/// Pi process behind.
pub struct AgentProcess {
    child: Option<Child>,
    pub(crate) timing: Option<Arc<crate::trace::E2eTiming>>,
    parser: fn(&str) -> Result<AgentResult, AgentRunnerError>,
    session_hint: Option<AgentSessionRef>,
    label: &'static str,
}

impl fmt::Debug for AgentProcess {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AgentProcess")
            .field("running", &self.child.is_some())
            .finish()
    }
}

impl AgentProcess {
    pub(crate) fn new(child: Child, timing: Option<Arc<crate::trace::E2eTiming>>) -> Self {
        Self::new_with_parser(child, timing, parse_pi_output, None, AgentKind::Pi.label())
    }

    pub(crate) fn new_with_parser(
        child: Child,
        timing: Option<Arc<crate::trace::E2eTiming>>,
        parser: fn(&str) -> Result<AgentResult, AgentRunnerError>,
        session_hint: Option<AgentSessionRef>,
        label: &'static str,
    ) -> Self {
        Self {
            child: Some(child),
            timing: timing.filter(|_| crate::trace::enabled()),
            parser,
            session_hint,
            label,
        }
    }

    pub fn wait(mut self) -> Result<AgentResult, AgentRunnerError> {
        let never_cancelled = AtomicBool::new(false);
        self.wait_with_cancellation(&never_cancelled)
    }

    pub fn wait_with_cancellation(
        &mut self,
        cancellation: &AtomicBool,
    ) -> Result<AgentResult, AgentRunnerError> {
        self.wait_with_cancellation_and_completion(cancellation, |_| {})
    }

    pub fn wait_with_cancellation_and_completion(
        &mut self,
        cancellation: &AtomicBool,
        on_completion: impl FnMut(AgentResult),
    ) -> Result<AgentResult, AgentRunnerError> {
        self.wait_with_cancellation_and_session(cancellation, |_| {}, on_completion)
    }

    pub fn wait_with_cancellation_and_session(
        &mut self,
        cancellation: &AtomicBool,
        mut on_session: impl FnMut(AgentSessionRef),
        mut on_completion: impl FnMut(AgentResult),
    ) -> Result<AgentResult, AgentRunnerError> {
        let mut child = self.child.take().ok_or_else(|| {
            AgentRunnerError::Process("process was already waited or cancelled".into())
        })?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| AgentRunnerError::Process("agent stdout pipe was unavailable".into()))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| AgentRunnerError::Process("agent stderr pipe was unavailable".into()))?;
        let stop_readers = Arc::new(AtomicBool::new(false));
        let (completion_tx, completion_rx) = mpsc::sync_channel(1);
        let (stdout_rx, stdout_thread) = spawn_pipe_reader(
            stdout,
            MAX_STDOUT_BYTES,
            "stdout",
            Arc::clone(&stop_readers),
            self.timing.clone(),
            Some(completion_tx),
        );
        let (stderr_rx, stderr_thread) = spawn_pipe_reader(
            stderr,
            MAX_STDERR_BYTES,
            "stderr",
            Arc::clone(&stop_readers),
            None,
            None,
        );

        let status = loop {
            if cancellation.load(Ordering::Acquire) {
                stop_readers.store(true, Ordering::Release);
                terminate_process_group(&mut child);
                let _ = child.wait();
                let stdout = collect_pipe(stdout_rx, stdout_thread);
                let _ = collect_pipe(stderr_rx, stderr_thread);
                if self.label == AgentKind::Pi.label()
                    && let Ok(stdout) = stdout
                    && let Some(session) = parse_pi_session_identity(&stdout)
                {
                    on_session(session);
                }
                return Err(AgentRunnerError::Cancelled);
            }
            if let Ok(result) = completion_rx.try_recv() {
                on_completion(result);
            }
            match child.try_wait() {
                Ok(Some(status)) => {
                    if let Ok(result) = completion_rx.try_recv() {
                        on_completion(result);
                    }
                    if let Some(timing) = self.timing.as_ref() {
                        timing.mark("pi_process_exit", "");
                    }
                    break status;
                }
                Ok(None) => thread::sleep(Duration::from_millis(20)),
                Err(source) => {
                    stop_readers.store(true, Ordering::Release);
                    terminate_process_group(&mut child);
                    let _ = child.wait();
                    let _ = collect_pipe(stdout_rx, stdout_thread);
                    let _ = collect_pipe(stderr_rx, stderr_thread);
                    return Err(AgentRunnerError::Wait { source });
                }
            }
        };

        // A child can exit while a descendant still owns a pipe. Kill the
        // process group before waiting for readers so completion is bounded.
        stop_readers.store(true, Ordering::Release);
        terminate_process_group(&mut child);
        let stdout = collect_pipe(stdout_rx, stdout_thread)?;
        let stderr = collect_pipe(stderr_rx, stderr_thread)?;
        if let Some(timing) = self.timing.as_ref() {
            timing.mark("pi_output_drained", "");
        }
        if !status.success() {
            let detail = stderr.trim();
            return Err(if detail.is_empty() {
                AgentRunnerError::Process(format!("{} exited with {status}", self.label))
            } else {
                AgentRunnerError::Process(format!("{} exited with {status}: {detail}", self.label))
            });
        }
        let mut result = (self.parser)(&stdout);
        if let (Ok(result), Some(hint)) = (&mut result, self.session_hint.as_ref()) {
            if result.session.id.as_deref().is_none_or(str::is_empty) {
                result.session.id = hint.id.clone();
            }
            if result.session.path.is_none() {
                result.session.path = hint.path.clone();
            }
            if result.session.cwd.is_none() {
                result.session.cwd = hint.cwd.clone();
            }
        }
        if let Some(timing) = self.timing.as_ref() {
            timing.mark("pi_return", "");
        }
        result
    }

    pub fn cancel(&mut self) -> Result<(), AgentRunnerError> {
        let Some(mut child) = self.child.take() else {
            return Ok(());
        };
        match child.try_wait() {
            Ok(Some(_)) => Ok(()),
            Ok(None) => {
                terminate_process_group(&mut child);
                child
                    .wait()
                    .map(|_| ())
                    .map_err(|source| AgentRunnerError::Wait { source })
            }
            Err(source) => Err(AgentRunnerError::Wait { source }),
        }
    }
}

impl Drop for AgentProcess {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            if child.try_wait().ok().flatten().is_none() {
                terminate_process_group(&mut child);
                let _ = child.wait();
            }
        }
    }
}

pub(crate) trait PipeNonblocking {
    fn set_nonblocking(&self) -> io::Result<()>;
}

#[cfg(unix)]
impl PipeNonblocking for std::process::ChildStdout {
    fn set_nonblocking(&self) -> io::Result<()> {
        set_fd_nonblocking(self)
    }
}

#[cfg(unix)]
impl PipeNonblocking for std::process::ChildStderr {
    fn set_nonblocking(&self) -> io::Result<()> {
        set_fd_nonblocking(self)
    }
}

#[cfg(unix)]
pub(crate) fn set_fd_nonblocking<T: std::os::fd::AsRawFd>(pipe: &T) -> io::Result<()> {
    use std::os::fd::RawFd;
    let fd: RawFd = pipe.as_raw_fd();
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if flags == -1 {
            return Err(io::Error::last_os_error());
        }
        if libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) == -1 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(not(unix))]
impl<T> PipeNonblocking for T {
    fn set_nonblocking(&self) -> io::Result<()> {
        Ok(())
    }
}

pub(crate) fn spawn_pipe_reader<R: Read + PipeNonblocking + Send + 'static>(
    mut pipe: R,
    limit: usize,
    stream: &'static str,
    stop: Arc<AtomicBool>,
    timing: Option<Arc<crate::trace::E2eTiming>>,
    completion_sender: Option<SyncSender<AgentResult>>,
) -> (
    Receiver<Result<String, AgentRunnerError>>,
    thread::JoinHandle<()>,
) {
    let (sender, receiver) = mpsc::channel();
    let handle = thread::spawn(move || {
        if let Err(source) = pipe.set_nonblocking() {
            let _ = sender.send(Err(AgentRunnerError::Io { source }));
            return;
        }
        let mut bytes = Vec::with_capacity(limit.min(8192));
        let mut chunk = [0u8; 8192];
        let mut oversized = false;
        let mut event_line = Vec::new();
        let mut first_json = false;
        let mut first_text_delta = false;
        let mut assistant_complete = false;
        let mut stop_deadline = None;
        let mut completion_output = Vec::new();
        let mut completion_sent = false;
        let mut completion_prefix_valid = true;
        loop {
            if stop.load(Ordering::Acquire) {
                let deadline =
                    *stop_deadline.get_or_insert_with(|| Instant::now() + PIPE_DRAIN_TIMEOUT);
                if Instant::now() >= deadline {
                    break;
                }
            }
            match pipe.read(&mut chunk) {
                Ok(0) => break,
                Ok(count) => {
                    if timing.is_some() || completion_sender.is_some() {
                        for byte in &chunk[..count] {
                            event_line.push(*byte);
                            if *byte == b'\n' {
                                observe_timing_event(
                                    timing.as_ref(),
                                    &event_line,
                                    &mut first_json,
                                    &mut first_text_delta,
                                    &mut assistant_complete,
                                );
                                if completion_sender.is_some()
                                    && !completion_sent
                                    && completion_prefix_valid
                                {
                                    if completion_output.len().saturating_add(event_line.len())
                                        > limit
                                    {
                                        completion_prefix_valid = false;
                                    } else {
                                        completion_output.extend_from_slice(&event_line);
                                        let is_agent_end =
                                            serde_json::from_slice::<Value>(&event_line)
                                                .ok()
                                                .and_then(|event| {
                                                    event
                                                        .get("type")
                                                        .and_then(Value::as_str)
                                                        .map(str::to_owned)
                                                })
                                                .as_deref()
                                                == Some("agent_end");
                                        if is_agent_end {
                                            // agent_end is terminal. Do not repeatedly reparse
                                            // growing prefixes if a malformed producer repeats it.
                                            completion_prefix_valid = false;
                                            if let Ok(result) =
                                                is_valid_agent_end_completion(&completion_output)
                                            {
                                                completion_sent = true;
                                                if let Some(sender) = completion_sender.as_ref() {
                                                    let _ = sender.try_send(result);
                                                }
                                            }
                                        }
                                    }
                                }
                                event_line.clear();
                            } else if event_line.len() > 1024 * 1024 {
                                completion_prefix_valid = false;
                                event_line.clear();
                            }
                        }
                    }
                    let keep = if bytes.len() < limit {
                        let keep = count.min(limit - bytes.len());
                        bytes.extend_from_slice(&chunk[..keep]);
                        keep
                    } else {
                        0
                    };
                    oversized |= count > keep;
                }
                Err(source) if source.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(source) => {
                    let _ = sender.send(Err(AgentRunnerError::Io { source }));
                    return;
                }
            }
        }
        if !event_line.is_empty() {
            observe_timing_event(
                timing.as_ref(),
                &event_line,
                &mut first_json,
                &mut first_text_delta,
                &mut assistant_complete,
            );
        }
        let result = if oversized {
            Err(AgentRunnerError::Process(format!(
                "Pi {stream} exceeded the {} byte limit",
                limit
            )))
        } else {
            String::from_utf8(bytes).map_err(|source| AgentRunnerError::Utf8 { source })
        };
        let _ = sender.send(result);
    });
    (receiver, handle)
}

pub(crate) fn collect_pipe(
    receiver: Receiver<Result<String, AgentRunnerError>>,
    handle: thread::JoinHandle<()>,
) -> Result<String, AgentRunnerError> {
    let result = receiver
        .recv_timeout(PIPE_DRAIN_TIMEOUT)
        .map_err(|_| AgentRunnerError::Process("timed out draining Pi output pipe".into()))?;
    handle
        .join()
        .map_err(|_| AgentRunnerError::Process("Pi output reader panicked".into()))?;
    result
}

pub(crate) fn observe_timing_event(
    timing: Option<&Arc<crate::trace::E2eTiming>>,
    line: &[u8],
    first_json: &mut bool,
    first_text_delta: &mut bool,
    assistant_complete: &mut bool,
) {
    let Ok(line) = std::str::from_utf8(line) else {
        return;
    };
    let Ok(event) = serde_json::from_str::<Value>(line.trim()) else {
        return;
    };
    let Some(timing) = timing else {
        return;
    };
    if !*first_json {
        *first_json = true;
        timing.mark("pi_first_stdout_json", "");
    }
    match event.get("type").and_then(Value::as_str) {
        Some("tool_execution_start") => timing.mark("pi_tool_start", ""),
        Some("tool_execution_end") => timing.mark("pi_tool_end", ""),
        Some("agent_end") => timing.mark("pi_agent_end", ""),
        _ => {}
    }
    if !*first_text_delta && is_assistant_text_delta(&event) {
        *first_text_delta = true;
        timing.mark("pi_first_assistant_text_delta", "");
    }
    if !*assistant_complete && is_assistant_completion(&event) {
        *assistant_complete = true;
        timing.mark("pi_assistant_complete", "");
    }
}

pub(crate) fn is_assistant_text_delta(event: &Value) -> bool {
    let event_type = event.get("type").and_then(Value::as_str);
    if event_type == Some("message_update") {
        return event
            .get("assistantMessageEvent")
            .and_then(|value| value.get("type"))
            .and_then(Value::as_str)
            == Some("text_delta")
            && event
                .get("assistantMessageEvent")
                .and_then(|value| value.get("delta"))
                .and_then(Value::as_str)
                .is_some_and(|text| !text.is_empty());
    }
    if matches!(event_type, Some("message_delta" | "text_delta")) {
        return event
            .get("delta")
            .or_else(|| event.get("text"))
            .and_then(Value::as_str)
            .is_some_and(|text| !text.is_empty());
    }
    if event_type == Some("message_end") {
        return event
            .get("message")
            .filter(|message| message.get("role").and_then(Value::as_str) == Some("assistant"))
            .and_then(extract_message_text)
            .is_some_and(|text| !text.is_empty());
    }
    false
}

pub(crate) fn is_assistant_completion(event: &Value) -> bool {
    match event.get("type").and_then(Value::as_str) {
        Some("agent_end") => true,
        Some("message_end") => event.get("message").is_some_and(|message| {
            message.get("role").and_then(Value::as_str) == Some("assistant")
                && matches!(
                    message.get("stopReason").and_then(Value::as_str),
                    Some("stop" | "length")
                )
        }),
        _ => false,
    }
}

#[cfg(unix)]
pub(crate) fn configure_process_group(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    unsafe {
        command.pre_exec(|| {
            if libc::setpgid(0, 0) == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

#[cfg(not(unix))]
pub(crate) fn configure_process_group(_command: &mut Command) {}

#[cfg(unix)]
pub(crate) fn terminate_process_group(child: &mut Child) {
    unsafe {
        if libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL) == -1 {
            let _ = child.kill();
        }
    }
}

#[cfg(not(unix))]
pub(crate) fn terminate_process_group(child: &mut Child) {
    let _ = child.kill();
}
