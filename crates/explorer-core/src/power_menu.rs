// SPDX-License-Identifier: GPL-3.0-or-later
//! The Win+X ("power user") menu, which Windows Explorer provides and which
//! the taskbar shows in shell mode (Win+X, or a right-click on Start).
//!
//! Entries open classic tools (Control Panel applets, MMC snap-ins) rather
//! than Settings pages: without explorer.exe the Settings app does not open
//! (see `explorer_win::apps`), and these tools work either way.

use crate::i18n::{tr, Lang};

/// What a [`PowerMenuItem`] does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerMenuAction {
    /// `ShellExecute` this file, with the "runas" verb when `elevated`.
    Open {
        file: &'static str,
        elevated: bool,
    },
    /// Windows' "Run" dialog.
    RunDialog,
    ShowDesktop,
    SignOut,
    ShutDown,
    Restart,
}

/// One menu line; `id` 0 is a separator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PowerMenuItem {
    /// Menu command id: non-zero for commands, below 0x8000 (the taskbar's
    /// "grayed" bit).
    pub id: u32,
    pub label: String,
    pub action: Option<PowerMenuAction>,
}

/// First command id; the taskbar's own context menu commands stay below.
pub const FIRST_ID: u32 = 100;

fn open(file: &'static str, elevated: bool) -> PowerMenuAction {
    PowerMenuAction::Open { file, elevated }
}

/// The menu, in Windows 11's order. `has_terminal`: Windows Terminal
/// (`wt.exe`) is installed; otherwise PowerShell takes its place.
pub fn power_menu(lang: Lang, has_terminal: bool) -> Vec<PowerMenuItem> {
    let l = |en, es| tr(lang, en, es);
    let (shell, shell_label, shell_admin) = if has_terminal {
        (
            "wt.exe",
            "Terminal",
            l("Terminal (Admin)", "Terminal (Administrador)"),
        )
    } else {
        (
            "powershell.exe",
            "Windows PowerShell",
            l(
                "Windows PowerShell (Admin)",
                "Windows PowerShell (Administrador)",
            ),
        )
    };
    let entries: Vec<Option<(&str, PowerMenuAction)>> = vec![
        Some((
            l("Programs and Features", "Programas y características"),
            open("appwiz.cpl", false),
        )),
        Some((
            l("Power Options", "Opciones de energía"),
            open("powercfg.cpl", false),
        )),
        Some((
            l("Event Viewer", "Visor de eventos"),
            open("eventvwr.msc", false),
        )),
        Some((
            l("System Properties", "Propiedades del sistema"),
            open("sysdm.cpl", false),
        )),
        Some((
            l("Device Manager", "Administrador de dispositivos"),
            open("devmgmt.msc", false),
        )),
        Some((
            l("Network Connections", "Conexiones de red"),
            open("ncpa.cpl", false),
        )),
        Some((
            l("Disk Management", "Administración de discos"),
            open("diskmgmt.msc", false),
        )),
        Some((
            l("Computer Management", "Administración de equipos"),
            open("compmgmt.msc", false),
        )),
        Some((shell_label, open(shell, false))),
        Some((shell_admin, open(shell, true))),
        None,
        Some((
            l("Task Manager", "Administrador de tareas"),
            open("taskmgr.exe", false),
        )),
        Some((
            l("File Explorer", "Explorador de archivos"),
            open("explorer.exe", false),
        )),
        Some((l("Run", "Ejecutar"), PowerMenuAction::RunDialog)),
        None,
        Some((l("Sign out", "Cerrar sesión"), PowerMenuAction::SignOut)),
        Some((l("Shut down", "Apagar"), PowerMenuAction::ShutDown)),
        Some((l("Restart", "Reiniciar"), PowerMenuAction::Restart)),
        None,
        Some((l("Desktop", "Escritorio"), PowerMenuAction::ShowDesktop)),
    ];
    let mut id = FIRST_ID;
    entries
        .into_iter()
        .map(|e| match e {
            Some((label, action)) => {
                id += 1;
                PowerMenuItem {
                    id,
                    label: label.to_string(),
                    action: Some(action),
                }
            }
            None => PowerMenuItem {
                id: 0,
                label: String::new(),
                action: None,
            },
        })
        .collect()
}

/// The action of the command `id` chosen from `menu`.
pub fn action_of(menu: &[PowerMenuItem], id: u32) -> Option<PowerMenuAction> {
    if id == 0 {
        return None;
    }
    menu.iter().find(|i| i.id == id).and_then(|i| i.action)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique_and_in_range() {
        for lang in [Lang::En, Lang::Es] {
            for t in [true, false] {
                let m = power_menu(lang, t);
                let ids: Vec<u32> = m.iter().map(|i| i.id).filter(|&i| i != 0).collect();
                let mut sorted = ids.clone();
                sorted.dedup();
                assert_eq!(ids, sorted);
                assert!(ids.iter().all(|&i| i > FIRST_ID && i < 0x8000));
                for i in &m {
                    assert_eq!(i.id == 0, i.action.is_none());
                    assert_eq!(i.id == 0, i.label.is_empty());
                    if i.id != 0 {
                        assert_eq!(action_of(&m, i.id), i.action);
                    }
                }
                assert_eq!(action_of(&m, 0), None);
                assert_eq!(action_of(&m, 9999), None);
            }
        }
    }

    #[test]
    fn terminal_or_powershell() {
        let opens = |m: &[PowerMenuItem]| -> Vec<(&'static str, bool)> {
            m.iter()
                .filter_map(|i| match i.action {
                    Some(PowerMenuAction::Open { file, elevated }) => Some((file, elevated)),
                    _ => None,
                })
                .collect()
        };
        let wt = power_menu(Lang::En, true);
        assert!(opens(&wt).contains(&("wt.exe", false)));
        assert!(opens(&wt).contains(&("wt.exe", true)));
        let ps = power_menu(Lang::Es, false);
        assert!(opens(&ps).contains(&("powershell.exe", true)));
        assert!(!opens(&ps).iter().any(|(f, _)| *f == "wt.exe"));
        assert!(ps
            .iter()
            .any(|i| i.label == "Windows PowerShell (Administrador)"));
    }

    #[test]
    fn nothing_needs_the_settings_app() {
        for i in power_menu(Lang::En, true) {
            if let Some(PowerMenuAction::Open { file, .. }) = i.action {
                assert!(!file.starts_with("ms-settings:"), "{file}");
            }
        }
        assert!(power_menu(Lang::En, true)
            .iter()
            .any(|i| i.action == Some(PowerMenuAction::RunDialog)));
    }
}
