# LocalEgress Quick Start

LocalEgress is a local egress governance layer for Windows. It captures traffic with a TUN adapter and routes it by rules to an existing local SOCKS5/HTTP proxy (the "upstream"). It also manages the Windows system proxy so a crashed upstream does not leave you offline.

**Hotspot cheat sheet (Windows Mobile Hotspot):** with the hotspot on, LocalEgress enters *hotspot compatibility mode* — it temporarily yields the TUN (green banner, not a fault) and turns the system proxy back on for the PC.
**Phone proxy (optional):** in the phone's Wi-Fi settings set the proxy to `192.168.137.1:8899` (HTTP). Leave it empty and the phone uses plain hotspot internet, which is also fine.
**Leaving the hotspot** turns the TUN back on by itself (about 5 s); port `8899` stops listening at the same time, so nothing stays exposed.

## Requirements

- Windows 10 22H2 or Windows 11 23H2+, x64
- Administrator rights (to install the Windows service and create the TUN adapter)
- An existing local proxy app exposing SOCKS5 or HTTP on 127.0.0.1

## 1. Get the core

LocalEgress does not bundle the mihomo core. Put a verified copy into `bin\mihomo`:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\fetch-core.ps1 -FromLocal "D:\path\to\mihomo-with-wintun-geo"
```

The source folder must contain `mihomo.exe`, `wintun.dll`, `geoip.dat`, `geosite.dat`; `geoip.metadb` is optional but recommended (avoids a first-run download). Hashes are written to `bin\mihomo\SHA256SUMS.txt`.

## 2. Configure

Edit `config\localegress.json`. The only required change is the upstream port:

```json
"upstream": { "type": "socks5", "host": "127.0.0.1", "port": 11808, "udp": true }
```

Useful fields:

| Field | Meaning |
|---|---|
| `rules.preset` | `cn-direct` (domestic direct, rest via upstream), `global` (all via upstream), `direct` (pause / full direct), `browser-only` (only `rules.proxy_processes` via upstream) |
| `rules.direct_processes` | Processes that must never enter TUN (your proxy app). The shipped default is `[]`; add your proxy's process name(s), e.g. `["YourProxy.exe", "your-core.exe"]`, otherwise its own traffic can loop through the tunnel. |
| `ip.ipv6` / `ip.disable_ipv6_on_tun` | IPv6 policy for TUN (default off, avoids NCSI flapping) |
| `dns.gateway_route` | `auto` samples the non-TUN default gateway before TUN starts |
| `proxy_policy.mode` | `managed` (tool controls system proxy) or `respect-user` |

Validate without touching the system:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\install.ps1 -DryRun
```

## 3. Install and start
```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\install.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\status.ps1
```

`install.ps1` registers the LocalEgress Windows service and the per-user proxy tasks. The service is the only TUN/route supervisor; the compatibility `watcher.ps1` entry point delegates to it.

- `LocalEgress` (SYSTEM, automatic): TUN and system-route supervisor
- `LocalEgress-ProxyGuard` (current user, elevated at logon +5s): system-proxy governor and per-user lease recovery
- `LocalEgress-ProxyGuard-KeepAlive` (current user, elevated every 5 min): restarts the governor if it dies

## 3.1 GUI (1.0.2)

`bin\app\LocalEgress.Gui.exe` (started at logon with `--tray`).

- **Overview**: status banner, **exit IP** (via proxy), **direct IP** (domestic), local IP/gateway/DNS, live download/upload speed with a 60-second sparkline, and a collapsible detail list.
- **Upstream / Logs / Settings**: same as before; privileged actions ask for confirmation and then call the CLI.
- Tray: live speed in the tooltip, **Copy exit IP** (disabled until known).
- If IP queries fail, the card shows a red "lookup failed" with the concrete reason (TLS/DNS/timeout/HTTP).

Screenshot: [overview.png](overview.png).

## 3.2 GUI 1.0.3 additions

- **Upstream / Settings** pages now use friendly names and hints; the upstream type is selected by value, so a `socks5` config always shows SOCKS5. An unknown value is shown as `(unknown: x)` and is never silently rewritten.
- **Save is reversible**: every apply takes a byte-exact snapshot and asks "Is the network working?" with a 30-second countdown. Timeout, Esc or "Is the network working?" restores the previous file and re-applies it.
- **Timed pause**: tray menu `Direct for 5/15/30 minutes`; the overview page shows the countdown and a "Resume takeover" button. The deadline survives a GUI restart.
- **Floating meter**: tray menu `Float meter`; always-on-top, draggable, position remembered.
- **Quality** tab: samples through the local upstream every 30 s (24-hour timeline, outages, export report). Data: `data\upstream-quality-*.csv`.
- **Checks** tab: TUN / DNS fake-ip / exit-vs-direct / IPv6 leak / system proxy / DNS servers.

## 4. Verify

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\verify.ps1
```

Checks: config, core, config render + `mihomo -t`, upstream TCP, TUN adapter, default route via TUN, proxy policy, Google/Baidu, exit IP family.

## 5. Uninstall

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\uninstall.ps1
```

Stops the service and restores only resources recorded in its lease. The proxy guard restores the current user's proxy lease if the registry still matches a value LocalEgress wrote. Uninstall stops when a system lease is still pending so the recovery journal and service remain available for another recovery attempt.

## 6. Quality bandwidth & upstream alert (1.1.1)

- The Quality page downloads 1 MB through the upstream every 5 minutes and shows KB/s; the rows live in `data\upstream-bandwidth-*.csv`, and the exported report carries the latest figure.
- The service must be running: an upstream port unreachable for 60 s raises a tray balloon and an in-app notice.

## 7. Connections page (1.1.0, optional)

Off by default. To enable:

```json
"controller": { "enabled": true, "port": 9090, "find_process": true }
```

Apply, then restart the GUI. The service:

- renders `external-controller: 127.0.0.1:<port>` plus a random 32-byte `secret`;
- writes `data\controller.json` (`{"url":"http://127.0.0.1:9090","secret":"..."}`) with an ACL limiting read to SYSTEM + Administrators;
- keeps the port loopback-only and writes no secret to the logs.

The **Connections** tab then shows per-process rates and per-connection process / destination / matched rule / outbound. Do not expose the port, do not copy `controller.json`, and delete it after disabling the controller.

## Troubleshooting

| Symptom | Check |
|---|---|
| No internet after install | `status.ps1`; is upstream alive? Is proxy `Enable=0` while TUN is down? |
| TUN adapter missing | Look for stale `SWD\WINTUN*` devices; the supervisor cleans them at start |
| Google works, domestic slow | `rules.preset` should be `cn-direct`; ensure `GEOSITE,cn`/`GEOIP,CN` rendered |
| Everything slow | Upstream node bandwidth, not LocalEgress; test the upstream directly |
| System proxy keeps flapping | Another app is fighting for the proxy; use `respect-user` mode or stop the other app |

## Scope

No nodes, no subscriptions, no protocols, no anti-cheat guarantees. LocalEgress only routes and governs local traffic.
