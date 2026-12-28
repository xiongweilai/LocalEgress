//! Directed self-healing before a core start: a stale Wintun adapter left behind by a crashed run.
//!
//! The shipped build hands this job to "uninstall and reinstall the adapter", which users will not do and
//! which loses state. The failure is narrow and provable, so the fix is too:
//!
//! * the adapter must carry **this project's configured TUN name**, matched exactly;
//! * its driver description must name a **userspace tunnel** (`Wintun` / `Meta Tunnel`), never a physical NIC;
//! * a third-party tunnel name (`tailscale`, `wireguard`, …) is refused outright, whatever the config says.
//!
//! Removal goes through the **device node**: `Get-PnpDevice -Class Net` finds the `SWD\WINTUN\*` instance whose
//! friendly name is exactly `<name> Tunnel`, and `pnputil /remove-device` deletes it. `Remove-NetAdapter` is
//! the obvious cmdlet and the one the first field build used, but it does not exist on every machine (the
//! field machine ships a trimmed `NetAdapter` module with only the `Get-*` verbs), so relying on it meant the
//! cleanup could never run while the log still claimed an attempt.
//!
//! Two identity checks run **inside** the elevated helper as well, so a name that changed between the probe
//! and the call still cannot hit a foreign adapter. A refusal is not an error: the caller logs it and refuses
//! to start a core that is guaranteed to carry nothing.

use std::os::windows::process::CommandExt;
use std::process::Command;

/// `CREATE_NO_WINDOW` — the service must never flash a console on a user's desktop.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Exit codes the helper script uses to tell the three outcomes apart.
const EXIT_REMOVED: i32 = 0;
const EXIT_NOT_MINE: i32 = 3;
const EXIT_REMOVE_FAILED: i32 = 4;

/// Tunnel names that belong to other products. A config that names one of these is refused before any script
/// runs: the friendly name of a Tailscale Wintun device is literally `Tailscale Tunnel`, so a user who typed
/// that into our own TUN field would otherwise aim our cleanup at another product's adapter.
const FOREIGN_TUNNEL_NAMES: [&str; 4] = ["tailscale", "wireguard", "zerotier", "openvpn"];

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

/// True when `tun_name` names another product's tunnel, which this project must never touch.
pub fn is_foreign_tunnel_name(tun_name: &str) -> bool {
    let lowered = tun_name.trim().to_ascii_lowercase();
    FOREIGN_TUNNEL_NAMES.iter().any(|foreign| lowered == *foreign)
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
    if is_foreign_tunnel_name(name) {
        return HealOutcome::NotOurs;
    }
    let literal = name.replace('\'', "''");
    // `-like` is only ever applied to the device class, never to the name; the name comparisons are `-ceq`
    // on the enumerated table, and the removal passes the instance id from that same object, so no pattern
    // can widen the target. `pnputil` is called by full path because the service's PATH is not the console's.
    let script = format!(
        "$ErrorActionPreference='Stop'; \
         $n = '{literal}'; \
         $dev = @(Get-PnpDevice -Class Net -ErrorAction SilentlyContinue | \
           Where-Object {{ $_.InstanceId -like 'SWD\\WINTUN\\*' -and ($_.FriendlyName -ceq $n -or $_.FriendlyName -ceq ($n + ' Tunnel')) }}); \
         if ($dev.Count -eq 0) {{ exit {not_mine} }}; \
         $ada = @(Get-NetAdapter -ErrorAction SilentlyContinue | Where-Object {{ $_.Name -ceq $n }}); \
         if ($ada.Count -eq 0) {{ exit {not_mine} }}; \
         if ($ada[0].InterfaceDescription -notmatch '(?i)(wintun|meta tunnel)') {{ exit {not_mine} }}; \
         $id = $dev[0].InstanceId; \
         $out = & \"$env:SystemRoot\\System32\\pnputil.exe\" /remove-device \"$id\" 2>&1; \
         if ($LASTEXITCODE -eq 0) {{ exit {removed} }}; \
         $out | Write-Output; exit {failed}",
        literal = literal,
        removed = EXIT_REMOVED,
        not_mine = EXIT_NOT_MINE,
        failed = EXIT_REMOVE_FAILED,
    );

    match run_powershell(&script) {
        Ok((Some(EXIT_REMOVED), _)) => HealOutcome::Removed,
        Ok((Some(EXIT_NOT_MINE), _)) => HealOutcome::NotOurs,
        Ok((Some(EXIT_REMOVE_FAILED), text)) => HealOutcome::Failed(non_empty(
            &text,
            format!("pnputil exited {EXIT_REMOVE_FAILED} without a message"),
        )),
        Ok((other, text)) => HealOutcome::Failed(if text.is_empty() {
            format!("helper exited {other:?}")
        } else {
            format!("helper exited {other:?}: {text}")
        }),
        Err(err) => HealOutcome::Failed(format!("could not run the helper: {err}")),
    }
}

/// Drop the `0.0.0.0/0` routes that still point at `if_index`.
///
/// A crashed core leaves its default route behind; with `auto-route` the tunnel also sits at metric 0 beside
/// the physical NICs, so the stale route is not merely cosmetic — it keeps half the machine's traffic aimed
/// at an adapter whose tunnel no longer serves. It is deleted **before** the device, because the device can
/// refuse to go while a route still holds it. `route.exe` is used rather than `Remove-NetRoute`: the same
/// trimmed-module machine that lacks `Remove-NetAdapter` cannot be relied on to carry every `NetTCPIP` verb.
pub fn remove_stale_default_routes(if_index: u32) -> HealOutcome {
    if if_index == 0 {
        return HealOutcome::NotOurs;
    }
    let exe = system32("route.exe");
    let mut removed_any = false;
    for args in [
        vec!["delete", "0.0.0.0", "mask", "0.0.0.0", "if", &if_index.to_string()],
        vec!["delete", "0.0.0.0", "if", &if_index.to_string()],
    ] {
        let output = Command::new(&exe).args(&args).creation_flags(CREATE_NO_WINDOW).output();
        match output {
            Ok(out) if out.status.success() => {
                removed_any = true;
                break;
            }
            // A non-zero exit here means "no such route"; the second spelling gets its own chance.
            Ok(_) => continue,
            Err(err) => return HealOutcome::Failed(format!("could not run route.exe: {err}")),
        }
    }
    if removed_any {
        HealOutcome::Removed
    } else {
        HealOutcome::NotOurs
    }
}

fn system32(exe: &str) -> String {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string());
    format!("{root}\\System32\\{exe}")
}

fn run_powershell(script: &str) -> Result<(Option<i32>, String), String> {
    let output = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|err| err.to_string())?;
    let mut text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if text.is_empty() {
        text = String::from_utf8_lossy(&output.stderr).trim().to_string();
    }
    Ok((output.status.code(), text))
}

fn non_empty(text: &str, fallback: String) -> String {
    if text.is_empty() {
        fallback
    } else {
        text.to_string()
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
    fn another_products_tunnel_name_is_never_a_removal_candidate() {
        // `Tailscale Tunnel` is a real `SWD\WINTUN` device on the field machine: a config that names it would
        // otherwise aim our cleanup at Tailscale's adapter.
        for name in ["Tailscale", " tailscale ", "WireGuard", "zerotier", "OPENVPN"] {
            assert!(is_foreign_tunnel_name(name), "{name} must be foreign");
            assert_eq!(remove_stale_adapter(name), HealOutcome::NotOurs, "{name} must be refused");
        }
        assert!(!is_foreign_tunnel_name("Meta"));
        assert!(!is_foreign_tunnel_name("LocalEgress"));
    }

    #[test]
    fn a_zero_index_has_no_routes_to_remove() {
        assert_eq!(remove_stale_default_routes(0), HealOutcome::NotOurs);
    }

    #[test]
    fn the_outcome_sentences_name_the_action() {
        assert!(HealOutcome::Removed.describe().contains("removed"));
        assert!(HealOutcome::NotOurs.describe().contains("no stale"));
        assert!(HealOutcome::Failed("denied".to_string()).describe().contains("denied"));
    }
}
