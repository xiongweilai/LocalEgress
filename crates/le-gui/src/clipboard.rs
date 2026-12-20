//! Clipboard write, three Win32 calls. Used only by the hotspot endpoint pill.
//!
//! The text is a displayed endpoint (`192.168.137.1:8899`); it is never logged and never echoed back in
//! an error message.

#[cfg(windows)]
pub fn set_text(text: &str) -> Result<(), String> {
    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};

    /// `CF_UNICODETEXT` from `winuser.h`; `windows-sys` does not re-export it in this feature set.
    const CF_UNICODETEXT: u32 = 13;

    let units: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = units.len() * std::mem::size_of::<u16>();

    // SAFETY: every pointer below comes from the API that owns it, stays alive for the duration of the
    // call, and the clipboard handle is closed on both the success and the failure path.
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return Err("another program is holding the clipboard, try again".to_string());
        }
        let outcome = (|| -> Result<(), String> {
            if EmptyClipboard() == 0 {
                return Err("could not empty the clipboard".to_string());
            }
            let block = GlobalAlloc(GMEM_MOVEABLE, bytes);
            if block.is_null() {
                return Err("could not allocate clipboard memory".to_string());
            }
            let target = GlobalLock(block);
            if target.is_null() {
                GlobalFree(block);
                return Err("could not lock clipboard memory".to_string());
            }
            std::ptr::copy_nonoverlapping(units.as_ptr().cast::<u8>(), target.cast::<u8>(), bytes);
            GlobalUnlock(block);
            // On success the system owns `block`; freeing it here would be a double free.
            if SetClipboardData(CF_UNICODETEXT, block).is_null() {
                GlobalFree(block);
                return Err("could not write to the clipboard".to_string());
            }
            Ok(())
        })();
        CloseClipboard();
        outcome
    }
}

#[cfg(not(windows))]
pub fn set_text(_text: &str) -> Result<(), String> {
    Err("clipboard writes are only implemented on Windows".to_string())
}
