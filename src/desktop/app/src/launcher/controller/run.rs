use super::*;

pub(crate) fn run_agent(
    session_id: String,
    request_id: String,
    prompt: String,
    native_session: Option<AgentSessionRef>,
    agent: AgentKind,
    target: Option<TargetWindowMetadata>,
    share_context: bool,
    read_only: bool,
    preparation: Option<PreparationHandle>,
    workspace: PathBuf,
    timing: Arc<crate::trace::E2eTiming>,
) {
    let cancellation = Arc::new(AtomicBool::new(false));
    if let Some(mut state) = lock_state() {
        let generation = state
            .idle_review_generation
            .entry(session_id.clone())
            .or_default();
        *generation = generation.wrapping_add(1);
        state
            .cancellations
            .insert(session_id.clone(), cancellation.clone());
    }
    set_running(true);
    thread::spawn(move || {
        timing.mark("run_worker_started", format!("session={session_id}"));
        let preparation_wait = preparation
            .filter(|_| share_context)
            .map(|handle| wait_for_preparation(&handle, &cancellation));
        if cancellation.load(Ordering::Acquire) {
            finish_run(
                &session_id,
                &request_id,
                &workspace,
                Err(crate::agent_runner::AgentRunnerError::Cancelled),
                Arc::clone(&timing),
                false,
                false,
            );
            return;
        }
        let prepared = preparation_wait
            .as_ref()
            .and_then(|(prepared, _timed_out)| prepared.clone());
        let preparation_timed_out = preparation_wait
            .as_ref()
            .is_some_and(|(_, timed_out)| *timed_out);
        let target = target.or_else(|| prepared.as_ref().map(|value| value.target.clone()));
        timing.mark(
            "target_ready",
            format!("session={} present={}", session_id, target.is_some()),
        );
        trace::agent_context(format_args!(
            "run_agent agent={} session={} share_context={} read_only={} prepared={} target={}",
            agent.key(),
            session_id,
            share_context,
            read_only,
            prepared.is_some(),
            target
                .as_ref()
                .map(target_log_label)
                .unwrap_or_else(|| "none".to_string())
        ));
        if let Some(target) = target.as_ref() {
            if let Some(mut state) = lock_state() {
                if let Err(error) = state.store.set_target_window(&session_id, target.clone()) {
                    trace::log(format_args!("agent_launcher:target_persist_error {error}"));
                }
            }
        }
        let mut request = AgentRequest::new(prompt);
        request.read_only = read_only;
        request.workspace = Some(workspace.clone());
        request.session = native_session.filter(|session| {
            session.id.as_deref().is_some_and(|id| !id.is_empty()) || session.path.is_some()
        });
        trace::log(format_args!(
            "agent_launcher:request_context_start share_context={share_context} target={} workspace={}",
            target
                .as_ref()
                .and_then(|value| value.window_ref.as_deref().or(value.native_id.as_deref()))
                .unwrap_or("none"),
            workspace.display()
        ));
        if share_context {
            request.target_window = target.as_ref().and_then(runner_target);
        }
        trace::agent_context(format_args!(
            "request session={} target_arg={} context_requested={} workspace={}",
            session_id,
            request
                .target_window
                .as_ref()
                .map(|value| value.id.as_str())
                .unwrap_or("none"),
            share_context,
            workspace.display()
        ));
        if share_context {
            if let Some(target) = target.as_ref() {
                trace::agent_context(format_args!(
                    "context lookup session={} prepared_context={}",
                    session_id,
                    prepared.as_ref().is_some_and(|value| value.context.is_ok())
                ));
                let context = match prepared {
                    Some(value) => match value.context {
                        Ok(context) => match target_window_is_current(target) {
                            Ok(true) => {
                                trace::agent_context(
                                    "context prefetch reused; target still current",
                                );
                                Ok(context)
                            }
                            Ok(false) => {
                                trace::agent_context(
                                    "context prefetch discarded; target is no longer current",
                                );
                                window_context_for_target(target, &timing)
                            }
                            Err(error) => {
                                trace::agent_context(format_args!(
                                    "context current-target check failed: {error}"
                                ));
                                Err(error)
                            }
                        },
                        Err(error) => {
                            trace::agent_context(format_args!(
                                "context prefetch result failed; retrying: {error}"
                            ));
                            window_context_for_target(target, &timing)
                        }
                    },
                    None => {
                        if preparation_timed_out {
                            trace::agent_context(
                                "context prefetch timed out; continuing without context",
                            );
                            Err("context prefetch timed out".to_string())
                        } else {
                            trace::agent_context("context has no prefetch result; capturing now");
                            window_context_for_target(target, &timing)
                        }
                    }
                };
                match context {
                    Ok(context) => match write_window_context(&workspace, target, &context) {
                        Ok(file_name) => {
                            timing.mark(
                                "window_context_file_written",
                                format!("session={} file={file_name}", session_id),
                            );
                            trace::agent_context(format_args!(
                                "context ready session={} snapshot_markdown_bytes={} file={}",
                                session_id,
                                context.tokenized_markdown.len(),
                                workspace.join(&file_name).display()
                            ));
                            trace::log(format_args!(
                                "agent_launcher:context_file_written target={} file={}",
                                target
                                    .window_ref
                                    .as_deref()
                                    .or(target.native_id.as_deref())
                                    .unwrap_or("unknown"),
                                workspace.join(&file_name).display()
                            ));
                            request.window_context = Some(window_context_prompt(&file_name));
                            request.context_path = Some(workspace.join(&file_name));
                            trace::agent_context(format_args!(
                                "request context_prompt attached session={} file={}",
                                session_id, file_name
                            ));
                        }
                        Err(error) => {
                            trace::agent_context(format_args!("context_file unavailable: {error}"));
                            trace::log(format_args!(
                                "agent_launcher:context_file_unavailable; continuing_without_context {error}"
                            ));
                        }
                    },
                    Err(error) => {
                        trace::agent_context(format_args!("context unavailable: {error}"));
                        trace::log(format_args!(
                            "agent_launcher:context_unavailable; continuing_without_context {error}"
                        ));
                    }
                }
            } else {
                trace::agent_context(format_args!(
                    "context skipped session={} reason=no_target",
                    session_id
                ));
                trace::log("agent_launcher:target_unavailable; continuing_without_target_context");
            }
        }
        if cancellation.load(Ordering::Acquire) {
            finish_run(
                &session_id,
                &request_id,
                &workspace,
                Err(crate::agent_runner::AgentRunnerError::Cancelled),
                Arc::clone(&timing),
                false,
                false,
            );
            return;
        }
        timing.mark(
            "agent_launch_start",
            format!("agent={} session={session_id}", agent.key()),
        );
        let mut early_published = false;
        let runner: Box<dyn AgentRunner> = match agent {
            AgentKind::Pi => Box::new(
                PiRunner::new()
                    .with_current_dir(workspace.clone())
                    .with_timing(Arc::clone(&timing)),
            ),
            AgentKind::Codex => Box::new(
                CodexRunner::new()
                    .with_current_dir(workspace.clone())
                    .with_timing(Arc::clone(&timing)),
            ),
            AgentKind::Goose => Box::new(
                GooseRunner::new()
                    .with_current_dir(workspace.clone())
                    .with_timing(Arc::clone(&timing)),
            ),
            AgentKind::OpenCode => Box::new(
                OpenCodeRunner::new()
                    .with_current_dir(workspace.clone())
                    .with_timing(Arc::clone(&timing)),
            ),
            AgentKind::DesktopAgent => Box::new(
                DesktopAgentRunner::new()
                    .with_current_dir(workspace.clone())
                    .with_timing(Arc::clone(&timing)),
            ),
            AgentKind::Hermes => Box::new(
                HermesRunner::new()
                    .with_current_dir(workspace.clone())
                    .with_timing(Arc::clone(&timing)),
            ),
        };
        let result = match runner.spawn(request) {
            Ok(mut process) => {
                let result = process.wait_with_cancellation_and_session(
                    &cancellation,
                    |session| {
                        persist_native_session_identity(&session_id, &workspace, agent, session);
                    },
                    |result| {
                        if !early_published {
                            early_published = finish_run(
                                &session_id,
                                &request_id,
                                &workspace,
                                Ok(result),
                                Arc::clone(&timing),
                                true,
                                false,
                            );
                        }
                    },
                );
                match &result {
                    Ok(_) => {
                        timing.mark("agent_response_received", format!("session={session_id}"))
                    }
                    Err(error) => timing.mark(
                        "agent_response_error",
                        format!("agent={} session={} error={error}", agent.key(), session_id),
                    ),
                }
                result
            }
            Err(error) => {
                timing.mark(
                    "pi_launch_error",
                    format!("session={} error={error}", session_id),
                );
                Err(error)
            }
        };
        finish_run(
            &session_id,
            &request_id,
            &workspace,
            result,
            timing,
            false,
            early_published,
        );
    });
}
