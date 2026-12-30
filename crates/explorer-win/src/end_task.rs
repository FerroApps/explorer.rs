// SPDX-License-Identifier: GPL-3.0-or-later
//! "End task" of the taskbar: end the processes behind an app's windows
//! without asking them, like the Windows 11 taskbar option.

use explorer_core::end_task::{end_target, EndTarget};
use explorer_core::window_filter::UWP_CORE_CLASS;
use windows::core::PWSTR;
use windows::Win32::Foundation::{CloseHandle, HWND};
use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::WindowsAndMessaging::FindWindowExW;

use crate::process::{session_processes, terminate, window_pid};
use crate::util::{u64_to_hwnd, WideString};

/// AppUserModelID of a packaged process.
fn process_app_id(pid: u32) -> Option<String> {
    // SAFETY: handle closed below; buffer and length are consistent.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        let r = GetApplicationUserModelId(h, &mut len, Some(PWSTR(buf.as_mut_ptr())));
        let _ = CloseHandle(h);
        r.is_ok().then(|| crate::util::from_wide(&buf))
    }
}

/// Processes of the UWP app shown in `frame`. The app's own window is a
/// child of the frame, except while the app is suspended; then its
/// processes are found by AppUserModelID.
fn hosted_app_pids(frame: HWND) -> Vec<u32> {
    let class = WideString::new(UWP_CORE_CLASS);
    // SAFETY: valid class string kept alive for the call.
    let core = unsafe { FindWindowExW(Some(frame), None, class.pcwstr(), None) };
    if let Some(pid) = core.ok().map(window_pid).filter(|p| *p != 0) {
        return vec![pid];
    }
    let Some(id) = crate::icons::window_app_id(frame) else {
        return Vec::new();
    };
    session_processes()
        .into_iter()
        .map(|p| p.pid)
        .filter(|pid| process_app_id(*pid).is_some_and(|a| a.eq_ignore_ascii_case(&id)))
        .collect()
}

/// Processes "End task" would end for these windows, each once. Empty when
/// it does not apply (File Explorer, explorer.rs itself). Requires COM.
pub fn target_pids(windows: &[u64]) -> Vec<u32> {
    let mut pids = Vec::new();
    for &w in windows {
        let hwnd = u64_to_hwnd(w);
        let pid = window_pid(hwnd);
        if pid == 0 {
            continue;
        }
        // An unreadable image is not one of the protected ones: those run as
        // this user.
        let image = crate::winlist::process_path(pid).unwrap_or_default();
        match end_target(&image) {
            EndTarget::Owner => pids.push(pid),
            EndTarget::HostedApp => pids.extend(hosted_app_pids(hwnd)),
            EndTarget::Protected => {}
        }
    }
    pids.sort_unstable();
    pids.dedup();
    pids
}

/// End the processes behind `windows`. Returns false if one of them is still
/// running because Windows refused (e.g. it runs as administrator).
pub fn end_task(windows: &[u64]) -> bool {
    let refused: Vec<u32> = target_pids(windows)
        .into_iter()
        .filter(|pid| !terminate(*pid))
        .collect();
    // `terminate` also fails for a process that has just exited.
    refused.is_empty() || !session_processes().iter().any(|p| refused.contains(&p.pid))
}
