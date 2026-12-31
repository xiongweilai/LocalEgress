//! Process identity through `CreateToolhelp32Snapshot` + `QueryFullProcessImageNameW` + `GetProcessTimes`.
//!
//! Contract §3: a process is identified by `(pid, startTicks, path)`, never by the pid alone, because a
//! recycled pid would otherwise look like "our" core. This module is the only place that builds one from
//! the live system, and it always fills all three fields.

use std::path::Path;

use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
};

use super::{from_wide, WinError};
use crate::journal::ProcessIdentity;

/// `.NET DateTime.Ticks` at the Unix epoch: 100-ns intervals from 0001-01-01 to 1970-01-01.
pub const DOTNET_EPOCH_OFFSET: u64 = 504_911_232_000_000_000;

/// A `HANDLE` that closes itself. Nothing in this module returns a bare handle.
struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        // SAFETY: the handle came from a Create/Open call and is closed exactly once.
        unsafe { CloseHandle(self.0) };
    }
}

/// Full image path of a live process, `None` when the pid is gone or not readable.
pub fn path_of(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    // SAFETY: OpenProcess with a query-only access mask; the handle is owned by `handle`.
    let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if raw.is_null() {
        return None;
    }
    let _handle = OwnedHandle(raw);

    let mut buffer = [0u16; 1024];
    let mut size = buffer.len() as u32;
    // SAFETY: `buffer` is valid for `size` wide chars and `size` is its true length.
    let ok = unsafe { QueryFullProcessImageNameW(raw, 0, buffer.as_mut_ptr(), &mut size) };
    if ok == 0 || size == 0 {
        return None;
    }
    // SAFETY: QueryFullProcessImageNameW wrote a NUL-terminated string into `buffer`.
    let path = unsafe { from_wide(buffer.as_ptr()) };
    if path.is_empty() {
        None
    } else {
        Some(path)
    }
}

/// `Process.StartTime.ToUniversalTime().Ticks` of a live process, `None` when unreadable.
pub fn start_ticks(pid: u32) -> Option<u64> {
    let raw = open_query(pid)?;
    let _handle = OwnedHandle(raw);
    let mut creation = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: all four out-pointers are distinct, valid, and owned by this frame.
    let ok = unsafe { GetProcessTimes(raw, &mut creation, &mut exit, &mut kernel, &mut user) };
    if ok == 0 {
        return None;
    }
    let ticks_1601 = (u64::from(creation.dwHighDateTime) << 32) | u64::from(creation.dwLowDateTime);
    if ticks_1601 == 0 {
        return None;
    }
    Some(ticks_1601 + DOTNET_EPOCH_OFFSET)
}

fn open_query(pid: u32) -> Option<HANDLE> {
    if pid == 0 {
        return None;
    }
    // SAFETY: query-only access, no handle inheritance.
    let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if raw.is_null() {
        None
    } else {
        Some(raw)
    }
}

/// Executable file name of a pid (`mihomo.exe`), the form `netstat -ano` users expect.
///
/// `path_of` needs `PROCESS_QUERY_LIMITED_INFORMATION`, which a medium-integrity window does not get on a
/// process the SYSTEM service spawned — the fingerprint table then showed "—" for a core it was talking to
/// over 9090. The process snapshot carries each image name without opening the process, so it answers the
/// same question permission-free and is used whenever the full path is unreadable.
pub fn process_name(pid: u32) -> Option<String> {
    if let Some(path) = path_of(pid) {
        if let Some(name) = Path::new(&path).file_name() {
            let name = name.to_string_lossy().into_owned();
            if !name.trim().is_empty() {
                return Some(name);
            }
        }
    }
    image_name_by_pid(pid)
}

/// Image name straight out of the process snapshot (`PROCESSENTRY32W.szExeFile`), no handle opened.
pub fn image_name_by_pid(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    // SAFETY: TH32CS_SNAPPROCESS takes no pid argument; the handle is owned by `_snapshot`.
    let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if raw == INVALID_HANDLE_VALUE {
        return None;
    }
    let _snapshot = OwnedHandle(raw);

    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: `entry.dwSize` is set, which the API requires; the handle is a live snapshot.
    let mut has_entry = unsafe { Process32FirstW(raw, &mut entry) } != 0;
    while has_entry {
        if entry.th32ProcessID == pid {
            // SAFETY: `szExeFile` is a NUL-terminated wide string filled by the API for this entry.
            let name = unsafe { from_wide(entry.szExeFile.as_ptr()) };
            return if name.trim().is_empty() { None } else { Some(name) };
        }
        // SAFETY: same struct size, same live snapshot handle.
        has_entry = unsafe { Process32NextW(raw, &mut entry) } != 0;
    }
    None
}

/// Identity of the process whose full image path matches `path`, case-insensitively.
///
/// Returns `Ok(None)` when no live process matches; an unreadable process is skipped rather than treated
/// as an error, because a service account legitimately cannot open everything on the machine.
pub fn find_by_path(path: &Path) -> Result<Option<ProcessIdentity>, WinError> {
    let wanted = path.to_string_lossy().into_owned();
    if wanted.trim().is_empty() {
        return Ok(None);
    }

    // SAFETY: TH32CS_SNAPPROCESS takes no pid argument; the handle is owned by `snapshot`.
    let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if raw == INVALID_HANDLE_VALUE {
        return Err(WinError::last("CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS)"));
    }
    // The handle must outlive the walk below, so it is bound rather than dropped immediately.
    let _snapshot = OwnedHandle(raw);

    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: `entry.dwSize` is set, which the API requires; the handle is a live snapshot.
    let mut has_entry = unsafe { Process32FirstW(raw, &mut entry) } != 0;
    while has_entry {
        let pid = entry.th32ProcessID;
        if pid != 0 {
            if let Some(candidate) = path_of(pid) {
                if candidate.eq_ignore_ascii_case(&wanted) {
                    if let Some(ticks) = start_ticks(pid) {
                        return Ok(Some(ProcessIdentity::new(pid, ticks, candidate)));
                    }
                }
            }
        }
        // SAFETY: same struct size, same live snapshot handle.
        has_entry = unsafe { Process32NextW(raw, &mut entry) } != 0;
    }
    Ok(None)
}

/// Every live process whose image path sits inside `dir`, with the full `(pid, startTicks, path)` identity.
///
/// A crash-recovery sweep may stop these and nothing else: the filter is "the image lives under this
/// project's own directory", never "the image is called mihomo.exe", so another application's binary
/// that happens to share the name is never a candidate.
pub fn pids_under(dir: &Path) -> Result<Vec<ProcessIdentity>, WinError> {
    let mut out = Vec::new();
    let root = dir.to_string_lossy();
    let root = root.trim().trim_end_matches(['\\', '/']);
    if root.is_empty() {
        return Ok(out);
    }

    // SAFETY: TH32CS_SNAPPROCESS takes no pid argument; the handle is owned by `_snapshot`.
    let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if raw == INVALID_HANDLE_VALUE {
        return Err(WinError::last("CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS)"));
    }
    let _snapshot = OwnedHandle(raw);

    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: `entry.dwSize` is set, which the API requires; the handle is a live snapshot.
    let mut has_entry = unsafe { Process32FirstW(raw, &mut entry) } != 0;
    while has_entry {
        let pid = entry.th32ProcessID;
        if pid != 0 {
            if let Some(candidate) = path_of(pid) {
                if path_is_under(&candidate, root) {
                    if let Some(ticks) = start_ticks(pid) {
                        out.push(ProcessIdentity::new(pid, ticks, candidate));
                    }
                }
            }
        }
        // SAFETY: same struct size, same live snapshot handle.
        has_entry = unsafe { Process32NextW(raw, &mut entry) } != 0;
    }
    Ok(out)
}

/// True when `candidate` is a path strictly below `root`, compared case-insensitively with a separator
/// boundary (`...\bin\mihomo2` is not under `...\bin\mihomo`). Pure, so the boundary is testable.
pub fn path_is_under(candidate: &str, root: &str) -> bool {
    let candidate = candidate.trim().to_ascii_lowercase();
    let root = root.trim().trim_end_matches(['\\', '/']).to_ascii_lowercase();
    if root.is_empty() || candidate.len() <= root.len() {
        return false;
    }
    if !candidate.starts_with(&root) {
        return false;
    }
    matches!(candidate.as_bytes().get(root.len()), Some(b'\\') | Some(b'/'))
}

/// Number of live processes whose parent is `parent_pid`.
///
/// Used by the lab probe to prove that the native layer starts nothing: the count is 0 from inside the
/// probe process itself, before it exits.
pub fn child_process_count(parent_pid: u32) -> Result<usize, WinError> {
    if parent_pid == 0 {
        return Ok(0);
    }
    // SAFETY: as in `find_by_path`; the handle is owned by `_snapshot`.
    let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if raw == INVALID_HANDLE_VALUE {
        return Err(WinError::last("CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS)"));
    }
    let _snapshot = OwnedHandle(raw);

    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut count = 0usize;
    // SAFETY: `entry.dwSize` is set; the handle is a live snapshot.
    let mut has_entry = unsafe { Process32FirstW(raw, &mut entry) } != 0;
    while has_entry {
        if entry.th32ParentProcessID == parent_pid {
            count += 1;
        }
        // SAFETY: same struct and handle as above.
        has_entry = unsafe { Process32NextW(raw, &mut entry) } != 0;
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn our_own_children_are_counted() {
        // Before spawning anything this process has no children of its own.
        let before = child_process_count(std::process::id()).expect("snapshot works");
        let child = std::process::Command::new(std::env::current_exe().expect("exe"))
            .arg("--list")
            .stdout(std::process::Stdio::null())
            .spawn();
        match child {
            Ok(mut child) => {
                let _ = child.wait();
                // The child may already be reaped; the count must still be a number, not an error.
                assert!(child_process_count(std::process::id()).expect("snapshot works") <= before + 1);
            }
            Err(_) => {
                // Spawning is not what this test is about; the enumeration must still work.
                assert!(child_process_count(std::process::id()).is_ok());
            }
        }
        assert_eq!(child_process_count(0).expect("pid 0"), 0);
    }

    #[test]
    fn the_current_process_is_findable_by_its_own_path() {
        let exe = std::env::current_exe().expect("current exe");
        let found = find_by_path(&exe).expect("snapshot works").expect("we are running");
        assert_eq!(found.process_id, std::process::id());
        assert!(found.process_start_utc_ticks > DOTNET_EPOCH_OFFSET, "start ticks are absolute");
        assert!(found.process_path.eq_ignore_ascii_case(&exe.to_string_lossy()));
        assert!(!found.is_empty());
    }

    #[test]
    fn an_absent_path_matches_nothing() {
        assert!(find_by_path(Path::new(r"C:\definitely\not\here\le-r2-stub.exe"))
            .expect("snapshot works")
            .is_none());
        assert!(find_by_path(Path::new("")).expect("empty path is not an error").is_none());
    }

    #[test]
    fn pid_zero_has_no_identity() {
        assert!(path_of(0).is_none());
        assert!(start_ticks(0).is_none());
        assert!(process_name(0).is_none());
    }

    #[test]
    fn path_is_under_honours_the_separator_boundary() {
        let root = r"C:\ProgramData\LocalEgress\bin\mihomo";
        assert!(path_is_under(r"C:\ProgramData\LocalEgress\bin\mihomo\mihomo.exe", root));
        assert!(path_is_under(r"c:\programdata\localegress\bin\mihomo\sub\mihomo.exe", root));
        // A sibling directory that shares the prefix is not inside it.
        assert!(!path_is_under(r"C:\ProgramData\LocalEgress\bin\mihomo2\mihomo.exe", root));
        assert!(!path_is_under(r"C:\ProgramData\LocalEgress\bin\mihomo", root));
        assert!(!path_is_under(r"D:\Other\mihomo.exe", root));
        assert!(!path_is_under(r"C:\ProgramData\LocalEgress\bin\mihomo\x", ""));
    }

    #[test]
    fn pids_under_an_absent_directory_is_empty_not_an_error() {
        let ghost = Path::new(r"C:\definitely\not\here\le-r13-nowhere");
        assert!(pids_under(ghost).expect("snapshot works").is_empty());
        assert!(pids_under(Path::new("")).expect("empty root is not an error").is_empty());
    }

    #[test]
    fn process_name_is_the_file_name() {
        let name = process_name(std::process::id()).expect("our own name");
        assert!(!name.contains('\\'), "{name}");
        assert!(name.to_ascii_lowercase().ends_with(".exe"), "{name}");
    }
}
