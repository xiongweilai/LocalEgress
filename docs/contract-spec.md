# LocalEgress — frozen contract (v1.1.6)

**Purpose.** This document is the behavioural contract of the shipped C# implementation. It is written so a
second implementation (for example a Rust rewrite) can replace the binaries without any other component —
GUI, CLI, scripts, the user's config, an existing installation's `data\` directory — noticing. Every value
here was verified on the reference machine; nothing is aspirational. Read it as "must", not "may".

Version of record: `VERSION` (currently `1.1.6`). Machine-specific values are shown as placeholders
(`<root>`, `<host>`), never as the real ones.

---

## 0. Invariants

1. **The controller is loopback-only.** `data\controller.json` must carry a loopback URL; a non-loopback
   entry is treated as absent (`ControllerStore.Load()` returns null). No component ever binds the
   controller to `0.0.0.0`.
2. **The hotspot proxy is never bound to `0.0.0.0`.** It binds the hotspot adapter's own address.
3. **`find-process-mode: strict`** in the rendered mihomo config. Process names come from the process
   table only, never from a traffic guess.
4. **Unknown system state is never deleted.** Routes, listeners and processes without a matching journal
   entry are reported and left alone; the state becomes `recoveryBlocked` instead.
5. **Every mutation is journalled first** (`data\state.json`) and only then applied, so a crash between
   the two can be recovered in either direction.

---

## 1. Layout

```
<root>\
  VERSION                         product version, text, CRLF, UTF-8 without BOM ("1.1.6\r\n")
  config\localegress.json         user config (only file the user edits)
  data\
    status.json                   service snapshot, rewritten every second (atomic)
    state.json                    live system-takeover journal
    state.last.json               last completed journal (read-only history)
    recovery-request.json         drop file: {"requestedAt","requestedBy"} (consumed by the service)
    proxy-backup.json             the user's pre-takeover proxy settings
    controller.json               {"url","secret","port"} — loopback only
    logs\
      watcher.log                 service/supervisor decisions
      guard.log                   user-session proxy guard
      upstream-switch.log         automatic upstream changes
  bin\
    app\                          LocalEgress.exe / .Service.exe / .Gui.exe / .Tray.exe / .Core.dll
    mihomo\                       mihomo.exe, wintun.dll, geo data, config.generated.yaml (rendered)
  scripts\                        PowerShell entry points (verify, install, proxy-guard, ...)
```

`<root>` resolution order: environment variable `LOCALEGRESS_ROOT`, else two levels above the executing
assembly (`bin\app\x.exe` → `<root>`). Production root is the machine-wide install directory; the ACL there
grants SYSTEM + Administrators only.

---

## 2. `localegress.json`

`version` must be `1`. Absent optional fields take the defaults below; unknown fields are ignored.

| Object | Field | Type | Default | Meaning |
| --- | --- | --- | --- | --- |
| `paths` | `root`, `data` | string | `auto` | Rarely set; `auto` resolves to `<root>` and `<root>\data`. |
| `upstream` | `type` | `socks5`\|`http` | — | Local proxy type. |
| | `host`, `port` | string, int | — | The local proxy endpoint (`127.0.0.1`, 1–65535). |
| | `udp` | bool | `true` | Carry UDP through the upstream. |
| | `username`, `password_dpapi` | string | `""` | DPAPI-encrypted password never leaves the file. |
| | `health_timeout_ms` | int | `800` | Per-attempt TCP connect budget. |
| | `auto_detect`, `confirmed` | bool, string[] | `false`, `[]` | Upstream discovery: only `confirmed` entries may ever be adopted. |
| | `fallbacks` | array | `[]` | Extra upstreams, tried in order (rendered as a `fallback` group). |
| `tun` | `enabled` | bool | `true` | Whole-machine TUN capture. |
| | `adapter_name` | string | `Meta` | Adapter the TUN creates and the lease owns. |
| | `stack` | `gvisor`\|`system`\|`mixed` | `gvisor` | mihomo TUN stack. |
| | `mtu` | int | `1500` | 1280–9000. |
| | `auto_route`, `strict_route` | bool | `true`, `false` | Route installation mode. |
| | `dns_hijack` | string[] | `["any:53"]` | Hijacked DNS. |
| `ip` | `ipv6`, `disable_ipv6_on_tun` | bool | `false`, `true` | IPv6 is never taken over silently; the TUN binding is journalled. |
| `dns` | `mode` | `fake-ip` | `fake-ip` | Only `fake-ip` is supported in v1. |
| | `fake_ip_range` | string | `198.18.0.1/16` | Also what verify.ps1 uses to spot a fake answer. |
| | `direct_dns` | string[] | — | Used for DIRECT lookups. |
| | `gateway_route`, `fake_ip_filter` | string, string[] | `auto`, — | Router-side DNS and names exempt from fake-ip. |
| `rules` | `preset` | `cn-direct`\|`global`\|`direct`\|`browser-only` | `cn-direct` | Route preset. |
| | `direct_processes`, `proxy_processes` | string[] | — | Emitted as `PROCESS-NAME` rules. |
| | `custom`, `traffic_rules` | array | `[]` | Validated by the same rules as the CLI (`rules test`). |
| `geo` | `source`, `auto_update` | string, bool | `""`, `false` | Geo data location. |
| `proxy_policy` | `mode` | `managed`\|`respect-user` | `managed` | Whether LocalEgress owns the WinINET proxy. |
| | `when_tun_healthy`, `when_tun_down`, `when_upstream_down` | `on`\|`off`\|`keep` | — | Proxy state per condition. |
| | `restore_on_exit`, `backup_original` | bool | `true`, `true` | Restore the pre-takeover state. |
| `supervisor` | `upstream_interval_s` | int | `15` | Upstream health cadence. |
| | `upstream_fail_threshold` | int | `3` | Consecutive failures before acting. |
| | `health_interval_s`, `health_target` | int, string | `60`, `1.1.1.1:443` | TUN health probe. |
| | `fail_threshold`, `start_timeout_s` | int | `3`, `14` | Restart policy. |
| | `restart_backoff_s` | int[] | `[5,15,60]` | Escalating backoff. |
| | `max_failures_in_10min` | int | `3` | Then pause until the window expires. |
| | `log_rotate_mb`, `log_keep` | int | `10`, `3` | Per-area log rotation (clamped: 1–20 copies, ≥1 MB). |
| | `node_cidr_rebuild` | bool | `false` | `true` = rebuild the TUN on a node-CIDR change (minutes); `false` = re-render only. |
| | `hotspot_compat` | bool? | absent = enabled | Master switch for hotspot compatibility mode. |
| | `hotspot_proxy_port` | int | `8899` | Phone-facing mixed port; refused if it equals the upstream or controller port. |
| | `interface_rewire` | bool? | absent = enabled | Runtime adapter re-pin. |
| `governor` | `poll_ms`, `tun_health_interval_s`, `flush_dns` | int, int, bool | `2000`, `60`, `true` | GUI-side polling (not the service loop). |
| `doctor`, `controller` | `redact_paths`; `enabled`,`port`,`find_process` | bool; bool,int,bool | `true`; `false`,`9090`,`true` | Diagnostics and the loopback controller. |

---

## 3. `status.json` (written by the service, read by everyone)

Rewritten about once per second, atomically (temp + replace). Consumers must tolerate a missing or
half-written file and must never write it.

| Field | Type | Meaning |
| --- | --- | --- |
| `time` | string | Local timestamp of the snapshot. |
| `upstream` | bool | Upstream TCP reachable. |
| `adapter` | bool | TUN adapter present. Forced `false` in hotspot mode (intentional, not a fault). |
| `health` | bool | End-to-end TUN health probe result; `false` in hotspot mode by design. |
| `proxyEnable`, `proxyServer` | int, string | Current WinINET proxy state. |
| `mihomoPid` | int | Running core PID (0 = none). |
| `preset` | string | Active rules preset. |
| `service` | string | Service state word (`running`, `recovery-required`, ...). |
| `lastError` | string | Last failure reason, empty when healthy. |
| `activeUpstream` | string | Currently used upstream (`host:port`). |
| `conflicts` | string[] | Detected conflicts (registry, routes, foreign listeners). |
| `controller` | bool | Loopback controller reachable. |
| `hotspotCompat`, `hotspotAdapter` | bool, string | Hotspot compatibility mode active, and on which adapter. |
| `hotspotProxy` | string | `"<hotspot-ip>:<port>"` while the phone listener is open, **empty otherwise**. |
| `outboundInterface` | string | Adapter mihomo is pinned to (empty = auto-detect). |
| `leaseId` | string | Identity of the current service lease (empty when none). |
| `leasePhase` | string | `ACTIVE`, `RECOVERY_REQUIRED`, ... |
| `leaseOwner` | string | Always `LocalEgress service`. |
| `recoveryBlocked` | bool | Recovery refused because unknown state exists. |
| `recoveryBlockedReason` | string | Human-readable reason; empty unless blocked. |
| `recoveryRequestedAt` | string | Set when a manual retry was consumed. |

### `state.json` (journal — write before acting)

`version`, `leaseId`, `phase`, `startedAt`, `completedAt`, `gateway`, `adapter`, `interfaceIndex`,
`routeWasPresent`, `routeMayHaveBeenAdded`, `legacyRouteJournal`, `routeBaseline[]`, `ownedRoutes[]`,
`processPlanned`, `processAttemptedAt`, `processId`, `processStartUtcTicks`, `processPath`,
`ipv6Known`, `ipv6WasEnabled`, `ipv6ChangePlanned`, `ipv6Changed`.

Rules: a lease owns only what it created. Process identity is `(pid, start time, image path)` — never the
PID alone. A route or an IPv6 binding that changed under the lease is left untouched and reported.

### `recovery-request.json` (drop file)

`{"requestedAt":"<ISO-ish local>","requestedBy":"gui|cli|<who>"}`. Any component may create it; only the
service consumes it (delete + log `manual recovery requested by <who>`), which then brings its 15 s retry
forward exactly once. It never names a resource, so it cannot be used to delete anything.

---

## 4. `controller.json` — loopback REST

```json
{"url": "http://127.0.0.1:<port>", "secret": "<64 hex chars>", "port": <port>}
```

- Created by the service with a random 32-byte hex secret, ACL-locked to SYSTEM + Administrators.
- Reused verbatim while `port` still matches `controller.port`; "port busy" is **not** a reason to rotate
  the entry (that used to rotate url + secret under a running core and produced 401 on every call).
- Every request: `Authorization: Bearer <secret>`, `Proxy = null` (never through the system proxy),
  8 s timeout, `KeepAlive = false`.
- Endpoints used: `GET /configs`, `PATCH /configs`, `PUT /configs?force=true`, `GET /connections`.

### Hot-reload contract

| Call | Body | Notes |
| --- | --- | --- |
| TUN on/off | `{"tun":{"enable":true\|false}}` | Verified with `GET /configs` (`tun.enable`, adapter presence). |
| New config file | `PUT /configs?force=true` with `{"path":"<abs path>","payload":""}` | Used by `reload`, the interface re-pin, and hotspot transitions. |
| Phone listener on | `{"tun":{"enable":false},"allow-lan":true,"bind-address":"<hotspot ip>","mixed-port":<port>}` | One call, both halves verified. |
| Phone listener off | `{"tun":{"enable":true},"allow-lan":false,"bind-address":"127.0.0.1","mixed-port":0}` | Fallback: `{"allow-lan":false,"mixed-port":0}` if the port survives. |

**Status codes are not evidence.** A `PATCH` returns `204` even when nothing changed. Every transition
must be confirmed by reading `GET /configs` (and, for the phone listener, by a real TCP connect to
`<hotspot ip>:<port>`).

---

## 5. Hotspot compatibility mode (state machine)

Why: a Windows Mobile Hotspot (`SharedAccess`/ICS) and a whole-machine `auto-route` TUN cannot both forward
DIRECT traffic on the reference host (5-way A/B: with ICS up, `tun.enable=false` → direct 200; `tun.enable`
with gVisor/system/mixed and `interface-name` set or empty → DIRECT i/o timeout, PROXY fine). So while a
hotspot is up, the TUN is deliberately yielded and the user-session guard carries the browser.

```
IDLE ──(hotspot adapter up, 2 consecutive ticks)──► ENTERING
ENTERING: 1. PATCH {tun:false, allow-lan:true, bind-address:<hotspot ip>, mixed-port:<port>}
          2. wait: listener accepts TCP on <hotspot ip>:<port> (≤10 s) and tun.enable=false in GET (≤8 s)
          3. ensure firewall rule (see below)
          success → HOTSPOT (status: hotspotCompat=true, hotspotProxy="<ip>:<port>")
          failure → HOTSPOT-YIELDED-ONLY (TUN still yielded; hotspotProxy stays "")
                    if even that fails → StopTun("hotspot compat")
HOTSPOT ──(no hotspot adapter for 5 consecutive ticks)──► EXITING
EXITING:  1. PATCH {tun:true, allow-lan:false, bind-address:"127.0.0.1", mixed-port:0}
          2. wait for TUN (≤20 s)  → AdoptRestoredTun() (re-lease what came back)
          3. port must stop listening (retry once with the narrow PATCH)
          failure → rebuild the TUN the normal way
```

Hotspot detection is name-agnostic: an adapter that is `Up`, not loopback/tunnel/TUN, holds an IPv4 address
whose prefix length matches an ICS subnet. No adapter name is hard-coded.

### Firewall rule

```
DisplayName : LocalEgress-Hotspot-<port>
Direction   : Inbound      Action : Allow      Protocol : TCP
LocalPort   : <port>       RemoteAddress : <hotspot subnet CIDR, e.g. 192.168.137.0/24>
Profile     : Any
```

Converged, not duplicated: an existing rule with the right shape is reused; a wrong one is deleted and
recreated. Removal on exit deletes only `LocalEgress-Hotspot-*`. Never `RemoteAddress=Any`, never
`0.0.0.0` as the bind address.

---

## 6. Interface re-pin (runtime adapter healing)

Enabled unless `supervisor.interface_rewire=false`. Every tick, throttled to 10 s, and only while
`tunProc != null`, no hotspot, no recovery block:

1. `Probes.Outbound()` (5 s cache) → the adapter that owns the physical default route.
2. Compare with the pinned `interface-name`. A different name must repeat **3 times** (~30 s).
3. Re-render `config.generated.yaml`, then `PUT /configs?force=true`.
4. Confirm `GET /configs` reports the new `interface-name` (≤10 s). Mismatch → log, keep the old pin,
   the yaml applies at the next TUN start. The TUN is **never** torn down for this.

---

## 7. User-session proxy guard (`scripts\proxy-guard.ps1`)

- Owns `HKCU\...\Internet Settings` only, and only while a lease is active; restores the saved values on
  exit, on logoff and on request.
- Lease file: `%LOCALAPPDATA%\LocalEgress\proxy-lease.json` (`leaseId`, `phase`, `baseline`, `ownedStates`).
- Published state: `%LOCALAPPDATA%\LocalEgress\proxy-guard.state.json` — `owner`
  (`LocalEgress proxy-guard`), `leaseId`, `phase`, `pid`, `serviceLeaseId`, `serviceLeaseMismatch`,
  `lastAction`, `lastError`, `conflicts`. Written atomically and only when the content changes; **never**
  writes `status.json`. Readers ignore it when older than 10 minutes.
- A service lease id that changes mid-lease is recorded once as a conflict and the registry state is kept
  (`CONFLICT: service lease changed ...; keeping HKCU state`).

---

## 8. Diagnostic bundle (`LocalEgress diag`, GUI Checks page -> Export diag bundle)

`diag [--out <dir>] [--logs <n>] [--dry-run]` — default directory is the desktop, `--logs` 20–5000
(default 200). Contents: `VERSION`, status, both journals, user config, controller endpoint, rendered
mihomo config, listener inventory, IPv4 route table, `sc query`, WinHTTP proxy, guard lease, the last N
lines of `watcher.log` / `guard.log` / `upstream-switch.log`, plus `manifest.txt` and `README.txt`.

One masking pass over every file: `secret` values and `Authorization: Bearer …` → `<secret>` / `<token>`;
public IPv4 → `<public-ip>`; private IPv4 → `<lan-ip>` (loopback, `0.0.0.0`, `255.255.255.255` and the
documented `192.168.137.x` prefix are kept so ports stay readable); `<drive>:\Users\<name>` →
`%USERPROFILE%`. The file list and the counters are printed before anything is written.

---

## 9. `verify.ps1` acceptance items

`config`, `core`, `config-render`, `upstream`, `tun-adapter`, `default-route`, `proxy-policy`, `google`,
`baidu`, `exit-ipv4` = **10 checks** normally; in hotspot mode `tun-adapter` becomes "yielded (hotspot
compat mode)" and `hotspot-proxy` is added = **11 checks**. `default-route` asserts the physical NIC while
the TUN is yielded, and the TUN peer otherwise.

---

## 10. Subprocess budget (audit, this version)

The service is the only long-running component that spawns PowerShell. Measured on the reference machine
in steady state: **5 spawns in 45 s ≈ 6.7/min**, i.e. the interface re-pin probe at its 10 s cadence plus
the 60 s node-CIDR discovery. `Capture`/`Run` both hard-stop at **15 s**.

| Site | Purpose | Cadence | Cap |
| --- | --- | --- | --- |
| `Probes.OutboundViaRouteTable` | physical egress (ifIndex + next hop) | ≤ every 10 s while TUN is up (5 s cache); on every render / TUN start | 15 s |
| `Probes.DiscoverUpstreamNodeCidrs` | node CIDRs from established connections | every 60 s while TUN is up | 15 s |
| `Probes.Listeners` | read-only listener inventory | on demand (upstream page, `diag`) | 15 s |
| `Probes.EnsureHotspotFirewall` / `Remove…` | hotspot rule convergence | on hotspot enter/exit only | 15 s |
| `Probes.RouteSnapshot` | journal baseline / recovery comparison | TUN start, stop, recovery | 15 s |
| `Probes.RouteEntryQuery` / `RemoveRouteEntry` | verify/undo one owned route | lease repair only | 15 s |
| `Probes.GetTunIpv6Binding` / `Set…` | journal the IPv6 binding | TUN start / stop | 15 s |
| `Probes.DeleteRoutesOnInterface` | sweep legacy `<gateway>/32` routes | TUN start / restore | 15 s |
| `Cli` → `install.ps1`, `proxy-guard -RestoreOnly`, `reload` helper | one-shot operator actions | user invoked | 15 s (except install, which waits) |

Not a spawn: `FlushDns` (`ipconfig.exe`), `sc.exe`, `netsh.exe`, `route.exe` — same 15 s cap.

Conclusion for unattended use: the only *periodic* cost is the probe above; everything else is
transition-driven. If this ever needs to shrink, replace `OutboundViaRouteTable` with a P/Invoke
(`GetIpForwardTable2`); nothing else is hot.

---

## 11. Log and state growth ceilings

| File | Rotation | Ceiling |
| --- | --- | --- |
| `watcher.log`, `guard.log`, `upstream-switch.log` | by size, `supervisor.log_rotate_mb` (10) with `log_keep` (3) copies | 4 × 10 MB per area |
| `status.json` | rewritten, never appended | ~2 KB |
| `state.json`, `state.last.json` | rewritten | journal-sized (tens of KB) |
| `controller.json`, `proxy-backup.json` | rewritten | < 1 KB |

Rotation is size-triggered at the next write (no timer), so a quiet period never rotates an already small
file. `log_keep` is clamped to 1–20; `log_rotate_mb` ≤ 0 falls back to 10.

---

## 12. Packaging and rollback entry points

```
scripts\package.ps1 [-ReplaceExisting]
    isolated build into dist\LocalEgress-<version>\bin\app, default config only, dev-only scripts and
    internal docs excluded, sensitive-content gate over the staged tree, SHA256SUMS.txt, zip + .sha256

scripts\rollback.ps1 -BackupPath <dir> [-Apply] [-WhatIf|-DryRun] [-IncludeConfig] [-SkipServiceControl]
    preview by default: prints REPLACE / ADD / same per file plus the files that exist only in the
    installed copy (never deleted). -Apply makes a safety copy (backup_before_rollback_<stamp>), stops
    the service, restores bin\app + scripts, restarts it. data\, bin\mihomo\, firewall rules, routes and
    the proxy registry are never touched.
```

---

## 13. Non-goals

No node/subscription handling, no protocol implementation, no traffic accounting, no remote control, no
automatic adoption of unknown ports or routes, and no rewriting of another tool's configuration. Anything
outside this contract is not LocalEgress' job.
