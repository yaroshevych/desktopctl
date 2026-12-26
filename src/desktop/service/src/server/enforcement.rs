use super::*;

pub(crate) fn request_frontmost_bounds(
    context: &RequestContext,
) -> Option<desktop_core::protocol::Bounds> {
    platform_runtime::request_frontmost_bounds(context)
}

pub(crate) fn request_frontmost_app(context: &RequestContext) -> Option<String> {
    platform_runtime::request_frontmost_app(context)
}

pub(crate) fn enforce_frontmost_app_policy(
    command: &Command,
    context: &RequestContext,
) -> Result<(), AppError> {
    if !policy::command_requires_policy(command) {
        return Ok(());
    }

    let cfg = policy::current();
    if policy::command_is_full_screen_capture(command) && !cfg.allow_full_screen_capture {
        return Err(
            AppError::permission_denied("full-screen capture is disabled by current policy")
                .with_details(json!({
                    "policy_mode": cfg.policy_mode,
                    "apps": cfg.apps,
                    "allow_full_screen_capture": cfg.allow_full_screen_capture,
                    "remediation": "open DesktopCtl menu -> App Access Policy and enable Allow full-screen capture"
                })),
        );
    }

    if policy::command_is_clipboard_operation(command) && !cfg.clipboard_allowed {
        return Err(
            AppError::permission_denied("clipboard operations are disabled by current policy")
                .with_details(json!({
                    "policy_mode": cfg.policy_mode,
                    "apps": cfg.apps,
                    "clipboard_allowed": cfg.clipboard_allowed,
                    "remediation": "open DesktopCtl menu -> App Access Policy and enable Allow clipboard access"
                })),
        );
    }

    if let Some(target_app) = policy::command_target_app_name(command) {
        return enforce_app_name_policy(&cfg, target_app, "target app", "target_app");
    }

    let Some(frontmost_app) = request_frontmost_app(context) else {
        if matches!(cfg.policy_mode, policy::PolicyMode::AllowAll) {
            return Ok(());
        }
        return Err(
            AppError::permission_denied(
                "frontmost app could not be resolved under restrictive app policy",
            )
            .with_details(json!({
                "frontmost_app": null,
                "policy_mode": cfg.policy_mode,
                "apps": cfg.apps,
                "remediation": "open DesktopCtl menu -> App Access Policy, switch to Allow all, or focus a resolvable app window"
            })),
        );
    };
    enforce_app_name_policy(&cfg, &frontmost_app, "frontmost app", "frontmost_app")
}

pub(crate) fn enforce_app_name_policy(
    cfg: &policy::AppPolicyConfig,
    app_name: &str,
    app_label: &'static str,
    details_key: &'static str,
) -> Result<(), AppError> {
    if policy::is_app_allowed(cfg, app_name) {
        return Ok(());
    }

    Err(AppError::permission_denied(format!(
        "{app_label} \"{app_name}\" is blocked by current policy"
    ))
    .with_details(json!({
        details_key: app_name,
        "policy_mode": cfg.policy_mode,
        "apps": cfg.apps,
        "remediation": "open DesktopCtl menu -> App Access Policy"
    })))
}

pub(crate) fn enforce_gui_ops_enabled(command: &Command) -> Result<(), AppError> {
    if !GUI_OPS_DISABLED.load(Ordering::SeqCst) {
        return Ok(());
    }
    if command_is_allowed_when_gui_disabled(command) {
        return Ok(());
    }

    Err(AppError::permission_denied(
        "GUI operations are disabled in daemon (desktopctl disable was previously issued)",
    ))
}

pub(crate) fn command_is_allowed_when_gui_disabled(command: &Command) -> bool {
    matches!(
        command,
        Command::Ping
            | Command::ServiceStatus
            | Command::Shutdown
            | Command::ActiveWindowDescribe
            | Command::ActiveAppPid
            | Command::WindowDescribeForPid { .. }
            | Command::AgentAccessSet { .. }
            | Command::SettingsGet
            | Command::SettingsUpdate { .. }
            | Command::DisableGui
            | Command::PermissionsCheck
            | Command::RequestShow { .. }
            | Command::RequestList { .. }
            | Command::RequestScreenshot { .. }
            | Command::RequestResponse { .. }
            | Command::RequestSearch { .. }
            | Command::ReplayRecord { .. }
            | Command::ReplayLoad { .. }
    )
}
