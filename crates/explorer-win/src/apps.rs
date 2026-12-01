// SPDX-License-Identifier: GPL-3.0-or-later
//! App discovery and launching.
//!
//! - Start Menu folders come from the documented known-folder API.
//! - `shell:AppsFolder` is enumerated with `IShellItem` / `IEnumShellItems`
//!   (documented Shell API). It lists both classic and packaged apps; the
//!   parent-relative parsing name is the AUMID for packaged apps.
//! - Packaged apps are started with `IApplicationActivationManager`;
//!   everything else with `ShellExecuteW`. Packaged Win32 apps start without
//!   explorer.exe, but UWP apps such as Settings need hosts that explorer.exe
//!   starts (ShellExperienceHost, StartMenuExperienceHost). Without them
//!   `ActivateApplication` never returns, so it runs with a time limit and
//!   is cancelled when that passes (see [`activate_packaged`]).

use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use explorer_core::catalog::{apps_folder_entry, is_aumid, AppEntry, LaunchTarget};
use windows::core::{GUID, PWSTR};
use windows::Win32::System::Com::{
    CoCancelCall, CoCreateInstance, CoEnableCallCancellation, CoTaskMemFree, CLSCTX_LOCAL_SERVER,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Shell::{
    ApplicationActivationManager, BHID_EnumItems, FOLDERID_CommonPrograms, FOLDERID_Programs,
    IApplicationActivationManager, IEnumShellItems, IShellItem, SHCreateItemFromParsingName,
    SHGetKnownFolderPath, ShellExecuteW, AO_NONE, KF_FLAG_DEFAULT, SIGDN_NORMALDISPLAY,
    SIGDN_PARENTRELATIVEPARSING,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use crate::util::{ComApartment, WideString};

/// Take ownership of a CoTaskMem-allocated string.
fn take_pwstr(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: p is a valid NUL-terminated string allocated with
    // CoTaskMemAlloc by the callee; freed exactly once here.
    unsafe {
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as *const core::ffi::c_void));
        s
    }
}

fn known_folder(id: &GUID) -> Option<PathBuf> {
    // SAFETY: valid GUID pointer; result freed by take_pwstr.
    let p = unsafe { SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None) }.ok()?;
    let s = take_pwstr(p);
    (!s.is_empty()).then(|| PathBuf::from(s))
}

/// Per-user and all-users Start Menu "Programs" folders.
pub fn start_menu_folders() -> Vec<PathBuf> {
    [&FOLDERID_Programs, &FOLDERID_CommonPrograms]
        .into_iter()
        .filter_map(known_folder)
        .collect()
}

/// Enumerate `shell:AppsFolder`. Requires COM on the calling thread.
pub fn apps_folder() -> Result<Vec<AppEntry>> {
    let root = WideString::new("shell:AppsFolder");
    // SAFETY: standard Shell COM calls with valid arguments.
    unsafe {
        let folder: IShellItem =
            SHCreateItemFromParsingName(root.pcwstr(), None).context("open shell:AppsFolder")?;
        let items: IEnumShellItems = folder
            .BindToHandler(None, &BHID_EnumItems)
            .context("enumerate shell:AppsFolder")?;
        let mut out = Vec::new();
        loop {
            let mut batch: [Option<IShellItem>; 1] = [None];
            let mut fetched = 0u32;
            if items.Next(&mut batch, Some(&mut fetched)).is_err() || fetched == 0 {
                break;
            }
            let Some(item) = batch[0].take() else { break };
            let name = item
                .GetDisplayName(SIGDN_NORMALDISPLAY)
                .map(take_pwstr)
                .unwrap_or_default();
            let id = item
                .GetDisplayName(SIGDN_PARENTRELATIVEPARSING)
                .map(take_pwstr)
                .unwrap_or_default();
            if let Some(e) = apps_folder_entry(&name, &id) {
                out.push(e);
            }
        }
        Ok(out)
    }
}

/// How long `ActivateApplication` may take. A healthy activation returns
/// as soon as the app's process exists (well under a second, a few seconds
/// for a cold start on a slow disk); a hung one never returns.
const ACTIVATE_TIMEOUT: Duration = Duration::from_secs(15);
/// After cancelling, how long to wait for the activation thread to end.
const CANCEL_GRACE: Duration = Duration::from_secs(3);

/// Why a packaged app did not start.
#[derive(Debug)]
enum ActivateError {
    /// No answer within [`ACTIVATE_TIMEOUT`]. Falling back to
    /// `ShellExecute` is pointless: it goes through the same activation.
    TimedOut,
    Failed(anyhow::Error),
}

/// Launch an entry. Requires COM on the calling thread. `elevated` uses
/// the "runas" verb (UAC prompt) and is ignored for packaged apps.
pub fn launch(target: &LaunchTarget, elevated: bool) -> Result<()> {
    match target {
        LaunchTarget::AppsFolder(id) if is_aumid(id) && !elevated => match activate_packaged(id) {
            Ok(pid) => {
                tracing::info!(aumid = %id, pid, "activated packaged app");
                Ok(())
            }
            Err(ActivateError::TimedOut) => Err(anyhow!(
                "{id} did not start within {}s; apps that need Windows Explorer \
                 (Settings, Windows Security) cannot start while explorer.rs \
                 replaces it",
                ACTIVATE_TIMEOUT.as_secs()
            )),
            Err(ActivateError::Failed(e)) => {
                tracing::warn!(aumid = %id, error = %e, "ActivateApplication failed, falling back to ShellExecute");
                shell_execute(&format!("shell:AppsFolder\\{id}"), false)
            }
        },
        LaunchTarget::AppsFolder(id) => shell_execute(&format!("shell:AppsFolder\\{id}"), elevated),
        LaunchTarget::Path(p) => shell_execute(&p.to_string_lossy(), elevated),
    }
}

/// `IApplicationActivationManager::ActivateApplication` with a time limit.
///
/// The call runs on its own thread with COM call cancellation enabled.
/// When it does not answer within [`ACTIVATE_TIMEOUT`], `CoCancelCall`
/// makes the blocked call return `RPC_E_CALL_CANCELED`, so the thread ends
/// instead of staying blocked until sign-out.
fn activate_packaged(aumid: &str) -> std::result::Result<u32, ActivateError> {
    let aumid = aumid.to_owned();
    let (tid_tx, tid_rx) = mpsc::channel::<u32>();
    let (tx, rx) = mpsc::channel::<Result<u32>>();
    let spawned = std::thread::Builder::new()
        .name("activate-app".into())
        .spawn(move || {
            let _com = ComApartment::mta();
            // SAFETY: plain calls on this thread; cancellation is enabled
            // for the calls this thread makes.
            let cancellable = unsafe { CoEnableCallCancellation(None) }.is_ok();
            let _ = tid_tx.send(if cancellable {
                // SAFETY: plain query.
                unsafe { GetCurrentThreadId() }
            } else {
                0
            });
            let id = WideString::new(&aumid);
            // SAFETY: documented COM activation.
            let r = unsafe {
                CoCreateInstance::<_, IApplicationActivationManager>(
                    &ApplicationActivationManager,
                    None,
                    CLSCTX_LOCAL_SERVER,
                )
                .and_then(|mgr| mgr.ActivateApplication(id.pcwstr(), None, AO_NONE))
            };
            let _ = tx.send(r.map_err(anyhow::Error::from));
        });
    if let Err(e) = spawned {
        return Err(ActivateError::Failed(e.into()));
    }
    let tid = tid_rx.recv().unwrap_or(0);
    match rx.recv_timeout(ACTIVATE_TIMEOUT) {
        Ok(r) => r.map_err(ActivateError::Failed),
        Err(mpsc::RecvTimeoutError::Disconnected) => Err(ActivateError::Failed(anyhow!(
            "the activation thread ended without a result"
        ))),
        Err(mpsc::RecvTimeoutError::Timeout) => {
            let cancelled = tid != 0
                // SAFETY: cancels the outstanding COM call of that thread,
                // which enabled cancellation; 0 = do not wait for the server.
                && unsafe { CoCancelCall(tid, 0) }.is_ok();
            let ended = cancelled && rx.recv_timeout(CANCEL_GRACE).is_ok();
            tracing::warn!(
                timeout_s = ACTIVATE_TIMEOUT.as_secs(),
                cancelled,
                ended,
                "ActivateApplication did not return in time"
            );
            Err(ActivateError::TimedOut)
        }
    }
}

/// `ShellExecuteW` with the "open" or "runas" verb.
pub fn shell_execute(file: &str, elevated: bool) -> Result<()> {
    let verb = WideString::new(if elevated { "runas" } else { "open" });
    let f = WideString::new(file);
    // SAFETY: valid strings kept alive for the call.
    let r = unsafe { ShellExecuteW(None, verb.pcwstr(), f.pcwstr(), None, None, SW_SHOWNORMAL) };
    // Values <= 32 are errors per the ShellExecute contract.
    if r.0 as isize <= 32 {
        return Err(anyhow!(
            "ShellExecuteW({file}) failed with code {}",
            r.0 as isize
        ));
    }
    Ok(())
}

/// Show Windows' "Run" dialog and return when it closes. Requires COM
/// (STA) on the calling thread, which must not be a UI thread that has to
/// keep running: the dialog is modal and runs its own message loop.
///
/// `RunFileDlg` is exported by shell32 only by ordinal (61) and is
/// undocumented (ADR 0007); the dialog itself lives in shell32 and works
/// without explorer.exe. Fails when the export is missing.
pub fn run_file_dialog() -> Result<()> {
    use windows::core::{w, PCSTR, PCWSTR};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use windows::Win32::UI::WindowsAndMessaging::HICON;
    type RunFileDlg = unsafe extern "system" fn(HWND, HICON, PCWSTR, PCWSTR, PCWSTR, u32);
    // SAFETY: shell32 stays loaded for the process (it is never freed);
    // a lookup by ordinal passes the ordinal in the low word of the name.
    unsafe {
        let shell32 = LoadLibraryW(w!("shell32.dll")).context("load shell32")?;
        let f = GetProcAddress(shell32, PCSTR(61 as *const u8))
            .ok_or_else(|| anyhow!("shell32 has no RunFileDlg (ordinal 61)"))?;
        let f: RunFileDlg = std::mem::transmute(f);
        // No owner, default icon, directory, title and text; no flags.
        f(
            HWND::default(),
            HICON::default(),
            PCWSTR::null(),
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
    }
    Ok(())
}
