# Changelog

Older per-release notes (1.1.3 - 1.1.7) are folded into the sections below.

## 1.1.7 - 2026-12-20

- **Export the diagnostic bundle from the GUI**: the Checks page gained `Export diag bundle` next to `Copy results`. It asks
  for a directory (default: the desktop), runs the export off the UI thread and reports the zip path plus
  the file count. The bundle itself moved from `Cli.cs` into `Core.DiagnosticBundle`, so the CLI (`diag`)
  and the button are one implementation; the CLI output is unchanged and stays the reference for scripts.
- **Log rotation closed its last gap**: `upstream-switch.log` used to be appended directly by the GUI and
  grew without any ceiling; it now goes through the shared logger and rotates like the other areas.
  `log_keep` is clamped to 1–20 on both sides (C# and `common.ps1`) so a hand-edited config can neither
  disable rotation nor keep an unbounded number of copies. Ceilings: 4 × `log_rotate_mb` per area.
- **Subprocess audit** (`docs/contract-spec.md` §10): measured 5 PowerShell spawns in 45 s (~6.7/min) in
  steady state — the 10 s interface probe plus the 60 s node-CIDR discovery, both capped at 15 s. Every
  other PowerShell site is transition-driven (TUN start/stop, hotspot enter/exit, lease repair). No
  P/Invoke rewrite in this round; the single hot site is named so a later rewrite has one target.
- **`scripts/package.ps1` hardened**: dev-only scripts (B12 merge helpers, git helpers, `package.ps1`
  itself) and internal docs (machine setup, dated review/planning notes) are excluded, the isolated build
  is checked for all five binaries, and a sensitive-content gate scans the staged tree before anything is
  zipped — repository owner, local git identity, profile paths, long hex secrets and any private IPv4
  outside the documented ranges abort the package with a file list. Output now also prints the version,
  file count and size, and ships `SHA256SUMS.txt` + `<zip>.sha256` as before.
- **`scripts/rollback.ps1` (new)**: preview first (no switch = read-only plan), `-Apply` to execute,
  `-WhatIf`/`-DryRun` accepted as explicit aliases. Restores `bin\app` and `scripts` from a backup
  directory, prints REPLACE/ADD/same per file, lists files that exist only in the installed copy and never
  deletes them, keeps a `backup_before_rollback_<stamp>` safety copy, and leaves `data\`, `bin\mihomo\`,
  firewall rules, routes and the proxy registry untouched.
- **`docs/contract-spec.md` (new)**: the frozen behavioural contract — config schema with defaults,
  `status.json` / `state.json` / lease fields, controller auth and hot-reload (including "204 is not
  evidence"), the hotspot state machine with its firewall rule, interface re-pin thresholds, the guard
  lease file, the diag redaction rules, `verify.ps1` items, the subprocess budget, log ceilings, and the
  package/rollback entry points. Written to be implemented against by a future rewrite.

## 1.1.6 - 2026-12-20

- **Lease visibility**: `status.json` now carries the service lease identity (`leaseId`, `leasePhase`, `leaseOwner`), the `recoveryBlocked` flag and its `recoveryBlockedReason`, plus `recoveryRequestedAt`. The user-session proxy guard publishes its own lease to `%LOCALAPPDATA%\LocalEgress\proxy-guard.state.json` (`owner`, `leaseId`, `phase`, `pid`, the service lease it observed, `serviceLeaseMismatch`, `lastAction`, `lastError`, `conflicts`) without ever writing `status.json`, so the two owners stay separate instead of silently overwriting each other; a service lease that changes under an active guard lease is reported once as a conflict and the registry state is kept.
- **"Retry recovery" entry**: when the service reports `recoveryBlocked`, the overview banner states the reason and shows a `Retry recovery` button. It only drops `data\recovery-request.json` (`requestedAt`, `requestedBy`); the service consumes it and shortens its own 15 s recovery retry. No route, listener or process is ever deleted by the UI - unknown resources stay untouched.
- **Redacted diagnostic bundle**: `LocalEgress diag [--out <dir>] [--logs <n>] [--dry-run]` writes a zip (default: the desktop) with `VERSION`, `status`, the takeover journals, config, rendered mihomo config, the controller endpoint, the listener inventory, the IPv4 route table, `sc query`, WinHTTP proxy, the proxy-guard lease and log tails. Every file passes one masking filter: controller secret and bearer tokens → `<secret>` / `<token>`, public IPv4 → `<public-ip>`, LAN IPv4 → `<lan-ip>` (loopback and the documented `192.168.137.x` prefix are kept so ports stay readable), user-profile paths → `%USERPROFILE%`. The file list with sizes and the redaction counters are printed before anything is written; `--dry-run` stops there.
- **Listener ordering**: recognised ports come first in the order users reason about them (upstream exit → controller → hotspot proxy), then everything else by port.
- **Shorter exit-IP subtitle**: the tile now reads `... - country estimate Singapore`; the source host moved to the overview details row, so it is no longer ellipsized mid-word.

## 1.1.5 - 2026-12-20

- **Exit country/region badge**: the overview "Exit IP (via proxy)" tile carries a country/region chip (`SG`, `US`, `JP`, ...) rendered in the caption row, plus `country estimate <name> (<source>)` under the IP and an `Exit country` row in the details pane. Data comes from keyless sources tried in order (`api.country.is`, `ip-api.com`, `ipapi.co`) with a 2.5 s per-source timeout; failures are silent, results are cached per IP in-process, and a failed IP is not retried for 30 minutes, so the IP display itself is never blocked or spammed.
- **Local listening-port inventory**: the "Upstream" page gained a read-only list of local TCP listeners (address, port, process name and PID) with recognition hints (`11808` upstream exit, `9090` controller, `8899` hotspot proxy, everything else "other listener (read-only)"). The list is informational only - unknown ports are never added to the failure-recovery allowlist and no listener is ever started, adopted or closed from it.
- **Runtime interface rewire**: the supervisor compares `Probes.Outbound()` (5 s cache) with the pinned `interface-name`; after three stable mismatches (10 s throttle) it re-renders `config.generated.yaml` and hot-applies it with `PUT /configs?force=true` - no TUN teardown, no service restart, verified afterwards against `GET /configs` and `Probes.TunAdapter`. Disable with `supervisor.interface_rewire: false`.
- **Docs**: mojibake left by a UTF-8/GBK double decode removed from `README.md`, `CHANGELOG.md` and `docs/quickstart.md`; `docs/quickstart.md` now opens with a 3-line cheat sheet for hotspot compatibility mode and the phone proxy entry `192.168.137.1:8899`.

## 1.1.4 - 2026-12-20

- **Dual-core nesting removed**: the chained cores (Windows traffic -> mihomo TUN -> xray upstream) no longer route each other's egress back into the TUN. Each core's own processes are pinned to `DIRECT` and the physical interface, so neither side sees the other's sockets as an inbound loop.
- **Short-connection storm**: bursty short-lived connections no longer pile up in the process/connection tables (bounded sampling, no per-connection handle growth); browsing stays responsive under hundreds of parallel requests.
- **CLIXML noise**: a failing PowerShell probe is condensed to one readable line (`CaptureFailureDetail`) instead of a CLIXML dump.
- **`Probes.Gateway()`**: egress resolution returns the real physical adapter (adapter that owns the IPv4 default gateway; TUN, hotspot, `Wi-Fi Direct` and virtual adapters excluded) and that name is what mihomo gets as `interface-name`. `tun.auto-detect-interface` stays `true` so an empty pin can never become a bare dial that loops back.
- **`reload` hot-applies**: `LocalEgress reload` pushes the rendered config through the loopback controller (`PATCH /configs`) and only restarts mihomo when that is impossible; `--dry-run` shows the diff and validates with `mihomo -t` without touching the running service.
- **GUI menu crash / handle leak**: the mode menu is created once and no longer disposed inside its own `Closed` event; detail rows dispose their labels instead of leaking USER handles (the old path starved the process of handles and broke `CreateHandle`/drop-downs after a few hours).
- **`supervisor.node_cidr_rebuild`**: a discovered upstream node CIDR change re-renders the config and logs it, but no longer tears the TUN down by default (that took ~5 minutes of rebuild on a large route table); opt in with `true` only when the new exclusion must apply immediately. Domestic CDN IPs leaked by the `smart` preset are therefore no longer treated as node changes.
- **Poison route removed**: `StartTun` no longer leases `<gateway>/32 -> Meta`. On Windows that entry captured the physical router into the TUN and black-holed it (ping/HTTP to `<physical gateway>` timed out until the route was deleted by hand). Old leases are swept idempotently (`Probes.DeleteRoutesOnInterface`), and the sweep also runs whenever a TUN is restored.
- **Hotspot compatibility mode**: Windows Mobile Hotspot (`SharedAccess`/ICS) and a whole-machine `auto-route` TUN cannot both forward `DIRECT` on this host (5-way A/B: with the hotspot up, `tun.enable=false` -> baidu 200/0.11s; `tun.enable=true` on gVisor/system/mixed with the interface pinned or empty -> `DIRECT` i/o timeout while `PROXY` stays 200). The supervisor now notices the hotspot adapter (UP and holding `192.168.137.1/24`, no hard-coded name), yields the TUN through `PATCH {"tun":{"enable":false}}` without stopping the service, writes `hotspotCompat`/`hotspotAdapter` to `status.json` so the user-session proxy guard takes over the browser, and takes the TUN back about 5 s after the hotspot is gone. Both transitions are verified against `GET /configs` because mihomo answers 204 to `/configs` even when the change does not take effect.
- **Phone proxy entry in hotspot mode**: the same PATCH opens a second inbound inside the running mihomo bound to the hotspot's own address - `allow-lan: true`, `bind-address: 192.168.137.1`, `mixed-port: 8899` (`supervisor.hotspot_proxy_port`, never `0.0.0.0`) - plus a converged firewall rule `LocalEgress-Hotspot-8899` (TCP, LocalPort 8899, RemoteAddress `192.168.137.0/24`, Allow). Leaving hotspot mode closes the listener (`allow-lan: false`, `bind-address: 127.0.0.1`, `mixed-port: 0`) and removes the rule. `status.json` publishes `hotspotProxy`, the overview banner shows `Phone wants the proxy: set the Wi-Fi proxy to 192.168.137.1:8899 (leave it blank to stay direct)` with a one-click copy button, and the state is presented as a green banner rather than a fault.
- **`verify.ps1` 11/11**: the script reads the freshest `status.json`, and in hotspot mode expects the direct path to leave through the physical NIC and asserts the advertised phone proxy is actually listening, instead of reporting the deliberately absent TUN as a failure.

## 1.1.3 - 2026-12-19

- **Split-routing presets and custom rules**: direct, global and CN-direct presets, plus an entry point for per-process and per-target rules.
- **Recoverable takeover leases**: the TUN process, the routes, the IPv6 binding and the current user's system proxy each record a lease that can be undone; when the outcome cannot be confirmed the record is kept and a new takeover is blocked.
- **Version conflicts are never forced**: the installer, GUI and tray now ask the user to quit an older or unrecognised build instead of killing its processes.
- **Isolated release output**: the build goes to its own `dist\LocalEgress-1.1.3` directory and never stops or overwrites the working-tree service and window that are running.
- Validation: offline C# compile, PowerShell syntax parsing, checksum and diff review. No live-network install, TUN fault injection or crash-recovery run in this round, so this is a local delivery build, not a published release.

## 1.1.2 - 2026-12-11

- **Strict ProgramData ACL**: the installer rebuilds the ACL per object; only SYSTEM and Administrators remain. Users have no access; GUI runs elevated.
- **GUI-local data**: pause deadline, quality CSV and floating-window state moved to `%LOCALAPPDATA%\LocalEgress`; service data stays admin-only.
- **Upstream discovery**: loopback-only scan, 9090 excluded, candidate list/confirmation with exit IP, `upstream.confirmed` allowlist.
- **Runtime auto-switch**: only confirmed candidates are used; switch writes `data\logs\upstream-switch.log` and shows an explicit A -> B notice.
- **Rollback**: old ProgramData directory is renamed to `.bak` before copy; failures restore it and restart the old service.
- **Single instance**: installer stops GUI/Tray from every path; GUI uses a Global mutex so only one instance remains.
- **Direct-process protection**: detected local proxy processes are added to `rules.direct_processes` to avoid the VPN's own egress looping through the LocalEgress TUN.
- **Portable install**: one-click `C:\ProgramData\LocalEgress` deployment; U disk is only transport.

## 1.1.1 - 2026-12-10

- **Quality page bandwidth**: every 5 min download 1 MB through the upstream and show KB/s (stored in `data\upstream-bandwidth-*.csv`, included in the exported report). This distinguishes a slow node from a broken TUN.
- **Upstream port alert**: when the upstream port stays unreachable for 60 s while the service is supposed to be running, show a tray balloon and an in-app toast.
- IPv6 check now compares the IPv6 egress owner with the IPv4 exit (no-public-IPv6 fast pass) — from the post-1.1.0 work.
## 1.1.0 - 2026-12-09

- **Service REST controller (task S)**: optional `controller` config; when enabled, the service renders `external-controller: 127.0.0.1:<port>`, a random 32-byte secret and `find-process-mode: always`. Secret lives in `data\controller.json` with an ACL restricted to SYSTEM + Administrators; loopback only; disabled by default.
- **Connections page**: per-process download/upload rates and a connection list with process, destination, matched rule, outbound and whether the connection is proxied.
- Security: 401 without the bearer secret, 200 with it; no secret in logs; controller file and generated config ACL-protected.
- CPU impact of `find-process-mode: always`: measured 0.1% vs 0.0% over 30 s.

## 1.0.3 - 2026-12-09

- **GUI pages**: rebuilt Upstream and Settings pages with stable value selection (SOCKS5 no longer displays as HTTP), unknown values preserved as `(unknown: x)`, friendly labels and hints, consistent system font, mono log view.
- **Safe apply**: every config change takes a byte-exact `FileSnapshot`, applies, then asks "Is the network working?" with a 30-second countdown; closing/Esc/timeout reverts byte-exactly and re-applies.
- **Timed pause**: tray menu `Direct for 5/15/30 minutes`, a countdown on the overview page, persists across GUI restarts, auto-resumes.
- **Floating meter**: always-on-top small window sharing the existing SpeedMeter (no extra sampling), position remembered.
- **Quality**: `UpstreamMonitor` probes through the local upstream every 30 s, 24-hour timeline, outage list, export report; CSV kept 30 days.
- **Checks**: one-click TUN / DNS fake-ip / exit-vs-direct / IPv6 leak / system-proxy consistency / DNS servers, with pass/warn/fail/info and copy.
- Packaging 1.0.3.

## 1.0.2 - 2026-12-09

- **TLS fix**: `Tls.Enable()` at startup plus `LocalEgress.Gui.exe.config`; "could not create the SSL/TLS secure channel" is gone.
- **Overview redesign**: status banner, exit IP / direct IP / local tiles, live speed with a 60-second sparkline, collapsible details.
- Exit IP (via proxy) and direct IP (domestic) are probed in the background; failures show a specific reason.
- DPI-awareness manifest for crisp text at 125%/150%.
- Tray shows live speed; new "Copy exit IP" menu item (disabled when unknown).
- Packaging: GUI `.config` included and checksummed; `config/*.bak_*` excluded; shipped default `rules.direct_processes` is `[]`.
- README scope wording: no node speed tests; the live interface speed meter is built in.

## 1.0.1 - 2026-12-08

- Fix GUI freezing: status refresh now runs on a background thread and reads `status.json` instead of calling `sc.exe` and TCP health checks from the UI thread.
- Tray icons are created once and reused (no more GDI handle growth).
- Log view reads only the last 256 KB on a background thread.
- GUI logon task runs with highest privileges (`/rl HIGHEST`) so privileged actions do not raise a UAC prompt on every click.

## 1.0.0 - 2026-12-08

- **M1**: Windows service supervisor, CLI (`install/uninstall/start/stop/status/doctor/verify`), tray status light. Real-machine switch, reboot and uninstall/reinstall acceptance passed.
- **M2**: three rule presets (plus browser-only), custom rule validation via `rules test`, upstream fallbacks with mihomo `fallback` group, conflict detection (other TUN/VPN, system proxy, WinHTTP, managed policy).
- **M3**: WinForms GUI with tray, overview, upstream, logs and settings; GUI replaces the standalone tray at logon.
- **M4**: portable packaging (`scripts/package.ps1`), `VERSION`, `update.json` + `update-check`, GitHub Actions workflow, architecture/troubleshooting/security/contributing docs.
- **M5**: versioned release package and final acceptance.

### Known limitations

- Stack is .NET Framework 4.8 (`csc`) because no .NET SDK is available; migration to .NET 8 is planned.
- Crash recovery takes ~17s (target 10 s).
- `rules test` approximates GeoSite/GeoIP; real matching is done by mihomo.
- No installer (portable zip); Windows SmartScreen may warn because the binaries are unsigned.
