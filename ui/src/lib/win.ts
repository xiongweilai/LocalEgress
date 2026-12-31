/**
 * v6.0.3 — the two hand-offs to Windows itself that the interface needs.
 *
 * `ipc.ts` is the frozen 43-call contract with the service, so a window-side helper that only asks the GUI
 * process to show a system panel lives here instead of growing that file. Nothing in here reads or writes
 * status: `open_adapter_settings` is a `ShellExecuteW("open", "ncpa.cpl")` in the GUI's own session, exactly
 * like `open_root` already does for the data folder.
 */
import { invoke } from "@tauri-apps/api/core";

/** Open Windows' own adapter list, where TCP/IPv6 is switched off per adapter. */
export const openAdapterSettings = () => invoke<void>("open_adapter_settings");
