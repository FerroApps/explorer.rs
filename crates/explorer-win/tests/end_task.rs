// SPDX-License-Identifier: GPL-3.0-or-later
//! "End task" against a real window (needs a desktop, as on the CI runner).
#![cfg(windows)]

use std::process::Command;
use std::time::{Duration, Instant};

use explorer_win::end_task::{end_task, target_pids};
use explorer_win::util::hwnd_to_u64;
use explorer_win::winlist::{class_name, process_id, process_path, top_level_windows};

#[test]
fn ends_the_process_behind_a_window() {
    let mut child = Command::new("charmap.exe").spawn().expect("start charmap");
    let deadline = Instant::now() + Duration::from_secs(30);
    let window = loop {
        let found = top_level_windows()
            .into_iter()
            .find(|h| process_id(*h) == child.id());
        if let Some(h) = found {
            break hwnd_to_u64(h);
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("charmap showed no window");
        }
        std::thread::sleep(Duration::from_millis(100));
    };

    // Two entries of the same process count once.
    assert_eq!(target_pids(&[window, window]), [child.id()]);
    assert!(end_task(&[window]));
    while child.try_wait().expect("wait for charmap").is_none() {
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("charmap is still running");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    // Nothing left to end: not a failure.
    assert!(end_task(&[window]));
}

#[test]
fn never_targets_windows_explorer() {
    let explorer: Vec<u64> = top_level_windows()
        .into_iter()
        .filter(|h| {
            class_name(*h) == "Shell_TrayWnd"
                && process_path(process_id(*h))
                    .is_some_and(|p| p.to_lowercase().ends_with(r"\explorer.exe"))
        })
        .map(hwnd_to_u64)
        .collect();
    assert_eq!(target_pids(&explorer), Vec::<u32>::new());
}
