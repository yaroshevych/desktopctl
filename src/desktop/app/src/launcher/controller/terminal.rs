use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TerminalKind {
    Ghostty,
    Kitty,
    Terminal,
}

impl TerminalKind {
    pub(crate) fn from_key(key: &str) -> Self {
        match key {
            "kitty" => Self::Kitty,
            "terminal" => Self::Terminal,
            _ => Self::Ghostty,
        }
    }

    pub(crate) fn from_code(code: i32) -> Self {
        match code {
            1 => Self::Kitty,
            2 => Self::Terminal,
            _ => Self::Ghostty,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Ghostty => "Ghostty",
            Self::Kitty => "Kitty",
            Self::Terminal => "Terminal",
        }
    }
}

pub(crate) fn preferred_terminal(terminal: TerminalKind) -> TerminalKind {
    if terminal == TerminalKind::Ghostty && !application_is_available("Ghostty") {
        TerminalKind::Terminal
    } else {
        terminal
    }
}

pub(crate) fn application_is_available(name: &str) -> bool {
    std::process::Command::new("/usr/bin/open")
        .args(["-Ra", name])
        .status()
        .is_ok_and(|status| status.success())
}

pub(crate) fn open_in_terminal(session_id: String) {
    let session = lock_state().and_then(|state| state.store.get(&session_id).cloned());
    let Some(session) = session else {
        return;
    };
    if session.status == AgentSessionStatus::Running
        || lock_state().is_some_and(|state| state.cancellations.contains_key(&session_id))
    {
        return;
    }
    let agent = AgentKind::from_key(&session.agent);
    let terminal = lock_state()
        .map(|state| state.terminal)
        .unwrap_or(TerminalKind::Ghostty);
    if !session_can_continue_in_terminal(&session, agent) {
        return;
    }
    let follow_up_shortcut = lock_state()
        .map(|state| launcher_ui::shortcut_label(state.open_shortcut))
        .unwrap_or_else(|| launcher_ui::shortcut_label(launcher_ui::LauncherShortcut::default()));
    thread::spawn(move || {
        let result = (|| -> Result<(), String> {
            let cwd = session_workspace(&session.id)?;
            let (executable, args) = agent_command_for_session(&session, agent)?;
            match terminal {
                TerminalKind::Ghostty => {
                    let command = command_for_terminal(&executable, &args);
                    let script = r#"on run argv
set commandText to item 1 of argv
set cwdText to item 2 of argv
tell application "Ghostty"
    activate
    set previousWindowCount to count windows
    try
        make new window with configuration {command:commandText, initial working directory:cwdText, wait after command:true}
    on error errorMessage number errorNumber
        if (count windows) is previousWindowCount then
            error errorMessage number errorNumber
        end if
    end try
end tell
return "ok"
end run"#;
                    run_osascript(
                        script,
                        &[command, cwd.to_string_lossy().into_owned()],
                        terminal,
                        agent,
                    )
                }
                TerminalKind::Terminal => {
                    let command =
                        terminal_shell_command(&cwd, &command_for_terminal(&executable, &args));
                    let script = r#"on run argv
set commandText to item 1 of argv
tell application "Terminal"
    activate
    set targetTab to do script ""
    delay 0.5
    do script commandText in targetTab
end tell
return "ok"
end run"#;
                    run_osascript(script, &[command], terminal, agent)
                }
                TerminalKind::Kitty => {
                    let mut command = std::process::Command::new("/usr/bin/open");
                    command.args(["-a", "Kitty", "-n", "--args", "--directory"]);
                    command.arg(&cwd);
                    command.arg("/usr/bin/env");
                    command.arg(format!(
                        "PATH={}",
                        terminal_path(&executable).to_string_lossy()
                    ));
                    command.arg(&executable);
                    command.args(&args);
                    let output = command
                        .output()
                        .map_err(|error| format!("failed to open Kitty: {error}"))?;
                    if output.status.success() {
                        Ok(())
                    } else {
                        let stderr = String::from_utf8_lossy(&output.stderr);
                        Err(format!(
                            "Kitty could not open the {} session: {}",
                            agent.label(),
                            stderr.trim()
                        ))
                    }
                }
            }
        })();
        if let Err(error) = result {
            launcher_ui::show_completion(
                completion_notice(&session, &error, &follow_up_shortcut),
                use_native_notifications(),
                None,
            );
        }
    });
}

pub(crate) fn run_osascript(
    script: &str,
    args: &[String],
    terminal: TerminalKind,
    agent: AgentKind,
) -> Result<(), String> {
    let mut command = std::process::Command::new("/usr/bin/osascript");
    command.arg("-e").arg(script).arg("--").args(args);
    let output = command
        .output()
        .map_err(|error| format!("failed to open {}: {error}", terminal.label()))?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        Err(format!(
            "{} could not open the {} session: {}",
            terminal.label(),
            agent.label(),
            stderr.trim()
        ))
    }
}

pub(crate) fn posix_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

#[cfg(test)]
pub(crate) fn ghostty_command(pi: &Path, native_session: &str) -> String {
    command_for_terminal(pi, &["--session".to_string(), native_session.to_string()])
}

pub(crate) fn terminal_shell_command(cwd: &Path, command: &str) -> String {
    format!("cd {} && {command}", posix_quote(&cwd.to_string_lossy()))
}

pub(crate) fn command_for_terminal(executable: &Path, args: &[String]) -> String {
    let path = terminal_path(executable);
    let mut command = format!(
        "/usr/bin/env {} {}",
        posix_quote(&format!("PATH={}", path.to_string_lossy())),
        posix_quote(&executable.to_string_lossy())
    );
    for arg in args {
        command.push(' ');
        command.push_str(&posix_quote(arg));
    }
    command
}

pub(crate) fn terminal_path(executable: &Path) -> std::ffi::OsString {
    let mut paths = executable
        .parent()
        .map(PathBuf::from)
        .into_iter()
        .collect::<Vec<_>>();
    if let Some(current_path) = std::env::var_os("PATH") {
        paths.extend(std::env::split_paths(&current_path));
    }
    std::env::join_paths(paths).unwrap_or_else(|_| "/usr/bin:/bin".into())
}

pub(crate) fn session_can_continue_in_terminal(session: &AgentSession, agent: AgentKind) -> bool {
    match agent {
        AgentKind::Pi => {
            session
                .native_session_path
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty())
                || session
                    .native_session_id
                    .as_deref()
                    .is_some_and(|value| !value.trim().is_empty())
        }
        AgentKind::Codex | AgentKind::Goose | AgentKind::OpenCode | AgentKind::Hermes => session
            .native_session_id
            .as_deref()
            .is_some_and(|value| !value.trim().is_empty()),
        AgentKind::DesktopAgent => false,
    }
}

pub(crate) fn agent_command_for_session(
    session: &AgentSession,
    agent: AgentKind,
) -> Result<(PathBuf, Vec<String>), String> {
    let executable = discover_agent_installations()
        .into_iter()
        .find(|installation| installation.kind == agent)
        .map(|installation| installation.executable)
        .ok_or_else(|| format!("{} executable is no longer installed", agent.label()))?;
    let native_id = || {
        session
            .native_session_id
            .clone()
            .filter(|id| !id.trim().is_empty())
            .ok_or_else(|| format!("{} session has no native session ID", agent.label()))
    };
    if agent == AgentKind::Pi {
        let native_session = session
            .native_session_path
            .clone()
            .or(session.native_session_id.clone())
            .ok_or_else(|| "Pi session has no native session identity".to_string())?;
        return Ok((executable, vec!["--session".to_string(), native_session]));
    }
    let args = match agent {
        AgentKind::Pi => unreachable!("Pi terminal command returned above"),
        AgentKind::Codex => vec!["resume".to_string(), native_id()?],
        AgentKind::Goose => vec![
            "session".to_string(),
            "--resume".to_string(),
            "--name".to_string(),
            native_id()?,
            "--provider".to_string(),
            "openrouter".to_string(),
            "--model".to_string(),
            GooseRunner::MODEL.to_string(),
        ],
        AgentKind::OpenCode => vec![
            "--session".to_string(),
            native_id()?,
            "--model".to_string(),
            OpenCodeRunner::MODEL.to_string(),
        ],
        AgentKind::DesktopAgent => unreachable!("Desktop Agent has no native terminal session"),
        AgentKind::Hermes => vec![
            "chat".to_string(),
            "--continue".to_string(),
            native_id()?,
            "--create-if-missing".to_string(),
            "--toolsets".to_string(),
            "terminal,memory".to_string(),
        ],
    };
    Ok((executable, args))
}
