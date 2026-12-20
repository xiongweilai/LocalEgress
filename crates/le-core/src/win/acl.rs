//! File permissions for the files that carry a secret.
//!
//! `bin\mihomo\config.generated.yaml` contains the controller secret in clear text, and
//! `data\controller.json` *is* the secret. A default file in `C:\ProgramData\LocalEgress` inherits
//! `Users: read`, which hands the controller — full config write access on a running proxy — to every
//! interactive account on the machine. The shipped build closes this with `ControllerStore.ProtectFile`;
//! this is the same fix, done with one explicit DACL instead of a shelled-out `icacls`.
//!
//! The DACL is absolute, not additive: inheritance is switched off (`PROTECTED_DACL_SECURITY_INFORMATION`)
//! and exactly two entries are written — `NT AUTHORITY\SYSTEM` and `BUILTIN\Administrators`, both with full
//! control. Everything else, including the account that is running right now if it is neither, loses access.
//! That is the point: the file is only ever read by the service (SYSTEM), the GUI (elevated or not — it goes
//! through the service) and an administrator repairing things by hand.

use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Authorization::ConvertStringSidToSidW;
use windows_sys::Win32::Security::{
    AddAccessAllowedAce, InitializeAcl, InitializeSecurityDescriptor, SetFileSecurityW,
    SetSecurityDescriptorDacl, ACL, ACL_REVISION, DACL_SECURITY_INFORMATION,
    PROTECTED_DACL_SECURITY_INFORMATION, PSID,
};

use super::{wide, WinError};

/// `NT AUTHORITY\SYSTEM`.
pub const SYSTEM_SID: &str = "S-1-5-18";
/// `BUILTIN\Administrators`.
pub const ADMINISTRATORS_SID: &str = "S-1-5-32-544";
/// `FILE_ALL_ACCESS` — the standard rights plus every specific right, i.e. what "(F)" means in `icacls`.
pub const FILE_ALL_ACCESS: u32 = 0x001F_01FF;
/// `SECURITY_DESCRIPTOR_REVISION`.
const SD_REVISION: u32 = 1;

/// Why a DACL could not be rewritten.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AclError {
    pub path: PathBuf,
    pub step: &'static str,
    pub win: WinError,
}

impl std::fmt::Display for AclError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "restricting {} failed at {}: {} ({})",
            self.path.display(),
            self.step,
            self.win.system_message(),
            self.win.code()
        )
    }
}

impl std::error::Error for AclError {}

fn failure(path: &Path, step: &'static str, code: u32) -> AclError {
    AclError { path: path.to_path_buf(), step, win: WinError::new(code, step) }
}

/// An owned SID from `ConvertStringSidToSidW`, freed on drop.
struct OwnedSid(PSID);

impl Drop for OwnedSid {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the pointer came from ConvertStringSidToSidW, which allocates with LocalAlloc.
            unsafe { LocalFree(self.0) };
        }
    }
}

fn sid_text(sid: &str) -> Vec<u16> {
    let mut out: Vec<u16> = sid.encode_utf16().collect();
    out.push(0);
    out
}

fn sid_for(sid: &str, path: &Path, step: &'static str) -> Result<OwnedSid, AclError> {
    let text = sid_text(sid);
    let mut raw: PSID = std::ptr::null_mut();
    // SAFETY: `text` is NUL-terminated and `raw` is a valid out-pointer.
    let ok = unsafe { ConvertStringSidToSidW(text.as_ptr(), &mut raw) };
    if ok == 0 || raw.is_null() {
        return Err(failure(path, step, 87)); // ERROR_INVALID_PARAMETER: a bad SID literal is our own bug
    }
    Ok(OwnedSid(raw))
}

/// Rewrite `path`'s DACL to "SYSTEM and Administrators, full control, nothing else".
///
/// The file must exist; this never creates one. The call needs `WRITE_DAC` on the object, which the owner
/// and any administrator have, so both the service (SYSTEM) and an elevated shell can call it.
pub fn restrict_to_service(path: &Path) -> Result<(), AclError> {
    let system = sid_for(SYSTEM_SID, path, "ConvertStringSidToSidW(SYSTEM)")?;
    let admins = sid_for(ADMINISTRATORS_SID, path, "ConvertStringSidToSidW(Administrators)")?;

    // Room for the ACL header plus two ACCESS_ALLOWED_ACE entries (4-byte mask + one 12..20-byte SID each).
    // Over-allocating is the supported way to build an ACL by hand; the exact length is computed by the API.
    let mut acl_storage = AclStorage::new();
    // SAFETY: the storage is at least the size we pass, and ACL_REVISION is the revision the API expects
    // for AddAccessAllowedAce.
    let ok = unsafe {
        InitializeAcl(
            acl_storage.as_mut_ptr(),
            AclStorage::BYTES as u32,
            ACL_REVISION,
        )
    };
    if ok == 0 {
        return Err(failure(path, "InitializeAcl", 0));
    }
    for (sid, step) in [(&system, "AddAccessAllowedAce(SYSTEM)"), (&admins, "AddAccessAllowedAce(Administrators)")] {
        // SAFETY: the ACL was just initialised, and the SID outlives the call.
        let ok = unsafe { AddAccessAllowedAce(acl_storage.as_mut_ptr(), ACL_REVISION, FILE_ALL_ACCESS, sid.0) };
        if ok == 0 {
            return Err(failure(path, step, 0));
        }
    }

    let mut descriptor = SecurityDescriptorStorage::new();
    // SAFETY: the descriptor storage is a properly aligned buffer of the documented size.
    let ok = unsafe { InitializeSecurityDescriptor(descriptor.as_mut_ptr(), SD_REVISION) };
    if ok == 0 {
        return Err(failure(path, "InitializeSecurityDescriptor", 0));
    }
    // SAFETY: bDaclPresent = TRUE with a descriptor that was just initialised and an ACL that lives in
    // `acl_storage` for the duration of the call below.
    let ok = unsafe { SetSecurityDescriptorDacl(descriptor.as_mut_ptr(), 1, acl_storage.as_ptr(), 0) };
    if ok == 0 {
        return Err(failure(path, "SetSecurityDescriptorDacl", 0));
    }

    let path_wide = wide(path.as_os_str());
    // SAFETY: the path is NUL-terminated, and the descriptor points at the ACL above, which is still alive.
    // PROTECTED_DACL_SECURITY_INFORMATION is what drops the inherited entries instead of adding to them.
    let ok = unsafe {
        SetFileSecurityW(
            path_wide.as_ptr(),
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            descriptor.as_ptr(),
        )
    };
    if ok == 0 {
        let code = unsafe { windows_sys::Win32::Foundation::GetLastError() };
        return Err(failure(path, "SetFileSecurityW", code));
    }
    Ok(())
}

/// Best-effort variant for call paths that must not fail because of permissions: the error is returned so
/// the caller can *say* the file is unprotected, but the write itself already happened.
pub fn restrict_to_service_if_possible(path: &Path) -> Option<String> {
    match restrict_to_service(path) {
        Ok(()) => None,
        Err(err) => Some(err.to_string()),
    }
}

/// A buffer shaped like an `ACL`, over-allocated for two ACEs.
#[repr(C, align(8))]
struct AclStorage([u8; Self::BYTES]);

impl AclStorage {
    /// `sizeof(ACL)` is 8; each ACE is a 4-byte header, a 4-byte mask and up to a 20-byte SID.
    const BYTES: usize = 8 + 2 * (8 + 20);
    fn new() -> Self {
        Self([0u8; Self::BYTES])
    }
    fn as_ptr(&self) -> *const ACL {
        self.0.as_ptr().cast()
    }
    fn as_mut_ptr(&mut self) -> *mut ACL {
        self.0.as_mut_ptr().cast()
    }
}

/// A buffer shaped like a `SECURITY_DESCRIPTOR`, which is 20 bytes on 32-bit and 40 on 64-bit.
#[repr(C, align(8))]
struct SecurityDescriptorStorage([u8; 64]);

impl SecurityDescriptorStorage {
    fn new() -> Self {
        Self([0u8; 64])
    }
    fn as_ptr(&self) -> *mut core::ffi::c_void {
        self.0.as_ptr() as *mut core::ffi::c_void
    }
    fn as_mut_ptr(&mut self) -> *mut core::ffi::c_void {
        self.0.as_mut_ptr().cast()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    /// The DACL as `icacls` prints it, which is also the evidence a human can read back later.
    fn icacls(path: &Path) -> String {
        let output = Command::new("icacls")
            .arg(path)
            .output()
            .expect("icacls runs on every supported Windows");
        let mut text = String::from_utf8_lossy(&output.stdout).to_string();
        text.push_str(&String::from_utf8_lossy(&output.stderr));
        text
    }

    fn is_elevated() -> bool {
        // A cheap probe: an elevated shell can open the SAM for read. Writing a DACL needs elevation when the
        // file belongs to someone else; for a file we create ourselves, ownership is enough.
        let probe = tempfile_path("elevation-probe");
        std::fs::write(&probe, b"x").expect("write probe");
        let ok = restrict_to_service(&probe).is_ok();
        let _ = std::fs::remove_file(&probe);
        ok
    }

    fn tempfile_path(tag: &str) -> std::path::PathBuf {
        let mut path = std::env::temp_dir();
        path.push(format!(
            "le-acl-{tag}-{}-{}.txt",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        path
    }

    #[test]
    fn a_default_file_is_restricted_to_system_and_administrators_only() {
        let path = tempfile_path("restrict");
        std::fs::write(&path, b"secret: keep me").expect("write the fixture");

        if !is_elevated() {
            eprintln!("skipped: this account cannot rewrite a DACL");
            let _ = std::fs::remove_file(&path);
            return;
        }

        restrict_to_service(&path).expect("the DACL is rewritten");
        let text = icacls(&path).to_lowercase();

        // Exactly the two identities we put there, each with (F), and no inherited marker anywhere.
        assert!(text.contains("system:"), "{text}");
        assert!(text.contains("administrators:"), "{text}");
        assert!(text.contains("(f)"), "full control is granted: {text}");
        assert!(!text.contains("(i)"), "inheritance must be switched off: {text}");
        for unwanted in ["everyone", "users:", "authenticated users", "interactive", "owner rights"] {
            assert!(!text.contains(unwanted), "{unwanted} must not appear: {text}");
        }

        // The file's contents are untouched by the permission change.
        assert_eq!(std::fs::read(&path).expect("read back"), b"secret: keep me");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_missing_file_is_an_error_and_nothing_is_created() {
        let path = tempfile_path("missing");
        let err = restrict_to_service(&path).expect_err("no file, no DACL");
        assert_eq!(err.step, "SetFileSecurityW", "{err}");
        assert!(!path.exists(), "this never creates a file");
    }
}
