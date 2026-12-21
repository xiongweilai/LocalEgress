//! The administrator autostart switch on the Settings view.
//!
//! "Run as administrator at logon" cannot be expressed with a `Run` registry value: Windows starts those
//! unelevated, and the GUI needs elevation for its own writes. The one mechanism that carries the run level
//! is a Task Scheduler task, so this module owns exactly one task — [`TASK_NAME`], trigger `ONLOGON`, run
//! level `HIGHEST`, action: this executable.
//!
//! Two rules keep the switch honest:
//!
//! 1. **The task is the state.** Nothing is cached in the config file: [`query`] asks the scheduler and the
//!    answer is what the toggle shows. A config flag could disagree with reality after a manual `schtasks
//!    /Delete`, and a switch that lies is worse than no switch.
//! 2. **A change is re-read.** [`set`] creates or deletes the task and then queries it again; the value
//!    returned is what the machine now says, not what was requested.
//!
//! `schtasks.exe` is a child process, so it is only ever started from these two paths — opening Settings or
//! moving the switch. The steady-state polling loop never touches it.

use std::process::{Command, Output};

/// The task the switch owns. One name, one owner: anything else on this machine that wanted to autostart the
/// GUI would have to fight for it.
pub const TASK_NAME: &str = "LocalEgress-Gui-Autostart";

/// `schtasks /Query` exit code for "no such task".
const TASK_NOT_FOUND: i32 = 1;

/// `CREATE_NO_WINDOW` — the GUI owns no console, and a flashed black box on every toggle reads as a crash.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Ask the scheduler, never the config file.
///
/// A failure to even start `schtasks.exe` reports `false`: from the user's seat the switch is off when
/// nothing is scheduled, and an unreachable scheduler is not a reason to paint it on.
pub fn query() -> bool {
    matches!(run(&["/Query", "/TN", TASK_NAME]), Ok(output) if output.status.success())
}

/// Turn the task on or off, then read it back and return what the machine now says.
///
/// Creating an `ONLOGON` task at `HIGHEST` needs elevation, so a failure here is reported with the scheduler's
/// own words (usually an access-denied line) instead of a generic "could not enable".
pub fn set(enabled: bool) -> Result<bool, String> {
    if enabled {
        let exe = std::env::current_exe()
            .map_err(|err| format!("the path of this executable could not be resolved: {err}"))?;
        let target = exe.to_string_lossy().to_string();
        let output = run(&[
            "/Create",
            "/TN",
            TASK_NAME,
            "/TR",
            &target,
            "/SC",
            "ONLOGON",
            "/RL",
            "HIGHEST",
            "/F",
        ])?;
        if !output.status.success() {
            return Err(format!(
                "Task Scheduler refused to create {TASK_NAME}: {}",
                detail(&output)
            ));
        }
    } else {
        let output = run(&["/Delete", "/TN", TASK_NAME, "/F"])?;
        // A missing task is the requested state already; anything else must not be reported as success.
        if !output.status.success() && output.status.code() != Some(TASK_NOT_FOUND) && query() {
            return Err(format!(
                "Task Scheduler refused to delete {TASK_NAME}: {}",
                detail(&output)
            ));
        }
    }

    let actual = query();
    if actual != enabled {
        return Err(format!(
            "{TASK_NAME} is {} after the change, not {}: the scheduler did not keep it",
            if actual { "enabled" } else { "gone" },
            if enabled { "enabled" } else { "gone" }
        ));
    }
    Ok(actual)
}

fn run(args: &[&str]) -> Result<Output, String> {
    Command::new("schtasks.exe")
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|err| format!("schtasks.exe could not be started: {err}"))
}

/// The scheduler's own message, single line: it explains the refusal far better than an exit code.
fn detail(output: &Output) -> String {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let text = format!("{} {}", stdout.trim(), stderr.trim());
    let joined = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if joined.is_empty() {
        format!("exit code {:?}", output.status.code())
    } else {
        joined
    }
}

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(test)]
mod tests {
    use super::*;

    /// The name is the contract with the user's Task Scheduler: a rename would orphan an existing task.
    #[test]
    fn the_task_name_is_the_documented_one() {
        assert_eq!(TASK_NAME, "LocalEgress-Gui-Autostart");
    }
}
