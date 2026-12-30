// SPDX-License-Identifier: GPL-3.0-or-later
//! Taskbar buttons as Windows 11 shows them: pinned apps first (in pin
//! order), then running apps; windows of the same app combined into one
//! button.
//!
//! Inputs are plain data gathered by the Win32 layer:
//! - [`WindowIdent`]: a window that passed the taskbar filter, with its
//!   AppUserModelID (if any) and process image path;
//! - [`PinnedApp`]: a pinned entry with whatever identity could be resolved
//!   (AppsFolder id / AUMID, executable path, display name).
//!
//! Grouping key: AUMID if the window has one, otherwise the process image
//! path (case-insensitive), otherwise the window itself.
//!
//! Pin matching (pure, see [`match_pin`]): AUMID equality first, then
//! executable path equality, then case-insensitive display-name equality as
//! a last resort.

use crate::catalog::{is_aumid, LaunchTarget};
use crate::config::Combine;
use crate::shellpath::{file_stem, normalize, same_path};

/// A window that gets a taskbar presence.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WindowIdent {
    pub hwnd: u64,
    pub title: String,
    /// AppUserModelID from the window's property store.
    pub app_id: Option<String>,
    /// Full process image path.
    pub exe_path: Option<String>,
    /// Display name of the app if known (catalog lookup), for tooltips and
    /// menus of unpinned apps.
    pub app_name: Option<String>,
    pub flashing: bool,
}

impl WindowIdent {
    /// Grouping key; windows with equal keys share one button.
    pub fn group_key(&self) -> String {
        if let Some(id) = self.app_id.as_deref().filter(|s| !s.is_empty()) {
            format!("aumid:{}", id.to_lowercase())
        } else if let Some(p) = self.exe_path.as_deref().filter(|s| !s.is_empty()) {
            format!("exe:{}", normalize(p))
        } else {
            format!("hwnd:{}", self.hwnd)
        }
    }
}

/// A pinned app with the identity information available for matching.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinnedApp {
    /// Key in the pins file (`LaunchTarget::key`).
    pub key: String,
    pub name: String,
    pub target: LaunchTarget,
    /// AppUserModelID / AppsFolder id when it is not a path.
    pub app_id: Option<String>,
    /// Executable this pin starts (expanded known-folder path, `.lnk`
    /// target, or the path itself).
    pub exe_path: Option<String>,
}

/// How a window matched a pin; higher is stronger.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum MatchKind {
    Name = 1,
    Exe = 2,
    AppId = 3,
}

fn eq_ci(a: &str, b: &str) -> bool {
    !a.is_empty() && a.to_lowercase() == b.to_lowercase()
}

/// AUMIDs whose windows never carry them in their property store (the
/// process sets them implicitly), with the executable those windows run,
/// as a path suffix below the volume. File Explorer windows report only
/// `C:\Windows\explorer.exe`, so the default File Explorer pin would
/// otherwise get a second button next to it.
const IMPLICIT_APP_IDS: &[(&str, &str)] =
    &[("microsoft.windows.explorer", r"\windows\explorer.exe")];

fn implicit_match(app_id: &str, exe: &str) -> bool {
    let (id, exe) = (app_id.to_lowercase(), normalize(exe));
    IMPLICIT_APP_IDS
        .iter()
        .any(|(i, suffix)| id == *i && exe.ends_with(suffix))
}

/// Does window `w` belong to pinned app `pin`?
///
/// 1. Both have an AUMID: equal -> match, different -> never a match (an
///    Edge web app has its own AUMID but runs `msedge.exe`).
/// 2. Executable paths equal.
/// 3. Last resort, only when neither side has a conflicting AUMID: the
///    pin's display name equals the executable's file stem or the window
///    title (case-insensitive).
pub fn match_pin(pin: &PinnedApp, w: &WindowIdent) -> Option<MatchKind> {
    match (pin.app_id.as_deref(), w.app_id.as_deref()) {
        (Some(a), Some(b)) if eq_ci(a, b) => return Some(MatchKind::AppId),
        (Some(_), Some(_)) => return None,
        _ => {}
    }
    if let (Some(a), Some(b)) = (pin.exe_path.as_deref(), w.exe_path.as_deref()) {
        if same_path(a, b) {
            return Some(MatchKind::Exe);
        }
    }
    if let (Some(id), None, Some(exe)) = (
        pin.app_id.as_deref(),
        w.app_id.as_deref(),
        w.exe_path.as_deref(),
    ) {
        if implicit_match(id, exe) {
            return Some(MatchKind::Exe);
        }
    }
    if pin.app_id.is_some() && w.app_id.is_none() && pin.exe_path.is_none() {
        // A packaged/AUMID pin vs. a classic window: only the AUMID could
        // have proved it; names are too weak here ("Terminal" vs. a
        // window titled "Terminal").
        return None;
    }
    let name = pin.name.trim();
    let by_stem = w
        .exe_path
        .as_deref()
        .is_some_and(|p| eq_ci(name, file_stem(p)));
    let by_title = eq_ci(name, w.title.trim());
    (by_stem || by_title).then_some(MatchKind::Name)
}

/// An installed app (`shell:AppsFolder` entry) that a window may belong to.
#[derive(Debug, Clone, Copy)]
pub struct AppIdentity<'a> {
    pub target: &'a LaunchTarget,
    pub app_id: Option<&'a str>,
    pub exe_path: Option<&'a str>,
}

/// What "Pin to taskbar" on a window should pin, so that the new pin shows
/// up and takes over the window's button (see [`match_pin`]):
///
/// 1. the installed app with the window's AUMID;
/// 2. an installed app with the window's executable, unless both have an
///    AUMID (a browser profile or web app window runs the browser's
///    executable, but a pin of the browser never matches it);
/// 3. the executable itself. An AUMID that no installed app has is only a
///    label the program gave its window: nothing can be started from it.
///
/// `None` if the app cannot be pinned (a packaged app that Windows does not
/// list; its executable cannot be started directly).
pub fn pin_target(
    app_id: Option<&str>,
    exe: Option<&str>,
    apps: &[AppIdentity],
) -> Option<LaunchTarget> {
    let app_id = app_id.filter(|a| !a.is_empty());
    let exe = exe.filter(|e| !e.is_empty());
    let by_id = app_id.and_then(|id| {
        apps.iter()
            .find(|a| a.app_id.is_some_and(|other| eq_ci(other, id)))
    });
    let by_exe = || {
        apps.iter().find(|a| {
            !(a.app_id.is_some() && app_id.is_some())
                && matches!((a.exe_path, exe), (Some(x), Some(y)) if same_path(x, y))
        })
    };
    if let Some(app) = by_id.or_else(by_exe) {
        return Some(app.target.clone());
    }
    if app_id.is_some_and(is_aumid) {
        return None;
    }
    exe.map(|e| LaunchTarget::Path(e.into()))
}

/// One taskbar button.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppButton {
    /// Stable identity (hover/drag tracking across rebuilds).
    pub id: String,
    /// The app this button belongs to: `pin:<key>` or a window's
    /// [`WindowIdent::group_key`]. Buttons of one app are always together.
    pub group: String,
    /// Index into the pins slice.
    pub pin: Option<usize>,
    /// App name (pin name, catalog name, or the first window's title).
    pub name: String,
    /// Windows in taskbar order (empty: pinned, not running).
    pub windows: Vec<u64>,
    pub active: bool,
    pub flashing: bool,
}

impl AppButton {
    pub fn is_running(&self) -> bool {
        !self.windows.is_empty()
    }
}

/// Best pin for a group of windows: strongest match, then lowest index.
fn best_pin(pins: &[PinnedApp], group: &[&WindowIdent]) -> Option<usize> {
    let mut best: Option<(MatchKind, usize)> = None;
    for (i, p) in pins.iter().enumerate() {
        let m = group.iter().filter_map(|w| match_pin(p, w)).max();
        if let Some(m) = m {
            if best.is_none_or(|(bm, _)| m > bm) {
                best = Some((m, i));
            }
        }
    }
    best.map(|(_, i)| i)
}

/// [`AppButton::group`] of a pinned app.
pub fn pin_group(key: &str) -> String {
    format!("pin:{key}")
}

/// Build the button list, pinned apps first. `windows` is in taskbar order (first appearance).
pub fn build_buttons(
    pins: &[PinnedApp],
    windows: &[WindowIdent],
    active: Option<u64>,
    combine: Combine,
) -> Vec<AppButton> {
    // Group windows by key, keeping first-appearance order.
    let mut groups: Vec<(String, Vec<&WindowIdent>)> = Vec::new();
    for w in windows {
        let k = w.group_key();
        match groups.iter_mut().find(|(gk, _)| *gk == k) {
            Some((_, v)) => v.push(w),
            None => groups.push((k, vec![w])),
        }
    }
    let assigned: Vec<Option<usize>> = groups.iter().map(|(_, g)| best_pin(pins, g)).collect();

    let make = |id: String, group: &str, pin: Option<usize>, name: String, ws: &[&WindowIdent]| {
        AppButton {
            id,
            group: group.to_string(),
            pin,
            name,
            windows: ws.iter().map(|w| w.hwnd).collect(),
            active: ws.iter().any(|w| Some(w.hwnd) == active),
            flashing: ws.iter().any(|w| w.flashing && Some(w.hwnd) != active),
        }
    };
    let window_name = |w: &WindowIdent| w.app_name.clone().unwrap_or_else(|| w.title.clone());

    let mut out = Vec::new();
    for (pi, pin) in pins.iter().enumerate() {
        let group = pin_group(&pin.key);
        let ws: Vec<&WindowIdent> = groups
            .iter()
            .zip(assigned.iter())
            .filter(|(_, a)| **a == Some(pi))
            .flat_map(|((_, g), _)| g.iter().copied())
            .collect();
        match combine {
            Combine::Always => {
                out.push(make(group.clone(), &group, Some(pi), pin.name.clone(), &ws))
            }
            Combine::Never if ws.is_empty() => {
                out.push(make(group.clone(), &group, Some(pi), pin.name.clone(), &[]))
            }
            Combine::Never => {
                for w in ws {
                    out.push(make(
                        format!("win:{}", w.hwnd),
                        &group,
                        Some(pi),
                        pin.name.clone(),
                        &[w],
                    ));
                }
            }
        }
    }
    for ((key, g), a) in groups.iter().zip(assigned.iter()) {
        if a.is_some() {
            continue;
        }
        match combine {
            Combine::Always => out.push(make(key.clone(), key, None, window_name(g[0]), g)),
            Combine::Never => {
                for w in g {
                    out.push(make(
                        format!("win:{}", w.hwnd),
                        key,
                        None,
                        window_name(w),
                        &[w],
                    ));
                }
            }
        }
    }
    out
}

/// Whether a button shows a label when labels are enabled: apps with open
/// windows do, pinned apps that are not running are only an icon (like
/// Windows).
pub fn has_label(b: &AppButton, labels: bool) -> bool {
    labels && b.is_running()
}

/// Label shown next to the icon when labels are enabled: the window title
/// for single-window buttons, the app name otherwise.
pub fn button_label(b: &AppButton, title_of: impl Fn(u64) -> Option<String>) -> String {
    match b.windows.as_slice() {
        [one] => title_of(*one).unwrap_or_else(|| b.name.clone()),
        _ => b.name.clone(),
    }
}

/// What a left click on a button does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupClick {
    /// Not running: start the app.
    Launch,
    /// One window: activate it.
    Activate(u64),
    /// One window that is already active: minimize it.
    Minimize(u64),
    /// Several windows: show the window picker.
    Picker,
}

pub fn click(b: &AppButton, active: Option<u64>, is_minimized: impl Fn(u64) -> bool) -> GroupClick {
    match b.windows.as_slice() {
        [] => GroupClick::Launch,
        [w] if active == Some(*w) && !is_minimized(*w) => GroupClick::Minimize(*w),
        [w] => GroupClick::Activate(*w),
        _ => GroupClick::Picker,
    }
}

// ---------------------------------------------------------------------------
// Button order, drag & drop
// ---------------------------------------------------------------------------

/// The apps of `buttons` (in [`build_buttons`] order) in the order the user
/// dragged them into. Apps that `order` does not know: a pin goes behind the
/// pin before it, a running app to the end.
pub fn group_order(buttons: &[AppButton], order: &[String]) -> Vec<String> {
    let mut out: Vec<String> = order
        .iter()
        .filter(|g| buttons.iter().any(|b| b.group == **g))
        .cloned()
        .collect();
    let mut last_pin: Option<&str> = None;
    for b in buttons {
        if !out.contains(&b.group) {
            let at = match (b.pin, last_pin) {
                (None, _) => out.len(),
                (Some(_), None) => 0,
                (Some(_), Some(p)) => out.iter().position(|g| g == p).map_or(0, |i| i + 1),
            };
            out.insert(at, b.group.clone());
        }
        if b.pin.is_some() {
            last_pin = Some(&b.group);
        }
    }
    out
}

/// Sort `buttons` into the order the user dragged the apps into.
pub fn arrange(buttons: &mut [AppButton], order: &[String]) {
    let order = group_order(buttons, order);
    buttons.sort_by_key(|b| order.iter().position(|g| *g == b.group));
}

/// Insertion slot (0..=n) for a drop at `x` among buttons with the given
/// horizontal centres.
pub fn drop_slot(centers: &[f32], x: f32) -> usize {
    centers.iter().take_while(|&&c| x > c).count()
}

/// What dropping a button does. The moved item ends up right before
/// `target`, or right behind it if `after`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DropMove {
    /// Another place among the windows of the same app.
    Window { hwnd: u64, target: u64, after: bool },
    /// The app, with all its buttons, moves next to another app.
    App {
        group: String,
        target: String,
        after: bool,
    },
}

/// Resolve a drop of `buttons[from]` at insertion `slot` (computed with the
/// button still in place): the slot where it really goes (an app never
/// lands between two windows of another app) and the move, if any.
pub fn drop_move(buttons: &[AppButton], from: usize, slot: usize) -> (usize, Option<DropMove>) {
    let slot = slot.min(buttons.len());
    let Some(dragged) = buttons.get(from) else {
        return (slot, None);
    };
    // The buttons (start..end) of the app that has button `i`.
    let run = |i: usize| {
        let same = |b: &&AppButton| b.group == buttons[i].group;
        let before = buttons[..i].iter().rev().take_while(same).count();
        let behind = buttons[i..].iter().take_while(same).count();
        (i - before, i + behind)
    };
    let (start, end) = run(from);
    if (start..=end).contains(&slot) {
        if slot == from || slot == from + 1 {
            return (slot, None);
        }
        let after = slot == end;
        let target = &buttons[if after { slot - 1 } else { slot }];
        let mv = match (dragged.windows.first(), target.windows.first()) {
            (Some(&hwnd), Some(&target)) => Some(DropMove::Window {
                hwnd,
                target,
                after,
            }),
            _ => None,
        };
        return (slot, mv);
    }
    let slot = match buttons.get(slot) {
        None => slot,
        Some(_) => match run(slot) {
            (s, _) if s == slot => slot,
            (s, _) if slot < from => s,
            (_, e) => e,
        },
    };
    let after = slot == buttons.len();
    let target = &buttons[if after { slot - 1 } else { slot }];
    let mv = DropMove::App {
        group: dragged.group.clone(),
        target: target.group.clone(),
        after,
    };
    (slot, Some(mv))
}

/// Move `item` right before `target` (behind it if `after`). Returns true
/// if the order changed.
pub fn move_next_to<T: PartialEq + Clone>(
    list: &mut Vec<T>,
    item: &T,
    target: &T,
    after: bool,
) -> bool {
    if item == target || !list.contains(target) {
        return false;
    }
    let Some(from) = list.iter().position(|x| x == item) else {
        return false;
    };
    let moved = list.remove(from);
    let to = list.iter().position(|x| x == target).unwrap_or(from) + usize::from(after);
    list.insert(to, moved);
    to != from
}

/// The order of the apps after moving app `group` next to app `target` (see
/// [`DropMove::App`]), or `None` if nothing changes. `buttons` is what the
/// taskbar shows now, already [`arrange`]d.
pub fn move_app(
    buttons: &[AppButton],
    group: &String,
    target: &String,
    after: bool,
) -> Option<Vec<String>> {
    let mut order: Vec<String> = buttons.iter().map(|b| b.group.clone()).collect();
    order.dedup();
    move_next_to(&mut order, group, target, after).then_some(order)
}

/// Give the pins on the bar the order `visible`. Keys that are not visible
/// (uninstalled apps) keep their positions. Returns true if the order
/// changed.
pub fn reorder_pins(keys: &mut [String], visible: &[String]) -> bool {
    let known: Vec<String> = visible
        .iter()
        .filter(|v| keys.contains(v))
        .cloned()
        .collect();
    let mut next = known.into_iter();
    let mut changed = false;
    for k in keys.iter_mut() {
        if visible.contains(k) {
            if let Some(n) = next.next() {
                changed |= *k != n;
                *k = n;
            }
        }
    }
    changed
}

// ---------------------------------------------------------------------------
// Show desktop
// ---------------------------------------------------------------------------

/// Toggle state of the "Show desktop" corner button.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ShowDesktop {
    minimized: Option<Vec<u64>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShowDesktopAction {
    /// Minimize these windows (top-most first).
    Minimize(Vec<u64>),
    /// Restore these windows (bottom-most first, so the original top window
    /// ends on top).
    Restore(Vec<u64>),
}

impl ShowDesktop {
    pub fn is_showing(&self) -> bool {
        self.minimized.is_some()
    }

    /// `visible` = taskbar windows that are not minimized, in Z order (top
    /// first).
    pub fn toggle(&mut self, visible: &[u64]) -> ShowDesktopAction {
        match self.minimized.take() {
            Some(mut list) if !list.is_empty() => {
                list.reverse();
                ShowDesktopAction::Restore(list)
            }
            _ => {
                let list = visible.to_vec();
                self.minimized = Some(list.clone());
                ShowDesktopAction::Minimize(list)
            }
        }
    }

    /// The user brought a window back (activated a taskbar window after the
    /// minimize sequence settled): forget the toggle, as Windows does.
    pub fn reset(&mut self) {
        self.minimized = None;
    }

    pub fn forget(&mut self, hwnd: u64) {
        if let Some(l) = self.minimized.as_mut() {
            l.retain(|&h| h != hwnd);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win(h: u64, aumid: Option<&str>, exe: Option<&str>) -> WindowIdent {
        WindowIdent {
            hwnd: h,
            title: format!("w{h}"),
            app_id: aumid.map(Into::into),
            exe_path: exe.map(Into::into),
            ..Default::default()
        }
    }

    fn pin(name: &str, app_id: Option<&str>, exe: Option<&str>) -> PinnedApp {
        PinnedApp {
            key: format!("k:{name}"),
            name: name.into(),
            target: LaunchTarget::AppsFolder(name.into()),
            app_id: app_id.map(Into::into),
            exe_path: exe.map(Into::into),
        }
    }

    #[test]
    fn group_keys() {
        assert_eq!(
            win(1, Some("MSEdge"), Some("x")).group_key(),
            "aumid:msedge"
        );
        assert_eq!(
            win(1, None, Some(r"C:\A\B.exe")).group_key(),
            r"exe:c:\a\b.exe"
        );
        assert_eq!(win(7, Some(""), None).group_key(), "hwnd:7");
    }

    #[test]
    fn matching_priorities() {
        let edge = pin("Microsoft Edge", Some("MSEdge"), None);
        assert_eq!(
            match_pin(&edge, &win(1, Some("msedge"), None)),
            Some(MatchKind::AppId)
        );
        // An Edge web app: different AUMID, same exe -> not Edge.
        let edge_exe = pin(
            "Microsoft Edge",
            Some("MSEdge"),
            Some(r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"),
        );
        assert_eq!(
            match_pin(
                &edge_exe,
                &win(
                    2,
                    Some("MSEdge._crx_abc"),
                    Some(r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe")
                )
            ),
            None
        );
        let ff = pin(
            "Firefox",
            None,
            Some(r"C:\Program Files\Mozilla Firefox\firefox.exe"),
        );
        assert_eq!(
            match_pin(
                &ff,
                &win(
                    3,
                    None,
                    Some(r"c:\program files\mozilla firefox\FIREFOX.EXE")
                )
            ),
            Some(MatchKind::Exe)
        );
        // Name fallback: pin with unknown exe vs. exe stem.
        let np = pin("Notepad++", None, None);
        assert_eq!(
            match_pin(&np, &win(4, None, Some(r"C:\NPP\notepad++.exe"))),
            Some(MatchKind::Name)
        );
        assert_eq!(match_pin(&np, &win(5, None, Some(r"C:\x\other.exe"))), None);
        // AUMID-only pin never name-matches a classic window.
        let term = pin(
            "w6",
            Some("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App"),
            None,
        );
        assert_eq!(match_pin(&term, &win(6, None, Some(r"C:\x\w6.exe"))), None);
    }

    #[test]
    fn file_explorer_windows_join_the_explorer_pin() {
        let explorer = pin(
            "Explorador de archivos",
            Some("Microsoft.Windows.Explorer"),
            None,
        );
        let w = win(20, None, Some(r"C:\WINDOWS\explorer.exe"));
        assert_eq!(match_pin(&explorer, &w), Some(MatchKind::Exe));
        let b = build_buttons(
            std::slice::from_ref(&explorer),
            &[w],
            Some(20),
            Combine::Always,
        );
        assert_eq!(b.len(), 1);
        assert_eq!(b[0].windows, vec![20]);
        // Another explorer.exe (not the system one) or another app: no.
        assert_eq!(
            match_pin(&explorer, &win(21, None, Some(r"D:\tools\explorer.exe"))),
            None
        );
        assert_eq!(
            match_pin(&explorer, &win(22, None, Some(r"C:\x\a.exe"))),
            None
        );
    }

    #[test]
    fn a_new_pin_takes_over_the_window() {
        let chrome_exe = r"C:\Program Files\Google\Chrome\Application\chrome.exe";
        let edge = LaunchTarget::AppsFolder("MSEdge".into());
        let chrome = LaunchTarget::AppsFolder("Chrome".into());
        let tool = LaunchTarget::AppsFolder(r"{6D809377}\Tool\tool.exe".into());
        let app = |target, app_id, exe_path| AppIdentity {
            target,
            app_id,
            exe_path,
        };
        let apps = [
            app(&edge, Some("MSEdge"), None),
            app(&chrome, Some("Chrome"), Some(chrome_exe)),
            app(&tool, None, Some(r"C:\Program Files\Tool\tool.exe")),
        ];
        let cases = [
            // Installed apps, by AUMID and by executable.
            (win(1, Some("msedge"), None), edge.clone()),
            (win(2, None, Some(chrome_exe)), chrome.clone()),
            (
                win(
                    3,
                    Some("Tool.Window"),
                    Some(r"c:\program files\tool\TOOL.exe"),
                ),
                tool.clone(),
            ),
            // A Chrome profile window is not the "Chrome" app.
            (
                win(4, Some("Chrome.UserData.Profile1"), Some(chrome_exe)),
                LaunchTarget::Path(chrome_exe.into()),
            ),
            // A program that is not installed, with an AUMID of its own.
            (
                win(5, Some("com.example.portable"), Some(r"D:\p\p.exe")),
                LaunchTarget::Path(r"D:\p\p.exe".into()),
            ),
        ];
        for (w, expected) in cases {
            let target = pin_target(w.app_id.as_deref(), w.exe_path.as_deref(), &apps);
            assert_eq!(target.as_ref(), Some(&expected), "{w:?}");
            // The identity the taskbar gives that pin matches the window.
            let known = apps.iter().find(|a| *a.target == expected);
            let exe = match &expected {
                LaunchTarget::Path(p) => p.to_str(),
                LaunchTarget::AppsFolder(_) => known.and_then(|a| a.exe_path),
            };
            let p = pin("pinned", known.and_then(|a| a.app_id), exe);
            assert!(match_pin(&p, &w).is_some(), "{w:?}");
        }
        // A packaged app Windows does not list cannot be started by path.
        let hidden = "Contoso.App_8wekyb3d8bbwe!App";
        assert_eq!(pin_target(Some(hidden), Some(r"C:\x\a.exe"), &apps), None);
        assert_eq!(pin_target(None, None, &apps), None);
    }

    #[test]
    fn pinned_first_and_merged() {
        let pins = vec![
            pin("Explorer", Some("Microsoft.Windows.Explorer"), None),
            pin("Edge", Some("MSEdge"), None),
        ];
        let ws = vec![
            win(10, None, Some(r"C:\Tools\a.exe")),
            win(11, Some("MSEdge"), None),
            win(12, None, Some(r"C:\Tools\A.EXE")),
            win(13, Some("MSEdge"), None),
        ];
        let b = build_buttons(&pins, &ws, Some(13), Combine::Always);
        assert_eq!(b.len(), 3);
        assert_eq!(b[0].name, "Explorer");
        assert!(b[0].windows.is_empty() && !b[0].active);
        assert_eq!(b[1].windows, vec![11, 13]);
        assert!(b[1].active);
        assert_eq!(b[2].windows, vec![10, 12]);
        assert_eq!(b[2].pin, None);
        assert_eq!(b[2].name, "w10");
    }

    #[test]
    fn never_combine_gives_one_button_per_window() {
        let pins = vec![
            pin("Edge", Some("MSEdge"), None),
            pin("Gone", Some("Gone"), None),
        ];
        let ws = vec![
            win(11, Some("MSEdge"), None),
            win(12, None, None),
            win(13, Some("MSEdge"), None),
        ];
        let b = build_buttons(&pins, &ws, None, Combine::Never);
        let ids: Vec<_> = b.iter().map(|b| (b.pin, b.windows.clone())).collect();
        assert_eq!(
            ids,
            vec![
                (Some(0), vec![11]),
                (Some(0), vec![13]),
                (Some(1), vec![]),
                (None, vec![12]),
            ]
        );
    }

    #[test]
    fn strongest_pin_wins() {
        // Window matches pin 0 by name and pin 1 by AUMID: pin 1 gets it.
        let pins = vec![pin("w1", None, None), pin("App", Some("X.App"), None)];
        let ws = vec![win(1, Some("X.App"), None)];
        let b = build_buttons(&pins, &ws, None, Combine::Always);
        assert!(b[0].windows.is_empty());
        assert_eq!(b[1].windows, vec![1]);
    }

    #[test]
    fn flashing_and_click() {
        let mut w = win(1, None, Some("a"));
        w.flashing = true;
        let ws = vec![w, win(2, None, Some("a")), win(3, None, Some("b"))];
        let b = build_buttons(&[], &ws, Some(3), Combine::Always);
        assert!(b[0].flashing && !b[0].active);
        assert!(b[1].active);
        assert_eq!(click(&b[0], Some(3), |_| false), GroupClick::Picker);
        assert_eq!(click(&b[1], Some(3), |_| false), GroupClick::Minimize(3));
        assert_eq!(click(&b[1], Some(3), |_| true), GroupClick::Activate(3));
        assert_eq!(click(&b[1], None, |_| false), GroupClick::Activate(3));
        let pinned = build_buttons(&[pin("P", Some("P"), None)], &[], None, Combine::Always);
        assert_eq!(click(&pinned[0], None, |_| false), GroupClick::Launch);
    }

    #[test]
    fn labels() {
        let b = build_buttons(&[], &[win(1, None, Some("a"))], None, Combine::Always);
        assert_eq!(button_label(&b[0], |h| Some(format!("T{h}"))), "T1");
        let b = build_buttons(
            &[],
            &[win(1, None, Some("a")), win(2, None, Some("a"))],
            None,
            Combine::Always,
        );
        assert_eq!(button_label(&b[0], |_| None), "w1");
    }

    fn groups_of(b: &[AppButton]) -> Vec<&str> {
        b.iter().map(|b| b.group.as_str()).collect()
    }

    #[test]
    fn only_running_apps_get_a_label() {
        let pins = [
            pin("Open", Some("Open"), None),
            pin("Closed", Some("Closed"), None),
        ];
        let ws = [win(1, Some("Open"), None), win(2, None, Some("a"))];
        for combine in [Combine::Always, Combine::Never] {
            let b = build_buttons(&pins, &ws, None, combine);
            let on: Vec<bool> = b.iter().map(|b| has_label(b, true)).collect();
            assert_eq!(on, [true, false, true]);
            assert!(!b.iter().any(|b| has_label(b, false)));
        }
    }

    #[test]
    fn arrange_keeps_the_users_order() {
        let pins = [
            pin("P", Some("P"), None),
            pin("Q", Some("Q"), None),
            pin("R", Some("R"), None),
        ];
        let ws = [
            win(1, None, Some("a")),
            win(2, None, Some("b")),
            win(3, Some("Q"), None),
        ];
        let mut b = build_buttons(&pins, &ws, None, Combine::Always);
        let default = b.clone();
        arrange(&mut b, &[]);
        assert_eq!(b, default);
        // A running app between pins; "b" and the pin "R" are new.
        let order = ["pin:k:Q", "exe:a", "exe:closed", "pin:k:P"].map(String::from);
        arrange(&mut b, &order);
        assert_eq!(
            groups_of(&b),
            ["pin:k:Q", "pin:k:R", "exe:a", "pin:k:P", "exe:b"]
        );
        // One button per window: the windows of an app stay together.
        let ws = [
            win(1, None, Some("a")),
            win(2, None, Some("b")),
            win(3, None, Some("a")),
        ];
        let mut b = build_buttons(&[], &ws, None, Combine::Never);
        arrange(&mut b, &["exe:b".to_string()]);
        let hwnds: Vec<u64> = b.iter().map(|b| b.windows[0]).collect();
        assert_eq!(hwnds, [2, 1, 3]);
    }

    #[test]
    fn slots() {
        let centers = [10.0, 30.0, 50.0];
        assert_eq!(drop_slot(&centers, 0.0), 0);
        assert_eq!(drop_slot(&centers, 35.0), 2);
        assert_eq!(drop_slot(&centers, 99.0), 3);
    }

    #[test]
    fn dragging_a_running_app() {
        let pins = [pin("P", Some("P"), None)];
        let ws = [win(1, None, Some("a")), win(2, None, Some("b"))];
        let b = build_buttons(&pins, &ws, None, Combine::Always);
        let app = |group: &str, target: &str, after| {
            Some(DropMove::App {
                group: group.into(),
                target: target.into(),
                after,
            })
        };
        assert_eq!(drop_move(&b, 1, 1), (1, None));
        assert_eq!(drop_move(&b, 1, 2), (2, None));
        assert_eq!(drop_move(&b, 1, 3), (3, app("exe:a", "exe:b", true)));
        // Unpinned apps can go before a pin, and pins behind running apps.
        assert_eq!(drop_move(&b, 2, 0), (0, app("exe:b", "pin:k:P", false)));
        assert_eq!(drop_move(&b, 0, 2), (2, app("pin:k:P", "exe:b", false)));
        assert_eq!(drop_move(&b, 9, 0), (0, None));
    }

    #[test]
    fn dragging_one_button_per_window() {
        // a: windows 1 and 2, b: window 3, c: windows 4 and 5.
        let ws: Vec<WindowIdent> = [(1, "a"), (2, "a"), (3, "b"), (4, "c"), (5, "c")]
            .into_iter()
            .map(|(h, exe)| win(h, None, Some(exe)))
            .collect();
        let b = build_buttons(&[], &ws, None, Combine::Never);
        // Inside its own app: only the window moves.
        assert_eq!(
            drop_move(&b, 0, 2),
            (
                2,
                Some(DropMove::Window {
                    hwnd: 1,
                    target: 2,
                    after: true
                })
            )
        );
        assert_eq!(
            drop_move(&b, 4, 3),
            (
                3,
                Some(DropMove::Window {
                    hwnd: 5,
                    target: 4,
                    after: false
                })
            )
        );
        // Elsewhere: the whole app, never between windows of another app.
        let app = |group: &str, target: &str, after| {
            Some(DropMove::App {
                group: group.into(),
                target: target.into(),
                after,
            })
        };
        assert_eq!(drop_move(&b, 2, 1), (0, app("exe:b", "exe:a", false)));
        assert_eq!(drop_move(&b, 2, 4), (5, app("exe:b", "exe:c", true)));
        assert_eq!(drop_move(&b, 0, 3), (3, app("exe:a", "exe:c", false)));
    }

    #[test]
    fn repeated_drags_add_up() {
        let pins = [pin("P", Some("P"), None), pin("Q", Some("Q"), None)];
        let ws = [win(1, None, Some("a")), win(2, None, Some("b"))];
        let mut order = Vec::new();
        for (from, slot, expected) in [
            (2, 0, ["exe:a", "pin:k:P", "pin:k:Q", "exe:b"]),
            (3, 2, ["exe:a", "pin:k:P", "exe:b", "pin:k:Q"]),
            (0, 4, ["pin:k:P", "exe:b", "pin:k:Q", "exe:a"]),
        ] {
            let mut b = build_buttons(&pins, &ws, None, Combine::Always);
            arrange(&mut b, &order);
            let Some(DropMove::App {
                group,
                target,
                after,
            }) = drop_move(&b, from, slot).1
            else {
                panic!("nothing moves");
            };
            order = move_app(&b, &group, &target, after).expect("moved");
            arrange(&mut b, &order);
            assert_eq!(groups_of(&b), expected);
        }
    }

    #[test]
    fn moving_next_to() {
        let mut k = vec!["a", "b", "c"];
        assert!(!move_next_to(&mut k, &"a", &"b", false));
        assert!(!move_next_to(&mut k, &"a", &"a", true));
        assert!(!move_next_to(&mut k, &"a", &"gone", true));
        assert!(!move_next_to(&mut k, &"gone", &"a", true));
        assert_eq!(k, ["a", "b", "c"]);
        assert!(move_next_to(&mut k, &"a", &"c", true));
        assert_eq!(k, ["b", "c", "a"]);
        assert!(move_next_to(&mut k, &"a", &"b", false));
        assert_eq!(k, ["a", "b", "c"]);
    }

    #[test]
    fn reorder_keeps_hidden_pins_in_place() {
        let strings = |k: &[&str]| k.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let mut keys = strings(&["a", "gone", "b", "c"]);
        // "x" was unpinned by another process in the meantime.
        assert!(reorder_pins(&mut keys, &strings(&["c", "x", "a", "b"])));
        assert_eq!(keys, ["c", "gone", "a", "b"]);
        assert!(!reorder_pins(&mut keys, &strings(&["c", "a", "b"])));
    }

    #[test]
    fn show_desktop_toggles() {
        let mut s = ShowDesktop::default();
        assert_eq!(
            s.toggle(&[1, 2, 3]),
            ShowDesktopAction::Minimize(vec![1, 2, 3])
        );
        assert!(s.is_showing());
        s.forget(2);
        assert_eq!(s.toggle(&[]), ShowDesktopAction::Restore(vec![3, 1]));
        assert!(!s.is_showing());
        s.toggle(&[1]);
        s.reset();
        assert_eq!(s.toggle(&[4]), ShowDesktopAction::Minimize(vec![4]));
        // Nothing left to restore: minimize again.
        let mut s = ShowDesktop::default();
        s.toggle(&[1]);
        s.forget(1);
        assert_eq!(s.toggle(&[5]), ShowDesktopAction::Minimize(vec![5]));
    }
}
