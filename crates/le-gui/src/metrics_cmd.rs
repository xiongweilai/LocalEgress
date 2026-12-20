//! The 24 h quality window: a 15 s sampler that lives in the window process.
//!
//! What it measures, and why each number is defensible:
//!
//! - **online** — the controller answered *and* `status.json` says `leasePhase=ACTIVE`. A controller
//!   that answers while the lease is releasing is not "online" for the user's traffic.
//! - **latency** — the wall time of `GET /configs`. It is the only round trip that is always allowed
//!   and it is the same call the supervisor makes, so a slow controller shows up here first.
//! - **active / proxy_pct** — from `GET /connections`, aggregated by `le-core::connections`.
//!
//! The sampler is a plain thread with a 15 s sleep: no subprocess, no timer wheel, no async runtime.
//! It stops when the window closes, which the view states plainly instead of drawing a straight line
//! across the gap. Samples are also appended to `data\metrics\quality-YYYYMMDD-HH.jsonl` so a restart
//! can still show the last hour; the ring buffer holds exactly 24 h and the file count is capped.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use le_core::connections::ConnectionsSummary;
use le_core::controller::ControllerClient;
use le_core::metrics::{
    self, QualityEvent, Sample, DEGRADED_MS, MAX_FILES, MAX_SAMPLES, SAMPLE_SECONDS,
    WINDOW_SECONDS,
};
use le_core::{AppPaths, StatusSnapshot};
use serde::Serialize;

/// The 24 h strip is drawn as 96 cells, 15 minutes each: one cell per hour would paint a whole hour
/// red for a 49 s outage, which reads as health, not as an event.
pub const BAR_SLOTS: usize = 96;

/// One point of the chart. `state` uses the same vocabulary as the status bar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QualityPoint {
    pub epoch: u64,
    pub latency_ms: u32,
    pub state: String,
    pub active: u32,
}

/// An interruption as the table shows it: when it started, how long, and the reason recorded then.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QualityEventDto {
    pub start: String,
    pub seconds: u64,
    pub reason: String,
}

/// Everything the Quality view needs, computed once per poll.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QualityDto {
    pub checked_at: String,
    /// First sample in the window, empty when nothing has been sampled yet.
    pub since: String,
    pub samples: usize,
    pub sample_seconds: u64,
    pub window_seconds: u64,
    pub online_pct: f64,
    pub avg_latency_ms: u32,
    pub interruptions: u32,
    pub proxy_pct: u32,
    /// 24 slots, oldest → newest: `none` | `ok` | `degraded` | `down`.
    pub bar: Vec<String>,
    pub points: Vec<QualityPoint>,
    pub events: Vec<QualityEventDto>,
    pub degraded_ms: u32,
    pub metrics_dir: String,
    pub files: usize,
    pub max_files: usize,
    /// Where the numbers come from, in one sentence the view prints under the title.
    pub note: String,
}

struct Inner {
    samples: VecDeque<Sample>,
    /// Last epoch that went to disk, so a 15 s cadence writes one line per hour file boundary only
    /// once per sample (not once per poll).
    last_written: u64,
}

/// Shared sampler state. Cheap to clone through the `Arc`, and the view only ever reads a copy.
pub struct MetricsStore {
    inner: Mutex<Inner>,
    paths: AppPaths,
}

impl MetricsStore {
    pub fn new(paths: AppPaths) -> Self {
        let restored = load_recent(&paths);
        Self {
            inner: Mutex::new(Inner {
                samples: restored,
                last_written: 0,
            }),
            paths,
        }
    }

    pub fn record(&self, sample: Sample) {
        let Ok(mut inner) = self.inner.lock() else {
            return;
        };
        if sample.epoch != inner.last_written {
            inner.last_written = sample.epoch;
            // Best effort: a read-only data directory must not break the window.
            if metrics::append(self.paths.root(), &sample).is_ok() {
                let dir = metrics::dir(self.paths.root());
                metrics::prune(&dir, MAX_FILES);
            }
        }
        inner.samples.push_back(sample);
        while inner.samples.len() > MAX_SAMPLES {
            inner.samples.pop_front();
        }
    }

    fn snapshot(&self) -> Vec<Sample> {
        match self.inner.lock() {
            Ok(inner) => inner.samples.iter().cloned().collect(),
            Err(_) => Vec::new(),
        }
    }

    /// The whole view, derived from the ring buffer.
    pub fn quality(&self) -> QualityDto {
        let samples = self.snapshot();
        let now = samples.last().map(|sample| sample.epoch).unwrap_or(0);
        let summary = metrics::summarize(&samples);
        let dir = metrics::dir(self.paths.root());

        QualityDto {
            checked_at: le_core::fsx::local_stamp(),
            since: samples.first().map(|sample| sample.ts.clone()).unwrap_or_default(),
            samples: summary.samples,
            sample_seconds: SAMPLE_SECONDS,
            window_seconds: WINDOW_SECONDS,
            online_pct: summary.online_pct,
            avg_latency_ms: summary.avg_latency_ms,
            interruptions: summary.interruptions,
            proxy_pct: summary.proxy_pct,
            bar: metrics::bar(&samples, now, BAR_SLOTS)
                .into_iter()
                .map(str::to_string)
                .collect(),
            points: downsample(&samples, 120),
            events: metrics::events(&samples)
                .into_iter()
                .take(20)
                .map(QualityEventDto::from)
                .collect(),
            degraded_ms: DEGRADED_MS,
            metrics_dir: dir.display().to_string(),
            files: count_files(&dir),
            max_files: MAX_FILES,
            note: if samples.is_empty() {
                "No samples yet: the window just started, or sampling was refused.".to_string()
            } else {
                format!(
                    "The window process samples every {} seconds and keeps the last 24 hours; nothing is sampled while the window is closed, and those gaps show as grey bars.",
                    SAMPLE_SECONDS
                )
            },
        }
    }
}

impl From<QualityEvent> for QualityEventDto {
    fn from(event: QualityEvent) -> Self {
        Self {
            start: event.start,
            seconds: event.seconds,
            reason: event.reason,
        }
    }
}

fn count_files(dir: &std::path::Path) -> usize {
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "jsonl"))
                .count()
        })
        .unwrap_or(0)
}

/// Warm start: the hour files on disk are read back so a restart does not open with an empty window.
/// Only the last 24 h survive, which is the same bound the ring buffer keeps. A corrupt line is
/// skipped rather than aborting the restore, and a missing directory is simply "no history".
fn load_recent(paths: &AppPaths) -> VecDeque<Sample> {
    let dir = metrics::dir(paths.root());
    let mut files: Vec<std::path::PathBuf> = match std::fs::read_dir(&dir) {
        Ok(entries) => entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension().and_then(|ext| ext.to_str()) == Some("jsonl")
                    && path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| name.starts_with("quality-"))
            })
            .collect(),
        Err(_) => return VecDeque::new(),
    };
    files.sort();

    let now = now_epoch();
    let mut samples: VecDeque<Sample> = VecDeque::new();
    for file in files {
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        for line in text.lines() {
            if let Some(sample) = metrics::parse_line(line) {
                if now.saturating_sub(sample.epoch) <= WINDOW_SECONDS {
                    samples.push_back(sample);
                }
            }
        }
    }
    // Files are read in name order, but a clock step can still reorder lines inside one hour.
    let mut ordered: Vec<Sample> = samples.into_iter().collect();
    ordered.sort_by_key(|sample| sample.epoch);
    let skip = ordered.len().saturating_sub(MAX_SAMPLES);
    ordered.into_iter().skip(skip).collect()
}

/// Keep the chart light: at most `limit` points, always including the newest sample so the right edge
/// of the line is the present, not 15 s ago.
fn downsample(samples: &[Sample], limit: usize) -> Vec<QualityPoint> {
    if samples.is_empty() || limit == 0 {
        return Vec::new();
    }
    let step = samples.len().div_ceil(limit).max(1);
    let mut points: Vec<QualityPoint> = samples
        .iter()
        .step_by(step)
        .map(|sample| QualityPoint {
            epoch: sample.epoch,
            latency_ms: sample.latency_ms,
            state: sample.state().to_string(),
            active: sample.active,
        })
        .collect();
    if let Some(last) = samples.last() {
        if points.last().map(|point| point.epoch) != Some(last.epoch) {
            points.push(QualityPoint {
                epoch: last.epoch,
                latency_ms: last.latency_ms,
                state: last.state().to_string(),
                active: last.active,
            });
        }
    }
    points
}

// ---------------------------------------------------------------------------
// sampling
// ---------------------------------------------------------------------------

/// One probe of the three sources. Returns the sample and keeps every failure inside the sample
/// instead of the log: a closed controller is a fact about quality, not an error to print.
pub fn sample_once(paths: &AppPaths) -> Sample {
    let started = Instant::now();
    let status = std::fs::read_to_string(paths.status_file())
        .ok()
        .and_then(|text| StatusSnapshot::from_json(&text).ok());
    let lease_active = status.as_ref().is_some_and(StatusSnapshot::lease_active);

    let (reachable, connections, failure) = match ControllerClient::load(&paths.controller_file()) {
        Ok(client) => {
            let configs = client.get_configs();
            let ok = configs.is_ok();
            let connections = if ok {
                client
                    .get_connections()
                    .ok()
                    .map(|payload| le_core::connections::summarize(&payload))
            } else {
                None
            };
            (ok, connections, configs.err().map(|err| err.to_string()))
        }
        Err(err) => (false, None, Some(err.to_string())),
    };
    let latency_ms = started.elapsed().as_millis().min(u128::from(u32::MAX)) as u32;

    let summary = connections.unwrap_or_else(ConnectionsSummary::default);
    let note = match (reachable, lease_active) {
        (true, true) => String::new(),
        (true, false) => "controller reachable but the lease is not active".to_string(),
        (false, _) => format!(
            "controller did not answer: {}",
            short_reason(failure.as_deref().unwrap_or("unknown reason"))
        ),
    };

    Sample {
        ts: le_core::fsx::local_stamp(),
        epoch: now_epoch(),
        online: reachable && lease_active,
        latency_ms: if reachable { latency_ms } else { 0 },
        active: summary.active.min(u32::MAX as usize) as u32,
        proxy_pct: proxied_pct(&summary),
        note,
    }
}

/// Share of live connections that left through something other than `DIRECT` / `REJECT`. An empty
/// payload reports 0 and the view dims it, rather than showing a confident 100 %.
fn proxied_pct(summary: &ConnectionsSummary) -> u32 {
    if summary.rows.is_empty() {
        return 0;
    }
    let proxied = summary
        .rows
        .iter()
        .filter(|row| row.outbound != le_core::connections::DIRECT)
        .filter(|row| row.outbound != le_core::connections::REJECT)
        .count();
    (proxied * 100 / summary.rows.len()) as u32
}

/// Keep a failure reason to one clause: the whole ureq error chain is not a table cell.
fn short_reason(raw: &str) -> String {
    let line = raw.lines().next().unwrap_or(raw).trim();
    line.chars().take(80).collect()
}

pub fn now_epoch() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|delta| delta.as_secs())
        .unwrap_or(0)
}

/// Start the sampler. Called once from `main`; the thread exits with the process.
pub fn spawn(paths: AppPaths) -> Arc<MetricsStore> {
    let store = Arc::new(MetricsStore::new(paths.clone()));
    let worker = Arc::clone(&store);
    std::thread::Builder::new()
        .name("le-quality".to_string())
        .spawn(move || {
            loop {
                worker.record(sample_once(&paths));
                std::thread::sleep(Duration::from_secs(SAMPLE_SECONDS));
            }
        })
        .ok();
    store
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(epoch: u64, online: bool, latency: u32) -> Sample {
        Sample {
            ts: format!("2026-12-20 20:00:{:02}", epoch % 60),
            epoch,
            online,
            latency_ms: latency,
            active: 3,
            proxy_pct: 100,
            note: String::new(),
        }
    }

    #[test]
    fn a_restart_reads_the_hour_files_back_and_drops_what_is_too_old() {
        let root = crate::testing::TempRoot::new("metrics-warm");
        let paths = AppPaths::from_root(root.path());
        let now = now_epoch();
        let fresh = sample(now - 60, true, 40);
        let stale = sample(now - WINDOW_SECONDS - 60, true, 40);
        for item in [&stale, &fresh] {
            metrics::append(paths.root(), item).expect("append");
        }

        let store = MetricsStore::new(paths);
        let samples = store.snapshot();
        assert_eq!(samples.len(), 1, "only the sample inside the window survives");
        assert_eq!(samples[0].epoch, fresh.epoch);
    }

    #[test]
    fn a_corrupt_hour_file_does_not_break_the_restore() {
        let root = crate::testing::TempRoot::new("metrics-corrupt");
        let paths = AppPaths::from_root(root.path());
        let dir = metrics::dir(paths.root());
        std::fs::create_dir_all(&dir).expect("dir");
        let fresh = sample(now_epoch() - 30, true, 20);
        let text = format!(
            "not json\n{}\n",
            metrics::to_line(&fresh).expect("line")
        );
        std::fs::write(dir.join("quality-20260101-00.jsonl"), text).expect("write");

        let samples = MetricsStore::new(paths).snapshot();
        assert_eq!(samples.len(), 1, "the good line is kept, the bad one skipped");
    }

    #[test]
    fn the_ring_keeps_at_most_a_full_day() {
        let root = crate::testing::TempRoot::new("metrics-ring");
        let paths = AppPaths::from_root(root.path());
        let store = MetricsStore::new(paths);
        for index in 0..(MAX_SAMPLES + 10) {
            // A distinct epoch per sample, otherwise the disk writer would collapse them.
            store.record(sample(10_000 + index as u64, true, 20));
        }
        let samples = store.snapshot();
        assert_eq!(samples.len(), MAX_SAMPLES);
        assert_eq!(samples.first().map(|item| item.epoch), Some(10_010));
    }

    #[test]
    fn the_summary_only_counts_samples_it_has() {
        let root = crate::testing::TempRoot::new("metrics-empty");
        let paths = AppPaths::from_root(root.path());
        let store = MetricsStore::new(paths);
        let quality = store.quality();
        assert_eq!(quality.samples, 0);
        assert_eq!(quality.bar.len(), BAR_SLOTS);
        assert!(quality.bar.iter().all(|slot| slot == "none"));
        assert!(quality.points.is_empty());
    }

    #[test]
    fn downsample_keeps_the_newest_point() {
        let samples: Vec<Sample> = (0..500)
            .map(|index| sample(1_000 + index, true, 20))
            .collect();
        let points = downsample(&samples, 120);
        assert!(points.len() <= 121, "got {}", points.len());
        assert_eq!(points.last().map(|point| point.epoch), Some(1_499));
        assert_eq!(points.first().map(|point| point.epoch), Some(1_000));
    }

    #[test]
    fn a_failure_is_described_in_one_clause() {
        let long = "connection refused\nwhile dialing 127.0.0.1:19090\nand more";
        assert_eq!(short_reason(long), "connection refused");
        assert!(short_reason(&"x".repeat(200)).chars().count() <= 80);
    }
}
