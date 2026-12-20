//! The tray icon as a status light.
//!
//! One glance should answer "is my traffic going through the take-over right now". Three colours, no new
//! state: green when the tunnel is up and healthy, amber when something is deliberately degraded (hotspot
//! compatibility, a blocked recovery, an unreachable upstream), grey when nothing is being taken over.
//!
//! The decision is a pure function of `status.json` plus the config's `tun.enabled`, so it is tested without
//! a window; the poller only diffs the result and calls `set_icon` / `set_tooltip` when the look changes.

use std::sync::Mutex;
use std::time::Duration;

use le_core::{AppPaths, LocalEgressConfig, StatusSnapshot};
use tauri::image::Image;
use tauri::AppHandle;

/// How often the snapshot is re-read. The service rewrites it about once per second; the tray is a light,
/// not an instrument, so a slower cadence is enough and costs nothing.
pub const POLL: Duration = Duration::from_secs(2);

/// carrying traffic.
pub const GREEN: (u8, u8, u8) = (0x10, 0xB9, 0x81);
/// hotspot compatible / recovery blocked / degraded.
pub const AMBER: (u8, u8, u8) = (0xF5, 0x9E, 0x0B);
/// paused / stopped / not carrying traffic.
pub const GRAY: (u8, u8, u8) = (0x9C, 0xA3, 0xAF);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lamp {
    Green,
    Amber,
    Gray,
}

impl Lamp {
    pub fn rgb(self) -> (u8, u8, u8) {
        match self {
            Self::Green => GREEN,
            Self::Amber => AMBER,
            Self::Gray => GRAY,
        }
    }

    /// The colour name, for test output only: nothing in the running app needs to print it.
    #[cfg(test)]
    pub fn name(self) -> &'static str {
        match self {
            Self::Green => "green",
            Self::Amber => "amber",
            Self::Gray => "gray",
        }
    }
}

/// What the tray should look like right now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayLook {
    pub lamp: Lamp,
    /// `LocalEgress · <state>`; the second half is the honest reason, never a generic "error".
    pub tooltip: String,
}

fn look_of(lamp: Lamp, state: impl AsRef<str>) -> TrayLook {
    TrayLook { lamp, tooltip: format!("LocalEgress · {}", state.as_ref()) }
}

/// Decide the lamp.
///
/// Order matters and mirrors how the service states its own situation:
/// * no snapshot / not running / paused → grey, because nothing is being taken over;
/// * hotspot compatibility → amber **before** `adapter`, which the service forces to `false` in that mode by
///   design: reading that as "not carrying traffic" grey would call a working state a fault;
/// * blocked recovery → amber;
/// * TUN adapter not up → grey (not carrying traffic);
/// * adapter up but health or upstream down → amber (degraded), with the failing half named;
/// * otherwise green.
pub fn look(status: Option<&StatusSnapshot>, tun_enabled: bool) -> TrayLook {
    let Some(status) = status else {
        return look_of(Lamp::Gray, "not carrying traffic · no service status");
    };
    let running = if status.service.is_empty() {
        status.mihomo_pid != 0
    } else {
        status.service.eq_ignore_ascii_case("running")
    };
    if !running {
        let word = if status.service.is_empty() { "service not running" } else { status.service.as_str() };
        return look_of(Lamp::Gray, format!("stopped · {word}"));
    }
    if status.hotspot_compat {
        return look_of(Lamp::Amber, "hotspot compatible · phone traffic uses this machine's port");
    }
    if !tun_enabled {
        return look_of(Lamp::Gray, "paused · not carrying this machine's traffic");
    }
    if status.recovery_is_blocked() {
        let reason = status.recovery_blocked_reason.trim();
        return look_of(
            Lamp::Amber,
            if reason.is_empty() { "recovery blocked".to_string() } else { format!("recovery blocked · {reason}") },
        );
    }
    if !status.adapter {
        return look_of(Lamp::Gray, "not carrying traffic · TUN not ready");
    }
    match (status.upstream, status.health) {
        (true, true) => look_of(Lamp::Green, "carrying traffic"),
        (false, true) => look_of(Lamp::Amber, "degraded · upstream unreachable"),
        (true, false) => look_of(Lamp::Amber, "degraded · health probe failed"),
        (false, false) => look_of(Lamp::Amber, "degraded · upstream unreachable, health probe failed"),
    }
}

/// A 32×32 ring in `rgb`, anti-aliased at the two edges. Drawn rather than shipped so the repository carries
/// no binary blobs and the three states cannot drift apart.
pub fn ring(rgb: (u8, u8, u8)) -> Image<'static> {
    const SIZE: u32 = 32;
    const OUTER: f32 = 14.0;
    const INNER: f32 = 5.5;
    let center = (SIZE as f32 - 1.0) / 2.0;
    let mut rgba = vec![0u8; (SIZE * SIZE * 4) as usize];
    for y in 0..SIZE {
        for x in 0..SIZE {
            let dx = x as f32 - center;
            let dy = y as f32 - center;
            let distance = (dx * dx + dy * dy).sqrt();
            let coverage = (OUTER - distance).clamp(0.0, 1.0) * (distance - INNER).clamp(0.0, 1.0);
            if coverage <= 0.0 {
                continue;
            }
            let index = ((y * SIZE + x) * 4) as usize;
            rgba[index] = rgb.0;
            rgba[index + 1] = rgb.1;
            rgba[index + 2] = rgb.2;
            rgba[index + 3] = (coverage * 255.0) as u8;
        }
    }
    Image::new_owned(rgba, SIZE, SIZE)
}

/// Read the two inputs the decision needs, tolerating a missing or half-written file.
fn read_inputs(paths: &AppPaths) -> (Option<StatusSnapshot>, bool) {
    let status = std::fs::read_to_string(paths.status_file())
        .ok()
        .and_then(|text| StatusSnapshot::from_json(&text).ok());
    // A config that cannot be read is treated as "TUN enabled": the lamp should not claim "paused" because a file
    // was momentarily unreadable.
    let tun_enabled = std::fs::read_to_string(paths.config_file())
        .ok()
        .and_then(|text| LocalEgressConfig::from_json(&text).ok())
        .map(|cfg| cfg.tun.enabled)
        .unwrap_or(true);
    (status, tun_enabled)
}

/// Poll `status.json` and keep the tray icon and tooltip in step with it.
///
/// The first look is pushed before the loop starts, straight from the file on disk: the icon is created by the
/// caller without a tooltip, so this is the only string the shell ever receives and no stale placeholder can
/// linger next to the real one. After that only a *changed* look is pushed — `set_icon` rebuilds the shell
/// icon, and doing that every two seconds for a steady state would flicker the notification area for nothing.
pub fn spawn(app: AppHandle, paths: AppPaths) {
    let last: Mutex<Option<TrayLook>> = Mutex::new(None);
    std::thread::spawn(move || {
        let push = |wanted: TrayLook| {
            let changed = match last.lock() {
                Ok(mut guard) => {
                    if guard.as_ref() == Some(&wanted) {
                        false
                    } else {
                        *guard = Some(wanted.clone());
                        true
                    }
                }
                Err(poisoned) => {
                    let mut guard = poisoned.into_inner();
                    *guard = Some(wanted.clone());
                    true
                }
            };
            if !changed {
                return true;
            }
            let Some(tray) = app.tray_by_id("main") else { return false };
            let _ = tray.set_icon(Some(ring(wanted.lamp.rgb())));
            let _ = tray.set_tooltip(Some(wanted.tooltip.as_str()));
            true
        };

        let (status, tun_enabled) = read_inputs(&paths);
        if !push(look(status.as_ref(), tun_enabled)) {
            return;
        }
        loop {
            std::thread::sleep(POLL);
            let (status, tun_enabled) = read_inputs(&paths);
            if !push(look(status.as_ref(), tun_enabled)) {
                return;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(pairs: &[(&str, bool)]) -> StatusSnapshot {
        let mut status = StatusSnapshot { service: "running".to_string(), mihomo_pid: 4242, ..StatusSnapshot::default() };
        for (field, value) in pairs {
            match *field {
                "adapter" => status.adapter = *value,
                "health" => status.health = *value,
                "upstream" => status.upstream = *value,
                "hotspot_compat" => status.hotspot_compat = *value,
                "recovery_blocked" => status.recovery_blocked = *value,
                _ => unreachable!("unknown field {field}"),
            }
        }
        status
    }

    #[test]
    fn a_healthy_takeover_is_green() {
        let status = snapshot(&[("adapter", true), ("health", true), ("upstream", true)]);
        let seen = look(Some(&status), true);
        assert_eq!(seen.lamp, Lamp::Green, "{seen:?}");
        assert_eq!(seen.tooltip, "LocalEgress · carrying traffic");
        assert_eq!(seen.lamp.rgb(), (0x10, 0xB9, 0x81));
    }

    #[test]
    fn hotspot_compatibility_is_amber_even_though_the_tun_is_down_by_design() {
        // In hotspot mode the service reports `adapter = false`; that is the mode working, not a fault.
        let status = snapshot(&[("adapter", false), ("hotspot_compat", true)]);
        let seen = look(Some(&status), true);
        assert_eq!(seen.lamp, Lamp::Amber, "{seen:?}");
        assert!(seen.tooltip.contains("hotspot compatible"), "{}", seen.tooltip);
    }

    #[test]
    fn a_blocked_recovery_is_amber_and_quotes_the_reason() {
        let mut status = snapshot(&[("adapter", true), ("health", true), ("upstream", true)]);
        status.recovery_blocked = true;
        status.recovery_blocked_reason = "TUN state unknown".to_string();
        let seen = look(Some(&status), true);
        assert_eq!(seen.lamp, Lamp::Amber, "{seen:?}");
        assert!(seen.tooltip.contains("TUN state unknown"), "{}", seen.tooltip);
    }

    #[test]
    fn degradation_names_which_half_failed() {
        let upstream_down = snapshot(&[("adapter", true), ("health", true), ("upstream", false)]);
        let first = look(Some(&upstream_down), true);
        assert_eq!(first.lamp, Lamp::Amber);
        assert!(first.tooltip.contains("upstream unreachable"), "{}", first.tooltip);

        let health_down = snapshot(&[("adapter", true), ("health", false), ("upstream", true)]);
        let second = look(Some(&health_down), true);
        assert_eq!(second.lamp, Lamp::Amber);
        assert!(second.tooltip.contains("health probe failed"), "{}", second.tooltip);
    }

    #[test]
    fn paused_stopped_and_untaken_over_are_grey() {
        let healthy = snapshot(&[("adapter", true), ("health", true), ("upstream", true)]);
        let paused = look(Some(&healthy), false);
        assert_eq!(paused.lamp, Lamp::Gray, "{paused:?}");
        assert!(paused.tooltip.contains("paused"), "{}", paused.tooltip);

        let mut stopped = healthy.clone();
        stopped.service = "stopped".to_string();
        let seen = look(Some(&stopped), true);
        assert_eq!(seen.lamp, Lamp::Gray, "{seen:?}");
        assert!(seen.tooltip.contains("stopped"), "{}", seen.tooltip);

        let no_tun = snapshot(&[("adapter", false), ("health", false), ("upstream", true)]);
        let seen = look(Some(&no_tun), true);
        assert_eq!(seen.lamp, Lamp::Gray, "{seen:?}");
        assert!(seen.tooltip.contains("not carrying traffic"), "{}", seen.tooltip);

        let missing = look(None, true);
        assert_eq!(missing.lamp, Lamp::Gray);
        assert!(missing.tooltip.contains("not carrying traffic"), "{}", missing.tooltip);
    }

    #[test]
    fn an_old_snapshot_without_a_service_word_falls_back_to_the_core_pid() {
        let mut status = snapshot(&[("adapter", true), ("health", true), ("upstream", true)]);
        status.service = String::new();
        assert_eq!(look(Some(&status), true).lamp, Lamp::Green);
        status.mihomo_pid = 0;
        assert_eq!(look(Some(&status), true).lamp, Lamp::Gray);
    }

    #[test]
    fn the_three_rings_are_32_square_and_fully_transparent_at_the_corners() {
        for lamp in [Lamp::Green, Lamp::Amber, Lamp::Gray] {
            let icon = ring(lamp.rgb());
            assert_eq!(icon.width(), 32);
            assert_eq!(icon.height(), 32);
            let rgba = icon.rgba();
            assert_eq!(rgba.len(), 32 * 32 * 4);
            assert_eq!(rgba[3], 0, "the top-left corner is outside the ring");
            // The ring's own colour lands in the middle of its band (x = 3 is inside the stroke).
            let mid = ((16 * 32) + 3) * 4;
            assert_eq!((rgba[mid], rgba[mid + 1], rgba[mid + 2]), lamp.rgb(), "{:?}", lamp.name());
        }
    }
}
