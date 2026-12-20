//! The "export a redacted diagnostic bundle" button.
//!
//! The masking pass is not reimplemented: every entry goes through [`le_core::diag::redact`] and the
//! literal secret scrub, and the file list is [`le_core::diag::MANIFEST`] — the same two pieces the
//! CLI uses. What differs is where the machine facts come from: the CLI shells out to
//! `netstat/route/sc/netsh`, while the window must never spawn a process, so listeners, the default
//! route and the service state are read through `le_core::win`, and the WinINET proxy values come out
//! of `status.json` (which the service already publishes).
//!
//! Planning and writing are separate: [`plan`] reads only, [`write_zip`] is the only function that
//! creates a directory. That is what makes `--dry-run` (and the `dry_run` argument) create nothing by
//! construction rather than by a check.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use le_core::diag::{self, MASK_SECRET, MANIFEST};
use le_core::fsx::utc_compact;
use le_core::win::{listeners, route, service};
use le_core::{AppPaths, ControllerConfig, StatusSnapshot};

use crate::dto::DiagDto;

/// One file inside the bundle, already masked.
pub struct Entry {
    pub name: String,
    pub description: &'static str,
    pub text: String,
    pub present: bool,
}

pub struct Bundle {
    pub target: PathBuf,
    pub entries: Vec<Entry>,
    pub secrets: usize,
    pub ips: usize,
    pub paths: usize,
    pub dry_run: bool,
}

impl Bundle {
    pub fn absent(&self) -> usize {
        self.entries.iter().filter(|entry| !entry.present).count()
    }

    pub fn report(&self) -> DiagDto {
        DiagDto {
            path: if self.dry_run {
                String::new()
            } else {
                self.target.display().to_string()
            },
            files: self.entries.len(),
            absent: self.absent(),
            secrets: self.secrets,
            ips: self.ips,
            masked_paths: self.paths,
            dry_run: self.dry_run,
        }
    }
}

/// Where the bundle goes when the caller does not choose: the desktop, then the temp dir.
pub fn default_out_dir() -> PathBuf {
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from);
    match home {
        Some(home) => {
            let desktop = home.join("Desktop");
            if desktop.is_dir() {
                desktop
            } else {
                home
            }
        }
        None => std::env::temp_dir(),
    }
}

/// Assemble the whole bundle in memory. Reads only; creates no file and no directory.
pub fn plan(paths: &AppPaths, out_dir: &Path, logs: u32, now: SystemTime, dry_run: bool) -> Bundle {
    let mut entries: Vec<Entry> = Vec::new();
    let (mut secrets, mut ips, mut masked_paths) = (0usize, 0usize, 0usize);
    // Pattern masking covers the documented shapes; the live secret is also replaced literally,
    // because a log line shaped `secret=<hex>` matches no pattern and must still never leave here.
    let known = known_secrets(paths);

    for (name, description) in MANIFEST {
        if *name == "manifest.txt" || *name == "README.txt" {
            continue;
        }
        let (raw, present) = source_text(paths, name, logs);
        let redaction = diag::redact(&raw);
        let (text, literal) = scrub_literals(&redaction.text, &known);
        secrets += redaction.secrets + literal;
        ips += redaction.ips;
        masked_paths += redaction.paths;
        entries.push(Entry {
            name: (*name).to_string(),
            description,
            text,
            present,
        });
    }

    entries.push(Entry {
        name: "manifest.txt".to_string(),
        description: "this list, with sizes",
        text: render_manifest(&entries),
        present: true,
    });
    entries.push(Entry {
        name: "README.txt".to_string(),
        description: "what was masked and how",
        text: render_readme(logs),
        present: true,
    });

    // Keep the archive in manifest order even though the manifest had to be built last.
    let order: Vec<String> = MANIFEST.iter().map(|(name, _)| (*name).to_string()).collect();
    entries.sort_by_key(|entry| {
        order
            .iter()
            .position(|name| *name == entry.name)
            .unwrap_or(usize::MAX)
    });

    Bundle {
        target: out_dir.join(format!("LocalEgress-diag-{}.zip", utc_compact(now))),
        entries,
        secrets,
        ips,
        paths: masked_paths,
        dry_run,
    }
}

/// Persist the bundle. The only function here that creates a directory, and only when not a dry run.
pub fn write_zip(bundle: &Bundle) -> Result<(), String> {
    if bundle.dry_run {
        return Ok(());
    }
    if let Some(parent) = bundle.target.parent() {
        fs::create_dir_all(parent).map_err(|err| format!("cannot create {}: {err}", parent.display()))?;
    }
    let file = fs::File::create(&bundle.target)
        .map_err(|err| format!("cannot create {}: {err}", bundle.target.display()))?;
    let mut zip = zip::ZipWriter::new(file);
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);

    for entry in &bundle.entries {
        // Zip entry names always use forward slashes, whatever the host separator is.
        let name = entry.name.replace('\\', "/");
        zip.start_file(name, options)
            .map_err(|err| format!("cannot add {} to the bundle: {err}", entry.name))?;
        zip.write_all(entry.text.as_bytes())
            .map_err(|err| format!("cannot write {} into the bundle: {err}", entry.name))?;
    }
    zip.finish()
        .map_err(|err| format!("cannot finish {}: {err}", bundle.target.display()))?;
    Ok(())
}

/// Every secret the local record still knows about. A malformed record contributes nothing: the
/// pattern rules still run, and exporting is never blocked on a broken file.
fn known_secrets(paths: &AppPaths) -> Vec<String> {
    let Ok(text) = fs::read_to_string(paths.controller_file()) else {
        return Vec::new();
    };
    match ControllerConfig::from_json(&text) {
        Ok(cfg) if cfg.secret.len() >= 8 => vec![cfg.secret],
        _ => Vec::new(),
    }
}

fn scrub_literals(text: &str, secrets: &[String]) -> (String, usize) {
    let mut out = text.to_string();
    let mut hits = 0usize;
    for secret in secrets {
        if secret.len() < 8 {
            continue;
        }
        let found = out.matches(secret.as_str()).count();
        if found > 0 {
            out = out.replace(secret.as_str(), MASK_SECRET);
            hits += found;
        }
    }
    (out, hits)
}

/// Where a manifest entry comes from, and whether it was there.
fn source_text(paths: &AppPaths, name: &str, logs: u32) -> (String, bool) {
    match name {
        "listeners.txt" => (render_listeners(), true),
        "routes.txt" => (render_routes(), true),
        "service.txt" => (render_service(), true),
        "proxy.txt" => (render_proxy(paths), true),
        other => match source_path(paths, other) {
            Some(path) => match fs::read_to_string(&path) {
                Ok(text) if other.starts_with("logs\\") => (tail(&text, logs), true),
                Ok(text) => (text, true),
                Err(_) => (String::new(), false),
            },
            None => (String::new(), false),
        },
    }
}

fn source_path(paths: &AppPaths, name: &str) -> Option<PathBuf> {
    match name {
        "VERSION.txt" => Some(paths.version_file()),
        "status.redacted.json" => Some(paths.status_file()),
        "state.redacted.json" => Some(paths.state_file()),
        "state.last.redacted.json" => Some(paths.state_last_file()),
        "localegress.redacted.json" => Some(paths.config_file()),
        "controller.redacted.json" => Some(paths.controller_file()),
        "generated.redacted.yaml" => Some(paths.generated_config()),
        "guard.redacted.json" => std::env::var_os("LOCALAPPDATA")
            .map(|dir| PathBuf::from(dir).join("LocalEgress").join("proxy-guard.state.json")),
        other => {
            let log = other.strip_prefix("logs\\")?;
            Some(paths.logs_dir().join(log))
        }
    }
}

fn render_listeners() -> String {
    match listeners::list_tcp_listeners() {
        Ok(mut table) => {
            listeners::sort_listeners(&mut table);
            let mut out = String::from("# local TCP listeners (GetExtendedTcpTable, read-only)\r\n");
            out.push_str("address | port | pid | process\r\n");
            for info in table {
                out.push_str(&format!(
                    "{} | {} | {} | {}\r\n",
                    info.address,
                    info.port,
                    info.pid,
                    info.process.as_deref().unwrap_or("-")
                ));
            }
            out
        }
        Err(err) => format!("# listing listeners failed: {err}\r\n"),
    }
}

fn render_routes() -> String {
    let mut out = String::from("# IPv4 default route (GetBestRoute2, read-only)\r\n");
    match route::default_route() {
        Ok(Some(found)) => {
            let adapter = le_core::win::adapter::by_index(found.interface_index)
                .ok()
                .flatten()
                .map(|info| info.name)
                .unwrap_or_default();
            out.push_str(&format!(
                "default via {} dev {} (ifIndex {}) prefix /{}\r\n",
                found.gateway, adapter, found.interface_index, found.prefix_len
            ));
        }
        Ok(None) => out.push_str("# no default route\r\n"),
        Err(err) => out.push_str(&format!("# reading the default route failed: {err}\r\n")),
    }
    out
}

fn render_service() -> String {
    match service::query("LocalEgress") {
        Ok(state) => format!("# SCM state for the LocalEgress service\r\nstate: {}\r\n", state.as_str()),
        Err(err) => format!("# querying the service failed: {err}\r\n"),
    }
}

fn render_proxy(paths: &AppPaths) -> String {
    let mut out = String::from(
        "# WinINET proxy as published by the service in status.json\r\n\
         # (this exporter reads no registry key of its own)\r\n",
    );
    match fs::read_to_string(paths.status_file()) {
        Ok(text) => match StatusSnapshot::from_json(&text) {
            Ok(status) => {
                out.push_str(&format!("ProxyEnable: {}\r\n", status.proxy_enable));
                out.push_str(&format!("ProxyServer: {}\r\n", status.proxy_server));
            }
            Err(err) => out.push_str(&format!("# status.json did not parse: {err}\r\n")),
        },
        Err(err) => out.push_str(&format!("# status.json unreadable: {err}\r\n")),
    }
    out
}

/// Last `count` lines, keeping the newest: logs grow from the bottom.
fn tail(text: &str, count: u32) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let take = count as usize;
    if lines.len() <= take {
        return text.to_string();
    }
    let mut out = lines[lines.len() - take..].join("\r\n");
    out.push_str("\r\n");
    out
}

fn render_manifest(entries: &[Entry]) -> String {
    let mut out = String::from("LocalEgress diagnostic bundle\r\n");
    out.push_str("name | bytes | state | description\r\n");
    for entry in entries {
        let state = if entry.present { "ok" } else { "absent" };
        let bytes = entry.text.len();
        let description = entry.description;
        out.push_str(&format!("{} | {} | {} | {}\r\n", entry.name, bytes, state, description));
    }
    out
}

fn render_readme(logs: u32) -> String {
    format!(
        "LocalEgress diagnostic bundle\r\n\
         \r\n\
         Everything here was produced locally and masked before it was written. Nothing in this archive\r\n\
         was uploaded anywhere by the exporter.\r\n\
         \r\n\
         Masked (replaced, never dropped, so the shape of a line stays readable):\r\n\
         \r\n\
         * controller and mihomo secrets        -> <secret>\r\n\
         * Authorization: Bearer ... values     -> <token>\r\n\
         * public IPv4 addresses                -> <public-ip>\r\n\
         * private/LAN IPv4 addresses           -> <lan-ip>\r\n\
         * <drive>:\\Users\\<name> paths          -> %USERPROFILE%\r\n\
         \r\n\
         Kept on purpose, because the diagnosis depends on them:\r\n\
         \r\n\
         * loopback addresses (127.0.0.0/8)\r\n\
         * 0.0.0.0 and 255.255.255.255\r\n\
         * the hotspot subnet 192.168.137.0/24\r\n\
         * interface names, ports and process ids\r\n\
         \r\n\
         Log files carry the last {logs} lines each.\r\n\
         \r\n\
         listeners.txt, routes.txt and service.txt were read through the Windows API\r\n\
         (GetExtendedTcpTable, GetBestRoute2, QueryServiceStatusEx). This exporter starts no process.\r\n\
         proxy.txt repeats the WinINET values the service already published in status.json.\r\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tail_keeps_the_newest_lines() {
        let text = "1\n2\n3\n4\n5\n";
        assert_eq!(tail(text, 2), "4\r\n5\r\n");
        assert_eq!(tail(text, 10), text);
    }

    #[test]
    fn literal_secret_scrub_catches_shapes_no_pattern_knows() {
        let secret = "abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789".to_string();
        let line = format!("2026-12-20 10:00:00  controller secret={secret} attached\n");
        let (masked, hits) = scrub_literals(&line, std::slice::from_ref(&secret));
        assert_eq!(hits, 1);
        assert!(!masked.contains(secret.as_str()), "{masked}");
        assert!(masked.contains(MASK_SECRET), "{masked}");
    }

    #[test]
    fn a_dry_run_report_carries_no_path() {
        let mut bundle = Bundle {
            target: PathBuf::from("x.zip"),
            entries: Vec::new(),
            secrets: 0,
            ips: 2,
            paths: 1,
            dry_run: true,
        };
        assert_eq!(bundle.report().path, "");
        assert_eq!(bundle.report().ips, 2);
        // Writing a dry-run bundle is a no-op, so nothing can appear on disk.
        assert!(write_zip(&bundle).is_ok());
        assert!(!Path::new("x.zip").exists());

        bundle.dry_run = false;
        assert_eq!(bundle.report().path, "x.zip");
    }

    #[test]
    fn the_manifest_lists_sizes_and_absence() {
        let entries = vec![
            Entry {
                name: "a.txt".to_string(),
                description: "first",
                text: "abc".to_string(),
                present: true,
            },
            Entry {
                name: "b.txt".to_string(),
                description: "second",
                text: String::new(),
                present: false,
            },
        ];
        let manifest = render_manifest(&entries);
        assert!(manifest.contains("a.txt | 3 | ok | first"), "{manifest}");
        assert!(manifest.contains("b.txt | 0 | absent | second"), "{manifest}");
    }
}
