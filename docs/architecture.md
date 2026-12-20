# Architecture

Temporary operating-system changes and restoration ownership are specified in [lifecycle-spec.md](lifecycle-spec.md). Closing the GUI hides it to the tray; the Windows service continues to own the TUN until it is stopped.

```
GUI (WinForms, user)          CLI (LocalEgress.exe)
        │                          │
        └──── reads status.json ────┘
                      │
        Supervisor (Windows service, LocalSystem)
        │            │                │
   Governor       mihomo           upstream(s)
 (user session,  (child process,   local SOCKS5/HTTP
  HKCU/WinINET)  TUN+DNS+rules)
```

## Processes

| Process | Account | Start | Responsibility |
|---|---|---|---|
| `LocalEgress.Service.exe` | LocalSystem | Windows service (auto) | config, TUN lease, health, self-heal, conflicts, status |
| `mihomo.exe` | LocalSystem (child) | started by service | TUN adapter, fake-ip DNS, rules, forwarding |
| `LocalEgress.Gui.exe` | current user | logon task (`--tray`) | tray status light, overview, upstream, logs, settings |
| `proxy-guard.ps1` | current user (elevated task) | VBS logon task + 5-min keepalive | per-user system proxy lease (HKCU + WinINET refresh) |

## State flow

1. Service loads `config/localegress.json`, then reconciles any previous system lease before accepting new work.
2. Probes the primary upstream (and fallbacks); when one is alive it renders `bin/mihomo/config.generated.yaml` and runs `mihomo -t`.
3. Atomically records a PREPARING lease before starting mihomo; after launch it records PID, process creation time and executable path.
4. After the `Meta` adapter appears, records its interface index and IPv6 binding baseline, adds and verifies only the gateway `/32` route it owns, then runs a TCP health check.
5. Upstream loss, health failure, service stop or Windows shutdown use the same idempotent release path: remove only the owned route tuple, restore IPv6 only if it still has the value LocalEgress set, and stop only the matching mihomo process. Failed cleanup retains the journal.
5. Every tick writes `data/status.json`; the GUI and CLI read it.
7. `proxy-guard.ps1` keeps the system proxy consistent: upstream dead → off; TUN healthy → off (browser also uses TUN); TUN missing → on. Its per-user lease records the pre-session state and restores only if current settings still match a state written by LocalEgress.

## Rules

Presets: `cn-direct` (GEOSITE cn + GEOIP CN direct, rest via upstream), `global`, `direct` (pause), `browser-only` (only `proxy_processes` via upstream).

Custom rules (`rules.custom`) support `domain`, `domain-suffix`, `process`, `ip-cidr` with `direct|proxy`. `LocalEgress.exe rules test <type> <value>` is an approximation for quick validation; the actual matching is done by mihomo with GeoSite/GeoIP data.

## Conflict detection

Detected and reported (never auto-fought): other TUN/TAP adapters, common VPN processes, WinHTTP proxy, `ProxySettingsPerUser=0` policy. The LocalSystem service does not inspect `Registry.CurrentUser` as a proxy-conflict source; the user-session proxy guard owns that HKCU state.

## Files

- `config/localegress.json` — single source of truth
- `data/logs/` — rotated logs (`watcher.log`, `guard.log`)
- `data/status.json` — service snapshot for GUI/CLI
- `data/state.json` — versioned system lease journal (owned process, pre-start route snapshot, TUN route deltas, IPv6 baseline, phase)
- `data/state.last.json` — most recently restored system lease summary
- `%LOCALAPPDATA%\LocalEgress\proxy-lease.json` — active user-session proxy lease
- `%LOCALAPPDATA%\LocalEgress\proxy-lease.last.json` — most recently completed proxy lease result
- `bin/mihomo/` — core (not bundled)

## Runtime state ownership

- The Windows service owns only the mihomo process it started, routes found by comparing the pre-start table to the TUN interface, and the exact system route tuples it added. It no longer deletes a pre-existing gateway route before adding its own.
- The logged-in user's proxy guard owns that user's WinINET proxy values and stores its journal in that user's LocalAppData, not the SYSTEM service data directory.
- The GUI displays state and sends control commands; closing its window hides it and leaves the service running.
- The legacy `watcher.ps1` entry point delegates to the Windows service; it no longer runs a second TUN supervisor. `install.ps1` registers the service through the CLI and installs only user-session proxy tasks.
- If a process identity or system route cannot be safely verified during recovery, the service reports `recovery-required` and retains the journal rather than sweeping by process name or gateway address.
