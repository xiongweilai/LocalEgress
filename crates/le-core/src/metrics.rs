//! The 24-hour quality window: samples, the numbers folded out of them, and the hourly file names.
//!
//! Everything in this module is pure — a `Vec<Sample>` in, statistics out — so the arithmetic that
//! decides "uptime ratio" and "interrupt count" is testable without a clock, a controller or a file system. The
//! sampler that produces the samples lives in `le-gui`, because the window is what owns the sampling
//! thread: when the window is closed there is no data, and the view says so instead of drawing a
//! straight line through a night of nothing.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// One sample every fifteen seconds: 5 760 a day, which is the ring buffer's capacity.
pub const SAMPLE_SECONDS: u64 = 15;
pub const MAX_SAMPLES: usize = 5_760;
/// Hourly files are kept for two days — enough to compare today with yesterday, bounded regardless.
pub const MAX_FILES: usize = 48;
pub const HOUR_SECONDS: u64 = 3_600;
/// Above this round trip the sample is still online, but the bar paints it amber instead of green.
pub const DEGRADED_MS: u32 = 300;
/// The window the bar and the charts cover.
pub const WINDOW_SECONDS: u64 = 86_400;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Sample {
    /// Local `YYYY-MM-DD HH:MM:SS`, the same stamp every log line uses.
    pub ts: String,
    /// Seconds since the Unix epoch — the only field the arithmetic uses.
    pub epoch: u64,
    pub online: bool,
    /// Controller round trip in milliseconds; 0 when the controller did not answer.
    pub latency_ms: u32,
    pub active: u32,
    /// Share of live connections that left through a proxy, 0–100.
    pub proxy_pct: u32,
    /// Short reason when the sample is not online, empty otherwise.
    pub note: String,
}

impl Sample {
    /// `ok` | `degraded` | `down` — what the status bar paints.
    pub fn state(&self) -> &'static str {
        if !self.online {
            "down"
        } else if self.latency_ms > DEGRADED_MS {
            "degraded"
        } else {
            "ok"
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QualityStats {
    pub samples: usize,
    /// Share of samples that were online, rounded to one decimal.
    pub online_pct: f64,
    /// Mean controller round trip over the online samples.
    pub avg_latency_ms: u32,
    /// Online → offline transitions. One drop counts once, however long it lasted.
    pub interruptions: u32,
    /// Mean share of proxied connections, 0–100.
    pub proxy_pct: u32,
}

/// A contiguous offline run, so the event table can name when it started and how long it lasted.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QualityEvent {
    pub start: String,
    pub end: String,
    pub seconds: u64,
    pub reason: String,
}

pub fn summarize(samples: &[Sample]) -> QualityStats {
    if samples.is_empty() {
        return QualityStats::default();
    }
    let online = samples.iter().filter(|sample| sample.online).count();
    let latency_total: u64 = samples
        .iter()
        .filter(|sample| sample.online)
        .map(|sample| u64::from(sample.latency_ms))
        .sum();
    let proxy_total: u64 = samples.iter().map(|sample| u64::from(sample.proxy_pct)).sum();

    let online_pct = (online as f64) * 100.0 / (samples.len() as f64);
    QualityStats {
        samples: samples.len(),
        online_pct: (online_pct * 10.0).round() / 10.0,
        avg_latency_ms: match online {
            0 => 0,
            count => u32::try_from(latency_total / count as u64).unwrap_or(u32::MAX),
        },
        interruptions: interruptions(samples),
        proxy_pct: u32::try_from(proxy_total / samples.len() as u64).unwrap_or(100).min(100),
    }
}

/// Counts each online → offline edge once; a run that starts the window already offline is not an edge
/// (the drop happened before the window could see it).
pub fn interruptions(samples: &[Sample]) -> u32 {
    let mut count = 0;
    let mut previous_online: Option<bool> = None;
    for sample in samples {
        if let Some(was_online) = previous_online {
            if was_online && !sample.online {
                count += 1;
            }
        }
        previous_online = Some(sample.online);
    }
    count
}

/// Offline runs, newest last. The end of a run that is still open is its last sample's stamp.
pub fn events(samples: &[Sample]) -> Vec<QualityEvent> {
    let mut out: Vec<QualityEvent> = Vec::new();
    let mut open: Option<QualityEvent> = None;
    let mut previous: Option<u64> = None;

    for sample in samples {
        match (&mut open, sample.online) {
            (None, false) => {
                open = Some(QualityEvent {
                    start: sample.ts.clone(),
                    end: sample.ts.clone(),
                    seconds: SAMPLE_SECONDS,
                    reason: sample.note.clone(),
                })
            }
            (Some(event), false) => {
                event.end = sample.ts.clone();
                let gap = previous.map(|prev| sample.epoch.saturating_sub(prev)).unwrap_or(SAMPLE_SECONDS);
                event.seconds = event.seconds.saturating_add(gap.max(1));
                if event.reason.is_empty() {
                    event.reason = sample.note.clone();
                }
            }
            (Some(_), true) => {
                if let Some(event) = open.take() {
                    out.push(event);
                }
            }
            (None, true) => {}
        }
        previous = Some(sample.epoch);
    }
    if let Some(event) = open {
        out.push(event);
    }
    // Newest first: the last thing that broke is what someone opens this page to read.
    out.reverse();
    out
}

/// Buckets the window into `slots` equal steps and keeps the worst state seen in each.
///
/// `ok` < `degraded` < `down`; an empty slot stays `none` so a closed window reads as "no data"
/// rather than as a healthy one.
pub fn bar(samples: &[Sample], now: u64, slots: usize) -> Vec<&'static str> {
    if slots == 0 {
        return Vec::new();
    }
    let mut states = vec!["none"; slots];
    let start = now.saturating_sub(WINDOW_SECONDS);
    let step = WINDOW_SECONDS / slots as u64;
    if step == 0 {
        return states;
    }
    for sample in samples {
        if sample.epoch < start || sample.epoch > now {
            continue;
        }
        let index = ((sample.epoch - start) / step) as usize;
        let index = index.min(slots - 1);
        let candidate = sample.state();
        states[index] = worst(states[index], candidate);
    }
    states
}

fn worst(current: &'static str, candidate: &'static str) -> &'static str {
    let rank = |state: &str| match state {
        "down" => 3,
        "degraded" => 2,
        "ok" => 1,
        _ => 0,
    };
    if rank(candidate) > rank(current) {
        candidate
    } else {
        current
    }
}

/// `data\metrics`: hour files sit beside `status.json` and `logs\`, under the same `data` folder the
/// service already owns, so nothing new appears at the root.
pub fn dir(root: &Path) -> PathBuf {
    root.join("data").join("metrics")
}

/// `data\metrics\quality-YYYYMMDD-HH.jsonl` for the hour a sample belongs to (UTC hours, local naming
/// would collide across a DST change while the filename must stay sortable).
pub fn hour_file(dir: &Path, epoch: u64) -> PathBuf {
    let hours = epoch / HOUR_SECONDS;
    let days = (hours / 24) as i64;
    let (year, month, day) = civil_from_days(days);
    let hour = hours % 24;
    dir.join(format!("quality-{year:04}{month:02}{day:02}-{hour:02}.jsonl"))
}

/// Keep the newest `keep` hourly files, delete the rest. Returns how many were removed.
pub fn prune(dir: &Path, keep: usize) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension().and_then(|ext| ext.to_str()) == Some("jsonl")
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("quality-"))
        })
        .collect();
    if files.len() <= keep {
        return 0;
    }
    files.sort();
    let excess = files.len() - keep;
    let mut removed = 0;
    for path in files.into_iter().take(excess) {
        if std::fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// `Sample` as one JSONL line. A sample that cannot be serialised is skipped, never panicked on.
pub fn to_line(sample: &Sample) -> Option<String> {
    serde_json::to_string(sample).ok()
}

pub fn parse_line(line: &str) -> Option<Sample> {
    serde_json::from_str::<Sample>(line).ok()
}

/// One line per sample, appended; the file names itself from the sample's own hour.
pub fn append(root: &Path, sample: &Sample) -> std::io::Result<PathBuf> {
    let dir = dir(root);
    std::fs::create_dir_all(&dir)?;
    let path = hour_file(&dir, sample.epoch);
    let mut line = to_line(sample).unwrap_or_default();
    if line.is_empty() {
        return Ok(path);
    }
    line.push('\n');
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)?;
    file.write_all(line.as_bytes())?;
    Ok(path)
}

/// Howard Hinnant's `civil_from_days`, kept local so this module stays dependency-free.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(epoch: u64, online: bool, latency_ms: u32, proxy_pct: u32) -> Sample {
        Sample {
            ts: format!("t{epoch}"),
            epoch,
            online,
            latency_ms,
            active: 3,
            proxy_pct,
            note: if online { String::new() } else { "controller unreachable".to_string() },
        }
    }

    #[test]
    fn an_empty_window_reports_zeros_instead_of_dividing_by_zero() {
        let stats = summarize(&[]);
        assert_eq!(stats, QualityStats::default());
        assert_eq!(stats.online_pct, 0.0);
        assert!(events(&[]).is_empty());
    }

    #[test]
    fn online_rate_latency_and_proxy_share_are_the_plain_means() {
        let samples = vec![
            sample(100, true, 10, 100),
            sample(115, true, 30, 50),
            sample(130, false, 0, 0),
            sample(145, true, 20, 0),
        ];
        let stats = summarize(&samples);
        assert_eq!(stats.samples, 4);
        assert_eq!(stats.online_pct, 75.0);
        assert_eq!(stats.avg_latency_ms, 20);
        assert_eq!(stats.proxy_pct, 37);
        assert_eq!(stats.interruptions, 1);
    }

    #[test]
    fn one_drop_counts_once_even_when_it_lasts_for_an_hour() {
        let mut samples = vec![sample(0, true, 5, 10)];
        for step in 1..=240 {
            samples.push(sample(step * SAMPLE_SECONDS, false, 0, 0));
        }
        samples.push(sample(241 * SAMPLE_SECONDS, true, 5, 10));
        assert_eq!(interruptions(&samples), 1);

        let found = events(&samples);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].seconds, 240 * SAMPLE_SECONDS);
        assert_eq!(found[0].reason, "controller unreachable");
    }

    #[test]
    fn events_are_newest_first_and_skip_a_window_that_starts_offline() {
        let samples = vec![
            sample(0, false, 0, 0),
            sample(15, true, 4, 0),
            sample(30, false, 0, 0),
            sample(45, false, 0, 0),
            sample(60, true, 4, 0),
        ];
        let found = events(&samples);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].start, "t30");
        assert_eq!(found[0].seconds, 30);
        assert_eq!(found[1].start, "t0");
    }

    #[test]
    fn the_bar_keeps_the_worst_state_per_slot_and_leaves_gaps_empty() {
        let now = 100_000;
        let samples = vec![
            sample(now - 7_200, true, 10, 0),
            sample(now - 5_400, true, 900, 0),
            sample(now - 60, false, 0, 0),
        ];
        let states = bar(&samples, now, 24);
        assert_eq!(states.len(), 24);
        assert!(states.contains(&"degraded"));
        assert!(states.contains(&"down"));
        assert!(states.contains(&"none"));
        assert!(bar(&samples, now, 0).is_empty());
    }

    #[test]
    fn hour_files_sort_lexicographically_and_pruning_keeps_the_newest() {
        let root = std::env::temp_dir().join(format!("le-metrics-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("temp dir");
        // `append` owns the layout: it writes into `data\metrics` under the root it is given.
        let dir = dir(&root);

        let base = 1_766_000_000_u64;
        let first = hour_file(&dir, base);
        let second = hour_file(&dir, base + HOUR_SECONDS);
        let third = hour_file(&dir, base + 2 * HOUR_SECONDS);
        assert!(first < second && second < third, "names must sort by hour");

        for epoch in [base, base + HOUR_SECONDS, base + 2 * HOUR_SECONDS] {
            append(&root, &sample(epoch, true, 1, 1)).expect("append one sample");
        }
        assert_eq!(std::fs::read_dir(&dir).map(|dir| dir.count()).unwrap_or(0), 3);
        assert_eq!(prune(&dir, 2), 1);
        assert_eq!(prune(&dir, MAX_FILES), 0);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_sample_round_trips_through_one_jsonl_line() {
        let original = sample(1_766_000_000, false, 0, 40);
        let line = to_line(&original).expect("serialisable");
        assert!(!line.contains('\n'));
        assert_eq!(parse_line(&line), Some(original));
        assert!(parse_line("not json").is_none());
    }
}
