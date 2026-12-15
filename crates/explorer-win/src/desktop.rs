// SPDX-License-Identifier: GPL-3.0-or-later
//! Desktop-window helpers: virtual screen and the undocumented
//! `SetShellWindow` (ADR 0007; failure is harmless).

use windows::core::s;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

/// Bounding rectangle of all monitors, physical pixels.
pub fn virtual_screen() -> RECT {
    // SAFETY: plain queries.
    unsafe {
        let x = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let y = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let w = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1);
        let h = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1);
        RECT {
            left: x,
            top: y,
            right: x + w,
            bottom: y + h,
        }
    }
}

/// Register `hwnd` as the shell window (what `GetShellWindow` returns).
/// Undocumented user32 export, resolved at run time. It fails (returns
/// false) when another shell window exists, e.g. explorer.exe's.
pub fn set_shell_window(hwnd: HWND) -> bool {
    type SetShellWindowFn = unsafe extern "system" fn(HWND) -> i32;
    // SAFETY: user32 is always loaded in a GUI process; the export, if
    // present, has the signature BOOL SetShellWindow(HWND).
    unsafe {
        let Ok(user32) = GetModuleHandleW(windows::core::w!("user32.dll")) else {
            return false;
        };
        let Some(f) = GetProcAddress(user32, s!("SetShellWindow")) else {
            tracing::info!("SetShellWindow is not exported; skipped");
            return false;
        };
        let f: SetShellWindowFn = std::mem::transmute(f);
        let ok = f(hwnd) != 0;
        tracing::info!(ok, "SetShellWindow");
        ok
    }
}

/// Register `hwnd` as the "taskman" window, what explorer.exe's taskbar
/// is: Windows then asks it where a window minimises to
/// (`HSHELL_GETMINRECT`) and treats minimised windows as belonging to a
/// taskbar. Undocumented user32 export, resolved at run time; shell mode
/// only (alongside explorer.exe its taskbar keeps the role). Adapted from
/// WinRust's topbar (MIT OR Apache-2.0, Copyright (c) 2026 Lemxy).
pub fn set_taskman_window(hwnd: HWND) -> bool {
    type SetTaskmanWindowFn = unsafe extern "system" fn(HWND) -> i32;
    // SAFETY: as for `set_shell_window`; the export, if present, has the
    // signature BOOL SetTaskmanWindow(HWND).
    unsafe {
        let Ok(user32) = GetModuleHandleW(windows::core::w!("user32.dll")) else {
            return false;
        };
        let Some(f) = GetProcAddress(user32, s!("SetTaskmanWindow")) else {
            tracing::info!("SetTaskmanWindow is not exported; skipped");
            return false;
        };
        let f: SetTaskmanWindowFn = std::mem::transmute(f);
        let ok = f(hwnd) != 0;
        tracing::info!(ok, "SetTaskmanWindow");
        ok
    }
}

/// Hide minimized windows instead of parking them as small title bars in
/// the bottom-left corner. Windows does the latter unless the shell asks
/// otherwise; explorer.exe sets `ARW_HIDE` at start-up, so in shell mode
/// nobody did. Windows that were already minimized are moved off-screen,
/// where `ARW_HIDE` puts new ones. Returns whether the setting changed.
pub fn hide_minimized_windows() -> bool {
    use windows::Win32::Foundation::{LPARAM, TRUE};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, IsIconic, IsWindowVisible, SetWindowPos, SystemParametersInfoW, ARW_HIDE,
        MINIMIZEDMETRICS, SPI_GETMINIMIZEDMETRICS, SPI_SETMINIMIZEDMETRICS, SWP_NOACTIVATE,
        SWP_NOSIZE, SWP_NOZORDER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    };
    let size = std::mem::size_of::<MINIMIZEDMETRICS>() as u32;
    let mut mm = MINIMIZEDMETRICS {
        cbSize: size,
        ..Default::default()
    };
    // SAFETY: mm is a valid MINIMIZEDMETRICS with cbSize set.
    let read = unsafe {
        SystemParametersInfoW(
            SPI_GETMINIMIZEDMETRICS,
            size,
            Some((&mut mm as *mut MINIMIZEDMETRICS).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    if read.is_err() {
        tracing::warn!("SPI_GETMINIMIZEDMETRICS failed");
        return false;
    }
    if mm.iArrange.0 & ARW_HIDE != 0 {
        return false;
    }
    mm.iArrange.0 |= ARW_HIDE;
    // Session-wide, not persisted (explorer.exe does the same each start).
    // SAFETY: as above.
    let set = unsafe {
        SystemParametersInfoW(
            SPI_SETMINIMIZEDMETRICS,
            size,
            Some((&mut mm as *mut MINIMIZEDMETRICS).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    if set.is_err() {
        tracing::warn!("SPI_SETMINIMIZEDMETRICS failed");
        return false;
    }
    unsafe extern "system" fn park(hwnd: HWND, _: LPARAM) -> windows::core::BOOL {
        // SAFETY: plain queries and a move of a minimized window, which
        // only changes where its minimized title bar sits.
        unsafe {
            if IsWindowVisible(hwnd).as_bool() && IsIconic(hwnd).as_bool() {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    -32000,
                    -32000,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        }
        TRUE
    }
    // SAFETY: the callback matches WNDENUMPROC and ignores lParam.
    let _ = unsafe { EnumWindows(Some(park), LPARAM(0)) };
    tracing::info!("minimized windows are now hidden (ARW_HIDE)");
    true
}
