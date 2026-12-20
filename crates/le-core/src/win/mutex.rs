//! A named kernel mutex used as the lease's cross-process lock.
//!
//! Contract §3: one process owns the takeover at a time. The mutex is `Global\LocalEgress.state` in
//! production, so a session-0 service and a user-session GUI cannot both think they hold the lease. Lab runs
//! pass a name with a random suffix through [`NamedMutex::acquire`] so parallel tests never collide.
//!
//! The handle is released by `Drop`; the kernel also releases it if the process dies, which is what makes it
//! a truthful liveness signal rather than a file a crash could leave behind.

use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};

use super::{wide_str, WinError};

/// `ERROR_ALREADY_EXISTS`: the object was already there, so ownership was not granted by `CreateMutexW`.
const ERROR_ALREADY_EXISTS: u32 = 183;

/// Why a mutex could not be taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MutexError {
    /// Another holder has it right now.
    Busy,
    Win(WinError),
}

impl std::fmt::Display for MutexError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Busy => f.write_str("the named mutex is held by another process"),
            Self::Win(err) => err.fmt(f),
        }
    }
}

impl std::error::Error for MutexError {}

/// An owned mutex. Dropping it releases the kernel object, always.
pub struct NamedMutex {
    handle: HANDLE,
    name: String,
}

// SAFETY: the handle is a kernel object reference; Windows mutexes are process-wide, and `ReleaseMutex`
// from a non-owning thread is a harmless failure that `Drop` ignores. Moving the guard between threads is
// therefore sound, and the service needs it to hand the lease to its worker.
unsafe impl Send for NamedMutex {}

impl NamedMutex {
    /// Take `name`, or report [`MutexError::Busy`] when a live holder exists.
    pub fn acquire(name: &str) -> Result<Self, MutexError> {
        if name.trim().is_empty() {
            return Err(MutexError::Win(WinError::new(0, "mutex name is empty")));
        }
        let name_wide = wide_str(name);
        // SAFETY: null security attributes and a NUL-terminated name; bInitialOwner = TRUE.
        let handle = unsafe { CreateMutexW(std::ptr::null(), 1, name_wide.as_ptr()) };
        if handle.is_null() {
            return Err(MutexError::Win(WinError::last(format!("CreateMutexW({name})"))));
        }
        // SAFETY: thread-local, read immediately after the call that sets it.
        let already_existed = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        if !already_existed {
            return Ok(Self { handle, name: name.to_string() });
        }

        // Existing object: `CreateMutexW` did not grant ownership, so ask for it without waiting.
        // SAFETY: `handle` is a live mutex handle.
        match unsafe { WaitForSingleObject(handle, 0) } {
            WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(Self { handle, name: name.to_string() }),
            WAIT_TIMEOUT => {
                // SAFETY: we will not use the handle again.
                unsafe { CloseHandle(handle) };
                Err(MutexError::Busy)
            }
            other => {
                // SAFETY: as above.
                unsafe { CloseHandle(handle) };
                Err(MutexError::Win(WinError::new(other, format!("WaitForSingleObject({name})"))))
            }
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }
}

impl Drop for NamedMutex {
    fn drop(&mut self) {
        // SAFETY: ReleaseMutex fails harmlessly if this thread is not the owner; the handle is still closed.
        unsafe {
            ReleaseMutex(self.handle);
            CloseHandle(self.handle);
        }
    }
}

impl std::fmt::Debug for NamedMutex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NamedMutex").field("name", &self.name).finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    fn lab_name(tag: &str) -> String {
        format!(
            r"Global\LocalEgress.r2.test.{tag}.{}.{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        )
    }

    #[test]
    fn the_same_name_is_busy_from_another_thread() {
        let name = lab_name("busy");
        let (ready_tx, ready_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel::<()>();

        let holder = {
            let name = name.clone();
            std::thread::spawn(move || {
                let guard = NamedMutex::acquire(&name).expect("first holder");
                ready_tx.send(()).expect("signal");
                let _ = release_rx.recv_timeout(Duration::from_secs(10));
                drop(guard);
            })
        };

        ready_rx.recv_timeout(Duration::from_secs(5)).expect("first holder is ready");
        assert_eq!(NamedMutex::acquire(&name).err(), Some(MutexError::Busy));

        release_tx.send(()).expect("release");
        holder.join().expect("holder thread");

        // After the holder dropped it, the name is free again.
        let again = NamedMutex::acquire(&name).expect("free after release");
        assert_eq!(again.name(), name);
        drop(again);
    }

    #[test]
    fn different_names_do_not_collide() {
        let first = NamedMutex::acquire(&lab_name("a")).expect("a");
        let second = NamedMutex::acquire(&lab_name("b")).expect("b");
        assert_ne!(first.name(), second.name());
    }

    #[test]
    fn an_empty_name_is_rejected() {
        assert!(NamedMutex::acquire("  ").is_err());
    }
}
