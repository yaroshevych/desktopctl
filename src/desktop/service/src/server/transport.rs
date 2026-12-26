use super::*;

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub fn start_background(config: DaemonConfig) -> Result<(), AppError> {
    apply_runtime_config(config);
    let outcome = policy::reload_current_from_disk();
    set_gui_ops_disabled(outcome.config.agent_access_disabled);
    platform_runtime::bootstrap_overlay_glow();
    let listener = bind_listener()?;
    thread::spawn(move || {
        if let Err(err) = accept_loop(listener, config) {
            eprintln!("daemon loop error: {err}");
        }
    });
    Ok(())
}

pub fn run_blocking(config: DaemonConfig) -> Result<(), AppError> {
    apply_runtime_config(config);
    let outcome = policy::reload_current_from_disk();
    set_gui_ops_disabled(outcome.config.agent_access_disabled);
    platform_runtime::bootstrap_overlay_glow();
    let listener = bind_listener()?;
    accept_loop(listener, config)
}

pub(crate) fn apply_runtime_config(config: DaemonConfig) {
    BACKGROUND_INPUT_ENABLED.store(config.background_input, Ordering::SeqCst);
    #[cfg(target_os = "macos")]
    crate::automation::set_nsevent_background_mouse_events(config.background_input);
}

pub fn gui_ops_disabled() -> bool {
    GUI_OPS_DISABLED.load(Ordering::SeqCst)
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub fn register_gui_ops_state_hook(hook: fn(bool)) {
    let _ = GUI_OPS_STATE_HOOK.set(hook);
}

pub fn set_gui_ops_disabled(disabled: bool) -> bool {
    let previous = GUI_OPS_DISABLED.swap(disabled, Ordering::SeqCst);
    if previous != disabled {
        if let Err(err) = policy::set_agent_access_disabled(disabled) {
            eprintln!("app policy: failed to persist agent_access_disabled={disabled}: {err}");
        }
        if let Some(hook) = GUI_OPS_STATE_HOOK.get() {
            hook(disabled);
        }
    }
    previous
}

pub(crate) fn bind_listener() -> Result<IpcListener, AppError> {
    #[cfg(unix)]
    {
        let path = socket_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|err| {
                AppError::backend_unavailable(format!(
                    "create socket directory {} failed: {err}",
                    parent.display()
                ))
            })?;
            fs::set_permissions(parent, fs::Permissions::from_mode(0o700)).map_err(|err| {
                AppError::backend_unavailable(format!(
                    "set socket directory permissions failed: {err}"
                ))
            })?;
        }
        if path.exists() {
            let _ = fs::remove_file(&path);
        }

        let name = path
            .as_os_str()
            .to_fs_name::<GenericFilePath>()
            .map_err(|err| {
                AppError::backend_unavailable(format!(
                    "build socket name {} failed: {err}",
                    path.display()
                ))
            })?;
        let listener = ListenerOptions::new()
            .name(name)
            .create_sync()
            .map_err(|err| {
                AppError::backend_unavailable(format!("bind {} failed: {err}", path.display()))
            })?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).map_err(|err| {
            AppError::backend_unavailable(format!("set socket permissions failed: {err}"))
        })?;
        listener
            .set_nonblocking(ListenerNonblockingMode::Accept)
            .map_err(|err| {
                AppError::backend_unavailable(format!("set nonblocking failed: {err}"))
            })?;
        trace::log(format_args!("listener:bound socket={}", path.display()));
        return Ok(listener);
    }

    #[cfg(windows)]
    {
        let name_raw = pipe_name();
        let name = name_raw
            .clone()
            .to_ns_name::<GenericNamespaced>()
            .map_err(|err| AppError::invalid_argument(format!("invalid pipe name: {err}")))?;
        let listener = ListenerOptions::new()
            .name(name)
            .create_sync()
            .map_err(|err| {
                AppError::backend_unavailable(format!("bind named pipe '{name_raw}' failed: {err}"))
            })?;
        listener
            .set_nonblocking(ListenerNonblockingMode::Accept)
            .map_err(|err| {
                AppError::backend_unavailable(format!("set nonblocking failed: {err}"))
            })?;
        trace::log(format_args!("listener:bound pipe={name_raw}"));
        return Ok(listener);
    }

    #[allow(unreachable_code)]
    Err(AppError::backend_unavailable(format!(
        "unsupported platform: {}",
        std::env::consts::OS
    )))
}

pub(crate) fn accept_loop(listener: IpcListener, config: DaemonConfig) -> Result<(), AppError> {
    let mut last_activity = Instant::now();
    let active_clients = Arc::new(AtomicUsize::new(0));

    loop {
        if SHUTDOWN_REQUESTED.load(Ordering::SeqCst) && active_clients.load(Ordering::SeqCst) == 0 {
            break;
        }
        match listener.accept() {
            Ok(stream) => {
                last_activity = Instant::now();
                let active = active_clients
                    .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |active| {
                        (active < MAX_CONCURRENT_CLIENTS).then_some(active + 1)
                    })
                    .map(|previous| previous + 1);
                let active = match active {
                    Ok(active) => active,
                    Err(active) => {
                        trace::log(format_args!(
                            "accept:client_rejected too_many_active_clients active={} max={}",
                            active, MAX_CONCURRENT_CLIENTS
                        ));
                        continue;
                    }
                };
                if let Err(err) = stream.set_nonblocking(false) {
                    trace::log(format_args!(
                        "accept:set_blocking_failed active={} error={}",
                        active, err
                    ));
                    active_clients.fetch_sub(1, Ordering::SeqCst);
                    continue;
                }
                trace::log(format_args!("accept:client_connected active={active}"));
                let active_clients = Arc::clone(&active_clients);
                thread::spawn(move || {
                    if let Err(err) = handle_client(stream) {
                        eprintln!("daemon client error: {err}");
                        trace::log(format_args!("client:error {err}"));
                    }
                    active_clients.fetch_sub(1, Ordering::SeqCst);
                });
            }
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                if let Some(timeout) = config.idle_timeout {
                    if active_clients.load(Ordering::SeqCst) == 0
                        && last_activity.elapsed() >= timeout
                    {
                        trace::log("listener:idle_timeout_exit");
                        break;
                    }
                }
                thread::sleep(Duration::from_millis(50));
            }
            Err(err) => {
                return Err(AppError::backend_unavailable(format!(
                    "accept failed: {err}"
                )));
            }
        }
    }

    #[cfg(unix)]
    {
        let path = socket_path();
        if path.exists() {
            let _ = fs::remove_file(path);
        }
    }
    trace::log("listener:closed");
    Ok(())
}

pub(crate) fn handle_client(mut stream: IpcStream) -> Result<(), AppError> {
    #[cfg(windows)]
    desktop_core::ipc::expect_windows_client_auth(&mut stream)?;
    let request: RequestEnvelope = read_framed_json(&mut stream)?;
    let request_started = Instant::now();
    let request_id = request.request_id.clone();
    let command = request.command.clone();
    let command_name = command.name().to_string();
    trace::log(format_args!(
        "client:request_start request_id={} command={}",
        request_id, command_name
    ));
    let mut request_context = RequestContext {
        frontmost: if platform_runtime::command_requires_frontmost_snapshot(&command) {
            Some(window_target::resolve_frontmost_snapshot())
        } else {
            None
        },
        menu_list_target: None,
        human: request.options.human,
    };
    let gui_ops_error = enforce_gui_ops_enabled(&command).err();
    let menu_target_started = matches!(
        &command,
        Command::MenuList {
            active_window: true,
            ..
        }
    )
    .then(Instant::now);
    let menu_target_result = if gui_ops_error.is_none() {
        if let Command::MenuList {
            active_window: true,
            active_window_id,
            ..
        } = &command
        {
            resolve_menu_list_target(active_window_id.as_deref())
        } else {
            Ok(None)
        }
    } else {
        Ok(None)
    };
    if let Some(started) = menu_target_started {
        trace::log(format_args!(
            "client:menu_target_resolve request_id={} elapsed_ms={}",
            request_id,
            started.elapsed().as_millis()
        ));
    }
    if let Ok(Some(target)) = &menu_target_result {
        request_context.menu_list_target = Some(target.clone());
    }
    let response = if let Some(err) = gui_ops_error {
        trace::log(format_args!(
            "client:gui_disabled_block request_id={} command={} msg={}",
            request_id, command_name, err.message
        ));
        ResponseEnvelope::from_error(request_id.clone(), command_name.clone(), err)
    } else if let Err(err) = menu_target_result {
        trace::log(format_args!(
            "client:menu_target_block request_id={} command={} msg={}",
            request_id, command_name, err.message
        ));
        ResponseEnvelope::from_error(request_id.clone(), command_name.clone(), err)
    } else if let Err(err) = enforce_frontmost_app_policy(&command, &request_context) {
        trace::log(format_args!(
            "client:policy_block request_id={} command={} msg={}",
            request_id, command_name, err.message
        ));
        ResponseEnvelope::from_error(request_id.clone(), command_name.clone(), err)
    } else {
        let runtime_state = platform_runtime::begin_command(&command, &request_context);
        let response = match acquire_command_execution_slot(&request_id, &command_name) {
            Ok(_slot) => {
                trace::log(format_args!(
                    "client:execute_start request_id={} command={}",
                    request_id, command_name
                ));
                let execute_started = Instant::now();
                let _background_input_mode =
                    BackgroundInputModeGuard::set(request.options.background_input);
                match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    execute_with_context(
                        command,
                        runtime_state.overlay_token_updates_enabled,
                        &request_context,
                    )
                })) {
                    Ok(Ok(result)) => {
                        trace::log(format_args!(
                            "client:execute_ok request_id={} command={} elapsed_ms={}",
                            request_id,
                            command_name,
                            execute_started.elapsed().as_millis()
                        ));
                        ResponseEnvelope::success(request_id.clone(), result)
                    }
                    Ok(Err(err)) => {
                        trace::log(format_args!(
                            "client:execute_err request_id={} command={} elapsed_ms={} code={:?} msg={}",
                            request_id,
                            command_name,
                            execute_started.elapsed().as_millis(),
                            err.code,
                            err.message
                        ));
                        ResponseEnvelope::from_error(request_id.clone(), command_name.clone(), err)
                    }
                    Err(payload) => {
                        let panic_message = if let Some(msg) = payload.downcast_ref::<&str>() {
                            (*msg).to_string()
                        } else if let Some(msg) = payload.downcast_ref::<String>() {
                            msg.clone()
                        } else {
                            "non-string panic payload".to_string()
                        };
                        trace::log(format_args!(
                            "client:execute_panic request_id={} command={} elapsed_ms={} msg={}",
                            request_id,
                            command_name,
                            execute_started.elapsed().as_millis(),
                            panic_message
                        ));
                        let err = AppError::internal(format!(
                            "daemon panic during command execution: {panic_message}"
                        ));
                        ResponseEnvelope::from_error(request_id.clone(), command_name.clone(), err)
                    }
                }
            }
            Err(err) => {
                trace::log(format_args!(
                    "client:queue_timeout request_id={} command={} msg={}",
                    request_id, command_name, err.message
                ));
                ResponseEnvelope::from_error(request_id.clone(), command_name.clone(), err)
            }
        };
        platform_runtime::end_command(runtime_state);
        response
    };
    if let Err(err) = recording::record_command(&request, &response) {
        eprintln!("recorder write failed: {err}");
        trace::log(format_args!("client:record_err {err}"));
    }
    if let Err(err) = request_store::record(&request, &response) {
        trace::log(format_args!("client:request_store_err {err}"));
    }
    trace::log("client:write_response_begin");
    write_framed_json(&mut stream, &response)?;
    trace::log("client:write_response_ok");
    trace::log(format_args!(
        "client:request_timing request_id={} command={} total_ms={}",
        request_id,
        command_name,
        request_started.elapsed().as_millis()
    ));
    Ok(())
}
