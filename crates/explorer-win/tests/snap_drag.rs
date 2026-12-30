// SPDX-License-Identifier: GPL-3.0-or-later
//! Drags a real window to the screen edges with synthetic mouse input. It
//! takes over the mouse, so it only runs when asked for:
//! `cargo test -p explorer-win --test snap_drag -- --ignored --nocapture`
//! (CI does, after stopping explorer.exe, to be in the same situation as
//! shell mode).
#![cfg(windows)]

use std::sync::mpsc;
use std::time::Duration;

use explorer_win::windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use explorer_win::windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTOPRIMARY,
};
use explorer_win::windows::Win32::UI::Input::KeyboardAndMouse::{
    mouse_event, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MOVE,
};
use explorer_win::windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetCursorPos, GetMessageW, GetShellWindow,
    GetSystemMetrics, GetWindowRect, IsZoomed, RegisterClassW, SetForegroundWindow, SetWindowPos,
    ShowWindow, WindowFromPoint, HWND_TOPMOST, MSG, SM_CXSCREEN, SM_CYSCREEN, SWP_NOMOVE,
    SWP_NOSIZE, SW_RESTORE, WINDOW_EX_STYLE, WNDCLASSW, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};

fn rect(h: HWND) -> RECT {
    let mut r = RECT::default();
    unsafe { GetWindowRect(h, &mut r) }.expect("window rect");
    r
}

fn wait(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

/// Move the pointer to `(x, y)` (primary monitor) as a mouse would.
fn point_at(x: i32, y: i32) {
    unsafe {
        let (w, h) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
        let abs = |v: i32, size: i32| (v * 65536 + 32768) / size;
        mouse_event(
            MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE,
            abs(x, w),
            abs(y, h),
            0,
            0,
        );
    }
}

/// Drag the window by its title bar to `(x, y)` and drop it there.
fn drag(h: HWND, x: i32, y: i32) {
    let r = rect(h);
    let from = ((r.left + r.right) / 2, r.top + 15);
    unsafe {
        point_at(from.0, from.1);
        wait(100);
        let mut pt = POINT::default();
        GetCursorPos(&mut pt).expect("cursor");
        println!(
            "pointer {pt:?}, over the window: {}",
            WindowFromPoint(pt) == h
        );
        mouse_event(MOUSEEVENTF_LEFTDOWN, 0, 0, 0, 0);
        wait(100);
        for i in 1..=20 {
            let at = |a: i32, b: i32| a + (b - a) * i / 20;
            point_at(at(from.0, x), at(from.1, y));
            wait(20);
        }
        wait(200);
        mouse_event(MOUSEEVENTF_LEFTUP, 0, 0, 0, 0);
    }
    wait(700);
}

unsafe extern "system" fn window_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(h, m, w, l) }
}

fn near(a: i32, b: i32) -> bool {
    (a - b).abs() <= 12
}

#[test]
#[ignore = "takes over the mouse"]
fn dragged_windows_snap() {
    let (tx, rx) = mpsc::channel::<usize>();
    std::thread::spawn(move || unsafe {
        let class = explorer_win::util::WideString::new("ExplorerRs.SnapTest");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            lpszClassName: class.pcwstr(),
            ..Default::default()
        };
        assert_ne!(RegisterClassW(&wc), 0);
        let h = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class.pcwstr(),
            None,
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            200,
            150,
            400,
            300,
            None,
            None,
            None,
            None,
        )
        .expect("window");
        tx.send(h.0 as usize).expect("send");
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).0 > 0 {
            DispatchMessageW(&m);
        }
    });
    let h = HWND(rx.recv().expect("window handle") as *mut _);
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        let _ = SetForegroundWindow(h);
        SetWindowPos(h, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE).expect("topmost");
        let mon = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
        assert!(GetMonitorInfoW(mon, &mut mi).as_bool());
    }
    wait(500);
    let (m, w) = (mi.rcMonitor, mi.rcWork);
    let shell = !unsafe { GetShellWindow() }.is_invalid();
    println!("explorer: {shell}, monitor {m:?}, work area {w:?}");

    // What Windows does on its own, for the record.
    drag(h, m.left, (m.top + m.bottom) / 2);
    println!("without explorer.rs, left edge: {:?}", rect(h));
    drag(h, (m.left + m.right) / 2, (m.top + m.bottom) / 2);
    unsafe { SetWindowPos(h, None, 200, 150, 400, 300, Default::default()) }.expect("reset");
    wait(300);

    assert!(explorer_win::snap::watch());
    wait(300);
    let (mx, my) = ((w.left + w.right) / 2, (w.top + w.bottom) / 2);

    drag(h, m.left, (m.top + m.bottom) / 2);
    let r = rect(h);
    println!("left edge: {r:?}");
    assert!(near(r.left, w.left) && near(r.right, mx));
    assert!(near(r.top, w.top) && near(r.bottom, w.bottom));

    drag(h, m.right - 1, m.top + 30);
    let r = rect(h);
    println!("top right corner: {r:?}");
    assert!(near(r.left, mx) && near(r.right, w.right));
    assert!(near(r.top, w.top) && near(r.bottom, my));

    drag(h, mx, my);
    let r = rect(h);
    println!("dragged away: {r:?}");
    assert!(near(r.right - r.left, 400) && near(r.bottom - r.top, 300));

    drag(h, mx, m.top);
    println!("top edge: {:?}", rect(h));
    assert!(unsafe { IsZoomed(h) }.as_bool());
    let _ = unsafe { ShowWindow(h, SW_RESTORE) };
}
