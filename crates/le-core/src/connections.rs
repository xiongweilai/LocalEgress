//! Aggregating `GET /connections` — the only place the window learns what is moving.
//!
//! mihomo reports one row per live connection, with the process it belongs to (when
//! `find-process-mode` is `strict`), the rule that matched, and the chain that carries it. The overview
//! wants "who is using the link", so this module folds rows into per-process totals and keeps a
//! traffic-sorted detail list. Pure data in, pure data out: no controller, no clock, no I/O.

use serde::Serialize;
use serde_json::Value;

/// A process name is bounded so a pathological payload cannot put a 4 KB path into a 12 px cell.
const MAX_PROCESS: usize = 48;
/// The detail table is a window, not a log: the busiest rows are what anyone reads.
pub const MAX_ROWS: usize = 120;
/// Rows whose process is unknown group under this label.
pub const UNKNOWN_PROCESS: &str = "unknown process";
/// The chain entry that means "straight out, no proxy".
pub const DIRECT: &str = "DIRECT";
/// The chain entry that means "dropped on purpose".
pub const REJECT: &str = "REJECT";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionRow {
    pub process: String,
    /// `host:port` as the core saw it; the IP when no host name was involved.
    pub destination: String,
    /// Rule type (`DomainSuffix`, `IPCIDR`, ...) so the row says *why* it went that way.
    pub rule: String,
    /// First chain entry: the outbound that actually carried the connection.
    pub outbound: String,
    pub download: u64,
    pub upload: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessSummary {
    pub process: String,
    pub download: u64,
    pub upload: u64,
    pub count: usize,
    /// Share of this process's connections that left through a proxy, 0-100.
    pub proxied_pct: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionsSummary {
    /// Cumulative bytes since the core started, exactly as the controller reports them. The view turns
    /// the deltas into a rate; this module never guesses.
    pub download_total: u64,
    pub upload_total: u64,
    pub active: usize,
    pub processes: Vec<ProcessSummary>,
    pub rows: Vec<ConnectionRow>,
}

/// Fold a `GET /connections` payload. Unknown fields are ignored, missing ones default: a core that
/// answers with `{}` yields an empty summary instead of an error.
pub fn summarize(payload: &Value) -> ConnectionsSummary {
    let mut summary = ConnectionsSummary {
        download_total: number(payload.get("downloadTotal")),
        upload_total: number(payload.get("uploadTotal")),
        ..ConnectionsSummary::default()
    };
    let Some(rows) = payload.get("connections").and_then(Value::as_array) else {
        return summary;
    };

    let mut details: Vec<ConnectionRow> = Vec::with_capacity(rows.len());
    for entry in rows {
        let metadata = entry.get("metadata");
        let process = process_name(metadata);
        let destination = destination(metadata);
        let rule = entry
            .get("rule")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let outbound = entry
            .get("chains")
            .and_then(Value::as_array)
            .and_then(|chains| chains.first())
            .and_then(Value::as_str)
            .unwrap_or(DIRECT)
            .to_string();
        details.push(ConnectionRow {
            process,
            destination,
            rule,
            outbound,
            download: number(entry.get("download")),
            upload: number(entry.get("upload")),
        });
    }

    summary.active = details.len();

    // Per-process totals, in a single pass over the same rows.
    let mut order: Vec<String> = Vec::new();
    let mut totals: std::collections::HashMap<String, ProcessSummary> =
        std::collections::HashMap::new();
    for row in &details {
        let slot = totals.entry(row.process.clone()).or_insert_with(|| {
            order.push(row.process.clone());
            ProcessSummary { process: row.process.clone(), ..ProcessSummary::default() }
        });
        slot.download = slot.download.saturating_add(row.download);
        slot.upload = slot.upload.saturating_add(row.upload);
        slot.count += 1;
    }
    for row in &details {
        if is_proxied(&row.outbound) {
            if let Some(slot) = totals.get_mut(&row.process) {
                slot.proxied_pct = slot.proxied_pct.saturating_add(100);
            }
        }
    }
    let mut processes: Vec<ProcessSummary> = order
        .into_iter()
        .filter_map(|name| totals.remove(&name))
        .map(|mut slot| {
            // `proxied_pct` accumulated 100 per proxied row; normalise to a percentage.
            let pct = (slot.proxied_pct as usize).checked_div(slot.count);
            if let Some(pct) = pct {
                slot.proxied_pct = pct.min(100) as u32;
            }
            slot
        })
        .collect();
    processes.sort_by(|left, right| {
        right
            .download
            .saturating_add(right.upload)
            .cmp(&left.download.saturating_add(left.upload))
            .then_with(|| left.process.cmp(&right.process))
    });

    details.sort_by(|left, right| {
        right
            .download
            .saturating_add(right.upload)
            .cmp(&left.download.saturating_add(left.upload))
            .then_with(|| left.destination.cmp(&right.destination))
    });
    details.truncate(MAX_ROWS);

    summary.processes = processes;
    summary.rows = details;
    summary
}

/// `DIRECT` and `REJECT` did not go through a proxy; anything else did.
pub fn is_proxied(outbound: &str) -> bool {
    !(outbound.eq_ignore_ascii_case(DIRECT) || outbound.eq_ignore_ascii_case(REJECT))
}

/// The image name, never the full path: mihomo reports `metadata.process` as `C:\…\chrome.exe`, and a
/// 12 px cell (and a screenshot shown to anyone) must not carry the user's directory layout.
fn process_name(metadata: Option<&Value>) -> String {
    let direct = metadata
        .and_then(|meta| meta.get("process"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(|name| name.rsplit(['\\', '/']).next().unwrap_or(name).to_string())
        .filter(|name| !name.is_empty());
    if let Some(name) = direct {
        return clip(&name);
    }
    // Fall back to the last path component of `processPath` (a Windows path, so split both ways).
    if let Some(path) = metadata
        .and_then(|meta| meta.get("processPath"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|path| !path.is_empty())
    {
        let name = path.rsplit(['\\', '/']).next().unwrap_or(path);
        if !name.is_empty() {
            return clip(name);
        }
    }
    UNKNOWN_PROCESS.to_string()
}

fn destination(metadata: Option<&Value>) -> String {
    let host = metadata
        .and_then(|meta| meta.get("host"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|host| !host.is_empty());
    let address = host
        .map(str::to_string)
        .or_else(|| {
            metadata
                .and_then(|meta| meta.get("destinationIP"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|ip| !ip.is_empty())
                .map(str::to_string)
        })
        .unwrap_or_default();
    let port = metadata
        .and_then(|meta| meta.get("destinationPort"))
        .and_then(|value| match value {
            Value::String(text) => text.parse::<u16>().ok(),
            Value::Number(number) => number.as_u64().and_then(|n| u16::try_from(n).ok()),
            _ => None,
        })
        .unwrap_or(0);
    if address.is_empty() {
        return String::new();
    }
    if port == 0 {
        address
    } else {
        format!("{address}:{port}")
    }
}

fn number(value: Option<&Value>) -> u64 {
    value
        .and_then(|value| match value {
            Value::Number(number) => number.as_u64(),
            Value::String(text) => text.parse().ok(),
            _ => None,
        })
        .unwrap_or(0)
}

fn clip(text: &str) -> String {
    if text.chars().count() <= MAX_PROCESS {
        text.to_string()
    } else {
        text.chars().take(MAX_PROCESS).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn payload() -> Value {
        json!({
            "downloadTotal": 9000,
            "uploadTotal": 4500,
            "connections": [
                {
                    "metadata": {"host": "example.com", "destinationPort": "443", "process": "chrome.exe"},
                    "upload": 100, "download": 1000, "chains": ["Node A", "Proxy"], "rule": "DomainSuffix"
                },
                {
                    "metadata": {"destinationIP": "1.1.1.1", "destinationPort": "53", "process": "chrome.exe"},
                    "upload": 50, "download": 50, "chains": ["DIRECT"], "rule": "GeoIP"
                },
                {
                    "metadata": {"host": "cdn.test", "destinationPort": "80", "processPath": "C:\\Tools\\edge\\msedge.exe"},
                    "upload": 400, "download": 4000, "chains": ["DIRECT"], "rule": "Match"
                },
                {
                    "metadata": {"host": "", "destinationPort": 0},
                    "upload": 0, "download": 0, "chains": [], "rule": ""
                }
            ]
        })
    }

    #[test]
    fn summarize_aggregates_by_process_and_marks_the_proxied_share() {
        let summary = summarize(&payload());
        assert_eq!(summary.download_total, 9000);
        assert_eq!(summary.upload_total, 4500);
        assert_eq!(summary.active, 4);

        let chrome = summary
            .processes
            .iter()
            .find(|item| item.process == "chrome.exe")
            .expect("chrome is summarised");
        assert_eq!(chrome.count, 2);
        assert_eq!(chrome.download, 1050);
        assert_eq!(chrome.upload, 150);
        assert_eq!(chrome.proxied_pct, 50, "one of two chrome connections left through a proxy");

        let edge = summary
            .processes
            .iter()
            .find(|item| item.process == "msedge.exe")
            .expect("processPath falls back to the file name");
        assert_eq!(edge.proxied_pct, 0);
        assert_eq!(edge.download, 4000);

        let unknown = summary
            .processes
            .iter()
            .find(|item| item.process == UNKNOWN_PROCESS)
            .expect("a row without a process is labelled, not dropped");
        assert_eq!(unknown.count, 1);
    }

    #[test]
    fn rows_are_sorted_by_traffic_and_destinations_are_rendered() {
        let summary = summarize(&payload());
        assert_eq!(summary.rows[0].process, "msedge.exe", "the busiest row is first");
        assert_eq!(summary.rows[0].destination, "cdn.test:80");
        let chrome_row = summary
            .rows
            .iter()
            .find(|row| row.destination == "example.com:443")
            .expect("host:port");
        assert_eq!(chrome_row.rule, "DomainSuffix");
        assert_eq!(chrome_row.outbound, "Node A", "the first chain entry carried it");
        let dns = summary
            .rows
            .iter()
            .find(|row| row.destination == "1.1.1.1:53")
            .expect("IP destination when no host");
        assert_eq!(dns.outbound, "DIRECT");
        assert_eq!(
            summary.processes[0].process, "msedge.exe",
            "the process table is traffic-sorted too"
        );
    }

    #[test]
    fn an_empty_or_foreign_payload_is_an_empty_summary() {
        assert_eq!(summarize(&json!({})), ConnectionsSummary::default());
        assert_eq!(
            summarize(&json!({"connections": "not a list"})),
            ConnectionsSummary::default()
        );
        let only_totals = summarize(&json!({"downloadTotal": 1, "uploadTotal": 2}));
        assert_eq!((only_totals.download_total, only_totals.upload_total), (1, 2));
        assert!(only_totals.rows.is_empty());
    }

    #[test]
    fn a_windows_process_path_is_reduced_to_its_image_name() {
        let payload = json!({
            "connections": [
                {
                    "metadata": {"host": "a.test", "destinationPort": "443", "process": "C:\\Users\\someone\\AppData\\Local\\chrome.exe"},
                    "upload": 1, "download": 2, "chains": ["DIRECT"], "rule": "Match"
                }
            ]
        });
        let summary = summarize(&payload);
        assert_eq!(summary.rows[0].process, "chrome.exe");
        assert_eq!(summary.processes[0].process, "chrome.exe");
        assert!(
            !summary.rows[0].process.contains('\\'),
            "no directory layout may reach the view"
        );
    }

    #[test]
    fn proxied_detection_is_case_insensitive_and_excludes_rejects() {
        assert!(is_proxied("Node A"));
        assert!(!is_proxied("DIRECT"));
        assert!(!is_proxied("direct"));
        assert!(!is_proxied("REJECT"));
    }
}
