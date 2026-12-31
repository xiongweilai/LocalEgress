# LocalEgress

**A Windows host egress and DNS/TUN governance tool**: it turns a local SOCKS5 / HTTP proxy into the machine's egress, checks the current network, tells you about leaks before doing anything, acts only after you approve, and restores the machine on exit. The UI is a solid Bento-style interface (Light / Dark, no glassmorphism) — auditable, honest, and symmetric.

It is not a proxy client: no nodes, subscriptions, or protocols. Current version **v6.1.2** (Rust + Tauri v2, Windows x64, MIT License).

| Light · Overview | Dark · Overview |
| --- | --- |
| ![Light overview](docs/images/overview-light.png) | ![Dark overview](docs/images/overview-dark.png) |
| **Relay center (Check & repair)** | **Strong-kill external TUN · second-step confirmation** |
| ![Relay center](docs/images/relay-center.png) | ![Strong-kill confirmation](docs/images/kill-consent.png) |

## Features

- **Multi-dimensional checks**: the local health check covers 10 items — service, controller, core process, TUN adapter, external TUN, upstream, lease, recovery gate, hotspot compatibility, and agent compatibility. Before takeover, 7 upstream audit probes run — exit address, IPv6, DNS ownership, key-site region, WebRTC, system proxy residue, and AI-domain fake IP. Every item reports only `pass` / `leak` / `untested`; `untested` is never rounded up to a pass.
- **External TUN detection and no-outage preflight (v6.1.1)**: service autostart and manual takeover share the same read-only preflight. If DNS or the default route still sits on an external fake-IP pool (`198.18.0.0/15`) or another TUN, it does not launch the core or take over the route; it stays on standby and asks you to remove the other TUN first. There is intentionally no "force takeover" switch.
- **Strong-kill external TUN with second-step confirmation**: when the preflight or audit finds another product's TUN holding the route, the relay center offers a request card. The first click only selects; the second click confirms and executes, and spells out which VPN will disconnect and which adapters are left untouched. It re-checks automatically afterwards and reports the result as-is.
- **IPv6 guard (v6.1.0)**: the tunnel itself has `ipv6=false`. When the machine has a public IPv6 address, takeover adds a temporary firewall rule (`LocalEgress-Block-IPv6-Temp`) blocking public IPv6 egress (`2000::/3`). Loopback `::1`, link-local `fe80::/10`, LAN ranges, and VPN internal ranges (`fc00::/7`) are unaffected. The rule is removed automatically on exit, rollback, or stop.
- **Per-process routing**: right-click a process under "Connections & rules" to force proxy, keep direct, reject, or return to the preset. Rules are written in place, hot-reloaded, read back for verification, and the process's existing connections are closed.
- **Agent compatibility**: under fake-IP mode, AI / agent domains resolve to `198.18.x.x` fake addresses, which agent SSRF guards may reject as private targets. With agent compatibility on, bundled domains (extensible) return real public IPs while traffic still goes through the proxy.
- **Three presets**: global proxy / direct for China / all direct.

## Quick start

### 1. Download

Get the release from [Releases](https://github.com/xiongweilai/LocalEgress/releases):

- `LocalEgress-v6.1.2-win64.zip`
- `LocalEgress-v6.1.2-win64.zip.sha256`

### 2. Verify SHA256

```powershell
Get-FileHash .\LocalEgress-v6.1.2-win64.zip -Algorithm SHA256
Get-Content .\LocalEgress-v6.1.2-win64.zip.sha256
```

Both hashes must match before continuing. `SHA256SUMS.txt` inside the archive also lists the SHA-256 of every executable.

### 3. Install (administrator PowerShell)

```powershell
Expand-Archive .\LocalEgress-v6.1.2-win64.zip -DestinationPath .
cd .\LocalEgress-v6.1.2-win64
powershell -ExecutionPolicy Bypass -File .\scripts\install.ps1
```

- The service is registered as **Manual (start on demand)**: it starts once during install and does not auto-start at boot or quietly grab the network.
- The installer does four things only: copy files, register the service, start it once, and create shortcuts. It does not change routing, DNS, or firewall; that only happens when you click "Take over traffic" in the window.

### 4. Uninstall (administrator PowerShell)

```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\uninstall.ps1
```

One symmetric cleanup: stop the service → remove the service registration → delete only the product's own firewall rules (`LocalEgress-*`) → restore the DNS policy backup → remove leftover `LocalEgress-TUN*` device nodes → turn off the system proxy only if it still points to loopback → remove the logon task and shortcuts. **Your configuration and logs are kept by default**; add `-RemoveFiles` to delete the install directory. `-DryRun` previews what it would do.

## Honest boundaries

- **IPv6**: the current tunnel has `ipv6=false`. That is the implementation today, not "IPv6 permanently fixed". Blocking `2000::/3` during takeover is a temporary guard that is restored on exit; this repository does not claim a permanent IPv6 leak fix.
- **Why administrator rights are needed**: creating or removing the TUN adapter (Wintun), changing the default route and DNS, setting the system proxy, adding or removing firewall rules, and registering a Windows service all require administrator rights. Install, uninstall, and the window itself need an administrator PowerShell.
- **It is not a proxy**: you bring the upstream (a local SOCKS5 or HTTP proxy); this tool only takes over, checks, and restores the host egress.
- **No rounding up**: a probe that cannot measure reports `untested`, never "pass"; after a fix it re-checks and says plainly when something is still not fixed.
- **Strong-kill has consequences**: removing another product's TUN disconnects that VPN. The confirmation dialog spells out which one breaks and which adapters are untouched; only the second confirmation executes.
- **Platform**: Windows 10 22H2 / Windows 11 23H2+ (x64).

## License

[MIT License](LICENSE). Third-party notices: `bin/clash-rs/LICENSE` and the clash-rs license note in `docs/`.
