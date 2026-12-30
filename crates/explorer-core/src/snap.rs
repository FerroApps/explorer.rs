// SPDX-License-Identifier: GPL-3.0-or-later
//! Snapping a dragged window to a part of the screen, for shell mode.
//!
//! Without explorer.exe, dragging a window to a screen edge does nothing.
//! `explorer_win::snap` follows window drags and asks this module where the
//! window goes: left or right edge = half, near a corner = quarter, top
//! edge = maximised. Pure geometry in physical pixels.

use crate::fullscreen::ScreenRect;

/// Where a window dropped at a screen edge goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zone {
    Maximize,
    Left,
    Right,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

/// The pointer cannot leave the desktop, so it only has to touch the edge.
const EDGE_PX: i32 = 2;
/// Part of an edge, from the corner, that means "quarter".
const CORNER_FRACTION: i32 = 6;

/// Zone for the pointer at `(x, y)` on `monitor` (its full rectangle), if
/// it touches an edge that snaps. The bottom edge does not, as in Windows.
pub fn zone_at(x: i32, y: i32, monitor: ScreenRect) -> Option<Zone> {
    let (w, h) = (monitor.right - monitor.left, monitor.bottom - monitor.top);
    let inside = x >= monitor.left && x < monitor.right && y >= monitor.top && y < monitor.bottom;
    if !inside {
        return None;
    }
    let left = x < monitor.left + EDGE_PX;
    let right = x >= monitor.right - EDGE_PX;
    let top = y < monitor.top + EDGE_PX;
    let near_top = y < monitor.top + h / CORNER_FRACTION;
    let near_bottom = y >= monitor.bottom - h / CORNER_FRACTION;
    // Along the top edge the corners are as long as along the sides.
    let corner = (h / CORNER_FRACTION).min(w / 2);
    let near_left = x < monitor.left + corner;
    let near_right = x >= monitor.right - corner;
    if (left && near_top) || (top && near_left) {
        Some(Zone::TopLeft)
    } else if (right && near_top) || (top && near_right) {
        Some(Zone::TopRight)
    } else if top {
        Some(Zone::Maximize)
    } else if left && near_bottom {
        Some(Zone::BottomLeft)
    } else if right && near_bottom {
        Some(Zone::BottomRight)
    } else if left {
        Some(Zone::Left)
    } else if right {
        Some(Zone::Right)
    } else {
        None
    }
}

/// The part of the work area `work` that `zone` covers.
pub fn zone_rect(zone: Zone, work: ScreenRect) -> ScreenRect {
    let mx = work.left + (work.right - work.left) / 2;
    let my = work.top + (work.bottom - work.top) / 2;
    let mut r = work;
    match zone {
        Zone::Left | Zone::TopLeft | Zone::BottomLeft => r.right = mx,
        Zone::Right | Zone::TopRight | Zone::BottomRight => r.left = mx,
        Zone::Maximize => {}
    }
    match zone {
        Zone::TopLeft | Zone::TopRight => r.bottom = my,
        Zone::BottomLeft | Zone::BottomRight => r.top = my,
        Zone::Maximize | Zone::Left | Zone::Right => {}
    }
    r
}

fn size(r: ScreenRect) -> (i32, i32) {
    (r.right - r.left, r.bottom - r.top)
}

/// Did the window move, rather than get resized by its border or stay
/// where it was (a click, or Esc)? Resizing leaves the opposite edges in
/// place; dragging a maximised window also changes its size, but no edge
/// stays.
pub fn is_move(start: ScreenRect, now: ScreenRect) -> bool {
    if start == now {
        return false;
    }
    let one_side_fixed = start.left == now.left || start.right == now.right;
    let other_side_fixed = start.top == now.top || start.bottom == now.bottom;
    size(start) == size(now) || !(one_side_fixed && other_side_fixed)
}

/// Outer window rectangle whose visible part is `target`. `outer` and
/// `visible` are the window's current rectangles: Windows 10 and 11 windows
/// have invisible resize borders.
pub fn with_borders(target: ScreenRect, outer: ScreenRect, visible: ScreenRect) -> ScreenRect {
    ScreenRect {
        left: target.left - (visible.left - outer.left),
        top: target.top - (visible.top - outer.top),
        right: target.right + (outer.right - visible.right),
        bottom: target.bottom + (outer.bottom - visible.bottom),
    }
}

/// A snapped window: what it looked like and where it was put.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Snapped {
    /// Size before snapping, given back when it is dragged away.
    pub size: (i32, i32),
    pub rect: ScreenRect,
}

impl Snapped {
    /// `win` still has the size snapping gave it.
    pub fn holds(&self, win: ScreenRect) -> bool {
        size(self.rect) == size(win)
    }
}

/// Record for a window with rectangle `now` that is about to be put at
/// `rect`. Going from one zone to another keeps the original size.
pub fn snapped(previous: Option<Snapped>, now: ScreenRect, rect: ScreenRect) -> Snapped {
    let original = previous.filter(|p| p.holds(now)).map(|p| p.size);
    Snapped {
        size: original.unwrap_or_else(|| size(now)),
        rect,
    }
}

/// Rectangle of a snapped window dragged away to `now` with the pointer at
/// `x`: its size before snapping, with the pointer at the same relative
/// place of the title bar.
pub fn unsnapped(s: Snapped, now: ScreenRect, x: i32) -> ScreenRect {
    let w = size(now).0.max(1);
    let grip = (x - now.left).clamp(0, w);
    let left = x - (i64::from(grip) * i64::from(s.size.0) / i64::from(w)) as i32;
    ScreenRect {
        left,
        top: now.top,
        right: left + s.size.0,
        bottom: now.top + s.size.1,
    }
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

    #[test]
    fn edges_and_corners() {
        // A monitor left of the primary one.
        let m = r(-1920, 0, 0, 1080);
        for (x, y, zone) in [
            (-1920, 540, Some(Zone::Left)),
            (-1, 540, Some(Zone::Right)),
            (-960, 0, Some(Zone::Maximize)),
            (-1920, 0, Some(Zone::TopLeft)),
            (-1920, 60, Some(Zone::TopLeft)),
            (-1860, 0, Some(Zone::TopLeft)),
            (-1, 0, Some(Zone::TopRight)),
            (-60, 0, Some(Zone::TopRight)),
            (-1920, 1079, Some(Zone::BottomLeft)),
            (-1, 1040, Some(Zone::BottomRight)),
            (-960, 1079, None),
            (-960, 540, None),
            // On another monitor.
            (0, 540, None),
        ] {
            assert_eq!(zone_at(x, y, m), zone, "({x}, {y})");
        }
    }

    #[test]
    fn zones_split_the_work_area() {
        // Odd sizes, taskbar at the bottom.
        let work = r(0, 0, 1367, 721);
        assert_eq!(zone_rect(Zone::Maximize, work), work);
        let (l, rr) = (zone_rect(Zone::Left, work), zone_rect(Zone::Right, work));
        assert_eq!((l.left, l.right, rr.right), (0, rr.left, 1367));
        assert_eq!((l.top, l.bottom), (0, 721));
        let (tl, bl) = (
            zone_rect(Zone::TopLeft, work),
            zone_rect(Zone::BottomLeft, work),
        );
        assert_eq!((tl.top, tl.bottom, bl.bottom), (0, bl.top, 721));
        assert_eq!((tl.right, bl.right), (l.right, l.right));
        let (tr, br) = (
            zone_rect(Zone::TopRight, work),
            zone_rect(Zone::BottomRight, work),
        );
        assert_eq!((tr.left, br.left), (rr.left, rr.left));
        assert_eq!((tr.bottom, br.bottom), (br.top, 721));
    }

    #[test]
    fn moves_and_resizes() {
        let start = r(100, 100, 500, 400);
        assert!(!is_move(start, start));
        assert!(is_move(start, r(0, 100, 400, 400)));
        assert!(is_move(start, r(150, 130, 550, 430)));
        // Resized by the left border, the bottom border and a corner.
        assert!(!is_move(start, r(0, 100, 500, 400)));
        assert!(!is_move(start, r(100, 100, 500, 700)));
        assert!(!is_move(start, r(0, 0, 500, 400)));
        // A maximised window that got its normal size back.
        assert!(is_move(r(-8, -8, 1928, 1048), r(300, 5, 900, 405)));
    }

    #[test]
    fn invisible_borders_stick_out() {
        let outer = r(100, 100, 500, 400);
        let visible = r(107, 100, 493, 393);
        let half = r(0, 0, 960, 1040);
        assert_eq!(with_borders(half, outer, visible), r(-7, 0, 967, 1047));
    }

    #[test]
    fn dragging_away_gives_the_size_back() {
        let half = r(0, 0, 960, 1040);
        let s = snapped(None, r(100, 100, 700, 500), half);
        assert_eq!(s.size, (600, 400));
        // From zone to zone, then away with the pointer in the middle.
        let right = r(960, 0, 1920, 1040);
        let s = snapped(Some(s), r(50, 20, 1010, 1060), right);
        assert_eq!(s.size, (600, 400));
        let now = r(200, 50, 1160, 1090);
        assert!(s.holds(now));
        assert_eq!(unsnapped(s, now, 680), r(380, 50, 980, 450));
        // Resized by hand since: that is its size now.
        let resized = r(0, 0, 800, 900);
        assert!(!s.holds(resized));
        assert_eq!(snapped(Some(s), resized, half).size, (800, 900));
    }
}
