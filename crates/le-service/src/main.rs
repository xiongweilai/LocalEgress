//! `LocalEgress_Service.exe` — the Windows service shell.
//!
//! Two ways in, one supervisor:
//!
//! * **SCM** (no arguments): `StartServiceCtrlDispatcherW` → `RegisterServiceCtrlHandlerExW` → `Supervisor`.
//!   `SERVICE_CONTROL_STOP` sets the same stop flag the console handler sets, so a stop from `services.msc`
//!   and a Ctrl+C take the identical shutdown path.
//! * **`--console`**: runs in the foreground against `LOCALEGRESS_ROOT` (or the directory two levels above the
//!   executable). This is how the lab drives a full lifecycle without installing anything.
//!
//! `--run-for <seconds>` is a lab convenience: it sets the stop flag after the given delay, which lets an
//! automated run exercise the graceful path end to end. It is rejected outside `--console`.

use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::time::Duration;

use le_core::AppPaths;
use windows_sys::Win32::System::Console::{
    SetConsoleCtrlHandler, CTRL_BREAK_EVENT, CTRL_CLOSE_EVENT, CTRL_C_EVENT, CTRL_SHUTDOWN_EVENT,
};
use windows_sys::Win32::System::Services::{
    RegisterServiceCtrlHandlerExW, SetServiceStatus, StartServiceCtrlDispatcherW,
    SERVICE_ACCEPT_STOP, SERVICE_CONTROL_STOP, SERVICE_RUNNING, SERVICE_START_PENDING,
    SERVICE_STATUS, SERVICE_STATUS_HANDLE, SERVICE_STOPPED, SERVICE_STOP_PENDING, SERVICE_TABLE_ENTRYW,
    SERVICE_WIN32_OWN_PROCESS,
};

mod audit_runner;
mod core_proc;
mod evidence;
mod hotspot;
mod kill_foreign;
mod live;
mod takeover;
mod supervisor;
mod tun_heal;

use supervisor::{RunOutcome, Supervisor, SupervisorConfig};

/// The name the SCM knows. Must match whatever installed the service.
const SERVICE_NAME: &str = "LocalEgress";

static STOP: AtomicBool = AtomicBool::new(false);
static SERVICE_STATUS_HANDLE_RAW: AtomicIsize = AtomicIsize::new(0);

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();

    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        print_usage();
        return ExitCode::SUCCESS;
    }

    let console = args.iter().any(|arg| arg == "--console");
    let run_for = match parse_run_for(&args) {
        Ok(value) => value,
        Err(message) => {
            eprintln!("le-service: {message}");
            return ExitCode::from(2);
        }
    };
    if !console && run_for.is_some() {
        eprintln!("le-service: --run-for only applies to --console");
        return ExitCode::from(2);
    }

    let root = AppPaths::discover().root().to_path_buf();
    let mut cfg = SupervisorConfig::for_root(root);

    let outcome = if console {
        cfg.stop_source = "console";
        run_console(cfg, run_for)
    } else if args.is_empty() {
        cfg.stop_source = "scm";
        run_as_service(cfg)
    } else {
        eprintln!("le-service: unknown argument {args:?}; try --console or --help");
        return ExitCode::from(2);
    };
    report_outcome(&outcome);
    ExitCode::from(outcome.exit_code())
}

fn report_outcome(outcome: &RunOutcome) {
    match outcome {
        RunOutcome::Stopped => {}
        RunOutcome::LeaseBusy(reason) => eprintln!("le-service: {reason}"),
        RunOutcome::Failed(reason) => eprintln!("le-service: failed: {reason}"),
    }
}

fn parse_run_for(args: &[String]) -> Result<Option<Duration>, String> {
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "--run-for" {
            let value = iter.next().ok_or("--run-for needs a number of seconds")?;
            let seconds: u64 = value.parse().map_err(|_| format!("--run-for {value}: not a number"))?;
            if seconds == 0 || seconds > 86_400 {
                return Err(format!("--run-for {seconds}: must be between 1 and 86400"));
            }
            return Ok(Some(Duration::from_secs(seconds)));
        }
    }
    Ok(None)
}

fn print_usage() {
    println!(
        "LocalEgress service (Rust, R2 skeleton)\n\
         \n\
         Usage:\n\
         \x20 LocalEgress_Service.exe            run under the service control manager\n\
         \x20 LocalEgress_Service.exe --console  run in the foreground (lab / diagnostics)\n\
         \x20     --run-for <seconds>            console only: stop gracefully after N seconds\n\
         \n\
         Root: LOCALEGRESS_ROOT, else two levels above the executable.\n\
         Core: LOCALEGRESS_CORE_CMD when set, else bin\\mihomo\\mihomo.exe -d bin\\mihomo -f bin\\mihomo\\config.generated.yaml\n\
         \x20 (cwd = bin\\mihomo, stdout/stderr appended to data\\logs\\mihomo.log).\n\
         Contract: docs\\contract-spec.md"
    );
}

// ---------------------------------------------------------------------------
// Console mode
// ---------------------------------------------------------------------------

/// Ctrl+C / Ctrl+Break / window close / logoff / shutdown all mean "stop cleanly". Returning 1 tells Windows
/// the event is handled, so the console does not tear the process down underneath the supervisor.
unsafe extern "system" fn console_ctrl_handler(ctrl_type: u32) -> i32 {
    match ctrl_type {
        CTRL_C_EVENT | CTRL_BREAK_EVENT | CTRL_CLOSE_EVENT | CTRL_SHUTDOWN_EVENT => {
            STOP.store(true, Ordering::SeqCst);
            1
        }
        _ => 0,
    }
}

fn run_console(cfg: SupervisorConfig, run_for: Option<Duration>) -> RunOutcome {
    // SAFETY: the handler is a plain `extern "system"` function with the documented signature.
    unsafe { SetConsoleCtrlHandler(Some(console_ctrl_handler), 1) };

    if let Some(duration) = run_for {
        std::thread::spawn(move || {
            std::thread::sleep(duration);
            STOP.store(true, Ordering::SeqCst);
        });
    }
    Supervisor::new(cfg).run(&STOP)
}

// ---------------------------------------------------------------------------
// SCM mode
// ---------------------------------------------------------------------------

fn run_as_service(cfg: SupervisorConfig) -> RunOutcome {
    let mut name: Vec<u16> = SERVICE_NAME.encode_utf16().chain(std::iter::once(0)).collect();
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: name.as_mut_ptr(),
            lpServiceProc: Some(service_main),
        },
        SERVICE_TABLE_ENTRYW { lpServiceName: std::ptr::null_mut(), lpServiceProc: None },
    ];
    // The supervisor needs the config inside `service_main`, which has no user argument; a static keeps the
    // contract simple and there is exactly one service per process.
    SERVICE_CONFIG.set(cfg).ok();

    // SAFETY: the table is NUL-name terminated and `name` outlives the call; this blocks for the service's life.
    let dispatched = unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) };
    if dispatched == 0 {
        let err = std::io::Error::last_os_error();
        return RunOutcome::Failed(format!(
            "StartServiceCtrlDispatcherW failed ({err}); run --console for a foreground run"
        ));
    }
    RunOutcome::Stopped
}

static SERVICE_CONFIG: std::sync::OnceLock<SupervisorConfig> = std::sync::OnceLock::new();

/// SCM entry point. Runs on a thread the SCM owns and must report status transitions itself.
unsafe extern "system" fn service_main(_argc: u32, _argv: *mut *mut u16) {
    let mut name: Vec<u16> = SERVICE_NAME.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: the name is NUL-terminated and the handler has the documented signature.
    let handle = unsafe { RegisterServiceCtrlHandlerExW(name.as_mut_ptr(), Some(service_control), std::ptr::null()) };
    if handle.is_null() {
        return;
    }
    SERVICE_STATUS_HANDLE_RAW.store(handle as isize, Ordering::SeqCst);

    report_status(SERVICE_START_PENDING, 1);
    report_status(SERVICE_RUNNING, 0);

    let cfg = match SERVICE_CONFIG.get() {
        Some(cfg) => cfg.clone(),
        None => {
            // Cannot happen in the normal flow; still report a clean stop rather than hanging.
            report_status(SERVICE_STOPPED, 0);
            return;
        }
    };
    let outcome = Supervisor::new(cfg).run(&STOP);
    if let RunOutcome::Failed(reason) = &outcome {
        eprintln!("le-service: {reason}");
    }
    report_status(SERVICE_STOPPED, 0);
}

unsafe extern "system" fn service_control(control: u32, _event: u32, _data: *mut std::ffi::c_void, _context: *mut std::ffi::c_void) -> u32 {
    if control == SERVICE_CONTROL_STOP {
        report_status(SERVICE_STOP_PENDING, 1);
        STOP.store(true, Ordering::SeqCst);
    }
    0
}

fn report_status(state: u32, checkpoint: u32) {
    let raw = SERVICE_STATUS_HANDLE_RAW.load(Ordering::SeqCst);
    if raw == 0 {
        return;
    }
    let handle = raw as SERVICE_STATUS_HANDLE;
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: if state == SERVICE_RUNNING { SERVICE_ACCEPT_STOP } else { 0 },
        dwWin32ExitCode: 0,
        dwServiceSpecificExitCode: 0,
        dwCheckPoint: checkpoint,
        dwWaitHint: if checkpoint == 0 { 0 } else { 5_000 },
    };
    // SAFETY: the handle was returned by RegisterServiceCtrlHandlerExW and the struct is valid.
    unsafe { SetServiceStatus(handle, &status) };
}
