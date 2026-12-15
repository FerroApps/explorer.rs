// SPDX-License-Identifier: GPL-3.0-or-later
//! `ShellAppRuntime.exe`: the immersive shell services outside explorer.exe.
//!
//! Store (UWP) apps need services that explorer.exe hosts; without them
//! `ActivateApplication` fails or never returns (docs/SHELL-MODE.md,
//! Limitations). Since 2023, Windows 11 ships
//! `%SystemRoot%\System32\ShellAppRuntime.exe`, which Microsoft split out of
//! explorer.exe and which can run on its own. In shell mode we start it
//! once, if it exists and is not running yet. Older Windows versions do not
//! have it; then nothing happens.
//!
//! Taken from WinRust's `rs-shell` (`start_app_runtime`, MIT OR Apache-2.0,
//! Copyright (c) 2026 Lemxy), where it made Calculator start without
//! Explorer. Unverified here: see docs/TESTING-ON-WINDOWS.md.

use std::path::PathBuf;

/// File name of the immersive shell host.
pub const APP_RUNTIME_EXE: &str = "ShellAppRuntime.exe";

/// Full path of `ShellAppRuntime.exe`, if this Windows has it.
pub fn app_runtime_path() -> Option<PathBuf> {
    let root = std::env::var_os("SystemRoot").or_else(|| std::env::var_os("WINDIR"))?;
    let p = PathBuf::from(root).join("System32").join(APP_RUNTIME_EXE);
    p.is_file().then_some(p)
}

/// Start `ShellAppRuntime.exe` unless it is missing, already running in
/// this session, or explorer.exe is the shell (it then hosts the services
/// itself). Returns whether it was started.
pub fn start_app_runtime() -> bool {
    let Some(path) = app_runtime_path() else {
        tracing::info!("ShellAppRuntime.exe not present; Store apps may not open");
        return false;
    };
    if crate::process::explorer_shell_running() {
        tracing::info!("explorer.exe is the shell; ShellAppRuntime.exe not started");
        return false;
    }
    if crate::process::session_processes()
        .iter()
        .any(|p| p.exe.eq_ignore_ascii_case(APP_RUNTIME_EXE))
    {
        tracing::info!("ShellAppRuntime.exe already running");
        return false;
    }
    match std::process::Command::new(&path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        Ok(child) => {
            tracing::info!(pid = child.id(), "started ShellAppRuntime.exe");
            true
        }
        Err(e) => {
            tracing::warn!(error = %e, "could not start ShellAppRuntime.exe");
            false
        }
    }
}
