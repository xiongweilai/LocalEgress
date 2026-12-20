# Troubleshooting

## No internet after install

1. `LocalEgress.exe status` — is the service RUNNING? is the upstream alive?
2. If the TUN adapter is missing, check `data/logs/watcher.log` for `mihomo -t failed` or `adapter timeout`.
3. If status says `recovery-required`, the service retained `data/state.json` because an owned route or process could not be safely verified. Read the last entries in `data/logs/watcher.log`; do not kill every `mihomo.exe` or delete a route by gateway alone. Retry service start after resolving the specific journal entry.
4. If TUN is missing while the upstream is still reachable, `proxy=1` may be the proxy guard's fallback; if the upstream is down, the guard disables the system proxy. Check `data/logs/guard.log` before changing settings. GUI close alone leaves the service and guard running.

## Everything is slow

LocalEgress is not a node provider. Test the upstream directly:

```powershell
curl.exe -x http://127.0.0.1:11808 -o NUL -w "%{speed_download}" https://speed.cloudflare.com/__down?bytes=2097152
```

If the upstream is slow, switch nodes in your proxy app. Domestic traffic should be direct (`cn-direct` preset); verify with `rules test domain www.qq.com` (approximate) and the generated mihomo config.

## System proxy keeps flapping

Another app may be fighting for the proxy. Set `proxy_policy.mode` to `respect-user` or stop the other app. The governor logs `SKIP: user manages proxy` in that mode. Its lease journal is per-user at `%LOCALAPPDATA%\LocalEgress\proxy-lease.json`; the scheduled user task runs elevated to read the protected ProgramData config.

## TUN conflicts

`status` lists conflicts such as `other-tun`, `vpn-process`, `winhttp-proxy`, and `managed-policy`. The service cannot read the interactive user's HKCU proxy; inspect the user guard log for proxy ownership. LocalEgress never auto-fights another tunnel/VPN.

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
