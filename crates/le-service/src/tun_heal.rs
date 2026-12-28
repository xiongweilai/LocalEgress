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
//! **The exit code is not the result.** The field run of 2.2.15 proved it: `pnputil` reported success
//! (setupapi logged `Query-and-Remove succeeded`, `[Exit status: SUCCESS]`) one second before mihomo failed
//! the create with "file already exists", because a device node that is gone from the IP stack is not a name
//! the Wintun driver has released yet. Cleanup therefore deletes, then **polls the PnP table until the
//! instance id is really gone**, and only then reports success.
//!
//! **A live holder is not ours to kill.** If another product's `mihomo.exe` (anything outside this install's
//! `bin\mihomo`) is running, that process owns the Wintun session and the name stays taken no matter how often
//! the device node is removed — the second field run showed a third-party watchdog deleting every
//! `SWD\WINTUN\*` device and restarting its own core every few seconds. In that case the caller must refuse
//! to start and name the holder; it must never kill it.

use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;

/// `CREATE_NO_WINDOW` — the service must never flash a console on a user's desktop.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Exit codes the helper scripts use to tell the outcomes apart.
const EXIT_REMOVED: i32 = 0;
const EXIT_NOT_MINE: i32 = 3;
const EXIT_REMOVE_FAILED: i32 = 4;

/// How long one removal may take to make the device node disappear. The Wintun driver releases a name within
/// a couple of seconds on the field machine; eight is generous without turning a failed start into a hang.
const RELEASE_WAIT_MS: u32 = 8_000;

/// Tunnel names that belong to other products. A config that names one of these is refused before any script
/// runs: the friendly name of a Tailscale Wintun device is literally `Tailscale Tunnel`, so a user who typed
/// that into our own TUN field would otherwise aim our cleanup at another product's adapter.
const FOREIGN_TUNNEL_NAMES: [&str; 4] = ["tailscale", "wireguard", "zerotier", "openvpn"];

/// One `SWD\WINTUN` device node carrying our tunnel name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WintunDevice {
    pub instance_id: String,
    pub friendly_name: String,
    pub status: String,
}

/// Result of one targeted cleanup attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HealOutcome {
    /// The adapter was removed **and the device node is confirmed gone**; the next core start gets a clean
    /// Wintun create.
    Removed,
    /// No such adapter, or it is not this project's stale Wintun remnant. Nothing was touched.
    NotOurs,
    /// The adapter matched but the device node is still there; the string is the helper's own message.
    Failed(String),
}

impl HealOutcome {
    pub fn describe(&self) -> String {
        match self {
            Self::Removed => "stale adapter removed and the device node is gone".to_string(),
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

/// True when `process_path` is a core that belongs to some install **other than** `root`.
///
/// The comparison is on the directory, never on the image name: another product's `mihomo.exe` in its own
/// folder is exactly the holder this module refuses to kill, while this install's own core is handled by the
/// supervisor's reap. An unreadable path counts as foreign — refusing is always safer than deleting a device a
/// stranger is using.
pub fn is_foreign_core_path(process_path: &str, root: &Path) -> bool {
    let path = process_path.trim().replace('/', "\\").to_ascii_lowercase();
    if path.is_empty() {
        return true;
    }
    let ours = root.join("bin").join("mihomo").to_string_lossy().replace('/', "\\").to_ascii_lowercase();
    !path.starts_with(&format!("{ours}\\"))
}

/// Enumerate the Wintun device node carrying `tun_name` (`<name>` or `<name> Tunnel`), if one exists.
///
/// This is the **PnP** view, which stays populated while the IP stack has already stopped showing the adapter.
/// That gap is what made 2.2.15 spawn cores into "file already exists" four times in a row: the heal asked the
/// adapter table, saw nothing, and called the machine clean.
pub fn find_wintun_device(tun_name: &str) -> Result<Option<WintunDevice>, String> {
    let name = tun_name.trim();
    if name.is_empty() || is_foreign_tunnel_name(name) {
        return Ok(None);
    }
    let literal = name.replace('\'', "''");
    let script = format!(
        "$ErrorActionPreference='Stop'; \
         $n = '{literal}'; \
         $dev = @(Get-PnpDevice -Class Net -ErrorAction SilentlyContinue | \
           Where-Object {{ $_.InstanceId -like 'SWD\\WINTUN\\*' -and ($_.FriendlyName -ceq $n -or $_.FriendlyName -ceq ($n + ' Tunnel')) }}); \
         if ($dev.Count -eq 0) {{ exit 0 }}; \
         \"$($dev[0].InstanceId)|$($dev[0].FriendlyName)|$($dev[0].Status)\"",
        literal = literal,
    );
    let (_, text) = run_powershell(&script)?;
    // The helper prints one trailer line; a warning on stderr is kept for the message, so take the last
    // non-empty one rather than assuming the whole stdout is the payload.
    let last = text.lines().rev().find(|line| !line.trim().is_empty()).unwrap_or("");
    let mut parts = last.split('|');
    let instance_id = parts.next().unwrap_or("").trim().to_string();
    if instance_id.is_empty() {
        return Ok(None);
    }
    Ok(Some(WintunDevice {
        instance_id,
        friendly_name: parts.next().unwrap_or("").trim().to_string(),
        status: parts.next().unwrap_or("").trim().to_string(),
    }))
}

/// Every running `mihomo.exe` whose image lives outside `root`, as `pid <n> — <path>`.
///
/// A foreign core holds a Wintun session: the name stays taken and the create fails with "file already exists"
/// even after the device node was removed. The supervisor refuses to start in that state and names these
/// processes; killing them is the user's decision, never this program's.
pub fn foreign_core_holders(root: &Path) -> Vec<String> {
    let script = "$ErrorActionPreference='SilentlyContinue'; \
         Get-CimInstance Win32_Process -Filter \"Name='mihomo.exe'\" | \
           ForEach-Object { \"$($_.ProcessId)|$($_.ExecutablePath)\" }";
    let Ok((_, text)) = run_powershell(script) else {
        return Vec::new();
    };
    text
        .lines()
        .filter_map(|line| {
            let (pid, path) = line.split_once('|')?;
            let pid = pid.trim();
            if pid.is_empty() {
                return None;
            }
            let path = path.trim();
            if !is_foreign_core_path(path, root) {
                return None;
            }
            Some(format!("pid {pid} — {}", if path.is_empty() { "(path unavailable)" } else { path }))
        })
        .collect()
}

/// Delete the stale Wintun adapter that carries `tun_name`, then wait for its device node to disappear.
///
/// The name is interpolated as a PowerShell single-quoted literal with every inner quote doubled, so a name
/// from a hand-edited `localegress.json` can never break out of the string. Identity is re-checked inside the
/// helper: device class, instance prefix, exact friendly name, and — **only when the adapter table still shows
/// the name** — a tunnel driver description.
///
/// The adapter table is allowed to be empty here. That is precisely the state the field run kept landing in:
/// the PnP node outlives the IP-stack adapter, so demanding an `Up` adapter meant the one removal that could
/// have fixed it answered "not mine" and the core was spawned into the same wall. The PnP match (class Net,
/// `SWD\WINTUN\*`, exact `<name>` / `<name> Tunnel`) is already proof of ownership; a *present* adapter with a
/// non-tunnel description still refuses, so a physical NIC that merely shares the name is never touched.
pub fn remove_stale_adapter(tun_name: &str) -> HealOutcome {
    let name = tun_name.trim();
    if name.is_empty() {
        return HealOutcome::NotOurs;
    }
    if is_foreign_tunnel_name(name) {
        return HealOutcome::NotOurs;
    }
    let literal = name.replace('\'', "''");
    // `pnputil`'s exit code is captured for the failure message only; success is decided by the PnP table.
    let script = format!(
        "$ErrorActionPreference='Stop'; \
         $n = '{literal}'; \
         $dev = @(Get-PnpDevice -Class Net -ErrorAction SilentlyContinue | \
           Where-Object {{ $_.InstanceId -like 'SWD\\WINTUN\\*' -and ($_.FriendlyName -ceq $n -or $_.FriendlyName -ceq ($n + ' Tunnel')) }}); \
         if ($dev.Count -eq 0) {{ exit {not_mine} }}; \
         $ada = @(Get-NetAdapter -ErrorAction SilentlyContinue | Where-Object {{ $_.Name -ceq $n }}); \
         if ($ada.Count -gt 0 -and $ada[0].InterfaceDescription -notmatch '(?i)(wintun|meta tunnel)') {{ exit {not_mine} }}; \
         $id = $dev[0].InstanceId; \
         $out = & \"$env:SystemRoot\\System32\\pnputil.exe\" /remove-device \"$id\" 2>&1; \
         $code = $LASTEXITCODE; \
         $sw = [Diagnostics.Stopwatch]::StartNew(); \
         while ($sw.ElapsedMilliseconds -lt {wait_ms}) {{ \
           $left = @(Get-PnpDevice -Class Net -ErrorAction SilentlyContinue | Where-Object {{ $_.InstanceId -ceq $id }}); \
           if ($left.Count -eq 0) {{ exit {removed} }}; \
           Start-Sleep -Milliseconds 250; \
         }}; \
         \"pnputil exited $code: $($out -join ' '); device $id is still enumerated after {wait_ms} ms\"; exit {failed}",
        literal = literal,
        not_mine = EXIT_NOT_MINE,
        removed = EXIT_REMOVED,
        failed = EXIT_REMOVE_FAILED,
        wait_ms = RELEASE_WAIT_MS,
    );

    match run_powershell(&script) {
        Ok((Some(EXIT_REMOVED), _)) => HealOutcome::Removed,
        Ok((Some(EXIT_NOT_MINE), _)) => HealOutcome::NotOurs,
        Ok((Some(EXIT_REMOVE_FAILED), text)) => HealOutcome::Failed(non_empty(
            &text,
            format!("the device node outlived {RELEASE_WAIT_MS} ms without a message"),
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
    use std::path::PathBuf;

    fn root() -> PathBuf {
        PathBuf::from("C:\\ProgramData\\LocalEgress")
    }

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
            assert_eq!(find_wintun_device(name).expect("refused, no script"), None);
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
        assert!(HealOutcome::Removed.describe().contains("device node is gone"));
        assert!(HealOutcome::NotOurs.describe().contains("no stale"));
        assert!(HealOutcome::Failed("denied".to_string()).describe().contains("denied"));
    }

    #[test]
    fn our_own_core_is_not_a_foreign_holder_and_everyone_elses_is() {
        let ours = "C:\\ProgramData\\LocalEgress\\bin\\mihomo\\mihomo.exe";
        assert!(!is_foreign_core_path(ours, &root()));
        assert!(!is_foreign_core_path(&ours.replace('\\', "/"), &root()), "slash spelling is the same path");
        assert!(!is_foreign_core_path(&ours.to_ascii_uppercase(), &root()), "case is not identity");
        // The field machine's second product: same image name, its own folder.
        assert!(is_foreign_core_path("D:\\OtherTunnel\\mihomo\\mihomo.exe", &root()));
        // A sibling directory that merely starts with our name is still foreign.
        assert!(is_foreign_core_path("C:\\ProgramData\\LocalEgress-old\\bin\\mihomo\\mihomo.exe", &root()));
        // Nothing readable: refusing is the safe answer.
        assert!(is_foreign_core_path("", &root()));
        assert!(is_foreign_core_path("   ", &root()));
    }
}
