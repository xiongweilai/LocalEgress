//! `LocalEgress_Gui.exe` — the desktop window over the same contract the service writes.
//!
//! Tauri v2 + a React/TypeScript view (built into `ui\dist`). The window owns no state of its own: it
//! reads `VERSION`, `data\status.json`, `config\localegress.json` and the native tables through the
//! commands in [`commands`], polls, and renders.
//!
//! Writes are limited to what the window can prove: `export_diag`, `request_recovery`, and the
//! configuration paths in [`apply`], each of which validates, writes atomically and demands a
//! `GET /configs` read-back for the fields mihomo owns. Nothing here stops, starts or restarts the
//! service — a failed apply stays a visible error instead of an invisible restart.
//!
//! Closing the window hides it; the tray icon brings it back.
//!
//! One window per session: the first instance owns `Local\LocalEgress.Gui.SingleInstance` and listens on the
//! `Local\LocalEgress.Gui.Show` event, so a second double-click rings the running window instead of adding a
//! second window and a second tray ring beside it.

// A release build is a window, not a console session: without this a double-clicked exe opens a black
// console box behind the window (and closing that box kills the app).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod apply;
mod autostart;
mod clipboard;
mod commands;
mod diag_export;
mod dns;
mod dto;
mod metrics_cmd;
mod probe_cmd;
mod sys_proxy;
mod tray;

#[cfg(test)]
mod testing;

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Manager, WindowEvent};

use commands::AppState;
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{
    CreateEventW, CreateMutexW, OpenEventW, SetEvent, WaitForSingleObject, EVENT_MODIFY_STATE, INFINITE,
};

/// The single-instance lock. `Local\` scopes it to the logon session, which is the right scope for a tray
/// window: two users signed in side by side each get their own window.
const INSTANCE_MUTEX: &str = r"Local\LocalEgress.Gui.SingleInstance";
/// Ringed by a second launch, waited on by the first. Auto-reset, so one ring wakes the waiter once.
const SHOW_EVENT: &str = r"Local\LocalEgress.Gui.Show";

/// The two kernel objects that make this a single-instance app.
///
/// They are created by the first instance and released by `Drop` at the end of `main`; the kernel also drops
/// them when the process dies, so a crashed window never leaves a lock behind that would refuse to start again.
struct Instance {
    mutex: HANDLE,
    show: HANDLE,
}

impl Drop for Instance {
    fn drop(&mut self) {
        // SAFETY: both handles come from `claim_single_instance`. `CloseHandle` on a zero handle fails
        // harmlessly, which is why the failure branches below can leave one unset.
        unsafe {
            CloseHandle(self.mutex);
            CloseHandle(self.show);
        }
    }
}

/// Take the single-instance lock, or hand the running instance a "show yourself" ring and exit.
///
/// A second copy is not merely redundant: it opens a second window, builds a second tray icon, and — because
/// both copies render and reload the same `config.generated.yaml` — can fight the first one over the core.
fn claim_single_instance() -> Instance {
    let mutex_name = le_core::win::wide_str(INSTANCE_MUTEX);
    let event_name = le_core::win::wide_str(SHOW_EVENT);
    // SAFETY: null security attributes, `bInitialOwner = FALSE` (this needs the object to *exist*, not to own
    // it — ownership would tie the lock to the creating thread), and a NUL-terminated name.
    let mutex = unsafe { CreateMutexW(std::ptr::null(), 0, mutex_name.as_ptr()) };
    if mutex.is_null() {
        // No named object available at all. A window that refuses to open is worse than two windows.
        eprintln!("LocalEgress GUI: could not create the single-instance mutex, starting without it");
    } else {
        // SAFETY: thread-local, read immediately after the call that sets it.
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            // SAFETY: the first instance created this event; opening it only needs modify access, and a null
            // result (the window is starting up or shutting down) simply means nobody to ring.
            let event = unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, event_name.as_ptr()) };
            if !event.is_null() {
                // SAFETY: `event` is a live event handle owned by this call.
                unsafe {
                    SetEvent(event);
                    CloseHandle(event);
                }
            }
            std::process::exit(0);
        }
    }

    // SAFETY: null security attributes, `bManualReset = FALSE` (auto-reset), not initially signalled, name
    // NUL-terminated. `CreateEventW` is create-or-open, so this is the same object a second launch opens.
    let show = unsafe { CreateEventW(std::ptr::null(), 0, 0, event_name.as_ptr()) };
    if show.is_null() {
        eprintln!("LocalEgress GUI: could not create the wake-up event; other recall paths still work");
    }
    Instance { mutex, show }
}

/// A kernel event handle handed to the watcher thread.
///
/// Raw handles are `*mut c_void`, which is not `Send`; the wrapper says why this one may cross a thread
/// boundary. `WaitForSingleObject` on an event is exactly the cross-thread use it is designed for, and the
/// handle outlives the thread because `Instance` owns it until the process ends. It is stored as an integer
/// rather than a pointer so the thread closure captures a plain number and only builds the pointer locally.
#[derive(Clone, Copy)]
struct ShowSignal(isize);

// SAFETY: see above — the value is a process-wide kernel handle, never dereferenced, and only passed to
// `WaitForSingleObject` from one thread.
unsafe impl Send for ShowSignal {}

/// Wait on the show event for the life of the process and bring the window back every time it is rung.
///
/// The wake-up is handed to the event loop instead of touching the window from this thread: Tauri's window
/// calls are queued work for the runtime, and a hidden window is restored reliably only when that work runs
/// where the window was created.
fn watch_for_second_launch(app: tauri::AppHandle, show: ShowSignal) {
    if show.0 == 0 {
        return;
    }
    std::thread::spawn(move || loop {
        // SAFETY: `show` is a live auto-reset event for the lifetime of the process; `app` is an owned clone.
        let rc = unsafe { WaitForSingleObject(show.0 as HANDLE, INFINITE) };
        if rc != WAIT_OBJECT_0 {
            return;
        }
        let handle = app.clone();
        if app.run_on_main_thread(move || show_main(&handle)).is_err() {
            return;
        }
    });
}

/// A 32×32 ink ring: the *window* icon, which identifies the app and does not change with traffic state. The
/// tray ring is the status light and lives in [`tray`].
fn mark_icon() -> tauri::image::Image<'static> {
    tray::ring((0x11, 0x11, 0x11))
}

/// Bring the window back from the tray, un-minimised and in front. Order matters: a window that is only
/// hidden ignores focus until it is shown, and a minimised one stays in the taskbar until it is restored.
fn show_main(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// Like [`show_main`], but also raised above other windows. A Quit arrives from the tray while the window is
/// hidden, and a window that is merely shown again can stay behind the browser the user was looking at — which
/// is one of the two reasons the 3-second overlay was never actually seen.
fn show_above(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_always_on_top(true);
        let _ = window.set_focus();
    }
}

/// Append one line to `data/logs/gui-exit.log`. The overlay is only trustworthy if the two sides of it can be
/// compared afterwards, so the GUI writes when it asks for the overlay and when it finally leaves, and the
/// webview writes the moment it receives the event (`note_exit_visible`). A failure here is not worth blocking
/// a quit over, but it is not worth hiding either.
fn exit_log(paths: &le_core::AppPaths, line: &str) {
    use std::io::Write;
    let dir = paths.logs_dir();
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("gui-exit.log"))
    {
        let _ = writeln!(file, "{}  {line}", le_core::local_stamp());
    }
}

static EXITING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// How long a quitting window waits for the service to report `standby`. The animation is 3 s, so this is a
/// ceiling on a slow release rather than a second wait stacked on top of it.
const EXIT_RELEASE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Minimum time the overlay stays on screen, counted from the moment Quit was pressed (i.e. from before the
/// release work starts), so a fast release cannot make it flash and a slow one cannot skip it: the release
/// happens *behind* a visible overlay instead of eating the animation's budget.
const EXIT_OVERLAY_MIN: std::time::Duration = std::time::Duration::from_secs(3);

/// An extra beat on the final "handed back, leaving now" line, so the last sentence can be read.
const EXIT_OVERLAY_READ: std::time::Duration = std::time::Duration::from_millis(900);

/// Time handed to the webview to paint the overlay before the release work begins. The work runs on its own
/// thread, but a 0 ms start still races the first frame on a cold window.
const EXIT_FIRST_PAINT: std::time::Duration = std::time::Duration::from_millis(350);

/// The takeover phase the service last published, or `None` when `status.json` is absent or unreadable.
fn takeover_phase(paths: &le_core::AppPaths) -> Option<le_core::takeover::TakeoverState> {
    let text = std::fs::read_to_string(paths.status_file()).ok()?;
    let status = le_core::status::StatusSnapshot::from_json(&text).ok()?;
    status.takeover.state()
}

/// Poll `status.json` until the service reports `standby`, bounded by `budget`. True only on a real release:
/// a window that cannot see the answer must say so instead of pretending the tunnel is gone.
fn wait_for_release(paths: &le_core::AppPaths, budget: std::time::Duration) -> bool {
    let started = std::time::Instant::now();
    loop {
        if matches!(takeover_phase(paths), Some(le_core::takeover::TakeoverState::Standby)) {
            return true;
        }
        if started.elapsed() >= budget {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// Really exit: raise the window with a 3-second loading overlay, hand the tunnel back behind it, restore the
/// user's loopback system proxy if it is still alive and LocalEgress was the one that disabled it, then destroy
/// the tray/window and exit.
///
/// v5.1 P0: quitting **is** a request to leave the machine clean. 5.0 exited with the service still carrying
/// a tunnel, so the Wintun node outlived the window and the machine was left with a default route nothing
/// served — "only the internet, no LAN". A real Quit now writes the same one-shot release the button writes,
/// waits (bounded) for `standby`, and only then restores the proxy and exits. Closing the window still only
/// hides it; nothing here runs unless the user picked Quit.
///
/// v5.1.0 (visible exit): three things kept this overlay off the screen. The window was shown but not raised,
/// the animation's 3 s ran on the same clock as the release (a 5 s release timeout destroyed the window with
/// the overlay never painted), and — the fatal one — the webview was never granted `core:event:default`, so
/// `listen("app-exiting")` rejected and no handler existed at all. Now the window is raised, the event goes
/// out before any work starts, the minimum hold is counted from the press rather than from the release, and
/// both sides stamp `data/logs/gui-exit.log` so the next person can see what actually happened.
pub(crate) fn quit(app: &tauri::AppHandle) {
    use tauri::Emitter;
    if EXITING.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    let paths = app.state::<AppState>().paths.clone();
    show_above(app);
    let visible_from = std::time::Instant::now();
    exit_log(&paths, "quit: window raised, app-exiting emitted");
    let _ = app.emit("app-exiting", serde_json::json!({ "delayMs": 3000 }));
    let handle = app.clone();
    std::thread::spawn(move || {
        // Paint first, release second: the overlay has to be on screen before the work that can take seconds.
        std::thread::sleep(EXIT_FIRST_PAINT);
        // Only a live tunnel needs handing back; on standby the service has nothing to release and asking
        // would only add a release step to the history for nothing.
        if matches!(
            takeover_phase(&paths),
            Some(le_core::takeover::TakeoverState::TakenOver | le_core::takeover::TakeoverState::Entering)
        ) {
            let _ = handle.emit("app-exiting-status", serde_json::json!({ "stage": "releasing" }));
            exit_log(&paths, "quit: release requested");
            let released = commands::request_release_for_exit(&paths).is_ok()
                && wait_for_release(&paths, EXIT_RELEASE_TIMEOUT);
            let stage = if released { "released" } else { "release-timeout" };
            exit_log(&paths, &format!("quit: release {stage}"));
            let _ = handle.emit("app-exiting-status", serde_json::json!({ "stage": stage }));
        }
        let restored = sys_proxy::restore_if_alive(&paths).ok().flatten();
        exit_log(
            &paths,
            &format!("quit: proxy {}", restored.as_deref().unwrap_or("nothing-to-restore")),
        );
        let _ = handle.emit(
            "app-exiting-status",
            serde_json::json!({ "stage": "done", "restoredEndpoint": restored }),
        );
        // The hold is measured from the press, not from here, so the 3 s is guaranteed *visible* time and a
        // slow release only ever extends it. The read beat is added on top of the guarantee.
        let shown = visible_from.elapsed();
        if shown < EXIT_OVERLAY_MIN {
            std::thread::sleep(EXIT_OVERLAY_MIN - shown);
        }
        std::thread::sleep(EXIT_OVERLAY_READ);
        exit_log(
            &paths,
            &format!("quit: overlay held {} ms, exiting", visible_from.elapsed().as_millis()),
        );
        let finish = handle.clone();
        let _ = handle.run_on_main_thread(move || {
            if let Some(tray) = finish.tray_by_id("main") {
                let _ = tray.set_visible(false);
            }
            if let Some(window) = finish.get_webview_window("main") {
                let _ = window.destroy();
            }
            finish.exit(0);
        });
    });
}

fn main() {
    // Before Tauri, before the tray: a second copy has nothing to build, it only has to wake the first.
    let instance = claim_single_instance();
    let show_event = ShowSignal(instance.show as isize);

    let outcome = tauri::Builder::default()
        .manage(AppState::discover())
        .invoke_handler(tauri::generate_handler![
            commands::read_snapshot,
            commands::read_version,
            commands::list_listeners,
            commands::list_adapters,
            commands::read_config,
            commands::read_core_info,
            commands::read_checks,
            commands::read_log_tail,
            commands::read_connections,
            commands::read_rules,
            commands::preview_rules,
            commands::save_rules,
            commands::read_quality,
            commands::probe_exit_ips,
            commands::cached_exit_ips,
            commands::detect_local_proxies,
            commands::test_upstream,
            commands::resolve_domain,
            commands::save_upstream,
            commands::switch_upstream,
            commands::read_upstream_history,
            commands::remove_upstream_history,
            commands::save_settings,
            commands::set_preset,
            commands::set_paused,
            commands::set_process_rule,
            commands::get_admin_autostart,
            commands::set_admin_autostart,
            commands::reload_configs,
            commands::start_service,
            commands::flush_dns_cache,
            commands::export_diag,
            commands::request_recovery,
            commands::request_audit,
            commands::request_patch,
            commands::request_core_switch,
            commands::request_kill,
            commands::request_takeover,
            commands::open_root,
            commands::open_adapter_settings,
            commands::copy_text,
            commands::hide_window,
            commands::note_exit_visible,
            commands::quit_app,
        ])
        .setup(move |app| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.set_icon(mark_icon());
            }
            // Right-click menu. Left click stays "show the window" — `show_menu_on_left_click(false)` is what
            // keeps the menu from swallowing the toggle users expect from a tray icon.
            let open = MenuItem::with_id(app, "open", "Open LocalEgress", true, None::<&str>)?;
            let separator = PredefinedMenuItem::separator(app)?;
            let quit_item = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open, &separator, &quit_item])?;

            TrayIconBuilder::with_id("main")
                // Grey until the first status read: claiming green before anything is known would be a lie.
                // No tooltip here — `tray::spawn` sets the real one before the event loop settles, so the shell
                // never sees a placeholder string it would keep beside the live one.
                .icon(tray::ring(tray::GRAY))
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "open" => show_main(app),
                    "quit" => quit(app),
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        show_main(tray.app_handle());
                    }
                })
                .build(app)?;
            // The tray ring is a status light: poll `status.json` and repaint only when the look changes.
            tray::spawn(app.handle().clone(), app.state::<AppState>().paths.clone());
            // Watchdog: close a leftover loopback system proxy only while the service is Running. It
            // writes HKCU from this session — no elevation, and the SYSTEM service never touches it.
            sys_proxy::spawn(app.handle().clone(), app.state::<AppState>().paths.clone());
            // A second double-click rings this event; the window may be hidden in the tray by then.
            watch_for_second_launch(app.handle().clone(), show_event);
            Ok(())
        })
        .on_window_event(|window, event| {
            // Close means hide: the window is the read-only face of a service that keeps running.
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .run(tauri::generate_context!());

    if let Err(err) = outcome {
        eprintln!("LocalEgress GUI failed to start: {err}");
        std::process::exit(1);
    }
}
