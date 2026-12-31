# LocalEgress

Local egress governance layer for Windows. It turns any local SOCKS5/HTTP proxy into a system-wide egress: TUN capture, rule-based routing (domestic direct / global / full direct), system-proxy governance, self-healing, and one-command diagnostics.

LocalEgress is **not** a proxy client: it does not provide nodes, subscriptions, or protocols. It sits between your existing local proxy app and Windows.

Version **5.0.0** — Rust + Tauri v2 rewrite of the legacy C# 1.1.7 client (archived on the `legacy-csharp` branch).

2.3.1 is the first real-machine follow-up: the IPv6 / key-site-region / AI-domain probes measure again behind
HTTPS (T1), standby no longer paints the old check table red and its recovery entry now *is* the audit's patch
chain (T2), and a WebRTC leak that has been seen before is labelled with its first sighting instead of reading
as news (T3). Merge and tags stay frozen until the T-package review and the six-step run pass.

5.0.0 closes the state-governance line: one TUN device name per running core, an honest first reading at the
moment of takeover, a readable sample clock, routing rules reachable and reloadable inside the five zones, and
the exit-IP probe reported as a claim without a planted placeholder. **IP-leak wording (scheme B)**: in standby
the audit only *tells* you what it measured and never touches the traffic path; after takeover the same probes
measure again and the window reports what they actually read. Neither the window, this file nor the release
notes claims that every leak family is cured — a probe left `untested` stays `untested`, and a leak that survives
is reported as surviving with its first-sighting time.

## Highlights

- **Native Rust core & Windows service**: takes over, splits, and recovers machine traffic according to the selected preset.
- **Upstream audit before takeover (2.3.0, probes hardened in 2.3.1)**: on start the service waits for the upstream and runs seven probes through the path the traffic will really use — exit address from two sources, IPv6, DNS ownership, key-site region, WebRTC via a real STUN binding, system-proxy residue, and fake-IP answers. Every probe answers `pass` / `leak` / `untested`; when every non-sentinel probe passes the service deliberately stays out of the way (no TUN). DNS ownership (P3) is a **sentinel**: it can only prove a leak, so its `untested` is the expected reading and never drags a pass down. A leak is told first, and only a consented patch item acts — then re-checks its own probe and rolls back if the leak survives. Since 2.3.1 the IPv6 and key-site-region probes ask HTTPS services through the upstream, the fake-IP probe judges on any answer (IPv4 or IPv6), a repeated leak is labelled `known, not patched · first seen <time>`, and in standby the check table reads "audit standby" instead of red faults. See `docs/upstream-audit.md`, `docs/雷霆检查-2.3.0-规格修订注.md` and `docs/雷霆检查-2.3.1-真机复跑清单.md`.
- **Frameless desktop app (Tauri v2 + TypeScript)**: pure-white minimal UI that keeps its chrome out of sight until hovered, with tray integration.
- **Simplified Chinese / English UI**: the whole window ships in both languages through a built-in dictionary (`ui/src/lib/i18n.tsx`, no extra dependency). The switch lives in Settings and applies instantly; the choice is stored under `localegress.lang` and defaults to `zh-CN`. Machine data (adapter names, process images, log lines) is never translated.
- **Verified upstream hot-reload**: saving the upstream form now runs the same pipeline as a preset switch — validate, atomic write, render `config.generated.yaml`, `PUT /configs?force=true`, `GET /configs` read-back, then drop the sockets of the old endpoint. The supervisor re-reads `config/localegress.json`, so `activeUpstream` follows a hot-reload instead of naming the endpoint the service booted with.
- **Recent upstream history with one-click switching**: used endpoints (deduplicated by protocol + host + port, capped at ten) are remembered in `data\upstream-history.json` with no credentials. Clicking a row opens one confirm card naming the exact endpoint, then a spinner bound to the real command; on success the status, config, listener table and exit IPs are re-read at once.
- **Proven local-proxy detection**: detection dials each candidate and reports the protocol that answered (SOCKS5 or HTTP) with its measured latency, so an open port is never mistaken for a working proxy.
- **Per-process rule switching**: right-click a process in Connections to force it through the proxy, keep it direct, reject it, or drop back to the preset. The rule is written in place, rendered between the protection layers and the geo rules, hot-reloaded, read back, and that process's stale connections are closed.
- **Safety-first governance**: per-session proxy lease journal, recovery-required state instead of silent cleanup, 30-second safe rollback for config changes, and redacted diagnostic bundles.
- **Observability & control**: live speed meter, exit/direct IP cards, upstream listener inventory, rule conflict detection, and optional loopback REST controller.
- **Admin autostart**: an optional Task Scheduler task (`LocalEgress-Gui-Autostart`, `ONLOGON`, run level `HIGHEST`) starts the window elevated at logon. Its state is read from the scheduler every time the switch is drawn.

## Quick Start

### Prerequisites

- Windows 10 22H2 / Windows 11 23H2+ (x64)
- Rust toolchain (pinned in `rust-toolchain.toml`)
- Node.js (for building `ui/`)

### Build from Source

```powershell
cd ui; npm run build
cd ..
cargo build --workspace --release
powershell -ExecutionPolicy Bypass -File scripts\package.ps1
```

`npm run build` runs `tsc --noEmit` and then `vite build`. The GUI embeds `ui\dist` at compile time, so changing the front end means rebuilding the GUI crate as well.

`scripts\package.ps1` takes `-Version` (default `2.2.3`, the workspace version), renames the three binaries to `LocalEgress.exe`, `LocalEgress.Service.exe` and `LocalEgress.Gui.exe` — Cargo does not allow dots in binary names — and writes them, together with `VERSION` and `SHA256SUMS.txt`, into `dist\release-<version>`. Since the B plan the release also carries `clash-rs\` — the fork core `LocalEgress-Engine.exe`, the untouched A-plan binary `clash-rs-orig.exe` (level-2 rollback), `wintun.dll` and `LICENSE` — copied from `bin\clash-rs\`; their hashes appear in `SHA256SUMS.txt` as `clash-rs/<name>`.

### Switch to the New Build

`scripts\cutover.ps1` previews by default and touches nothing:

```powershell
powershell -File scripts\cutover.ps1              # preview what would change
powershell -File scripts\cutover.ps1 -Apply       # cut over (backs up first)
powershell -File scripts\cutover.ps1 -Rollback    # roll back to the backup
```

The install root defaults to `%ProgramData%\LocalEgress`; `-InstallRoot` points it elsewhere, `-Release` selects the version directory to install, `-Backup` names an existing backup and `-KeepVersion` leaves the previous version in place. For a B-plan release the script also installs `clash-rs\` to `<InstallRoot>\bin\clash-rs\`, saves whatever was in that folder to `backup\clash-rs\` and restores it on `-Rollback`; an A-plan release without the subfolder leaves `bin\clash-rs` untouched. After a cutover you can verify the installed files against `SHA256SUMS.txt` instead of rebuilding.

The full lifecycle (start, takeover, stop, recover) can also be exercised without touching the installed copy: point `LOCALEGRESS_ROOT` at a scratch directory and run the service in the foreground with `--console`. That registers no service and writes nothing outside that directory; `--run-for <seconds>` bounds the run.

## Command Line

`LocalEgress.exe` reports on and drives the running installation:

```
LocalEgress version
LocalEgress status
LocalEgress diag [--out <dir>] [--logs <n>] [--dry-run]
LocalEgress reload [--dry-run] [--expect <field>=<json>]...
LocalEgress render [--dry-run] [--print] [--out <path>]
```

`diag` masks the bundle before writing it, and `--dry-run` creates nothing. `reload` confirms the result with `GET /configs` and never restarts the service when the check fails. `render` writes `bin\mihomo\config.generated.yaml`; `--dry-run` prints the masked file instead and `--print` sends it to standard output.

## Repository Layout

| Path | Contents | Status |
| --- | --- | --- |
| `crates/le-core` | Contract core: configuration, status and lease journal, controller records and client, server-side rule rendering, exit probing, connection table, quality metrics, diagnostic redaction, atomic writes and rotating logs. `win/` wraps the Win32 surface: DACLs, adapters, firewall, listener table, mutexes, processes, routes and service state. | Complete |
| `crates/le-cli` | `LocalEgress.exe` — `version`, `status`, `diag`, `reload`, `render`, plus bundle assembly and zip output. | Complete |
| `crates/le-service` | `LocalEgress.Service.exe` — SCM dispatch and control handling, supervisor heartbeat and status persistence, core supervision through a Job Object, hotspot state machine. | Complete |
| `crates/le-gui` | `LocalEgress.Gui.exe` — the Tauri v2 host: IPC commands for snapshot, config writes, preset switching, probing and diagnostic export, plus tray, single instance and window recall. | Complete |
| `ui` | React + TypeScript + Tailwind front end, eight views: Overview, Upstream & ports, Connections, Adapters & hotspot, Split routing, Quality, Checks & diagnostics, Settings. The build output is embedded at GUI compile time, so no static files ship next to the binary. | Complete |
| `scripts` | `package.ps1` builds and assembles `dist\release-<version>`; `cutover.ps1` previews, applies and rolls back an installation. | Complete |

## Two Engineering Invariants

1. **A `204` is not success.** Every call that writes controller configuration is followed by a `GET` that re-reads the fields that matter. If they disagree, the operation fails and names what was expected and what came back. The kernel accepting a request does not mean the rule set is in effect.
2. **The secret never leaves its circle.** The controller secret is kept out of logs, error messages and front-end DTOs. Diagnostic bundles are scanned literally at packaging time, so even shapes no pattern would recognise get replaced.

## Where the Contract Lives

The behavioural contract for the environment layer was frozen at the C# release and its text ships with that archive, in `docs/contract-spec.md` on the `legacy-csharp` branch. The 2.3.0 upstream audit has its own contract in this branch: `docs/upstream-audit.md` describes the probes, the three-valued verdict, the states, the patch items and the log lines, and `docs/雷霆检查-2.3.0-施工报告.md` records what was built, what was verified and what is still open. Where the implementation and a document disagree, the code here and the results from real-machine acceptance runs win.
