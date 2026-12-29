//! j4.8 (2.3.2) — 强杀对面 TUN.
//!
//! The one place where this program removes something that is not its own. Everything here is built around the
//! three limits of the package:
//!
//! * **K1** the device is classified as `own` / `foreign` / `unknown` from at least two independent evidence
//!   classes; a single class only ever yields `unknown`, which is told and never offered. A shared friendly name
//!   (`Meta`) is deliberately *not* evidence: 2.3.1 field, our own tunnel and the other VPN's carry the same
//!   name, so a name match would point a removal at our own adapter.
//! * **K3** nothing runs without a recorded nod. This module has no timer of its own and no auto path; the
//!   supervisor only calls [`remove_device_by_id`] from a request that carries `decision=approved`.
//! * **K4/K6** success is decided by the PnP table, not by `pnputil`'s exit code (the 2.2.15 lesson), and the
//!   book ([`KillBook`]) keeps the per-device hourly cap and the post-execution cooldown across restarts.
//!
//! No process is ever touched: the removal is `pnputil /remove-device <instance id>` and nothing else (X7).

#![cfg(windows)]

use serde::{Deserialize, Serialize};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const EXIT_REMOVED: i32 = 0;
const EXIT_ALREADY_GONE: i32 = 3;
const EXIT_REMOVE_FAILED: i32 = 4;
const RELEASE_WAIT_MS: u32 = 8_000;

/// K6.3: after any strong-kill, the next offer waits this long.
pub const COOLDOWN_MS: u64 = 5 * 60 * 1000;
/// K6.2: at most this many kills per device fingerprint inside one hour.
pub const CAP_PER_HOUR: usize = 3;
const WINDOW_MS: u64 = 60 * 60 * 1000;

/// Descriptions that name another product outright. `wintun` / `meta tunnel` are absent on purpose: ours and
/// mihomo's are both "Wintun", so that word separates nothing.
const OTHER_PRODUCT_DESCRIPTIONS: [&str; 6] =
    ["tailscale", "wireguard", "zerotier", "openvpn", "sing-box", "clash-verge"];

/// One Wintun device node plus the adapter facts needed to classify it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TunDevice {
    pub instance_id: String,
    pub friendly_name: String,
    pub status: String,
    /// 0 when the PnP node has no adapter in the IP stack (the 2.2.15 gap).
    pub if_index: u32,
    pub description: String,
    pub addresses: Vec<String>,
}

/// One attempt's outcome, as the log line spells it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Removal {
    pub removed: bool,
    pub code: Option<i32>,
    pub waited_ms: u64,
    pub output: String,
    /// `gone` from the helper trailer: the PnP table said the node is no longer there.
    pub gone: bool,
}

/// Every Wintun device node on the machine, with its adapter index, description and IPv4 addresses.
///
/// The PnP view is the authority here for the same reason it is in `tun_heal`: a node outlives its adapter, and
/// a classification that only saw the adapter table would call a half-dead device "not there".
pub fn list_wintun_devices() -> Result<Vec<TunDevice>, String> {
    let script = "$ErrorActionPreference='SilentlyContinue'; \
         $devs = @(Get-PnpDevice -Class Net -ErrorAction SilentlyContinue | \
           Where-Object { $_.InstanceId -like 'SWD\\WINTUN\\*' }); \
         foreach ($d in $devs) { \
           $ada = @(Get-NetAdapter -ErrorAction SilentlyContinue | \
             Where-Object { $_.PnpDeviceID -ceq $d.InstanceId }); \
           $idx = 0; $desc = ''; $ips = ''; \
           if ($ada.Count -gt 0) { \
             $idx = [int]$ada[0].ifIndex; $desc = [string]$ada[0].InterfaceDescription; \
             $ips = (@(Get-NetIPAddress -InterfaceIndex $idx -ErrorAction SilentlyContinue | \
               Where-Object { $_.AddressFamily -eq 'IPv4' } | \
               ForEach-Object { $_.IPAddress }) -join ',') }; \
           \"$($d.InstanceId)|$($d.FriendlyName)|$($d.Status)|$idx|$desc|$ips\" }";
    let (_, text) = run_powershell(&script)?;
    let mut devices = Vec::new();
    for line in text.lines() {
        let mut parts = line.split('|');
        let Some(instance_id) = parts.next().map(str::trim) else { continue };
        if instance_id.is_empty() || !instance_id.to_ascii_uppercase().starts_with("SWD\\WINTUN\\") {
            continue;
        }
        devices.push(TunDevice {
            instance_id: instance_id.to_string(),
            friendly_name: parts.next().unwrap_or("").trim().to_string(),
            status: parts.next().unwrap_or("").trim().to_string(),
            if_index: parts.next().unwrap_or("").trim().parse().unwrap_or(0),
            description: parts.next().unwrap_or("").trim().to_string(),
            addresses: parts
                .next()
                .unwrap_or("")
                .split(',')
                .map(str::trim)
                .filter(|ip| !ip.is_empty())
                .map(str::to_string)
                .collect(),
        });
    }
    Ok(devices)
}

/// The interface indexes that currently hold a `0.0.0.0/0` route.
pub fn default_route_indexes() -> Vec<u32> {
    let script = "$ErrorActionPreference='SilentlyContinue'; \
         @(Get-NetRoute -DestinationPrefix '0.0.0.0/0') | ForEach-Object { $_.ifIndex }";
    let Ok((_, text)) = run_powershell(script) else { return Vec::new() };
    text.lines().filter_map(|line| line.trim().parse().ok()).collect()
}

/// Classify every device: `own`, `foreign`, or `unknown`.
///
/// * **Our core running ⇒ everything is `unknown`.** Two adapters can share one name, one description and one
///   default route (2.3.1 field: both `Meta`, both "Wintun Userspace Tunnel", both carrying `0.0.0.0/0`), and
///   nothing in the PnP view separates them. The classification then refuses to guess — the table says so and
///   no removal is offered. j4.8's whole field case (B1/B2) is the *other* state: the other VPN holds the
///   adapter so our core never started, which is exactly when the evidence classes do separate.
/// * the device-bound evidence classes are `name-not-ours`, `route-holds-default` and `desc-other-product`;
///   `foreign-holder` is the one **indirect** class, and it is only attached when it can be attributed to a
///   single device — see [`holder_is_attributable`]. Two of them must agree (K1.2), because any one alone is a
///   guess: a leftover of ours behind a stale route, a tailscale adapter on a machine with no holders at all, a
///   mihomo fork described as wireguard.
pub fn classify(
    devices: &[TunDevice],
    our_name: &str,
    core_running: bool,
    foreign_holders: usize,
    default_indexes: &[u32],
) -> Vec<le_core::audit::KillCandidate> {
    if core_running {
        return devices
            .iter()
            .map(|device| candidate(device, "unknown", vec!["own-core-running"]))
            .collect();
    }
    let holder_evidence = holder_is_attributable(devices.len(), foreign_holders);
    let ours = our_name.trim().to_ascii_lowercase();
    devices
        .iter()
        .map(|device| {
            let name = device.friendly_name.trim().to_ascii_lowercase();
            let name_is_ours = !ours.is_empty() && (name == ours || name == format!("{ours} tunnel"));
            let mut evidence: Vec<&str> = Vec::new();
            if !name_is_ours {
                evidence.push("name-not-ours");
            }
            if holder_evidence {
                evidence.push("foreign-holder");
            }
            if device.if_index != 0 && default_indexes.contains(&device.if_index) {
                evidence.push("route-holds-default");
            }
            let description = device.description.to_ascii_lowercase();
            if OTHER_PRODUCT_DESCRIPTIONS.iter().any(|product| description.contains(product)) {
                evidence.push("desc-other-product");
            }
            let class = if evidence.len() >= 2 { "foreign" } else { "unknown" };
            candidate(device, class, evidence)
        })
        .collect()
}

/// Whether the `foreign-holder` fact may be attached to a device (review 2, 2026-12-29).
///
/// `core_holders` answers a machine-wide question — "is a core of another install running" — not "which device
/// does it hold". Binding it to every device is how a two-adapter machine could read `name-not-ours` on one
/// device and a stranger's process as evidence against **the other** one. The attribution rule is deliberately
/// narrow: exactly one Wintun device exists, so the holder can only be holding that one. With two or more
/// devices the fact is worth nothing per device and is dropped; those devices must then be called by their own
/// device-bound evidence, or not at all.
pub fn holder_is_attributable(device_count: usize, foreign_holders: usize) -> bool {
    device_count == 1 && foreign_holders > 0
}

fn candidate(
    device: &TunDevice,
    class: &str,
    evidence: Vec<&str>,
) -> le_core::audit::KillCandidate {
    le_core::audit::KillCandidate {
        instance_id: device.instance_id.clone(),
        friendly_name: device.friendly_name.clone(),
        class: class.to_string(),
        evidence: evidence.join(","),
    }
}

/// The fingerprint K6.2 counts by: the friendly name, lowercased.
///
/// Not the instance id: a removed adapter comes back with a new `SWD\WINTUN\{…}` guid, so an id-based counter
/// would read "a different device" every time and the hourly cap would never hold.
pub fn fingerprint(device_name: &str) -> String {
    device_name.trim().to_ascii_lowercase()
}

/// Remove one device **by instance id** and wait for its PnP node to go.
///
/// The helper re-checks what it is about to delete: the id must still exist and must still be a Wintun node. A
/// device that vanished between the offer and the nod answers `already-gone`, which is a success for the caller
/// (the thing it wanted gone is gone) and is logged as such rather than as a failure.
pub fn remove_device_by_id(instance_id: &str) -> Removal {
    let id = instance_id.trim();
    if id.is_empty() {
        return Removal { output: "empty instance id".to_string(), ..Removal::default() };
    }
    let literal = id.replace('\'', "''");
    let script = format!(
        "$ErrorActionPreference='Stop'; \
         $id = '{literal}'; \
         $dev = @(Get-PnpDevice -Class Net -ErrorAction SilentlyContinue | \
           Where-Object {{ $_.InstanceId -ceq $id -and $_.InstanceId -like 'SWD\\WINTUN\\*' }}); \
         if ($dev.Count -eq 0) {{ \"pnputil=- gone=1 waited=0\"; exit {gone} }}; \
         $out = & \"$env:SystemRoot\\System32\\pnputil.exe\" /remove-device \"$id\" 2>&1; \
         $code = $LASTEXITCODE; \
         $sw = [Diagnostics.Stopwatch]::StartNew(); \
         while ($sw.ElapsedMilliseconds -lt {wait_ms}) {{ \
           $left = @(Get-PnpDevice -Class Net -ErrorAction SilentlyContinue | Where-Object {{ $_.InstanceId -ceq $id }}); \
           if ($left.Count -eq 0) {{ \
             \"pnputil=$code gone=1 waited=$($sw.ElapsedMilliseconds)\"; exit {removed} }}; \
           Start-Sleep -Milliseconds 250; \
         }}; \
         \"pnputil=$code gone=0 waited=$($sw.ElapsedMilliseconds) out=$(@($out) -join ' ')\"; exit {failed}",
        literal = literal,
        gone = EXIT_ALREADY_GONE,
        removed = EXIT_REMOVED,
        failed = EXIT_REMOVE_FAILED,
        wait_ms = RELEASE_WAIT_MS,
    );
    match run_powershell(&script) {
        Ok((code, text)) => {
            let mut removal = parse_trailer(&text);
            removal.code = removal.code.or(code);
            removal.removed = removal.gone;
            removal
        }
        Err(err) => Removal { output: format!("could not run the helper: {err}"), ..Removal::default() },
    }
}

/// True when the PnP table still carries the node. `None` when the question could not be asked — the caller
/// must then treat the removal as unproven rather than as done.
pub fn device_present(instance_id: &str) -> Option<bool> {
    let id = instance_id.trim().replace('\'', "''");
    if id.is_empty() {
        return Some(false);
    }
    let script = format!(
        "$ErrorActionPreference='SilentlyContinue'; \
         $left = @(Get-PnpDevice -Class Net -ErrorAction SilentlyContinue | Where-Object {{ $_.InstanceId -ceq '{id}' }}); \
         if ($left.Count -eq 0) {{ 'present=0' }} else {{ 'present=1' }}",
        id = id,
    );
    let (_, text) = run_powershell(&script).ok()?;
    let line = text.lines().rev().find(|line| line.contains("present="))?;
    line.split_whitespace()
        .find_map(|token| token.strip_prefix("present="))
        .map(|value| value == "1")
}

/// Read `pnputil=<code> gone=<0|1> waited=<ms> [out=…]`. A missing trailer leaves the fields empty rather than
/// inventing a zero — "the helper said nothing" is itself evidence (same rule as `tun_heal::parse_detail`).
fn parse_trailer(text: &str) -> Removal {
    let mut removal = Removal { output: text.trim().to_string(), ..Removal::default() };
    let Some(trailer) = text.lines().rev().find(|line| line.contains("pnputil=")) else {
        return removal;
    };
    for token in trailer.split_whitespace() {
        if let Some(code) = token.strip_prefix("pnputil=") {
            removal.code = code.parse().ok();
        } else if let Some(gone) = token.strip_prefix("gone=") {
            removal.gone = gone == "1";
        } else if let Some(waited) = token.strip_prefix("waited=") {
            removal.waited_ms = waited.parse().unwrap_or(0);
        } else if let Some(out) = token.strip_prefix("out=") {
            removal.output = out.to_string();
        }
    }
    removal
}

/// One executed strong-kill, as persisted.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct KillRun {
    pub device: String,
    pub fingerprint: String,
    /// Unix milliseconds of the execution's start.
    pub at_ms: u64,
    /// `ok` | `kill-failed` | `rolled-back` | `rollback-failed`.
    pub result: String,
}

/// The persisted book behind K6's two timers. `data/kill-state.json`; survives service restarts and is never
/// cleared by a reinstall of the tunnel (only by the cap window sliding past).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct KillBook {
    pub executions: Vec<KillRun>,
}

impl KillBook {
    pub fn load(path: &PathBuf) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str::<KillBook>(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &PathBuf) {
        if let Ok(bytes) = serde_json::to_vec_pretty(self) {
            let _ = le_core::fsx::atomic_write(path, &bytes);
        }
    }

    /// K6.3: any execution inside the cooldown window blocks the next offer, whatever the device.
    pub fn cooling(&self, now_ms: u64) -> bool {
        self.executions.iter().any(|run| now_ms.saturating_sub(run.at_ms) < COOLDOWN_MS)
    }

    /// K6.2: this device fingerprint has spent its hourly allowance.
    pub fn capped(&self, device_name: &str, now_ms: u64) -> bool {
        let key = fingerprint(device_name);
        let used = self
            .executions
            .iter()
            .filter(|run| run.fingerprint == key && now_ms.saturating_sub(run.at_ms) < WINDOW_MS)
            .count();
        used >= CAP_PER_HOUR
    }

    pub fn applied_this_hour(&self, device_name: &str, now_ms: u64) -> u32 {
        let key = fingerprint(device_name);
        self.executions
            .iter()
            .filter(|run| run.fingerprint == key && now_ms.saturating_sub(run.at_ms) < WINDOW_MS)
            .count() as u32
    }

    /// Record an execution and trim runs that fell out of the window (the file stays a book, not a diary).
    pub fn record(&mut self, device: &str, now_ms: u64, result: &str) {
        self.executions.push(KillRun {
            device: device.to_string(),
            fingerprint: fingerprint(device),
            at_ms: now_ms,
            result: result.to_string(),
        });
        self.executions.retain(|run| now_ms.saturating_sub(run.at_ms) < WINDOW_MS);
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn device(id: &str, name: &str, if_index: u32, desc: &str, addresses: &[&str]) -> TunDevice {
        TunDevice {
            instance_id: format!("SWD\\WINTUN\\{id}"),
            friendly_name: name.to_string(),
            status: "OK".to_string(),
            if_index,
            description: desc.to_string(),
            addresses: addresses.iter().map(|ip| ip.to_string()).collect(),
        }
    }

    #[test]
    fn a_running_own_core_stops_every_guess() {
        // Both adapters are `Meta`, both "Wintun Userspace Tunnel", both hold a default route. While our core
        // runs, nothing in the PnP view separates them, so the classification refuses to name either one.
        let devices = vec![
            device("a", "Meta", 12, "Wintun Userspace Tunnel", &["198.18.0.1"]),
            device("b", "Meta", 20, "Wintun Userspace Tunnel", &["198.18.0.2"]),
        ];
        let classified = classify(&devices, "Meta", true, 1, &[12, 20]);
        assert_eq!(classified[0].class, "unknown");
        assert_eq!(classified[1].class, "unknown");
        assert_eq!(classified[1].evidence, "own-core-running");
    }

    #[test]
    fn the_field_state_is_foreign_from_two_classes() {
        // The state j4.8 exists for: the other VPN holds the only Wintun device, so our core never started.
        let devices = vec![device("b", "Meta", 20, "Wintun Userspace Tunnel", &["198.18.0.2"])];
        let classified = classify(&devices, "Meta", false, 1, &[20]);
        assert_eq!(classified[0].class, "foreign");
        assert_eq!(classified[0].evidence, "foreign-holder,route-holds-default");
        assert_eq!(classified[0].instance_id, "SWD\\WINTUN\\b");
    }

    #[test]
    fn the_same_name_alone_never_makes_a_device_foreign() {
        // Our core is not running, no foreign core is alive, and no route is left: a lone leftover `Meta` is
        // `unknown` — told, never offered. A name match must never read as ownership or as a target.
        let devices = vec![device("b", "Meta", 20, "Wintun Userspace Tunnel", &["198.18.0.2"])];
        let classified = classify(&devices, "Meta", false, 0, &[]);
        assert_eq!(classified[0].class, "unknown");
        assert!(classified[0].evidence.is_empty());
    }

    #[test]
    fn a_single_evidence_class_is_unknown_and_never_foreign() {
        // A tunnel named by another product, described as a plain Wintun tunnel, with no live holder and no
        // route: only `name-not-ours` speaks. One class is a guess — `unknown`, told, never offered.
        let devices = vec![device("t", "Tailscale", 31, "Wintun Userspace Tunnel", &[])];
        let classified = classify(&devices, "Meta", false, 0, &[]);
        assert_eq!(classified[0].class, "unknown");
        assert_eq!(classified[0].evidence, "name-not-ours");
    }

    #[test]
    fn two_classes_on_a_foreign_device_are_enough() {
        let devices = vec![device("m", "Meta", 20, "Wintun Userspace Tunnel", &["198.18.0.2"])];
        assert_eq!(classify(&devices, "Meta", false, 2, &[20])[0].class, "foreign");
        assert_eq!(classify(&devices, "Meta", false, 0, &[20])[0].class, "unknown");
        assert_eq!(classify(&devices, "Meta", false, 2, &[])[0].class, "unknown");
    }

    #[test]
    fn a_holder_is_only_evidence_when_there_is_one_device_to_hold() {
        // Review 2 (2026-12-29): `core_holders` is a machine-wide fact, so it can only be attached when exactly
        // one Wintun device exists. Otherwise a stranger's process would count against an unrelated adapter.
        assert!(holder_is_attributable(1, 1));
        assert!(!holder_is_attributable(2, 1));
        assert!(!holder_is_attributable(3, 2));
        assert!(!holder_is_attributable(1, 0));
    }

    #[test]
    fn two_devices_never_reach_foreign_on_a_machine_wide_holder() {
        // Two adapters, one foreign core running, both behind a default route. Neither device may use the
        // holder, so each has at most one class of its own → `unknown`. This is the misfire the review named:
        // before the fix, both would have been `foreign` and the card would have offered the wrong one.
        let devices = vec![
            device("a", "Meta", 12, "Wintun Userspace Tunnel", &["198.18.0.1"]),
            device("b", "Meta", 20, "Wintun Userspace Tunnel", &["198.18.0.2"]),
        ];
        let classified = classify(&devices, "Meta", false, 1, &[12, 20]);
        assert_eq!(classified[0].class, "unknown");
        assert_eq!(classified[1].class, "unknown");
        assert_eq!(classified[1].evidence, "route-holds-default");
        // …while the same machine with two device-bound classes on one device still reads `foreign`.
        let mixed = vec![
            device("a", "Tailscale", 31, "Tailscale Tunnel", &[]),
            device("b", "Meta", 20, "Wintun Userspace Tunnel", &[]),
        ];
        let classified = classify(&mixed, "Meta", false, 1, &[]);
        assert_eq!(classified[0].class, "foreign");
        assert_eq!(classified[0].evidence, "name-not-ours,desc-other-product");
        assert_eq!(classified[1].class, "unknown");
    }

    #[test]
    fn the_same_holder_counts_once_it_is_the_only_device() {
        // The field shape (B1): one `Meta` node, one foreign core, the default route through it → two classes.
        let devices = vec![device("m", "Meta", 20, "Wintun Userspace Tunnel", &[])];
        let classified = classify(&devices, "Meta", false, 1, &[20]);
        assert_eq!(classified[0].class, "foreign");
        assert_eq!(classified[0].evidence, "foreign-holder,route-holds-default");
    }

    #[test]
    fn a_named_other_product_adapter_is_never_mistaken_for_our_tunnel() {
        let devices = vec![device("t", "WireGuard", 31, "WireGuard Tunnel", &[])];
        let classified = classify(&devices, "Meta", false, 1, &[31]);
        assert_eq!(classified[0].class, "foreign");
        assert!(classified[0].evidence.contains("desc-other-product"));
    }

    #[test]
    fn the_book_blocks_a_second_run_for_five_minutes() {
        let mut book = KillBook::default();
        let start = 1_000_000;
        assert!(!book.cooling(start));
        book.record("Meta", start, "ok");
        assert!(book.cooling(start + COOLDOWN_MS - 1));
        assert!(!book.cooling(start + COOLDOWN_MS));
    }

    #[test]
    fn the_book_caps_three_runs_per_hour_per_fingerprint() {
        let mut book = KillBook::default();
        let now = 10_000_000;
        // Old runs fall out of the window; the counter is not a permanent ban.
        book.executions.push(KillRun {
            device: "Meta".to_string(),
            fingerprint: "meta".to_string(),
            at_ms: now - WINDOW_MS - 1,
            result: "ok".to_string(),
        });
        assert_eq!(book.applied_this_hour("meta", now), 0);
        for _ in 0..CAP_PER_HOUR {
            book.record("Meta", now, "ok");
        }
        assert!(book.capped("META", now));
        assert!(!book.capped("Meta Tunnel", now));
    }

    #[test]
    fn the_trailer_reads_like_the_heal_one() {
        let removal = parse_trailer("pnputil=0 gone=1 waited=812");
        assert!(removal.gone);
        assert_eq!(removal.code, Some(0));
        assert_eq!(removal.waited_ms, 812);
        let silent = parse_trailer("nothing at all");
        assert_eq!(silent.code, None);
        assert!(!silent.gone);
    }

    #[test]
    fn the_book_keeps_its_windows_across_a_restart() {
        let dir = std::env::temp_dir().join("le-kill-book");
        std::fs::create_dir_all(&dir).ok();
        let path = PathBuf::from(dir.join("kill-state.json"));
        let mut book = KillBook::default();
        book.record("Meta", 5_000, "ok");
        book.save(&path);
        let loaded = KillBook::load(&path);
        assert_eq!(loaded.executions.len(), 1);
        assert_eq!(loaded.executions[0].fingerprint, "meta");
        assert!(loaded.cooling(5_100));
        std::fs::remove_file(&path).ok();
    }
}
