//! M — service-side sampling of the controller for the live projection in `status.json`.
//!
//! The GUI never talks to the controller directly: it projects `StatusSnapshot.live`, which this module
//! fills only while the machine is in `taken-over`. A failed read leaves `up_bps`/`down_bps`/`active` as
//! `None` and names the reason; nothing is estimated and no old number is kept on screen.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use le_core::connections::summarize;
use le_core::controller::ControllerClient;
use le_core::fsx::local_stamp;
use le_core::status::StatusSnapshot;
use le_core::takeover::{LiveConnection, LiveSample};
use le_core::win::{adapter, route};
use le_core::{AppPaths, CoreKind, LocalEgressConfig};

/// One beat: 1 s. A dead controller times out in 700 ms so the heartbeat is never stalled (M5).
pub const SAMPLE_PERIOD: Duration = Duration::from_secs(1);
const CONTROLLER_TIMEOUT: Duration = Duration::from_millis(700);
/// Rate fallback only when `/traffic` is absent: measured cumulative-byte delta over the measured interval.
const MIN_DELTA_SECONDS: f64 = 0.5;

#[derive(Debug, Default)]
pub struct LiveSampler {
    totals: Option<(u64, u64, Instant)>,
}

impl LiveSampler {
    /// Called on every non-taken-over beat. No stale speed, connection or sample may survive (M1/M2).
    pub fn standby(&mut self, status: &mut StatusSnapshot) {
        self.totals = None;
        status.live.clear_for_standby();
    }

    /// One real sample from `GET /traffic` and `GET /connections`, plus the M3 evidence chain.
    pub fn sample(
        &mut self,
        paths: &AppPaths,
        settings: &LocalEgressConfig,
        status: &mut StatusSnapshot,
        stop: &AtomicBool,
        core: CoreKind,
    ) {
        if stop.load(Ordering::SeqCst) {
            return;
        }
        let stamp = local_stamp();
        self.evidence_chain(settings, status, &stamp, core);
        match ControllerClient::with_timeout(&paths.controller_file(), CONTROLLER_TIMEOUT) {
            Err(err) => self.degrade(status, &err.to_string()),
            Ok(client) => {
                let connections = client.get_connections().map_err(|e| e.to_string());
                let traffic = client.get_traffic().map_err(|e| e.to_string());
                match (connections, traffic) {
                    (Err(err), _) => self.degrade(status, &format!("GET /connections: {err}")),
                    (Ok(payload), traffic) => {
                        let summary = summarize(&payload);
                        let now = Instant::now();
                        let (up, down, source) = match traffic {
                            Ok((up, down)) => (up, down, "controller · /traffic"),
                            Err(err) => match self.totals {
                                Some((prev_down, prev_up, at))
                                    if now.duration_since(at).as_secs_f64() >= MIN_DELTA_SECONDS =>
                                {
                                    let secs = now.duration_since(at).as_secs_f64();
                                    self.totals = Some((summary.download_total, summary.upload_total, now));
                                    (
                                        measured_rate(summary.upload_total, prev_up, secs),
                                        measured_rate(summary.download_total, prev_down, secs),
                                        "controller · /connections 增量",
                                    )
                                }
                                _ => {
                                    self.totals = Some((summary.download_total, summary.upload_total, now));
                                    self.degrade(status, &format!("GET /traffic: {err}"));
                                    status.live.active = Some(summary.active);
                                    status.live.rows = recent_rows(&summary.rows);
                                    return;
                                }
                            },
                        };
                        self.totals = Some((summary.download_total, summary.upload_total, now));
                        status.live.source = source.to_string();
                        status.live.ok = true;
                        status.live.error.clear();
                        status.live.updated_at = stamp.clone();
                        status.live.up_bps = Some(up);
                        status.live.down_bps = Some(down);
                        status.live.active = Some(summary.active);
                        status.live.rows = recent_rows(&summary.rows);
                        status.live.push_sample(LiveSample { time: clock_time(&stamp), up, down });
                        // Exit IP/country is the last real probe reading, not a fresh 1 s controller field;
                        // the view labels it with the check timestamp (never as live traffic).
                        let fresh = status.audit.last.as_ref().filter(|_| !status.audit.expired);
                        status.live.exit_ip = fresh.map_or_else(String::new, |r| r.exit_ip.clone());
                        status.live.exit_country = fresh.map_or_else(String::new, |r| r.exit_country.clone());
                    }
                }
            }
        }
    }

    /// M3: adapter name + ifIndex, default-route owner, and the last verify verdict with its stamp.
    ///
    /// The device name comes from the core that is running ([`le_core::config::tun_device_name`]), not from
    /// `tun.adapter_name` in the config file: a fork run creates `LocalEgress-TUN` and never the mihomo-era
    /// `Meta`, so reading the config would report a healthy tunnel as absent and a leftover as ours.
    fn evidence_chain(
        &self,
        settings: &LocalEgressConfig,
        status: &mut StatusSnapshot,
        stamp: &str,
        core: CoreKind,
    ) {
        let device = le_core::config::tun_device_name(core, &settings.tun);
        let name = device.trim();
        let ours = adapter::find_by_name(name).ok().flatten();
        status.live.adapter_name = ours.as_ref().map_or_else(|| name.to_string(), |a| a.name.clone());
        status.live.adapter_if_index = ours.as_ref().map_or(0, |a| a.if_index);
        // v6.1.4: ask Windows for the longest-prefix-match route to public probe destinations instead of
        // filtering the table for `/0` or `/1` rows. clash-rs carries public IPv4 with split routes
        // (`0.0.0.0/5`, `8.0.0.0/7`, …) whose next hop is on-link `0.0.0.0`; the old table walk skipped those
        // rows and always named the leftover physical default row, which made an active tunnel look like
        // "not our tunnel". The probe answer is the route packets actually take; only a unanimous answer on
        // our adapter may be reported as ours.
        let probes = route::public_egress_probes().unwrap_or_default();
        let default_owner = describe_default_owner(ours.as_ref(), &probes, |index| {
            adapter::by_index(index).ok().flatten().map(|a| a.name)
        });
        status.live.default_route_owner = default_owner;
        status.live.verify_result = status.takeover.verify.clone();
        status.live.verify_at = if status.takeover.verify_at.is_empty() {
            stamp.to_string()
        } else {
            status.takeover.verify_at.clone()
        };
    }

    fn degrade(&mut self, status: &mut StatusSnapshot, reason: &str) {
        self.totals = None;
        status.live.ok = false;
        status.live.error = reason.to_string();
        status.live.source.clear();
        status.live.up_bps = None;
        status.live.down_bps = None;
        status.live.active = None;
        status.live.exit_ip.clear();
        status.live.exit_country.clear();
    }
}

fn measured_rate(total: u64, prev: u64, secs: f64) -> u64 {
    (total.saturating_sub(prev) as f64 / secs).round() as u64
}

/// `HH:MM:SS` out of the `YYYY-MM-DD HH:MM:SS` stamp the service writes.
///
/// The sample list is plotted by clock time only (M4: `curveSegments` splits on a second-level gap), so a
/// full stamp in `time` would leave every beat unparsable and the curve drawn as one isolated dot per second.
fn clock_time(stamp: &str) -> String {
    match stamp.split_once(' ') {
        Some((_, time)) if !time.trim().is_empty() => time.trim().to_string(),
        _ => stamp.trim().to_string(),
    }
}

/// Format the M3 route-owner sentence. Only a unanimous public-probe route on our adapter that is up is
/// allowed to say `our tunnel`; split answers and a route anywhere else are `not our tunnel`.
fn describe_default_owner(
    ours: Option<&adapter::AdapterInfo>,
    probes: &[route::PublicEgressProbe],
    adapter_name: impl Fn(u32) -> Option<String>,
) -> String {
    match route::unanimous_public_route(probes) {
        Some(probe) => {
            let index = probe.route.interface_index;
            let owner = adapter_name(index).unwrap_or_else(|| format!("ifIndex {index}"));
            let matches_ours = ours.is_some_and(|a| a.if_index == index && a.is_up);
            if matches_ours {
                format!("{owner} (ifIndex {index}) · our tunnel")
            } else {
                format!("{owner} (ifIndex {index}) · not our tunnel")
            }
        }
        None if probes.is_empty() => "no public route".to_string(),
        None => {
            let detail = probes
                .iter()
                .map(|probe| format!("{}→ifIndex {}", probe.destination, probe.route.interface_index))
                .collect::<Vec<_>>()
                .join(", ");
            format!("public routes disagree ({detail}) · not our tunnel")
        }
    }
}

fn recent_rows(rows: &[le_core::connections::ConnectionRow]) -> Vec<LiveConnection> {
    rows.iter()
        .take(le_core::takeover::MAX_LIVE_ROWS)
        .map(|row| LiveConnection {
            process: row.process.clone(),
            destination: row.destination.clone(),
            rule: row.rule.clone(),
            outbound: row.outbound.clone(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sample clock must match the plot's contract: `HH:MM:SS`, never the full stamp the service keeps
    /// for `live.updatedAt`, or every beat lands on an unparsable gap and the curve loses its line.
    #[test]
    fn sample_clock_is_hh_mm_ss() {
        assert_eq!(clock_time("2026-12-30 14:09:59"), "14:09:59");
        assert_eq!(clock_time("14:09:59"), "14:09:59");
        assert_eq!(clock_time(""), "");
    }

    #[test]
    fn rate_fallback_never_underflows_or_guesses() {
        assert_eq!(measured_rate(100, 200, 1.0), 0);
        assert_eq!(measured_rate(1500, 500, 2.0), 500);
    }

    #[test]
    fn route_owner_only_says_our_tunnel_when_public_probes_agree_on_our_adapter() {
        let ours = adapter::AdapterInfo {
            name: "LocalEgress-TUN".to_string(),
            description: "Wintun Userspace Tunnel".to_string(),
            guid: "{00000000-0000-0000-0000-000000000054}".to_string(),
            if_index: 54,
            is_up: true,
            is_wireless: false,
            ipv4: Some(std::net::Ipv4Addr::new(100, 99, 0, 1)),
            prefix_len: 30,
            gateway: None,
        };
        let probe = |destination: [u8; 4], if_index: u32, prefix_len: u8, gateway: &str| {
            route::PublicEgressProbe {
                destination: std::net::Ipv4Addr::from(destination),
                route: route::DefaultRoute {
                    interface_index: if_index,
                    gateway: gateway.parse().expect("gateway"),
                    prefix_len,
                },
            }
        };
        let both_ours = vec![
            probe([1, 1, 1, 1], 54, 5, "0.0.0.0"),
            probe([8, 8, 8, 8], 54, 5, "0.0.0.0"),
        ];
        let text = describe_default_owner(Some(&ours), &both_ours, |_| Some("LocalEgress-TUN".to_string()));
        assert_eq!(text, "LocalEgress-TUN (ifIndex 54) · our tunnel");

        let ethernet = vec![
            probe([1, 1, 1, 1], 9, 0, "192.0.2.1"),
            probe([8, 8, 8, 8], 9, 0, "192.0.2.1"),
        ];
        let text = describe_default_owner(Some(&ours), &ethernet, |_| Some("Physical NIC".to_string()));
        assert_eq!(text, "Physical NIC (ifIndex 9) · not our tunnel");

        let split = vec![
            probe([1, 1, 1, 1], 54, 5, "0.0.0.0"),
            probe([8, 8, 8, 8], 9, 0, "192.0.2.1"),
        ];
        let text = describe_default_owner(Some(&ours), &split, |_| Some("NIC".to_string()));
        assert!(text.ends_with("· not our tunnel"), "{text}");
        assert!(text.contains("disagree"), "{text}");
        assert_eq!(describe_default_owner(Some(&ours), &[], |_| None), "no public route");
    }

    #[test]
    fn recent_rows_are_bounded_to_the_agreed_count() {
        let rows: Vec<le_core::connections::ConnectionRow> = (0..40)
            .map(|i| le_core::connections::ConnectionRow { destination: format!("h{i}.test"), ..Default::default() })
            .collect();
        assert_eq!(recent_rows(&rows).len(), le_core::takeover::MAX_LIVE_ROWS);
    }
}
