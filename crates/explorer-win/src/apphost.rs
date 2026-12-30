// SPDX-License-Identifier: GPL-3.0-or-later
//! `ShellAppRuntime.exe`: the immersive shell services outside explorer.exe.
//!
//! Store (UWP) apps such as Settings, Microsoft Store and Calculator need
//! services that explorer.exe hosts; without them `ActivateApplication`
//! fails (`0x80040900`) or never returns. Windows 11 ships
//! `%SystemRoot%\System32\ShellAppRuntime.exe`, which hosts them on its own
//! and starts ShellExperienceHost / StartMenuExperienceHost as needed.
//!
//! It only stays up if it can make its `Progman` window the shell window,
//! so in shell mode the supervisor starts it **before** the components
//! (our desktop calls `SetShellWindow` too, and whoever comes first wins;
//! the decision rules are in `explorer_core::app_runtime`). Our desktop
//! window still draws the wallpaper: it is created later and sits above
//! the host's empty `Progman`.
//!
//! The idea comes from WinRust's `rs-shell` (`start_app_runtime`, MIT OR
//! Apache-2.0, Copyright (c) 2026 Lemxy).

pub use explorer_core::app_runtime::APP_RUNTIME_EXE;

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use explorer_core::app_runtime::{self, Decision, Snapshot};
use windows::Win32::UI::WindowsAndMessaging::GetShellWindow;

/// Full path of `ShellAppRuntime.exe`, if this Windows has it.
pub fn app_runtime_path() -> Option<PathBuf> {
    let root = std::env::var_os("SystemRoot").or_else(|| std::env::var_os("WINDIR"))?;
    let p = PathBuf::from(root).join("System32").join(APP_RUNTIME_EXE);
    p.is_file().then_some(p)
}

/// Pid and image of the shell window's owner, if there is a shell window.
fn shell_window_owner() -> Option<(u32, String)> {
    // SAFETY: plain query.
    let h = unsafe { GetShellWindow() };
    if h.is_invalid() {
        return None;
    }
    let pid = crate::process::window_pid(h);
    let image = crate::process::image_of_window(h)?;
    Some((pid, image))
}

fn snapshot(exists: bool) -> Snapshot {
    Snapshot {
        exists,
        explorer_shell: crate::process::explorer_shell_running(),
        running: crate::process::session_processes()
            .iter()
            .any(|p| app_runtime::is_app_runtime(&p.exe)),
        shell_window_owner: shell_window_owner().map(|(_, image)| image),
    }
}

/// Start `ShellAppRuntime.exe` when [`app_runtime::decide`] says so, wait
/// (up to [`app_runtime::CLAIM_TIMEOUT`]) until it owns the shell window,
/// and restart it if it later dies (see [`app_runtime::should_restart`]).
/// `session_ending` stops restarts at sign-out. Returns whether it started.
pub fn start_app_runtime(session_ending: Arc<dyn Fn() -> bool + Send + Sync>) -> bool {
    start(session_ending, 0)
}

fn start(session_ending: Arc<dyn Fn() -> bool + Send + Sync>, restarts: u32) -> bool {
    let path = app_runtime_path();
    match app_runtime::decide(&snapshot(path.is_some())) {
        Decision::Start => {}
        Decision::NotPresent => {
            tracing::info!("ShellAppRuntime.exe not present; Store apps may not open");
            return false;
        }
        Decision::ExplorerIsShell => {
            tracing::info!("explorer.exe is the shell; ShellAppRuntime.exe not started");
            return false;
        }
        Decision::AlreadyRunning => {
            tracing::info!("ShellAppRuntime.exe already running");
            return false;
        }
        Decision::ShellWindowTaken(owner) => {
            tracing::warn!(
                %owner,
                "the shell window is taken, ShellAppRuntime.exe would exit at once; \
                 Store apps will not open until the next sign-in"
            );
            return false;
        }
    }
    // `Decision::Start` implies the file exists.
    let child = match Command::new(path.unwrap_or_default())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!(error = %e, "could not start ShellAppRuntime.exe");
            return false;
        }
    };
    let pid = child.id();
    let started = Instant::now();
    let Some(child) = wait_for_claim(child) else {
        return false;
    };
    tracing::info!(
        pid,
        ms = started.elapsed().as_millis() as u64,
        "started ShellAppRuntime.exe"
    );
    watch(child, started, session_ending, restarts);
    true
}

/// Wait until the host owns the shell window, exits, or the time is up.
/// `None` if it exited.
fn wait_for_claim(mut child: Child) -> Option<Child> {
    let pid = child.id();
    let deadline = Instant::now() + app_runtime::CLAIM_TIMEOUT;
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            tracing::warn!(%status, "ShellAppRuntime.exe exited right after starting");
            return None;
        }
        if shell_window_owner().is_some_and(|(owner, _)| owner == pid) {
            return Some(child);
        }
        if Instant::now() >= deadline {
            tracing::warn!(
                pid,
                "ShellAppRuntime.exe did not take the shell window in time; continuing"
            );
            return Some(child);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Restart the host if it dies after running a while.
fn watch(
    mut child: Child,
    started: Instant,
    session_ending: Arc<dyn Fn() -> bool + Send + Sync>,
    restarts: u32,
) {
    let spawned = std::thread::Builder::new()
        .name("app-runtime-watch".into())
        .spawn(move || {
            let status = child.wait();
            let uptime = started.elapsed();
            let ending = session_ending();
            tracing::info!(
                ?status,
                secs = uptime.as_secs(),
                ending,
                "ShellAppRuntime.exe exited"
            );
            if app_runtime::should_restart(uptime, restarts, ending) {
                start(session_ending, restarts + 1);
            }
        });
    if let Err(e) = spawned {
        tracing::warn!(error = %e, "could not watch ShellAppRuntime.exe");
    }
}
