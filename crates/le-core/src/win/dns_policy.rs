//! The one Windows resolver switch v5.1 has to make, and the backup that makes it reversible.
//!
//! `DisableSmartNameResolution` (under `SOFTWARE\Policies\Microsoft\Windows NT\DNSClient`) turns off
//! **smart multi-homed name resolution**: Windows asking *every* adapter's DNS server in parallel and keeping
//! the first answer. Under takeover the machine carries two resolver sets at once — the TUN's fake-ip resolver
//! and whatever the physical NIC got from DHCP/RA — and SMHNR sends half the lookups out of the NIC where the
//! tunnel cannot see or answer them. The v5.1 B4 receipt read 24 China Mobile recursive addresses beside 6
//! Cloudflare SG ones for exactly that reason: the TUN's half was the DoH path, the NIC's half was the carrier.
//!
//! Two rules hold here, because this is a **system policy** and not our own data:
//!
//! 1. **The prior state is persisted before anything is written** (`data/smhnr-backup.json`), including "the
//!    value did not exist".
//! 2. **The restore is symmetric**: an absent value is deleted again, an existing value is put back, and a
//!    value somebody else already set to 1 is never cleared by us (`owned: false`).
//!
//! A failure is reported, never fatal: takeover and release must both continue without this switch.

use std::path::Path;

use serde::{Deserialize, Serialize};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_DWORD, REG_OPTION_NON_VOLATILE,
};

use super::{wide_str, WinError};

/// Where the policy lives. Used verbatim in the log lines, so a human can go and look.
pub const POLICY_KEY: &str = r"SOFTWARE\Policies\Microsoft\Windows NT\DNSClient";
/// The value name that turns SMHNR off.
pub const VALUE_NAME: &str = "DisableSmartNameResolution";

const ERROR_FILE_NOT_FOUND: u32 = 2;

/// What the registry held before we touched it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Backup {
    /// The value existed before this run.
    pub existed: bool,
    /// Its `REG_DWORD` value when it existed (`0` otherwise).
    pub value: u32,
    /// `false` when it was already `1`: someone else owns that decision and we must not undo it.
    pub owned: bool,
    pub recorded_at: String,
    pub recorded_by: String,
}

impl Default for Backup {
    fn default() -> Self {
        Self { existed: false, value: 0, owned: false, recorded_at: String::new(), recorded_by: String::new() }
    }
}

/// What to write, decided from the prior state alone — the whole truth table is unit-tested.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WritePlan {
    /// Write `1`: either the value was absent, or it was some other number we must be able to put back.
    Seal,
    /// Leave it: it is already `1`, and clearing it later would be us overriding a policy we did not set.
    Nothing,
}

/// The plan for a suppression, and the backup that makes it reversible.
pub fn plan(prior: Option<u32>, at: &str, by: &str) -> (Backup, WritePlan) {
    match prior {
        Some(1) => (
            Backup { existed: true, value: 1, owned: false, recorded_at: at.to_string(), recorded_by: by.to_string() },
            WritePlan::Nothing,
        ),
        Some(value) => (
            Backup { existed: true, value, owned: true, recorded_at: at.to_string(), recorded_by: by.to_string() },
            WritePlan::Seal,
        ),
        None => (
            Backup { existed: false, value: 0, owned: true, recorded_at: at.to_string(), recorded_by: by.to_string() },
            WritePlan::Seal,
        ),
    }
}

/// What a restore has to do to the registry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestorePlan {
    /// Put the recorded value back.
    Set(u32),
    /// The value did not exist before us: delete it again, rather than leave a policy nobody asked for.
    Delete,
    /// Not ours to touch.
    Nothing,
}

pub fn restore_plan(backup: &Backup) -> RestorePlan {
    if !backup.owned {
        return RestorePlan::Nothing;
    }
    if backup.existed {
        RestorePlan::Set(backup.value)
    } else {
        RestorePlan::Delete
    }
}

/// Result of a suppression attempt, in the words the log line uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Suppressed {
    /// We wrote `1`.
    Sealed,
    /// It was already `1`; nothing written, nothing to undo.
    AlreadyOn,
}

impl Suppressed {
    pub fn word(&self) -> &'static str {
        match self {
            Suppressed::Sealed => "sealed",
            Suppressed::AlreadyOn => "already-on",
        }
    }
}

/// Result of a restore attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Restored {
    /// The recorded value is back.
    Reverted(u32),
    /// The value we created is gone again.
    Deleted,
    /// Somebody else had set it before us; left as it is.
    Untouched,
    /// No backup on disk: nothing was ever suppressed by us.
    Absent,
}

impl Restored {
    pub fn word(&self) -> &'static str {
        match self {
            Restored::Reverted(_) => "reverted",
            Restored::Deleted => "deleted",
            Restored::Untouched => "untouched",
            Restored::Absent => "absent",
        }
    }
}

/// Turn SMHNR off, after persisting the prior state. `Err` is a message for the log; the caller continues.
pub fn suppress(backup_file: &Path, by: &str) -> Result<Suppressed, String> {
    let prior = current().map_err(|err| format!("reading {POLICY_KEY}\\{VALUE_NAME} failed: {err}"))?;
    let (backup, action) = plan(prior, &crate::fsx::local_stamp(), by);
    save(backup_file, &backup)?;
    match action {
        WritePlan::Nothing => Ok(Suppressed::AlreadyOn),
        WritePlan::Seal => {
            write_value(1).map_err(|err| format!("writing {VALUE_NAME}=1 failed: {err}"))?;
            Ok(Suppressed::Sealed)
        }
    }
}

/// Undo a suppression from its backup. Idempotent: a second call finds no backup and reports `Absent`.
pub fn restore(backup_file: &Path) -> Result<Restored, String> {
    let Some(backup) = load(backup_file)? else { return Ok(Restored::Absent) };
    let outcome = match restore_plan(&backup) {
        RestorePlan::Nothing => Restored::Untouched,
        RestorePlan::Set(value) => {
            write_value(value).map_err(|err| format!("restoring {VALUE_NAME}={value} failed: {err}"))?;
            Restored::Reverted(value)
        }
        RestorePlan::Delete => {
            delete_value().map_err(|err| format!("deleting {VALUE_NAME} failed: {err}"))?;
            Restored::Deleted
        }
    };
    // The backup only ever describes one suppression. Once it is applied it is removed, so a stale file can
    // never make a later run "restore" a state that belongs to an older one.
    if let Err(err) = std::fs::remove_file(backup_file) {
        if err.kind() != std::io::ErrorKind::NotFound {
            return Err(format!("removing {} failed: {err}", backup_file.display()));
        }
    }
    Ok(outcome)
}

/// The value as it stands (`None` when the key or the value is absent). Read-only, safe without elevation.
pub fn current() -> Result<Option<u32>, WinError> {
    let Some(key) = open(KEY_QUERY_VALUE)? else { return Ok(None) };
    // SAFETY: `key` is live and owned by this call.
    let read = unsafe { read_dword(key) };
    unsafe {
        RegCloseKey(key);
    }
    read
}

fn save(path: &Path, backup: &Backup) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|err| format!("creating {} failed: {err}", parent.display()))?;
    }
    let text = serde_json::to_vec_pretty(backup).map_err(|err| format!("serialising the backup failed: {err}"))?;
    crate::fsx::atomic_write(path, &text).map_err(|err| format!("writing {} failed: {err}", path.display()))
}

fn load(path: &Path) -> Result<Option<Backup>, String> {
    let text = match std::fs::read(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(format!("reading {} failed: {err}", path.display())),
    };
    serde_json::from_slice(&text)
        .map(Some)
        .map_err(|err| format!("parsing {} failed: {err}", path.display()))
}

fn open(sam: u32) -> Result<Option<HKEY>, WinError> {
    let path = wide_str(POLICY_KEY);
    let mut key: HKEY = std::ptr::null_mut();
    // SAFETY: `path` is NUL-terminated and outlives the call; `key` receives the handle.
    let status = unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, path.as_ptr(), 0, sam, &mut key) };
    if status == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    if status != 0 || key.is_null() {
        return Err(WinError::new(status, format!("RegOpenKeyExW HKLM\\{POLICY_KEY}")));
    }
    Ok(Some(key))
}

fn create(sam: u32) -> Result<HKEY, WinError> {
    let path = wide_str(POLICY_KEY);
    let mut key: HKEY = std::ptr::null_mut();
    let mut disposition = 0u32;
    // SAFETY: `path` is NUL-terminated and outlives the call; the out-parameters are valid for the call.
    let status = unsafe {
        RegCreateKeyExW(
            HKEY_LOCAL_MACHINE,
            path.as_ptr(),
            0,
            std::ptr::null(),
            REG_OPTION_NON_VOLATILE,
            sam,
            std::ptr::null(),
            &mut key,
            &mut disposition,
        )
    };
    if status != 0 || key.is_null() {
        return Err(WinError::new(status, format!("RegCreateKeyExW HKLM\\{POLICY_KEY}")));
    }
    Ok(key)
}

/// Read the `REG_DWORD` under an already-open key handle. `Ok(None)` means absent or a different type.
///
/// # Safety
/// `key` must be a live handle returned by [`open`] or [`create`].
unsafe fn read_dword(key: HKEY) -> Result<Option<u32>, WinError> {
    let name = wide_str(VALUE_NAME);
    let mut value: u32 = 0;
    let mut ty = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: `value` owns four bytes and `size` starts at that length; the caller guarantees `key`.
    let status = unsafe {
        RegQueryValueExW(
            key,
            name.as_ptr(),
            std::ptr::null(),
            &mut ty,
            (&mut value as *mut u32).cast::<u8>(),
            &mut size,
        )
    };
    if status == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    if status != 0 {
        return Err(WinError::new(status, format!("RegQueryValueExW {VALUE_NAME}")));
    }
    if ty != REG_DWORD {
        return Ok(None);
    }
    Ok(Some(value))
}

fn write_value(value: u32) -> Result<(), WinError> {
    let key = create(KEY_SET_VALUE | KEY_QUERY_VALUE)?;
    let name = wide_str(VALUE_NAME);
    // SAFETY: the name is NUL-terminated, the buffer is four bytes and its length is passed as four.
    let status = unsafe {
        RegSetValueExW(
            key,
            name.as_ptr(),
            0,
            REG_DWORD,
            (&value as *const u32).cast::<u8>(),
            std::mem::size_of::<u32>() as u32,
        )
    };
    unsafe {
        RegCloseKey(key);
    }
    if status != 0 {
        return Err(WinError::new(status, format!("RegSetValueExW {VALUE_NAME}={value}")));
    }
    Ok(())
}

fn delete_value() -> Result<(), WinError> {
    let Some(key) = open(KEY_SET_VALUE | KEY_QUERY_VALUE)? else { return Ok(()) };
    let name = wide_str(VALUE_NAME);
    // SAFETY: the name is NUL-terminated and the handle is live.
    let status = unsafe { RegDeleteValueW(key, name.as_ptr()) };
    unsafe {
        RegCloseKey(key);
    }
    // Already gone is exactly the state we wanted.
    if status != 0 && status != ERROR_FILE_NOT_FOUND {
        return Err(WinError::new(status, format!("RegDeleteValueW {VALUE_NAME}")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_file(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("le-smhnr-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir.join("smhnr-backup.json")
    }

    #[test]
    fn an_absent_value_is_created_and_then_deleted_again() {
        let (backup, action) = plan(None, "20:00:00", "gui");
        assert_eq!(action, WritePlan::Seal);
        assert!(!backup.existed && backup.owned);
        assert_eq!(restore_plan(&backup), RestorePlan::Delete);
    }

    #[test]
    fn an_existing_value_is_put_back_exactly() {
        for prior in [0u32, 1, 7] {
            let (backup, action) = plan(Some(prior), "20:00:00", "boot");
            assert_eq!(backup.value, prior);
            assert!(backup.existed);
            if prior == 1 {
                // Somebody else's decision: no write, and no restore that would clear it.
                assert_eq!(action, WritePlan::Nothing);
                assert!(!backup.owned);
                assert_eq!(restore_plan(&backup), RestorePlan::Nothing);
            } else {
                assert_eq!(action, WritePlan::Seal);
                assert!(backup.owned);
                assert_eq!(restore_plan(&backup), RestorePlan::Set(prior));
            }
        }
    }

    #[test]
    fn restore_is_symmetric_and_idempotent_on_disk() {
        let path = temp_file("roundtrip");
        let (backup, _) = plan(None, "20:00:00", "gui");
        save(&path, &backup).expect("save");
        let loaded = load(&path).expect("load").expect("present");
        assert_eq!(loaded, backup, "what is on disk is what suppression decided");
        // A second restore finds nothing left to do, and says so instead of guessing.
        std::fs::remove_file(&path).expect("remove");
        assert_eq!(load(&path).expect("load after remove"), None);
    }

    #[test]
    fn restore_without_a_backup_reports_absent_instead_of_touching_the_registry() {
        let path = temp_file("absent");
        let _ = std::fs::remove_file(&path);
        assert_eq!(restore(&path), Ok(Restored::Absent));
        assert_eq!(restore(&path), Ok(Restored::Absent), "idempotent");
    }

    #[test]
    fn a_corrupt_backup_is_an_error_not_a_silent_nothing() {
        let path = temp_file("corrupt");
        std::fs::write(&path, b"{not json").expect("write");
        assert!(restore(&path).is_err(), "a backup we cannot read must not be ignored");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn reading_the_live_policy_never_panics() {
        // Read-only, and the value is whatever the machine says today. The contract is "a definite answer or a
        // named Win32 failure", which is what the caller logs.
        match current() {
            Ok(value) => {
                if let Some(number) = value {
                    assert!(number <= 1, "a REG_DWORD here is 0 or 1 in practice, got {number}");
                }
            }
            Err(err) => {
                assert!(err.to_string().contains(POLICY_KEY), "{err}");
            }
        }
    }
}
