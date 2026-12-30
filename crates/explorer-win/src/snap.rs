// SPDX-License-Identifier: GPL-3.0-or-later
//! Snap windows dragged to a screen edge in shell mode (rules in
//! `explorer_core::snap`).
//!
//! Out-of-context `EVENT_SYSTEM_MOVESIZESTART` / `END` hooks on a thread of
//! its own; the pointer is polled only during a drag, to show where the
//! window would go. Follows Windows' own settings ("Snap windows"), and
//! does nothing for a window that Windows itself has arranged.

use std::cell::RefCell;
use std::collections::HashMap;

use explorer_core::fullscreen::ScreenRect;
use explorer_core::snap::{
    is_move, snapped, unsnapped, with_borders, zone_at, zone_rect, Snapped, Zone,
};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::Graphics::Gdi::{
    CreateSolidBrush, GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, MONITORINFO,
    MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::Accessibility::{SetWinEventHook, HWINEVENTHOOK};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetCursorPos, GetMessageW, GetWindowLongW,
    GetWindowRect, IsWindow, IsWindowArranged, IsZoomed, KillTimer, RegisterClassExW,
    SetLayeredWindowAttributes, SetTimer, SetWindowPos, ShowWindow, ShowWindowAsync,
    SystemParametersInfoW, TranslateMessage, CHILDID_SELF, EVENT_SYSTEM_MOVESIZEEND,
    EVENT_SYSTEM_MOVESIZESTART, GWL_STYLE, LWA_ALPHA, MSG, OBJID_WINDOW, SPI_GETDOCKMOVING,
    SPI_GETWINARRANGING, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE,
    SW_MAXIMIZE, SYSTEM_PARAMETERS_INFO_ACTION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    WINEVENT_OUTOFCONTEXT, WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_MAXIMIZEBOX, WS_POPUP, WS_THICKFRAME,
};

use crate::util::WideString;

const PREVIEW_CLASS: &str = "ExplorerRs.SnapPreview";
const PREVIEW_ALPHA: u8 = 90;
const POLL_MS: u32 = 16;

struct Drag {
    hwnd: HWND,
    start: ScreenRect,
    timer: usize,
    shown: Option<(Zone, ScreenRect)>,
}

#[derive(Default)]
struct State {
    preview: HWND,
    drag: Option<Drag>,
    /// Windows we snapped, by handle.
    snapped: HashMap<isize, Snapped>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn screen_rect(r: RECT) -> ScreenRect {
    ScreenRect {
        left: r.left,
        top: r.top,
        right: r.right,
        bottom: r.bottom,
    }
}

fn outer_rect(hwnd: HWND) -> Option<ScreenRect> {
    let mut r = RECT::default();
    // SAFETY: valid out-pointer; a dead handle is an error.
    unsafe { GetWindowRect(hwnd, &mut r) }.ok()?;
    Some(screen_rect(r))
}

/// The window without its invisible borders.
fn visible_rect(hwnd: HWND) -> Option<ScreenRect> {
    let mut r = RECT::default();
    // SAFETY: the buffer is a RECT of the size passed.
    unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut r as *mut RECT as *mut core::ffi::c_void,
            std::mem::size_of::<RECT>() as u32,
        )
    }
    .ok()?;
    Some(screen_rect(r))
}

fn setting(action: SYSTEM_PARAMETERS_INFO_ACTION) -> bool {
    let mut on = windows::core::BOOL(1);
    // SAFETY: these actions write one BOOL.
    let _ = unsafe {
        SystemParametersInfoW(
            action,
            0,
            Some(&mut on as *mut _ as *mut core::ffi::c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    on.as_bool()
}

/// Windows' "Snap windows" and "drag a window to the edge" settings.
fn enabled() -> bool {
    setting(SPI_GETWINARRANGING) && setting(SPI_GETDOCKMOVING)
}

fn cursor() -> Option<POINT> {
    let mut pt = POINT::default();
    // SAFETY: valid out-pointer.
    unsafe { GetCursorPos(&mut pt) }.ok()?;
    Some(pt)
}

/// Zone under the pointer and the screen area it covers, for a drag of
/// `hwnd` that started at `start`.
fn target(hwnd: HWND, start: ScreenRect, pt: POINT) -> Option<(Zone, ScreenRect)> {
    if !is_move(start, outer_rect(hwnd)?) {
        return None;
    }
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: plain queries with a valid struct.
    let (ok, style) = unsafe {
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        (
            GetMonitorInfoW(mon, &mut mi).as_bool(),
            GetWindowLongW(hwnd, GWL_STYLE) as u32,
        )
    };
    let zone = zone_at(pt.x, pt.y, screen_rect(mi.rcMonitor)).filter(|_| ok)?;
    let needed = match zone {
        Zone::Maximize => WS_MAXIMIZEBOX,
        _ => WS_THICKFRAME,
    };
    (style & needed.0 != 0).then(|| (zone, zone_rect(zone, screen_rect(mi.rcWork))))
}

fn hide_preview(preview: HWND) {
    // SAFETY: our own window.
    let _ = unsafe { ShowWindow(preview, SW_HIDE) };
}

fn on_start(st: &mut State, hwnd: HWND) {
    if !enabled() {
        return;
    }
    let Some(start) = outer_rect(hwnd) else {
        return;
    };
    // SAFETY: a thread timer, delivered to this thread's message loop.
    let timer = unsafe { SetTimer(None, 0, POLL_MS, None) };
    st.drag = Some(Drag {
        hwnd,
        start,
        timer,
        shown: None,
    });
}

/// Show, move or hide the preview while the window is dragged.
fn on_tick(st: &mut State) {
    let preview = st.preview;
    let Some(d) = st.drag.as_mut() else { return };
    let now = cursor().and_then(|pt| target(d.hwnd, d.start, pt));
    if now == d.shown {
        return;
    }
    d.shown = now;
    match now {
        Some((_, r)) => {
            // Right below the dragged window.
            // SAFETY: our own window, placed behind another one.
            let _ = unsafe {
                SetWindowPos(
                    preview,
                    Some(d.hwnd),
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                )
            };
        }
        None => hide_preview(preview),
    }
}

fn place(hwnd: HWND, r: ScreenRect) {
    // SAFETY: asynchronous request, so a hung program does not block us. An
    // elevated window refuses it.
    let res = unsafe {
        SetWindowPos(
            hwnd,
            None,
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
        )
    };
    if let Err(e) = res {
        tracing::debug!(error = %e, "cannot place the dragged window");
    }
}

fn on_end(st: &mut State, hwnd: HWND) {
    let Some(d) = st.drag.take() else { return };
    // SAFETY: the timer of this drag.
    let _ = unsafe { KillTimer(None, d.timer) };
    hide_preview(st.preview);
    // SAFETY: plain queries.
    let arranged = unsafe { IsZoomed(hwnd).as_bool() || IsWindowArranged(hwnd).as_bool() };
    if d.hwnd != hwnd || arranged {
        return; // Windows did it
    }
    let (Some(now), Some(pt)) = (outer_rect(hwnd), cursor()) else {
        return;
    };
    let key = hwnd.0 as isize;
    match target(hwnd, d.start, pt) {
        Some((Zone::Maximize, _)) => {
            tracing::debug!("maximizing the window dropped at the top edge");
            // SAFETY: asynchronous show request.
            let _ = unsafe { ShowWindowAsync(hwnd, SW_MAXIMIZE) };
        }
        Some((zone, area)) => {
            let to = with_borders(area, now, visible_rect(hwnd).unwrap_or(now));
            tracing::debug!(?zone, "snapping the dragged window");
            st.snapped
                // SAFETY: tolerates any handle value.
                .retain(|&h, _| unsafe { IsWindow(Some(HWND(h as *mut _))) }.as_bool());
            let record = snapped(st.snapped.get(&key).copied(), now, to);
            st.snapped.insert(key, record);
            // SAFETY: plain queries.
            let other_monitor = unsafe {
                MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST)
                    != MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST)
            };
            place(hwnd, to);
            if other_monitor {
                // The first move may rescale the window for the new monitor.
                place(hwnd, to);
            }
        }
        None if is_move(d.start, now) => {
            if let Some(s) = st.snapped.remove(&key).filter(|s| s.holds(now)) {
                place(hwnd, unsnapped(s, now, pt.x));
            }
        }
        None => {}
    }
}

unsafe extern "system" fn on_event(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _thread: u32,
    _time: u32,
) {
    if hwnd.is_invalid() || id_object != OBJID_WINDOW.0 || id_child != CHILDID_SELF as i32 {
        return;
    }
    STATE.with(|s| {
        if let Ok(mut st) = s.try_borrow_mut() {
            match event {
                EVENT_SYSTEM_MOVESIZESTART => on_start(&mut st, hwnd),
                EVENT_SYSTEM_MOVESIZEEND => on_end(&mut st, hwnd),
                _ => {}
            }
        }
    });
}

unsafe extern "system" fn preview_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: plain forwarding of the received message.
    unsafe { DefWindowProcW(h, m, w, l) }
}

/// The translucent rectangle that shows where the window would go. It is
/// not visible to the mouse and never gets the focus.
fn create_preview() -> windows::core::Result<HWND> {
    let class = WideString::new(PREVIEW_CLASS);
    let accent = crate::theme::system_theme().accent;
    let bgr = ((accent & 0xff) << 16) | (accent & 0xff00) | ((accent >> 16) & 0xff);
    // SAFETY: the class name outlives both calls; brush and class live as
    // long as the process.
    unsafe {
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(preview_proc),
            hInstance: crate::window::module_instance(),
            hbrBackground: CreateSolidBrush(COLORREF(bgr)),
            lpszClassName: class.pcwstr(),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            class.pcwstr(),
            None,
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(wc.hInstance),
            None,
        )?;
        SetLayeredWindowAttributes(hwnd, COLORREF(0), PREVIEW_ALPHA, LWA_ALPHA)?;
        Ok(hwnd)
    }
}

/// Start the watcher thread (lives as long as the process). Returns false
/// if the thread could not be started.
pub fn watch() -> bool {
    std::thread::Builder::new()
        .name("snap-windows".into())
        .spawn(|| {
            match create_preview() {
                Ok(h) => STATE.with(|s| s.borrow_mut().preview = h),
                Err(e) => {
                    tracing::warn!(error = %e, "no preview window; windows do not snap");
                    return;
                }
            }
            tracing::info!(enabled = enabled(), "snapping dragged windows");
            // SAFETY: out-of-context hook with a 'static callback; this
            // thread pumps the messages the hook is delivered through.
            unsafe {
                let hook = SetWinEventHook(
                    EVENT_SYSTEM_MOVESIZESTART,
                    EVENT_SYSTEM_MOVESIZEEND,
                    None,
                    Some(on_event),
                    0,
                    0,
                    WINEVENT_OUTOFCONTEXT,
                );
                if hook.is_invalid() {
                    tracing::warn!("SetWinEventHook failed; windows do not snap");
                    return;
                }
                let mut m = MSG::default();
                while GetMessageW(&mut m, None, 0, 0).0 > 0 {
                    if m.message == WM_TIMER && m.hwnd.is_invalid() {
                        STATE.with(|s| {
                            if let Ok(mut st) = s.try_borrow_mut() {
                                on_tick(&mut st);
                            }
                        });
                        continue;
                    }
                    let _ = TranslateMessage(&m);
                    DispatchMessageW(&m);
                }
            }
        })
        .is_ok()
}
