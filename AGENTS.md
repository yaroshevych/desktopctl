# Project Instructions for AI Agents

This file provides instructions and context for AI coding agents working on this project.

## Remote Operations

**IMPORTANT**: All remote operations (push, pull, fetch) are **DONE BY HUMAN ONLY**.

## Commits

When making commits, keep messages brief and descriptive:
- Use imperative mood ("Add", "Fix", "Update", not "Added", "Fixed")
- Be concise: "Windows permissions dialog" not "This commit adds a dialog..."
- Include scope when helpful: "tray: embedded idle+active icons"

## Build & Test

Primary desktop commands live in `src/desktop/Justfile`.

```bash
# Build the macOS app and CLI artifacts
just -f src/desktop/Justfile build

# Compile CLI and daemon tests without running them
just -f src/desktop/Justfile test-compile

# Run release gates, excluding the stricter clippy pass
just -f src/desktop/Justfile release-gates

# Optional strict gate
just -f src/desktop/Justfile release-gates-strict
```

Note: `release-gates` currently runs the known failing
`golden_controls_have_expected_text_fields_and_buttons` test. Do not fix that
test unless explicitly asked.

## Architecture Overview

DesktopCtl splits into four Rust crates under `src/desktop`:

- `desktop-common` (`common/`): shared IPC framing, protocol command/response types, paths, errors, and text helpers.
- `desktopctld` (`service/`): headless daemon. Owns platform access (AX, input, capture, menus), the vision pipeline (OCR, tokenization, diff, overlay), policy, journal, storage, and the local IPC server. `src/lib.rs` exposes `run()`; `src/main.rs` is a thin wrapper. Helper binaries and integration tests use the library target.
- `desktop-app` (`app/`): menu bar process, launcher UI (Swift + Rust bridge), launcher controller, agent runners and session store, and settings dialogs. `src/lib.rs` holds the modules; `src/main.rs` starts the app.
- `desktopctl` (`cli/`): stateless CLI that parses commands, talks to the daemon over local IPC, and renders JSON or markdown output.

Data flow: the CLI or app sends a framed request over the local socket to `desktopctld`. The server checks app policy and runs commands through the platform and vision modules, then returns a framed response. The app owns launcher session state and starts external agent CLIs through `agent_runner`, storing sessions under the data root. The service persists configuration and journal state in `config.toml` and `state/`.

Module layout:
- Service platform code lives under `service/src/platform/`, `app_runtime/`, `automation/`, and `overlay/`, with per-OS files selected in each `mod.rs`.
- App launcher code lives under `app/src/launcher/`; controller submodules live in `app/src/launcher/controller/`.
- Agent adapters, parsing, process control, and transcripts live under `app/src/agent_runner/`.
- CLI output rendering is split by concern under `cli/src/output/`.
- Unit tests sit with modules; integration tests and fixtures live in `service/tests/` and `cli/tests/`. `eval/` and `src/desktop/scripts/` are separate tooling projects.

## Conventions & Patterns

### Tools
- Use `rg` instead of `grep`
- Use `fd` instead of `find`

### Known Issues
- Test `golden_controls_have_expected_text_fields_and_buttons` is currently failing - **do NOT attempt to fix this test**
