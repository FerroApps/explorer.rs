// SPDX-License-Identifier: GPL-3.0-or-later
//! Dialogs that Windows creates off screen in shell mode.
//!
//! explorer.exe positions some system dialogs it owns or hosts (the
//! "How do you want to open this file?" chooser, Properties, ...). Without
//! it they can appear at (0, 0) or partly outside the monitor. In shell
//! mode a WinEvent hook looks at each top-level window as it is shown and
//! pulls a small one that sticks out back inside its monitor's work area.
//!
//! The idea comes from WinRust's `rs-shell` (`keep_inside`, MIT OR
//! Apache-2.0, Copyright (c) 2026 Lemxy); this is our own implementation.

use crate::fullscreen::ScreenRect;

/// Where to move `win` so that it lies inside `work`, or `None` when it
/// should stay where it is: already inside, empty, or at least as large as
/// the work area in either direction (a maximised, full-screen or huge
/// window is not a stray dialog).
pub fn fit_inside(win: ScreenRect, work: ScreenRect) -> Option<(i32, i32)> {
    let (w, h) = (win.right - win.left, win.bottom - win.top);
    let (ww, wh) = (work.right - work.left, work.bottom - work.top);
    if w <= 0 || h <= 0 || ww <= 0 || wh <= 0 || w > ww || h > wh {
        return None;
    }
    let x = win.left.min(work.right - w).max(work.left);
    let y = win.top.min(work.bottom - h).max(work.top);
    ((x, y) != (win.left, win.top)).then_some((x, y))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(left: i32, top: i32, right: i32, bottom: i32) -> ScreenRect {
        ScreenRect {
            left,
            top,
            right,
            bottom,
        }
    }

    fn inside(p: (i32, i32), win: ScreenRect, work: ScreenRect) -> bool {
        let (w, h) = (win.right - win.left, win.bottom - win.top);
        p.0 >= work.left && p.1 >= work.top && p.0 + w <= work.right && p.1 + h <= work.bottom
    }

    #[test]
    fn a_window_inside_stays() {
        let work = r(0, 0, 1920, 1040);
        assert_eq!(fit_inside(r(100, 100, 500, 400), work), None);
    }

    #[test]
    fn a_window_sticking_out_moves_inside() {
        let work = r(0, 0, 1920, 1040);
        for win in [
            r(-200, -50, 200, 250),
            r(1800, 900, 2200, 1200),
            r(-400, 500, 0, 700),
        ] {
            let p = fit_inside(win, work).expect("moved");
            assert!(inside(p, win, work), "{win:?} -> {p:?}");
        }
    }

    #[test]
    fn works_on_a_secondary_monitor_left_of_the_primary() {
        let work = r(-1280, 0, 0, 984);
        let win = r(-100, 10, 300, 210);
        let p = fit_inside(win, work).expect("moved");
        assert!(inside(p, win, work));
    }

    #[test]
    fn large_or_empty_windows_are_left_alone() {
        let work = r(0, 0, 1920, 1040);
        assert_eq!(fit_inside(r(-8, -8, 1928, 1048), work), None);
        assert_eq!(fit_inside(r(-50, 0, 1950, 300), work), None);
        assert_eq!(fit_inside(r(10, 10, 10, 10), work), None);
    }
}
