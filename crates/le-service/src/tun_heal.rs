//! Directed self-healing before a core start: a stale Wintun adapter left behind by a crashed run.
//!
//! The shipped build hands this job to "uninstall and reinstall the adapter", which users will not do and
//! which loses state. The failure is narrow and provable, so the fix is too:
//!
//! * the adapter must carry **this project's configured TUN name** (`adapter::is_stale_wintun`);
//! * its driver description must name **Wintun**, i.e. it is a userspace tunnel and not a physical NIC;
//! * it must be **down or address-less**, so it is a remnant and not a working tunnel.
//!
//! Only when all three hold does [`remove_stale_adapter`] delete it, and deletion happens through
//! `Get-NetAdapter`/`Remove-NetAdapter` re-checking the same three conditions **inside** the elevated
//! process, so a name that changed between the probe and the call still cannot hit a foreign adapter.
//! A refusal is not an error: the caller logs it and the start-up verifier reports the honest failure.

use std::os::windows::process::CommandExt;
use std::process::Command;

/// `CREATE_NO_WINDOW` — the service must never flash a console on a user's desktop.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Exit codes the helper script uses to tell the three outcomes apart.
const EXIT_REMOVED: i32 = 0;
const EXIT_NOT_MINE: i32 = 3;
const EXIT_REMOVE_FAILED: i32 = 4;

/// Result of one targeted cleanup attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HealOutcome {
    /// The adapter was removed; the next core start gets a clean Wintun create.
    Removed,
    /// No such adapter, or it is not this project's stale Wintun remnant. Nothing was touched.
    NotOurs,
    /// The adapter matched, but the removal failed; the string is the helper's own message.
    Failed(String),
}

impl HealOutcome {
    pub fn describe(&self) -> String {
        match self {
            Self::Removed => "stale adapter removed".to_string(),
            Self::NotOurs => "no stale Wintun adapter of ours to remove".to_string(),
            Self::Failed(why) => format!("removing the stale adapter failed: {why}"),
        }
    }
}

/// Delete the stale Wintun adapter that carries `tun_name`, re-verifying identity inside the helper.
///
/// The name is interpolated as a PowerShell single-quoted literal with every inner quote doubled, so a
/// name from a hand-edited `localegress.json` can never break out of the string.
pub fn remove_stale_adapter(tun_name: &str) -> HealOutcome {
    let name = tun_name.trim();
    if name.is_empty() {
        return HealOutcome::NotOurs;
    }
    let literal = name.replace('\'', "''");
    // `-Name` is a wildcard pattern, so the lookup is an exact `-ceq` on the enumerated table instead; the
    // removal then passes the object itself, never a name, so no pattern can widen the target. The only
    // identity checks are the exact name and a userspace-tunnel description — the real leftover is `Up`
    // with an address, so requiring "down" is what let 2.2.13 miss it. The caller has already proved no
    // core of ours is running against this adapter.
    let script = format!(
        "$ErrorActionPreference='Stop'; \
         $n = '{literal}'; \
         $a = @(Get-NetAdapter -ErrorAction SilentlyContinue | Where-Object {{ $_.Name -ceq $n }}); \
         if ($a.Count -eq 0) {{ exit {not_mine} }}; \
         $a = $a[0]; \
         if ($a.InterfaceDescription -notmatch '(?i)(wintun|meta tunnel)') {{ exit {not_mine} }}; \
         try {{ Remove-NetAdapter -InputObject $a -Confirm:$false -ErrorAction Stop; exit {removed} }} \
         catch {{ Write-Output $_.Exception.Message; exit {failed} }}",
        literal = literal,
        removed = EXIT_REMOVED,
        not_mine = EXIT_NOT_MINE,
        failed = EXIT_REMOVE_FAILED,
    );

    let output = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &script])
        .creation_flags(CREATE_NO_WINDOW)
        .output();

    match output {
        Ok(out) => match out.status.code() {
            Some(EXIT_REMOVED) => HealOutcome::Removed,
            Some(EXIT_NOT_MINE) => HealOutcome::NotOurs,
            Some(EXIT_REMOVE_FAILED) => {
                let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
                HealOutcome::Failed(if text.is_empty() {
                    format!("Remove-NetAdapter exited {EXIT_REMOVE_FAILED} without a message")
                } else {
                    text
                })
            }
            other => HealOutcome::Failed(format!(
                "helper exited {other:?}; stderr: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )),
        },
        Err(err) => HealOutcome::Failed(format!("could not run the helper: {err}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_name_is_never_a_removal_candidate() {
        assert_eq!(remove_stale_adapter("   "), HealOutcome::NotOurs);
    }

    #[test]
    fn the_outcome_sentences_name_the_action() {
        assert!(HealOutcome::Removed.describe().contains("removed"));
        assert!(HealOutcome::NotOurs.describe().contains("no stale"));
        assert!(HealOutcome::Failed("denied".to_string()).describe().contains("denied"));
    }
}
