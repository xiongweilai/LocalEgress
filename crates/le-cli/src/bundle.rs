//! The `diag` bundle: assembly, masking and the zip write.
//!
//! Contract: `docs\contract-spec.md` §8, with `le_core::diag::MANIFEST` as the file list and
//! `le_core::diag::redact` as the only masking pass — there is no second implementation here, so a
//! bundle produced by the Rust build reads exactly like the one the C# build produced.
//!
//! Planning and writing are the same function: [`build`] produces the full byte list in memory and
//! prints nothing, and [`write_zip`] persists it. `--dry-run` stops after `build`, which is what makes
//! "dry run creates no file and no directory" true by construction rather than by a flag check.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

use le_core::diag::{self, MASK_SECRET, MANIFEST};
use le_core::fsx::utc_compact;
use le_core::{AppPaths, ControllerConfig};

/// One file inside the bundle, already masked.
pub struct Entry {
    pub name: String,
    pub description: &'static str,
    pub text: String,
    /// `false` when the source on disk was absent, so the manifest can say so instead of claiming `0 B`.
    pub present: bool,
    /// `true` for content the bundle generates (listeners, routes, manifest, README).
    pub generated: bool,
}

impl Entry {
    pub fn bytes(&self) -> usize {
        self.text.len()
    }
}

pub struct Bundle {
    pub target: PathBuf,
    pub entries: Vec<Entry>,
    /// Masked-item counts, for the one-line summary printed before writing.
    pub secrets: usize,
    pub ips: usize,
    pub paths: usize,
}

impl Bundle {
    pub fn files_present(&self) -> usize {
        self.entries.iter().filter(|entry| entry.present).count()
    }
}

/// Assemble the whole bundle in memory. Touches nothing on disk except reads.
pub fn build(paths: &AppPaths, out_dir: &Path, logs: u32, now: SystemTime) -> Bundle {
    let mut entries: Vec<Entry> = Vec::new();
    let mut secrets = 0;
    let mut ips = 0;
    let mut masked_paths = 0;
    // Pattern masking covers the shapes the contract lists. The live secret is also scrubbed literally,
    // because a log line like `secret=<hex>` matches no pattern but must never leave the machine.
    let known = known_secrets(paths);

    for (name, description) in MANIFEST {
        if *name == "manifest.txt" || *name == "README.txt" {
            continue;
        }
        let (raw, present, generated) = source_text(paths, name, logs);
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
            generated,
        });
    }

    let manifest = render_manifest(&entries);
    entries.push(Entry {
        name: "manifest.txt".to_string(),
        description: MANIFEST
            .iter()
            .find(|(name, _)| *name == "manifest.txt")
            .map(|(_, description)| *description)
            .unwrap_or("this list, with sizes"),
        text: manifest,
        present: true,
        generated: true,
    });
    entries.push(Entry {
        name: "README.txt".to_string(),
        description: MANIFEST
            .iter()
            .find(|(name, _)| *name == "README.txt")
            .map(|(_, description)| *description)
            .unwrap_or("what was masked and how"),
        text: render_readme(logs),
        present: true,
        generated: true,
    });

    // Keep the zip in manifest order even though the manifest itself had to be built last.
    let order: Vec<String> = MANIFEST.iter().map(|(name, _)| (*name).to_string()).collect();
    entries.sort_by_key(|entry| order.iter().position(|name| *name == entry.name).unwrap_or(usize::MAX));

    Bundle {
        target: out_dir.join(format!("LocalEgress-diag-{}.zip", utc_compact(now))),
        entries,
        secrets,
        ips,
        paths: masked_paths,
    }
}

/// Persist the bundle. The parent directory is created here and nowhere else.
pub fn write_zip(bundle: &Bundle) -> Result<(), String> {
    if let Some(parent) = bundle.target.parent() {
        fs::create_dir_all(parent)
            .map_err(|err| format!("cannot create {}: {err}", parent.display()))?;
    }
    let file = fs::File::create(&bundle.target)
        .map_err(|err| format!("cannot create {}: {err}", bundle.target.display()))?;
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);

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

/// Every secret the local record still knows about. A record that cannot be parsed contributes nothing:
/// the pattern rules still run, and the bundle is never blocked on a malformed file.
fn known_secrets(paths: &AppPaths) -> Vec<String> {
    let Ok(text) = fs::read_to_string(paths.controller_file()) else {
        return Vec::new();
    };
    match ControllerConfig::from_json(&text) {
        Ok(cfg) if cfg.secret.len() >= 8 => vec![cfg.secret],
        _ => Vec::new(),
    }
}

/// Replace exact occurrences of a known secret, whatever the surrounding text looks like.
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

/// Where a manifest entry comes from, and whether it is copied or generated.
fn source_text(paths: &AppPaths, name: &str, logs: u32) -> (String, bool, bool) {
    match name {
        "listeners.txt" => (capture("netstat", &["-ano", "-p", "TCP"]), true, true),
        "routes.txt" => (capture("route", &["print", "-4"]), true, true),
        "service.txt" => (capture("sc", &["query", "LocalEgress"]), true, true),
        "proxy.txt" => (capture("netsh", &["winhttp", "show", "proxy"]), true, true),
        other => match source_path(paths, other) {
            Some(path) => match fs::read_to_string(&path) {
                Ok(text) if other.starts_with("logs\\") => (tail(&text, logs), true, false),
                Ok(text) => (text, true, false),
                Err(_) => (String::new(), false, false),
            },
            None => (String::new(), false, false),
        },
    }
}

fn source_path(paths: &AppPaths, name: &str) -> Option<PathBuf> {
    let path = match name {
        "VERSION.txt" => paths.version_file(),
        "status.redacted.json" => paths.status_file(),
        "state.redacted.json" => paths.state_file(),
        "state.last.redacted.json" => paths.state_last_file(),
        "localegress.redacted.json" => paths.config_file(),
        "controller.redacted.json" => paths.controller_file(),
        "generated.redacted.yaml" => paths.generated_config(),
        "guard.redacted.json" => std::env::var_os("LOCALAPPDATA")
            .map(|p| PathBuf::from(p).join("LocalEgress").join("proxy-guard.state.json"))?,
        other => {
            let log = other.strip_prefix("logs\\")?;
            paths.logs_dir().join(log)
        }
    };
    Some(path)
}

/// Run a read-only Windows tool. A missing tool or a non-zero exit yields an explanatory line instead of
/// failing the bundle: a diagnostic package that refuses to build is worse than one with a gap.
fn capture(program: &str, args: &[&str]) -> String {
    match Command::new(program).args(args).output() {
        Ok(output) if output.status.success() => String::from_utf8_lossy(&output.stdout)
            .replace("\r\n", "\n")
            .replace('\r', "\n"),
        Ok(output) => format!(
            "# {program} {} exited with {}\n{}",
            args.join(" "),
            output.status,
            String::from_utf8_lossy(&output.stdout)
        ),
        Err(err) => format!("# {program} {} could not run: {err}\n", args.join(" ")),
    }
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
        out.push_str(&format!(
            "{} | {} | {} | {}\r\n",
            entry.name,
            entry.bytes(),
            state,
            entry.description
        ));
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
         listeners.txt, routes.txt, service.txt and proxy.txt are captured read-only from netstat,\r\n\
         route print, sc query and netsh winhttp show proxy. A failed capture is recorded as a comment\r\n\
         in the same file instead of being silently skipped.\r\n"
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
        let line = format!("2026-12-20T10:00:00Z  controller secret={secret} attached\n");
        let (masked, hits) = scrub_literals(&line, std::slice::from_ref(&secret));
        assert_eq!(hits, 1);
        assert!(!masked.contains(secret.as_str()), "{masked}");
        assert!(masked.contains("<secret>"), "{masked}");
    }

    #[test]
    fn manifest_lists_every_entry_with_its_size() {
        let entries = vec![
            Entry {
                name: "a.txt".to_string(),
                description: "first",
                text: "abc".to_string(),
                present: true,
                generated: false,
            },
            Entry {
                name: "b.txt".to_string(),
                description: "second",
                text: String::new(),
                present: false,
                generated: true,
            },
        ];
        let manifest = render_manifest(&entries);
        assert!(manifest.contains("a.txt | 3 | ok | first"), "{manifest}");
        assert!(manifest.contains("b.txt | 0 | absent | second"), "{manifest}");
    }
}

