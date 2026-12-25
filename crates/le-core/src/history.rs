//! `data\upstream-history.json` — the remembered local proxy endpoints, newest first.
//!
//! Deliberately no credential field: this file is plain text under `data\`, and the upstream password
//! stays DPAPI-encrypted inside `localegress.json`. `label` is a display name (`xray.exe`), never a
//! secret. The service records an endpoint here **after** a follow/switch has been verified, so a
//! failed attempt never rewrites the list to look like it happened.

use serde::{Deserialize, Serialize};

use crate::fsx::{atomic_write, local_stamp};
use crate::AppPaths;

/// How many upstreams the list remembers. Ten is a workbench, not a library.
pub const HISTORY_MAX: usize = 10;

/// One remembered upstream.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UpstreamHistoryEntry {
    /// `socks5` | `http`.
    pub kind: String,
    pub host: String,
    pub port: u16,
    /// Empty when nothing named it.
    pub label: String,
    pub last_used_at: String,
}

/// The History section of the Upstream view: the remembered endpoints plus why the file could not be read.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpstreamHistoryDto {
    pub path: String,
    pub entries: Vec<UpstreamHistoryEntry>,
    /// Non-empty when the file exists but could not be parsed — the view says so instead of showing "empty".
    pub error: String,
}

/// On-disk shape. Versioned so a later build can migrate instead of guessing.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct HistoryFile {
    version: u32,
    entries: Vec<UpstreamHistoryEntry>,
}

const HISTORY_VERSION: u32 = 1;

fn history_path(paths: &AppPaths) -> std::path::PathBuf {
    paths.data_dir().join("upstream-history.json")
}

/// `proto + host + port` is the identity of an endpoint: the same socket reached twice is one row.
fn history_key(entry: &UpstreamHistoryEntry) -> (String, String, u16) {
    (entry.kind.to_ascii_lowercase(), entry.host.to_ascii_lowercase(), entry.port)
}

/// Put `entry` at the front, replacing any earlier row for the same endpoint, and cap the list.
///
/// Newest first is not cosmetic: the row the user just switched to has to be the one the view marks
/// current without a second lookup.
pub fn push_history(entries: &mut Vec<UpstreamHistoryEntry>, entry: UpstreamHistoryEntry) {
    let key = history_key(&entry);
    let mut merged = entry;
    if let Some(index) = entries.iter().position(|item| history_key(item) == key) {
        let old = entries.remove(index);
        // A switch from the history list carries no label; the name recorded the first time is still true.
        if merged.label.is_empty() {
            merged.label = old.label;
        }
    }
    entries.insert(0, merged);
    entries.truncate(HISTORY_MAX);
}

fn read_history(paths: &AppPaths) -> Result<Vec<UpstreamHistoryEntry>, String> {
    let path = history_path(paths);
    match std::fs::read_to_string(&path) {
        Ok(text) => match serde_json::from_str::<HistoryFile>(&text) {
            Ok(mut file) => {
                file.entries.truncate(HISTORY_MAX);
                Ok(file.entries)
            }
            Err(err) => Err(format!("{} could not be parsed: {err}", path.display())),
        },
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(err) => Err(format!("{} could not be read: {err}", path.display())),
    }
}

fn write_history(paths: &AppPaths, entries: &[UpstreamHistoryEntry]) -> Result<String, String> {
    let path = history_path(paths);
    let body = HistoryFile { version: HISTORY_VERSION, entries: entries.to_vec() };
    let text = serde_json::to_string_pretty(&body)
        .map_err(|err| format!("upstream history could not be serialized: {err}"))?;
    atomic_write(&path, text.as_bytes())
        .map_err(|err| format!("could not write {}: {err}", path.display()))?;
    Ok(path.display().to_string())
}

/// The remembered upstreams, newest first. A broken file is reported in `error`, never thrown: the form
/// above it still works.
pub fn read_upstream_history(paths: &AppPaths) -> UpstreamHistoryDto {
    let path = history_path(paths).display().to_string();
    match read_history(paths) {
        Ok(entries) => UpstreamHistoryDto { path, entries, error: String::new() },
        Err(error) => UpstreamHistoryDto { path, entries: Vec::new(), error },
    }
}

/// Record an endpoint that is now in force. Called **after** the switch was verified, so a failed
/// switch never rewrites the history to look like it happened.
pub fn record_upstream_history(
    paths: &AppPaths,
    kind: &str,
    host: &str,
    port: u16,
    label: &str,
) -> Result<(), String> {
    let mut entries = read_history(paths).unwrap_or_default();
    push_history(
        &mut entries,
        UpstreamHistoryEntry {
            kind: kind.to_string(),
            host: host.to_string(),
            port,
            label: label.trim().to_string(),
            last_used_at: local_stamp(),
        },
    );
    write_history(paths, &entries).map(|_| ())
}

/// Forget one endpoint — the `×` on a history row.
pub fn remove_upstream_history(
    paths: &AppPaths,
    kind: &str,
    host: &str,
    port: u16,
) -> Result<UpstreamHistoryDto, String> {
    let key = (
        kind.trim().to_ascii_lowercase(),
        host.trim().to_ascii_lowercase(),
        port,
    );
    let mut entries = read_history(paths)?;
    entries.retain(|item| history_key(item) != key);
    let path = write_history(paths, &entries)?;
    Ok(UpstreamHistoryDto { path, entries, error: String::new() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_endpoint_is_deduplicated_and_kept_newest_first() {
        let mut entries = Vec::new();
        push_history(
            &mut entries,
            UpstreamHistoryEntry { kind: "socks5".into(), host: "127.0.0.1".into(), port: 11808, label: "old".into(), last_used_at: "a".into() },
        );
        push_history(
            &mut entries,
            UpstreamHistoryEntry { kind: "http".into(), host: "127.0.0.1".into(), port: 7890, label: "b".into(), last_used_at: "b".into() },
        );
        // Same endpoint again, protocol lower/upper and host case differ — still one row.
        push_history(
            &mut entries,
            UpstreamHistoryEntry { kind: "SOCKS5".into(), host: "127.0.0.1".into(), port: 11808, label: String::new(), last_used_at: "c".into() },
        );
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].port, 11808);
        assert_eq!(entries[0].label, "old", "an empty re-record keeps the earlier label");
        assert_eq!(entries[0].last_used_at, "c");
    }

    #[test]
    fn list_is_capped_at_ten() {
        let mut entries = Vec::new();
        for port in 1..=12 {
            push_history(
                &mut entries,
                UpstreamHistoryEntry { kind: "socks5".into(), host: "127.0.0.1".into(), port, label: String::new(), last_used_at: String::new() },
            );
        }
        assert_eq!(entries.len(), HISTORY_MAX);
        assert_eq!(entries[0].port, 12);
    }
}
