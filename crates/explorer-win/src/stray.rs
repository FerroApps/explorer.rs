// SPDX-License-Identifier: GPL-3.0-or-later
//! Keep dialogs on screen in shell mode (rules in
//! `explorer_core::stray_window`).
//!
//! An out-of-context `EVENT_OBJECT_SHOW` hook on a thread of its own: no
//! polling, only the window that was just shown is looked at. Adapted from
//! WinRust's `rs-shell` (`watch_stray_windows`, MIT OR Apache-2.0,
//! Copyright (c) 2026 Lemxy).

use explorer_core::fullscreen::ScreenRect;
use explorer_core::stray_window::fit_inside;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    MONITOR_DEFAULTTONULL,
};
use windows::Win32::UI::Accessibility::{SetWinEventHook, HWINEVENTHOOK};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetAncestor, GetMessageW, GetWindowLongW, GetWindowRect, IsIconic,
    IsWindowVisible, IsZoomed, SetWindowPos, TranslateMessage, CHILDID_SELF, EVENT_OBJECT_SHOW,
    GA_ROOT, GWL_EXSTYLE, MSG, OBJID_WINDOW, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
    WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
};

fn screen_rect(r: RECT) -> ScreenRect {
    ScreenRect {
        left: r.left,
        top: r.top,
        right: r.right,
        bottom: r.bottom,
    }
}

/// Move `hwnd` inside its monitor's work area if it is a shown, normal,
/// top-level window that sticks out. Tool and no-activate windows (bars,
/// popups sliding in) and windows on no monitor at all (parked on
/// purpose) are left alone.
fn keep_inside(hwnd: HWND) {
    // SAFETY: plain queries on a window handle that may already be gone;
    // every call tolerates an invalid handle.
    unsafe {
        if !IsWindowVisible(hwnd).as_bool()
            || IsIconic(hwnd).as_bool()
            || IsZoomed(hwnd).as_bool()
            || GetAncestor(hwnd, GA_ROOT) != hwnd
        {
            return;
        }
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if ex & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) != 0 {
            return;
        }
        if MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL).is_invalid() {
            return;
        }
        let mut r = RECT::default();
        if GetWindowRect(hwnd, &mut r).is_err() {
            return;
        }
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if !GetMonitorInfoW(mon, &mut mi).as_bool() {
            return;
        }
        if let Some((x, y)) = fit_inside(screen_rect(r), screen_rect(mi.rcWork)) {
            tracing::debug!(x, y, "moving a window that was shown off screen");
            let _ = SetWindowPos(
                hwnd,
                None,
                x,
                y,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
}

unsafe extern "system" fn on_show(
    _hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _thread: u32,
    _time: u32,
) {
    if !hwnd.is_invalid() && id_object == OBJID_WINDOW.0 && id_child == CHILDID_SELF as i32 {
        keep_inside(hwnd);
    }
}

/// Start the watcher thread (lives as long as the process). Returns false
/// if the thread could not be started.
pub fn watch() -> bool {
    std::thread::Builder::new()
        .name("stray-windows".into())
        .spawn(|| {
            // SAFETY: out-of-context hook with a 'static callback; this
            // thread pumps the messages the hook is delivered through.
            unsafe {
                let hook = SetWinEventHook(
                    EVENT_OBJECT_SHOW,
                    EVENT_OBJECT_SHOW,
                    None,
                    Some(on_show),
                    0,
                    0,
                    WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                );
                if hook.is_invalid() {
                    tracing::warn!("SetWinEventHook failed; off-screen dialogs stay off screen");
                    return;
                }
                let mut m = MSG::default();
                while GetMessageW(&mut m, None, 0, 0).0 > 0 {
                    let _ = TranslateMessage(&m);
                    DispatchMessageW(&m);
                }
            }
        })
        .is_ok()
}
