// SPDX-License-Identifier: GPL-3.0-or-later
//! When to start `ShellAppRuntime.exe`, the Windows 11 host of the
//! "immersive shell" services that Store (UWP) apps need without
//! explorer.exe (the Win32 side lives in `explorer-win::apphost`).
//!
//! `ShellAppRuntime.exe` makes its own `Progman` window the shell window
//! (`GetShellWindow`). If another process already owns that window it
//! exits at once (exit code 2) and Store apps keep failing to open. So in
//! shell mode it must start before our desktop calls `SetShellWindow`, and
//! starting it is pointless while another process holds the shell window.

use std::time::Duration;

/// File name of the immersive shell host.
pub const APP_RUNTIME_EXE: &str = "ShellAppRuntime.exe";

/// How long the supervisor waits for `ShellAppRuntime.exe` to own the shell
/// window before it starts the components anyway (it took well under a
/// second in tests; a broken host must not hold up sign-in).
pub const CLAIM_TIMEOUT: Duration = Duration::from_secs(5);

/// A host that ran at least this long and then exited is restarted; one
/// that dies sooner is broken and is left alone.
pub const MIN_UPTIME_FOR_RESTART: Duration = Duration::from_secs(30);

/// Restarts per supervisor run.
pub const MAX_RESTARTS: u32 = 3;

/// What the system looks like when deciding.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    /// `ShellAppRuntime.exe` exists on this Windows build.
    pub exists: bool,
    /// The Windows Explorer shell runs (it hosts the services itself).
    pub explorer_shell: bool,
    /// A `ShellAppRuntime.exe` already runs in this session.
    pub running: bool,
    /// Image (file name or path) of the shell window's owner, if any.
    pub shell_window_owner: Option<String>,
}

/// Decision for [`decide`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Start,
    /// Older Windows: no such file.
    NotPresent,
    ExplorerIsShell,
    AlreadyRunning,
    /// Another process owns the shell window; the host would exit at once.
    ShellWindowTaken(String),
}

pub fn decide(s: &Snapshot) -> Decision {
    if !s.exists {
        return Decision::NotPresent;
    }
    if s.explorer_shell {
        return Decision::ExplorerIsShell;
    }
    if s.running {
        return Decision::AlreadyRunning;
    }
    match s.shell_window_owner.as_deref() {
        Some(owner) if !is_app_runtime(owner) => Decision::ShellWindowTaken(owner.to_string()),
        _ => Decision::Start,
    }
}

/// True if `image` (file name or full path) is `ShellAppRuntime.exe`.
pub fn is_app_runtime(image: &str) -> bool {
    image
        .rsplit(['\\', '/'])
        .next()
        .is_some_and(|n| n.eq_ignore_ascii_case(APP_RUNTIME_EXE))
}

/// Restart a host that exited after `uptime`, given `restarts` so far?
pub fn should_restart(uptime: Duration, restarts: u32, session_ending: bool) -> bool {
    !session_ending && restarts < MAX_RESTARTS && uptime >= MIN_UPTIME_FOR_RESTART
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap() -> Snapshot {
        Snapshot {
            exists: true,
            ..Default::default()
        }
    }

    #[test]
    fn starts_when_nobody_owns_the_shell_window() {
        assert_eq!(decide(&snap()), Decision::Start);
    }

    #[test]
    fn skips_when_missing_explorer_or_running() {
        assert_eq!(decide(&Snapshot::default()), Decision::NotPresent);
        let s = Snapshot {
            explorer_shell: true,
            ..snap()
        };
        assert_eq!(decide(&s), Decision::ExplorerIsShell);
        let s = Snapshot {
            running: true,
            ..snap()
        };
        assert_eq!(decide(&s), Decision::AlreadyRunning);
    }

    #[test]
    fn a_taken_shell_window_makes_starting_pointless() {
        // Our desktop came first (the bug this module fixes): the host
        // would exit with code 2.
        let desktop = r"C:\Program Files\explorer-rs\explorer-rs-desktop.exe";
        let s = Snapshot {
            shell_window_owner: Some(desktop.into()),
            ..snap()
        };
        assert_eq!(decide(&s), Decision::ShellWindowTaken(desktop.into()));
        // Owned by a previous host: start (it is not running any more).
        let s = Snapshot {
            shell_window_owner: Some(r"C:\Windows\System32\ShellAppRuntime.exe".into()),
            ..snap()
        };
        assert_eq!(decide(&s), Decision::Start);
    }

    #[test]
    fn image_names() {
        assert!(is_app_runtime("shellappruntime.exe"));
        assert!(is_app_runtime(r"C:\Windows\System32\ShellAppRuntime.exe"));
        assert!(!is_app_runtime("explorer.exe"));
        assert!(!is_app_runtime(r"C:\x\NotShellAppRuntime.exe"));
    }

    #[test]
    fn restart_policy() {
        let long = MIN_UPTIME_FOR_RESTART;
        assert!(should_restart(long, 0, false));
        assert!(!should_restart(long, 0, true));
        assert!(!should_restart(long, MAX_RESTARTS, false));
        assert!(!should_restart(Duration::from_secs(1), 0, false));
    }
}
