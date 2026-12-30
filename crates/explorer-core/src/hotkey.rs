// SPDX-License-Identifier: GPL-3.0-or-later
//! "Windows key pressed and released alone" detection.
//!
//! Fed by a low-level keyboard hook (`WH_KEYBOARD_LL`) in `explorer-win`. When
//! the Win key is released without any other key in between, we open the
//! launcher. When another Start menu would open as well (explorer.exe's in dev
//! mode, ShellAppRuntime.exe's in shell mode), the hook holds back that Win
//! key-up and sends a "mask" key press (an unassigned virtual key) followed by
//! the key-up: Windows then sees a Win+key chord, not a lone Win tap.
//! Shortcuts such as Win+E or Win+L are untouched: only the key-up of a lone
//! tap is ever held back, and it is always sent again.

pub const VK_LWIN: u32 = 0x5B;
pub const VK_RWIN: u32 = 0x5C;
/// Unassigned virtual-key code used as the mask key (0xE8 per WinUser.h).
pub const VK_MASK: u32 = 0xE8;
/// `dwExtraInfo` tag on the keys we inject (the mask key and a Win key-up
/// sent again), so the hook can tell our own events apart from input
/// injected by others (game-streaming hosts such as Sunshine,
/// remote-control tools, on-screen keyboards), which is real input.
pub const MASK_EXTRA_INFO: usize = 0x4558_5253; // "EXRS"

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyAction {
    /// Let the event through unchanged.
    Pass,
    /// A lone Win tap: open the launcher, and mask the tap if another Start
    /// menu would open too.
    MaskAndTrigger,
}

#[derive(Debug, Default)]
pub struct WinKeyDetector {
    win_down: bool,
    chorded: bool,
}

impl WinKeyDetector {
    pub fn new() -> Self {
        Self::default()
    }

    fn is_win(vk: u32) -> bool {
        vk == VK_LWIN || vk == VK_RWIN
    }

    /// Feed one keyboard event. `own` marks events we injected ourselves (the
    /// mask key): they are ignored so they cannot confuse the state machine.
    /// Input injected by other programs is handled like hardware input: a
    /// streaming host (Sunshine, Moonlight clients) delivers every key that
    /// way, so ignoring it would make the Win key dead in those sessions.
    pub fn on_key(&mut self, vk: u32, down: bool, own: bool) -> KeyAction {
        if own {
            return KeyAction::Pass;
        }
        match (Self::is_win(vk), down) {
            (true, true) => {
                if !self.win_down {
                    self.win_down = true;
                    self.chorded = false;
                }
                // Auto-repeat of the Win key keeps the current state.
                KeyAction::Pass
            }
            (true, false) => {
                let alone = self.win_down && !self.chorded;
                self.win_down = false;
                self.chorded = false;
                if alone {
                    KeyAction::MaskAndTrigger
                } else {
                    KeyAction::Pass
                }
            }
            (false, _) => {
                if self.win_down {
                    self.chorded = true;
                }
                KeyAction::Pass
            }
        }
    }

    /// Whether a Win key is held down (as far as the detector knows).
    pub fn win_down(&self) -> bool {
        self.win_down
    }

    /// A mouse click while Win is held (Win+click) also cancels the tap.
    pub fn on_mouse_button(&mut self) {
        if self.win_down {
            self.chorded = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lone_tap_triggers() {
        let mut d = WinKeyDetector::new();
        assert!(!d.win_down());
        assert_eq!(d.on_key(VK_LWIN, true, false), KeyAction::Pass);
        assert!(d.win_down());
        assert_eq!(d.on_key(VK_LWIN, true, false), KeyAction::Pass); // repeat
        assert_eq!(d.on_key(VK_LWIN, false, false), KeyAction::MaskAndTrigger);
        assert!(!d.win_down());
    }

    #[test]
    fn chord_does_not_trigger() {
        let mut d = WinKeyDetector::new();
        d.on_key(VK_LWIN, true, false);
        d.on_key(0x45, true, false); // E
        d.on_key(0x45, false, false);
        assert_eq!(d.on_key(VK_LWIN, false, false), KeyAction::Pass);
        // Next lone tap works again.
        d.on_key(VK_RWIN, true, false);
        assert_eq!(d.on_key(VK_RWIN, false, false), KeyAction::MaskAndTrigger);
    }

    #[test]
    fn injected_and_mouse() {
        let mut d = WinKeyDetector::new();
        d.on_key(VK_LWIN, true, false);
        d.on_key(VK_MASK, true, true);
        assert_eq!(d.on_key(VK_LWIN, false, false), KeyAction::MaskAndTrigger);
        d.on_key(VK_LWIN, true, false);
        d.on_mouse_button();
        assert_eq!(d.on_key(VK_LWIN, false, false), KeyAction::Pass);
    }

    #[test]
    fn shell_shortcuts_do_not_open_start() {
        // Win+Shift+S.
        let mut d = WinKeyDetector::new();
        d.on_key(VK_LWIN, true, false);
        d.on_key(0xA0, true, false); // left Shift
        d.on_key(0x53, true, false); // S
        d.on_key(0x53, false, false);
        d.on_key(0xA0, false, false);
        assert_eq!(d.on_key(VK_LWIN, false, false), KeyAction::Pass);
        // Win+PrtScn: Print Screen may reach the hook as a key-up only.
        d.on_key(VK_LWIN, true, false);
        d.on_key(0x2C, false, false);
        assert_eq!(d.on_key(VK_LWIN, false, false), KeyAction::Pass);
    }

    #[test]
    fn other_programs_injected_input_counts() {
        // A streaming host injects every key: a lone Win tap must still
        // trigger, and a Win+E chord must still not.
        let mut d = WinKeyDetector::new();
        d.on_key(VK_LWIN, true, false);
        assert_eq!(d.on_key(VK_LWIN, false, false), KeyAction::MaskAndTrigger);
        d.on_key(VK_LWIN, true, false);
        d.on_key(0x45, true, false);
        d.on_key(0x45, false, false);
        assert_eq!(d.on_key(VK_LWIN, false, false), KeyAction::Pass);
        // Our own mask key between Win down and up does not chord it.
        d.on_key(VK_LWIN, true, false);
        d.on_key(VK_MASK, true, true);
        d.on_key(VK_MASK, false, true);
        assert_eq!(d.on_key(VK_LWIN, false, false), KeyAction::MaskAndTrigger);
    }

    #[test]
    fn held_back_key_up_sent_again_is_ignored() {
        // The hook holds back a lone tap's key-up and sends mask + key-up
        // itself, tagged as ours: that key-up must not trigger again.
        let mut d = WinKeyDetector::new();
        d.on_key(VK_LWIN, true, false);
        assert_eq!(d.on_key(VK_LWIN, false, false), KeyAction::MaskAndTrigger);
        assert_eq!(d.on_key(VK_MASK, true, true), KeyAction::Pass);
        assert_eq!(d.on_key(VK_MASK, false, true), KeyAction::Pass);
        assert_eq!(d.on_key(VK_LWIN, false, true), KeyAction::Pass);
        assert!(!d.win_down());
        // The next tap works as before.
        d.on_key(VK_LWIN, true, false);
        assert_eq!(d.on_key(VK_LWIN, false, false), KeyAction::MaskAndTrigger);
    }

    #[test]
    fn stray_keyup_ignored() {
        let mut d = WinKeyDetector::new();
        assert_eq!(d.on_key(VK_LWIN, false, false), KeyAction::Pass);
    }
}
