# Troubleshooting

## No internet after install

1. `LocalEgress.exe status` — is the service RUNNING? is the upstream alive?
2. If the TUN adapter is missing, check `data/logs/watcher.log` for `mihomo -t failed` or `adapter timeout`.
3. Stale Wintun devices: the service cleans `SWD\WINTUN*` on start; if it still fails, reboot.
4. If `proxy=1` while TUN is down, the governor should restore direct/off; check `guard.log`.

## Everything is slow

LocalEgress is not a node provider. Test the upstream directly:

```powershell
curl.exe -x http://127.0.0.1:11808 -o NUL -w "%{speed_download}" https://speed.cloudflare.com/__down?bytes=2097152
```

If the upstream is slow, switch nodes in your proxy app. Domestic traffic should be direct (`cn-direct` preset); verify with `rules test domain www.qq.com` (approximate) and the generated mihomo config.

## System proxy keeps flapping

Another app may be fighting for the proxy. Set `proxy_policy.mode` to `respect-user` or stop the other app. The governor logs `SKIP: user manages proxy` in that mode.

## TUN conflicts

`status` lists conflicts such as `other-tun`, `vpn-process`, `system-proxy`, `winhttp-proxy`, `managed-policy`. LocalEgress never auto-fights; stop the other tunnel/VPN first.

## Reinstall does not start the governor

Fixed in 1.0.0: `LocalEgress.exe install` starts the governor tasks. If an older build is in use, run `schtasks /run /tn LocalEgress-ProxyGuard`.

## Service cannot be deleted (build lock)

`build.ps1` stops the service and the GUI/tray before compiling. If you build manually, stop them first:

```powershell
sc stop LocalEgress
Stop-Process -Name LocalEgress.Gui,LocalEgress.Tray -ErrorAction SilentlyContinue
```

## Collect diagnostics

```powershell
LocalEgress.exe doctor
```

Creates `data/doctor-YYYYMMDD-HHMMSS.zip` with config, logs, status, routes, adapters and proxy state.
