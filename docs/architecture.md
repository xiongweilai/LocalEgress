# Architecture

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
| `LocalEgress.Service.exe` | LocalSystem | Windows service (auto) | config, TUN lifecycle, health, self-heal, conflicts, status |
| `mihomo.exe` | LocalSystem (child) | started by service | TUN adapter, fake-ip DNS, rules, forwarding |
| `LocalEgress.Gui.exe` | current user | logon task (`--tray`) | tray status light, overview, upstream, logs, settings |
| `proxy-guard.ps1` | current user | VBS logon task + 5-min keepalive | system proxy governance (HKCU + WinINET refresh) |

## State flow

1. Service loads `config/localegress.json` and validates it.
2. Probes the primary upstream (and fallbacks); when one is alive it renders `bin/mihomo/config.generated.yaml`, runs `mihomo -t`, then starts the core.
3. Waits for the `Meta` adapter, disables its IPv6 binding, adds a `/32` route for the gateway so DNS enters the tunnel, then runs a TCP health check.
4. Upstream gone → stop core, remove route, flush DNS. Health failures → restart with backoff.
5. Every tick writes `data/status.json`; the GUI and CLI read it.
6. `proxy-guard.ps1` keeps the system proxy consistent: upstream dead → off; TUN healthy → off (browser also uses TUN); TUN missing → on.

## Rules

Presets: `cn-direct` (GEOSITE cn + GEOIP CN direct, rest via upstream), `global`, `direct` (pause), `browser-only` (only `proxy_processes` via upstream).

Custom rules (`rules.custom`) support `domain`, `domain-suffix`, `process`, `ip-cidr` with `direct|proxy`. `LocalEgress.exe rules test <type> <value>` is an approximation for quick validation; the actual matching is done by mihomo with GeoSite/GeoIP data.

## Conflict detection

Detected and reported (never auto-fought): other TUN/TAP adapters, common VPN processes, system proxy pointing elsewhere, WinHTTP proxy, `ProxySettingsPerUser=0` policy.

## Files

- `config/localegress.json` — single source of truth
- `data/logs/` — rotated logs (`watcher.log`, `guard.log`)
- `data/status.json` — service snapshot for GUI/CLI
- `data/state.json` — gateway/adapter used for cleanup
- `data/proxy-backup.json` — original system proxy for restore
- `bin/mihomo/` — core (not bundled)
