// SPDX-License-Identifier: GPL-3.0-or-later
//! "End task" in the taskbar's context menu: which processes it may end.

use crate::guardian::{is_explorer_image, is_shell_process};

/// Owns the frame windows of every UWP app; ending it closes them all.
const UWP_FRAME_HOST_EXE: &str = "ApplicationFrameHost.exe";

/// What "End task" does with the process that owns a window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndTarget {
    /// End the owner itself.
    Owner,
    /// The owner only hosts the frame of a UWP app: end the app instead.
    HostedApp,
    /// Never end it: Windows Explorer (Windows does not offer "End task" for
    /// it either) and explorer.rs itself.
    Protected,
}

/// Decide by the owner's image (file name or full path).
pub fn end_target(image: &str) -> EndTarget {
    let name = image.rsplit(['\\', '/']).next().unwrap_or(image);
    if is_explorer_image(image) || is_shell_process(image) {
        EndTarget::Protected
    } else if name.eq_ignore_ascii_case(UWP_FRAME_HOST_EXE) {
        EndTarget::HostedApp
    } else {
        EndTarget::Owner
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shells_are_protected_and_uwp_frames_point_to_the_app() {
        assert_eq!(end_target(r"C:\Windows\notepad.exe"), EndTarget::Owner);
        assert_eq!(end_target(r"C:\Windows\Explorer.EXE"), EndTarget::Protected);
        assert_eq!(
            end_target(r"C:\Program Files\explorer-rs\explorer-rs.exe"),
            EndTarget::Protected
        );
        assert_eq!(
            end_target(r"C:\Windows\System32\applicationframehost.exe"),
            EndTarget::HostedApp
        );
    }
}
