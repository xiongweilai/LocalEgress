//! Atomic writes and size-based log rotation.
//!
//! Contract: `docs\contract-spec.md` §3 (a snapshot is rewritten atomically, temp + replace), invariant 5
//! (never leave a half-written journal behind) and §11 (log ceilings: `log_rotate_mb` with `log_keep`
//! copies, clamped 1–20, `<= 0` falls back to 10 MB).
//!
//! The replace step is `MoveFileExW(.., MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)`: same
//! directory, so the rename stays on one volume and cannot be observed half-done. A failure removes the
//! temporary file and returns an error that names both paths.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION, SYSTEMTIME,
};
use windows_sys::Win32::Storage::FileSystem::{
    MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;

use crate::config::SupervisorConfig;

/// Fallback when `log_rotate_mb` is missing or `<= 0`.
pub const DEFAULT_ROTATE_MB: u32 = 10;
pub const MIN_KEEP: u32 = 1;
pub const MAX_KEEP: u32 = 20;

static TEMP_COUNTER: AtomicU32 = AtomicU32::new(0);

/// Write `bytes` to `path` atomically: temp file in the same directory, flush + `sync_all`, then replace.
///
/// On any failure the temporary file is removed, so a crash or a permission problem never leaves a
/// `.tmp` behind. Missing parent directories are created first.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("refusing to write {}: it has no parent directory", path.display()),
        )
    })?;
    fs::create_dir_all(parent)
        .map_err(|err| contextual("create directory for", parent, err))?;

    let temp = temp_path(path);
    let mut file = match OpenOptions::new().write(true).create_new(true).open(&temp) {
        Ok(file) => file,
        Err(err) => return Err(contextual("create temporary file", &temp, err)),
    };

    let written = file
        .write_all(bytes)
        .and_then(|()| file.flush())
        .and_then(|()| file.sync_all());
    drop(file);

    let outcome = match written {
        Ok(()) => replace_file(&temp, path),
        Err(err) => Err(contextual("write temporary file", &temp, err)),
    };
    if outcome.is_err() {
        let _ = fs::remove_file(&temp);
    }
    outcome
}

/// Read a file as text, `None` when it is absent or unreadable (a missing journal is normal).
pub fn read_text(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok()
}

fn temp_path(path: &Path) -> PathBuf {
    let sequence = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    let temp_name = format!(".{name}.{}-{sequence}.tmp", std::process::id());
    match path.parent() {
        Some(parent) => parent.join(temp_name),
        None => PathBuf::from(temp_name),
    }
}

fn wide(path: &Path) -> Vec<u16> {
    let mut units: Vec<u16> = path.as_os_str().encode_wide().collect();
    units.push(0);
    units
}

fn replace_file(from: &Path, to: &Path) -> io::Result<()> {
    let from_wide = wide(from);
    let to_wide = wide(to);
    // A reader can hold the destination open for a few milliseconds — an antivirus scan, the window reading
    // the snapshot it just noticed, a file manager preview. `MoveFileExW` then fails with
    // ERROR_ACCESS_DENIED (5) or ERROR_SHARING_VIOLATION (32), and a single attempt throws the whole publish
    // away (field: `writing status.json failed … os error 5`, three times in one standby hour). Retry
    // briefly — 5 + 10 + 20 + 40 ms, four retries at most, so the caller never stalls for long.
    const BACKOFF_MS: [u64; 4] = [5, 10, 20, 40];
    let mut retries = 0u32;
    loop {
        // SAFETY: both buffers are NUL-terminated UTF-16 owned by this call and outlive it.
        let ok = unsafe {
            MoveFileExW(
                from_wide.as_ptr(),
                to_wide.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if ok != 0 {
            return Ok(());
        }
        let err = io::Error::last_os_error();
        let transient = matches!(
            err.raw_os_error(),
            Some(e) if e == ERROR_ACCESS_DENIED as i32 || e == ERROR_SHARING_VIOLATION as i32
        );
        if !transient || retries as usize >= BACKOFF_MS.len() {
            return Err(io::Error::new(
                err.kind(),
                format!(
                    "MoveFileExW({} -> {}) failed: {err} (after {retries} retries)",
                    from.display(),
                    to.display()
                ),
            ));
        }
        std::thread::sleep(Duration::from_millis(BACKOFF_MS[retries as usize]));
        retries += 1;
    }
}

fn contextual(operation: &str, path: &Path, err: io::Error) -> io::Error {
    io::Error::new(err.kind(), format!("{operation} {}: {err}", path.display()))
}

// ---------------------------------------------------------------------------
// Rotating logger
// ---------------------------------------------------------------------------

/// UTF-8 byte-order mark, written once when a log file is created (T1.4).
const UTF8_BOM: &[u8] = &[0xEF, 0xBB, 0xBF];

/// One log area (`watcher.log`, `guard.log`, `upstream-switch.log`).
///
/// Rotation is size-triggered at the next write, exactly like the shipped build: a quiet period never
/// rotates an already small file. Copies are `.1` (newest) through `.keep` (oldest); `.keep` is dropped
/// when the next rotation happens, which bounds the area at `(keep + 1) × max_bytes`.
pub struct RotatingLogger {
    path: PathBuf,
    max_bytes: u64,
    keep: u32,
}

impl RotatingLogger {
    /// Clamp the config values the way the contract requires: `rotate_mb <= 0` → 10 MB, `keep` 1–20.
    pub fn new(path: impl Into<PathBuf>, rotate_mb: u32, keep: u32) -> Self {
        let mb = if rotate_mb == 0 { DEFAULT_ROTATE_MB } else { rotate_mb };
        Self {
            path: path.into(),
            max_bytes: u64::from(mb) * 1024 * 1024,
            keep: keep.clamp(MIN_KEEP, MAX_KEEP),
        }
    }

    /// Raw byte ceiling — used by tests and by callers that already know the byte budget.
    pub fn with_limits(path: impl Into<PathBuf>, max_bytes: u64, keep: u32) -> Self {
        Self {
            path: path.into(),
            max_bytes,
            keep: keep.clamp(MIN_KEEP, MAX_KEEP),
        }
    }

    /// Build from `supervisor.log_rotate_mb` / `supervisor.log_keep` (clamping included).
    pub fn from_supervisor(path: impl Into<PathBuf>, supervisor: &SupervisorConfig) -> Self {
        Self::new(path, supervisor.log_rotate_mb, supervisor.log_keep)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn max_bytes(&self) -> u64 {
        self.max_bytes
    }

    pub fn keep(&self) -> u32 {
        self.keep
    }

    /// Append one timestamped line, rotating first when the current file is over the ceiling.
    ///
    /// T1.4 (2.3.1): a **new** log file starts with a UTF-8 BOM. The content was already UTF-8, but Windows
    /// PowerShell 5.1 and Notepad read a BOM-less file as ANSI, so a Chinese adapter name in P3's evidence
    /// (`以太网`) displayed as `浠ュお缃?` — the bytes were right, the reading was wrong. The BOM makes the two
    /// sides agree, and appends never add a second one.
    pub fn write_line(&self, message: &str) -> io::Result<()> {
        self.rotate_if_needed()?;
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)
                .map_err(|err| contextual("create log directory", parent, err))?;
        }
        let fresh = fs::metadata(&self.path).map(|meta| meta.len() == 0).unwrap_or(true);
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .map_err(|err| contextual("open log", &self.path, err))?;
        if fresh {
            file.write_all(UTF8_BOM)
                .map_err(|err| contextual("write log BOM", &self.path, err))?;
        }
        let line = format!("{}  {}\r\n", local_stamp(), message.trim_end());
        file.write_all(line.as_bytes())
            .map_err(|err| contextual("append log", &self.path, err))
    }

    /// Rotate when the file is strictly larger than the ceiling. Returns whether anything moved.
    pub fn rotate_if_needed(&self) -> io::Result<bool> {
        let size = match fs::metadata(&self.path) {
            Ok(meta) => meta.len(),
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(err) => return Err(contextual("stat log", &self.path, err)),
        };
        if size <= self.max_bytes {
            return Ok(false);
        }

        for index in (1..self.keep).rev() {
            let from = numbered(&self.path, index);
            if from.exists() {
                let to = numbered(&self.path, index + 1);
                fs::rename(&from, &to).map_err(|err| contextual("rotate log", &from, err))?;
            }
        }
        let first = numbered(&self.path, 1);
        fs::rename(&self.path, &first).map_err(|err| contextual("rotate log", &self.path, err))?;
        Ok(true)
    }
}

fn numbered(path: &Path, index: u32) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(format!(".{index}"));
    PathBuf::from(name)
}

/// `YYYYMMDD-HHMMSS` (UTC). Used where a file name needs a stamp and colons are not allowed.
pub fn utc_compact(now: SystemTime) -> String {
    let digits: String = utc_stamp(now).chars().filter(char::is_ascii_digit).collect();
    match digits.split_at_checked(8) {
        Some((date, time)) => format!("{date}-{time}"),
        None => "00000000-000000".to_string(),
    }
}

/// `YYYY-MM-DD HH:MM:SS` in the machine's local timezone — the format every log line of the shipped build
/// uses (`2026-12-20 18:52:40  message`), so logs from both implementations line up in a diff or a merge.
pub fn local_stamp() -> String {
    // SAFETY: GetLocalTime writes a SYSTEMTIME into the provided pointer; all-zero is a valid start value.
    let mut now: SYSTEMTIME = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut now) };
    format_local(&now)
}

/// Render a `SYSTEMTIME` as `YYYY-MM-DD HH:MM:SS`. Pure, so the format is testable without a clock.
pub fn format_local(time: &SYSTEMTIME) -> String {
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        time.wYear, time.wMonth, time.wDay, time.wHour, time.wMinute, time.wSecond
    )
}

/// `YYYY-MM-DDTHH:MM:SSZ` in UTC. Kept for artefacts whose name must not depend on the local zone.
fn utc_stamp(now: SystemTime) -> String {
    let seconds = now.duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let days = (seconds / 86_400) as i64;
    let rest = seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    let (hour, minute, second) = (rest / 3600, (rest % 3600) / 60, rest % 60);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// Howard Hinnant's `civil_from_days`: days since 1970-01-01 → (year, month, day).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let mut year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let mp = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    if month <= 2 {
        year += 1;
    }
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn lab(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("le-r1-fsx-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("lab dir");
        dir
    }

    fn temp_files(dir: &Path) -> Vec<String> {
        fs::read_dir(dir)
            .expect("read dir")
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".tmp"))
            .collect()
    }

    #[test]
    fn atomic_write_replaces_existing_and_leaves_no_temp_files() {
        let dir = lab("replace");
        let target = dir.join("status.json");

        atomic_write(&target, br#"{"health":false}"#).expect("first write");
        assert_eq!(read_text(&target).expect("read back"), r#"{"health":false}"#);

        atomic_write(&target, br#"{"health":true,"leaseId":"abc"}"#).expect("overwrite");
        assert_eq!(
            read_text(&target).expect("read back"),
            r#"{"health":true,"leaseId":"abc"}"#
        );
        assert!(temp_files(&dir).is_empty(), "temp file left behind: {:?}", temp_files(&dir));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn atomic_write_creates_missing_directories() {
        let dir = lab("mkdir");
        let target = dir.join("data").join("logs").join("VERSION");
        atomic_write(&target, b"1.1.7\r\n").expect("write into a new tree");
        assert_eq!(read_text(&target).expect("read back"), "1.1.7\r\n");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn atomic_write_cleans_up_when_the_replace_fails() {
        let dir = lab("failing");
        // A directory cannot be replaced by a file, so MoveFileExW fails after the temp file exists.
        let target = dir.join("occupied");
        fs::create_dir_all(&target).expect("make target a directory");

        let err = atomic_write(&target, b"data").expect_err("replace must fail");
        let message = err.to_string();
        assert!(message.contains("MoveFileExW"), "error lacks context: {message}");
        assert_eq!(temp_files(&dir), Vec::<String>::new(), "temp file was not cleaned up");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_new_log_file_carries_one_utf8_bom_and_keeps_chinese_intact() {
        // T1.4: `192.168.1.1@以太网` was stored as UTF-8 and displayed as `192.168.1.1@浠ュお缃?` because
        // PowerShell read the BOM-less file as GBK. The BOM fixes the reader; the bytes were never the problem.
        let dir = lab("bom");
        let path = dir.join("watcher.log");
        let logger = RotatingLogger::with_limits(&path, 1_000, 2);
        logger.write_line("audit-probe probe=p3 evidence=resolvers=192.168.1.1@以太网").expect("append");
        logger.write_line("second line").expect("append");

        let bytes = fs::read(&path).expect("read bytes");
        assert_eq!(&bytes[..3], UTF8_BOM, "a created log file starts with the BOM");
        assert_eq!(
            bytes.iter().filter(|byte| **byte == 0xEF).count(),
            1,
            "an append must not add a second BOM"
        );
        let text = String::from_utf8(bytes).expect("utf-8");
        assert!(text.contains("以太网"), "the adapter name survives verbatim: {text}");
        assert!(text.contains("second line"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn logger_rotation_drops_the_oldest_copy() {
        let dir = lab("rotate");
        let logger = RotatingLogger::with_limits(dir.join("watcher.log"), 200, 2);
        assert_eq!(logger.keep(), 2);
        assert_eq!(logger.max_bytes(), 200);

        for index in 0..10 {
            let line = format!("write-{index:02}-{}", "x".repeat(90));
            logger.write_line(&line).expect("append");
        }

        let current = read_text(&dir.join("watcher.log")).expect("current log");
        assert!(current.contains("write-09"), "current file must hold the newest line");
        assert!(!current.contains("write-05"), "current file was not rotated: {current}");

        let first = read_text(&dir.join("watcher.log.1")).expect(".1 must exist");
        let second = read_text(&dir.join("watcher.log.2")).expect(".2 must exist");
        assert!(first.contains("write-0"), ".1 should be the previous file: {first}");
        assert!(second.contains("write-0"), ".2 should be the one before that: {second}");
        assert!(
            !dir.join("watcher.log.3").exists(),
            "keep=2 must not create a third copy"
        );
        assert!(temp_files(&dir).is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn logger_clamps_rotate_mb_and_keep() {
        let dir = lab("clamp");
        let zero = RotatingLogger::new(dir.join("a.log"), 0, 0);
        assert_eq!(zero.max_bytes(), u64::from(DEFAULT_ROTATE_MB) * 1024 * 1024);
        assert_eq!(zero.keep(), MIN_KEEP);

        let high = RotatingLogger::new(dir.join("b.log"), 5, 999);
        assert_eq!(high.max_bytes(), 5 * 1024 * 1024);
        assert_eq!(high.keep(), MAX_KEEP);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn logger_uses_the_clamped_supervisor_values() {
        let supervisor = SupervisorConfig { log_rotate_mb: 0, log_keep: 0, ..Default::default() };
        let logger = RotatingLogger::from_supervisor(std::env::temp_dir().join("le-r1-clamp.log"), &supervisor);
        assert_eq!(logger.max_bytes(), u64::from(DEFAULT_ROTATE_MB) * 1024 * 1024);
        assert_eq!(logger.keep(), 1, "config default 3 was overridden to 0, clamped to 1");

        let supervisor = SupervisorConfig { log_rotate_mb: 3, log_keep: 4, ..Default::default() };
        let logger = RotatingLogger::from_supervisor(std::env::temp_dir().join("le-r1-clamp2.log"), &supervisor);
        assert_eq!(logger.max_bytes(), 3 * 1024 * 1024);
        assert_eq!(logger.keep(), 4);
    }

    #[test]
    fn small_files_are_not_rotated() {
        let dir = lab("quiet");
        let logger = RotatingLogger::with_limits(dir.join("upstream-switch.log"), 10 * 1024 * 1024, 3);
        logger.write_line("a -> b").expect("append");
        assert!(!logger.rotate_if_needed().expect("rotate check"));
        assert!(!dir.join("upstream-switch.log.1").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn log_lines_carry_a_local_timestamp() {
        // The pure formatter is what the logger prints; the shape must match the C# build exactly.
        let time = SYSTEMTIME {
            wYear: 2026,
            wMonth: 12,
            wDay: 20,
            wDayOfWeek: 0,
            wHour: 18,
            wMinute: 52,
            wSecond: 40,
            wMilliseconds: 123,
        };
        assert_eq!(format_local(&time), "2026-12-20 18:52:40");

        let stamp = local_stamp();
        assert_eq!(stamp.len(), 19, "{stamp}");
        let bytes = stamp.as_bytes();
        assert_eq!(bytes[4], b'-', "{stamp}");
        assert_eq!(bytes[7], b'-', "{stamp}");
        assert_eq!(bytes[10], b' ', "{stamp}");
        assert_eq!(bytes[13], b':', "{stamp}");
        assert_eq!(bytes[16], b':', "{stamp}");
        assert!(!stamp.contains('T') && !stamp.ends_with('Z'), "local, not UTC: {stamp}");

        let year: u16 = stamp[0..4].parse().expect("year");
        let month: u16 = stamp[5..7].parse().expect("month");
        assert!((2020..2100).contains(&year), "{stamp}");
        assert!((1..=12).contains(&month), "{stamp}");
    }

    #[test]
    fn logger_writes_local_time_not_utc() {
        let dir = lab("stamp");
        let logger = RotatingLogger::with_limits(dir.join("guard.log"), 1024, 2);
        logger.write_line("started").expect("append");
        let stamp = read_text(&dir.join("guard.log")).expect("log");
        // T1.4: a fresh file starts with the BOM; the first line is the first line **after** it.
        let text = stamp.strip_prefix('\u{feff}').unwrap_or(&stamp);
        assert!(text.ends_with("  started\r\n"), "{text:?}");
        assert!(!text.contains('T'), "no ISO 'T' separator: {text:?}");
        assert!(!text.contains('Z'), "no UTC 'Z' suffix: {text:?}");
        assert!(text.starts_with(&local_stamp()[0..4]), "today's year: {text:?}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn utc_stamp_keeps_its_iso_shape_for_artefact_names() {
        assert_eq!(utc_stamp(UNIX_EPOCH), "1970-01-01T00:00:00Z");
        assert_eq!(
            utc_stamp(UNIX_EPOCH + Duration::from_secs(1_700_000_000)),
            "2023-11-14T22:13:20Z"
        );
        assert_eq!(
            utc_stamp(UNIX_EPOCH + Duration::from_secs(1_766_189_300)),
            "2025-12-20T00:08:20Z"
        );
        assert_eq!(
            utc_compact(UNIX_EPOCH + Duration::from_secs(1_766_189_300)),
            "20251220-000820"
        );
        assert_eq!(utc_compact(UNIX_EPOCH), "19700101-000000");
    }
}
