# Shell mode

When explorer.rs is registered as your shell (installer or
`scripts/install-shell.ps1`), Windows starts `explorer-rs.exe --shell` at
sign-in instead of `explorer.exe`. This page describes what explorer.rs then
does in place of Windows Explorer, and what it does not do. For getting back
to Windows Explorer see [RECOVERY.md](RECOVERY.md); the design is in
[ADR 0014](decisions/0014-guardian-and-recovery.md).

## Processes

```
explorer-rs.exe --shell                 guardian: restarts the supervisor,
│                                       emergency keys, crash-loop fallback
└─ explorer-rs.exe --supervise --shell  supervisor: components, config reload,
   ├─ explorer-rs-taskbar.exe           startup apps
   ├─ explorer-rs-launcher.exe
   ├─ explorer-rs-desktop.exe           wallpaper
   └─ explorer-rs-indexd.exe            file search (if enabled)
```

`--config <file>` and `--only <component>` given to the guardian are passed
through to the supervisor and from there to the components (`--config`).

## What shell mode does

### Tells Windows the shell is ready
Once per sign-in the supervisor sets the `msgina: ShellReadyEvent` and
`ShellDesktopSwitchEvent` events when they exist (what explorer.exe does so
the sign-in animation ends promptly). They are undocumented; if missing,
nothing happens.

### Starts the Store app host
Before it starts any component, the supervisor starts
`%SystemRoot%\System32\ShellAppRuntime.exe` when it exists and is not
running yet. Microsoft split it out of explorer.exe in Windows 11; it hosts
the "immersive shell" services that Store (UWP) apps need, so Settings,
Microsoft Store, Calculator and the like open as with Explorer. It must
come first: it makes its own `Progman` window the shell window and exits
at once (exit code 2) when another process, such as our desktop, already
holds it. The supervisor waits up to 5 s for it to take the shell window,
then starts the components; our desktop window is created later and draws
the wallpaper above the host's empty one. If the host dies after running
for a while it is started again (up to 3 times). Older builds do not have
it, and then nothing happens (`ShellAppRuntime.exe not present` in
`supervisor.*.log`). The idea comes from WinRust (MIT/Apache-2.0).

### Runs your startup apps
Once per sign-in, after the taskbar is up (so tray icons appear), with
300 ms between launches, in this order:

1. `HKCU\Software\Microsoft\Windows\CurrentVersion\RunOnce` (each value is
   deleted before it runs; values whose name starts with `!` after it ran);
2. `HKLM\...\Run` and `HKLM\Software\WOW6432Node\...\Run`;
3. `HKCU\...\Run`;
4. the common Startup folder, then your Startup folder (`shell:startup`).

Apps switched off in **Settings > Apps > Startup** or Task Manager are
skipped (`...\Explorer\StartupApproved`). Environment variables are expanded;
unquoted paths with spaces are resolved like Windows does. Apps that require
administrator rights are skipped (explorer.exe does not elevate them either).
Every launch is logged in `supervisor.*.log`. Not processed: `HKLM\...\RunOnce`
(needs admin rights), `Policies\Explorer\Run`, scheduled tasks and services
(Windows runs those itself). Nothing of this runs in `--dev` mode.

Before the first launch the supervisor creates the volatile keys
`HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\SessionInfo\<session>\RunStuffHasBeenRun`
and `...\StartupHasBeenRun`, as explorer.exe does. An explorer.exe started
later in the same sign-in (crash-loop fallback, `Ctrl+Alt+Shift+E`,
`--restore-explorer`) sees them and does not start every startup app a
second time. The keys go away at sign-out.

A restarted supervisor (crash, `Ctrl+Alt+Shift+R`) does **not** run startup
apps again, nor does explorer.rs restarted by setup after an upgrade
(`--shell --resume`). Startup apps are not in explorer.rs's job object, so
they keep running when explorer.rs restarts.

### Draws the desktop background
`explorer-rs-desktop.exe` paints your wallpaper on every monitor using your
settings: image (`Settings > Personalization > Background`), fit (fill, fit,
stretch, tile, center, span) and background colour. It follows changes to the
wallpaper and to the monitor layout. Right-click shows *Personalize*,
*Display settings* and *Refresh*. In shell mode the window is registered as
the shell window (`GetShellWindow`) with the classic `Progman` /
"Program Manager" name some programs look for.

Animated-wallpaper apps (Wallpaper Engine, Lively Wallpaper, …) work by
sending the undocumented message `0x052C` to `Progman`, after which Explorer
splits the desktop into `WorkerW` windows and the app puts its own window in
the one behind the icons. The desktop answers that message the same way,
with the layout Explorer has on the running Windows version:

- up to Windows 11 23H2, a hidden `WorkerW` holding an empty
  `SHELLDLL_DefView`, and right below it a full-screen `WorkerW` (above our
  `Progman`) for the app's window;
- since Windows 11 24H2 (build 26100), both the `SHELLDLL_DefView` and the
  full-screen `WorkerW` below it are children of our `Progman`.

That `WorkerW` shows the normal wallpaper while no app window is inside it.

Configure it with:

```toml
[desktop]
enabled = "shell"   # "shell" (default), "always" (also in --dev), "never"
```

### Provides Explorer's keyboard shortcuts
Many Win+ shortcuts are not handled by Windows but by explorer.exe, so
without it they did nothing. In shell mode the taskbar registers these
(`RegisterHotKey`; alongside Explorer, Explorer keeps handling them):

| Keys | Does |
|------|------|
| Win+Shift+S | Screen clip overlay (`ms-screenclip:`, Snipping Tool) |
| Print Screen | The same, when Settings -> Accessibility -> Keyboard -> "Use the Print screen key to open screen capture" is on (`HKCU\Control Panel\Keyboard\PrintScreenKeyForSnippingEnabled`; missing means on in Windows 11). When it is off the key is left to Windows, which copies the screen to the clipboard |
| Win+Print Screen | Whole screen (all monitors) to `Pictures\Screenshots\Screenshot (N).png` ("Captura de pantalla (N).png" in Spanish; N continues Windows' `ScreenshotIndex` counter) and to the clipboard. The screen is not dimmed |
| Win+E | A File Explorer window (as the Start menu's File Explorer button) |
| Win+R | Windows' Run dialog (`RunFileDlg`, shell32 ordinal 61; the Start menu if it is missing) |
| Win+I | Settings (needs `ShellAppRuntime.exe`, see "Starts the Store app host") |
| Win+X | The power user menu at the Start button (also a right-click on Start): Programs and Features, Power Options, Event Viewer, System Properties, Device Manager, Network Connections, Disk and Computer Management, Terminal (or PowerShell) and its admin version, Task Manager, File Explorer, Run, sign out / shut down / restart, Desktop. It opens classic tools, not Settings pages |
| Win+D | Show desktop / bring the windows back |
| Win+A | Quick settings |
| Win+N | The calendar (there is no notification centre) |

A shortcut another program already holds is skipped and logged
(`cannot register shortcut` in `taskbar.*.log`).

### Acts as the taskbar for Windows
The taskbar registers itself as the "taskman" window (undocumented
`SetTaskmanWindow`, what explorer.exe's taskbar does), on top of the shell
hook (`RegisterShellHookWindow`) it always uses.

### Keeps dialogs on screen
explorer.exe places some dialogs it hosts (the "How do you want to open
this file?" chooser, Properties, ...). Without it they can appear at the
top-left corner or partly off the monitor. In shell mode the taskbar
watches each window as it is shown and moves a normal top-level window
that sticks out of its monitor back inside the work area. Maximised,
minimised, tool and no-activate windows, windows at least as large as the
work area and windows on no monitor at all are left alone.

### Snaps windows to the screen edges
Dragging a window to a screen edge works as with Explorer: left or right
edge for half of the screen, near a corner for a quarter, the top edge to
maximise. A translucent rectangle shows where the window will go, and
dragging a snapped window away gives it its previous size back. It follows
Windows' own switches (Settings > System > Multitasking > "Snap windows")
and leaves alone what Windows arranged itself, windows that cannot be
resized and elevated windows. Not provided: the snap layouts flyout, snap
assist (choosing the window for the other half) and Win+arrow keys.

### Detects sign-out and shutdown
Nothing is restarted while the session ends, and components closing then are
not counted as crashes.

## Limitations

- **Without `ShellAppRuntime.exe` (Windows 10, early Windows 11), Settings,
  Windows Security and other UWP apps do not open.** They need the
  immersive shell services that explorer.exe hosts; without them
  `ActivateApplication` fails or never returns. explorer.rs gives up after
  15 s and cancels the call (logged as "ActivateApplication did not return
  in time"). Packaged desktop apps (Minecraft's launcher, Claude, ...)
  start normally. The same happens on newer builds if the host could not
  take the shell window (`the shell window is taken` in
  `supervisor.*.log`); signing out and in again fixes it.
- **The Win key does nothing while an elevated window is active** (Task
  Manager, an administrator terminal, installers): Windows does not pass
  their input to the low-level hook of a normal process. Only a signed
  binary with `uiAccess="true"` could see it. The same applies alongside
  Explorer, where Explorer's own Start menu opens instead.
- **No desktop icons.** The desktop shows the wallpaper only; files on your
  Desktop folder are reachable through File Explorer or the launcher.
- **No AppBar server.** Third-party AppBars (e.g. docks, other taskbars) that
  rely on explorer.exe's AppBar management do not get screen space reserved.
- **No notification toasts / Action Center** of explorer.exe's design;
  Windows shows toasts itself where possible (unverified).
- Slideshow and Windows Spotlight wallpapers are shown as the current image;
  explorer.rs does not advance the slideshow.
- Explorer shortcuts not provided: Win+Tab (Task View),
  Win+1..9 (taskbar apps), Win+T and Win+B (focus the taskbar or tray),
  Win+M / Win+Shift+M, Win+Home and Win+, (peek at the desktop). Win+V,
  Win+., Win+K, Win+P and Win+H belong to other Windows components and may
  or may not work without Explorer (unverified). Win+L and Ctrl+Alt+Del are
  handled by Windows itself.

## For the lead

Merged into ARCHITECTURE.md, STATUS.md and TESTING-ON-WINDOWS.md.
