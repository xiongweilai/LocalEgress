# LocalEgress GUI refresh patch (1.0.2 draft)

Solves three things: **exit-IP lookup fails (TLS)**, **no live speed readout**, **weak information hierarchy on the overview page**.
The code is C# 5 / .NET Framework 4.8 / WinForms, compiles with the existing `csc`, and needs no SDK and no NuGet.

> Note: these files were never compiled or run on Windows during authoring - they were only reviewed by hand. If the first build reports errors, send the raw output back and it will be fixed.

## Files

| File | Purpose |
|---|---|
| `src/NetKit.cs` | `Tls` (TLS fix), `IpProbe` (exit-IP lookup), `SpeedMeter` (live speed), `LocalInfo` (local network info), `Fmt` (formatting) |
| `src/OverviewPanel.cs` | the new overview page: status bar, three IP cards, speed plus a 60-second sparkline, main button, collapsible details |
| `src/Demo.cs` | standalone demo program that shows the UI without the service (compiled only with `/define:DEMO`) |
| `src/app.manifest` | high-DPI declaration that fixes blurry rendering |
| `src/LocalEgress.Gui.exe.config` | second layer of the TLS fix (runtime switch) |

## See it first (5 minutes)

From PowerShell in the project root:

```powershell
$csc = "$env:WINDIR\Microsoft.NET\Framework64\v4.0.30319\csc.exe"
& $csc /nologo /define:DEMO /target:winexe /out:demo.exe `
  /r:System.Windows.Forms.dll /r:System.Drawing.dll `
  src\NetKit.cs src\OverviewPanel.cs src\Demo.cs
.\demo.exe
```

The window cycles a new state every 4 seconds (takeover active / partly degraded / paused / conflict); the sparkline and the IP cards show real data. Integrate only after the direction looks right.

## Why the GUI used to say "could not create the SSL/TLS secure channel"

1. A program compiled with a bare `csc` and no `TargetFramework` information makes .NET Framework run in **legacy compatibility mode**.
2. In that mode `ServicePointManager.SecurityProtocol` does not include TLS 1.2 by default.
3. Sites such as ipify only accept TLS 1.2 or newer, so the handshake fails and you get exactly that message.
4. The fix has two layers, and **both are needed**:
   - code layer: the first line of `Main` calls `Tls.Enable()`;
   - runtime layer: `LocalEgress.Gui.exe.config` sits next to the exe, declares 4.8 and enables the system default TLS.
5. Note: `LocalEgress.exe` (CLI) and the service need their own `.config` and `Tls.Enable()` if they ever make network calls too (for example `update-check`).

## Integration steps

### 1. Build

Add `NetKit.cs` and `OverviewPanel.cs` to the GUI compile command and keep `/win32manifest`. The GUI line in `build.ps1` becomes something like:

```powershell
& $csc /nologo /optimize+ /target:winexe /out:bin\app\LocalEgress.Gui.exe `
  /win32manifest:src\app.manifest `
  /r:bin\app\LocalEgress.Core.dll /r:System.Windows.Forms.dll /r:System.Drawing.dll `
  src\Gui.cs src\NetKit.cs src\OverviewPanel.cs
Copy-Item src\LocalEgress.Gui.exe.config bin\app\ -Force
```

`package.ps1` must also ship `bin\app\LocalEgress.Gui.exe.config` and include it in `SHA256SUMS.txt`.

### 2. First line of the entry point

```csharp
[STAThread]
static void Main(string[] args)
{
    LocalEgress.Ui.Tls.Enable();   // must run before any network request
    // ... existing code
}
```

### 3. Replace the "Overview" page with the new panel

```csharp
using LocalEgress.Ui;

// when the window is constructed (UI thread)
OverviewPanel ov = new OverviewPanel();
ov.AdapterName = cfg.TunAdapterName;   // tun.adapter_name from the config, "Meta" by default
ov.Dock = DockStyle.Fill;
overviewTab.Controls.Clear();          // drop the old label and the four buttons
overviewTab.Controls.Add(ov);
ov.PauseResumeClicked += OnPauseResume;
ov.Start();

// when the window really closes (not hiding to the tray)
ov.Stop();
```

### 4. Call `SetStatus` where the existing code reads status.json and calls BeginInvoke

The existing flow does not change; only this extra step is added on the UI thread:

```csharp
StatusModel m = new StatusModel();
m.Level = ...;                 // see the table below
m.Headline = ...;
m.Detail = ...;
m.ActiveUpstream = status.ActiveUpstream;   // an upstream switch triggers a new IP lookup
m.Paused = servicePausedOrStopped;
m.AddDetail("Service", status.Service);     // one AddDetail line per old overview row
m.AddDetail("Upstream", ...);
m.AddDetail("Active upstream", ...);
m.AddDetail("TUN", ...);
m.AddDetail("Health", ...);
m.AddDetail("System proxy", ...);
m.AddDetail("Conflicts", ...);
ov.SetStatus(m);
```

Suggested state mapping:

| Condition | Level | Headline |
|---|---|---|
| conflicts present | `Conflict` | Conflicts detected |
| service running, TUN up, health ok | `Protected` | Takeover active - all machine traffic via LocalEgress |
| service running, upstream online, but TUN not up or health failing | `Degraded` | Partly degraded - recovering |
| service stopped / paused / upstream unreachable | `Off` | Not taking over - direct connections (or "paused") |

Suggested `Detail` (the small line under the status bar): `TUN ok - upstream socks5 127.0.0.1:11808 - health ok`.

### 5. Main button: confirm before acting

```csharp
void OnPauseResume(object sender, EventArgs e)
{
    bool pausing = !servicePausedOrStopped;
    string msg = pausing
        ? "All machine traffic will go direct while paused, and the system proxy will be restored per policy. Continue?"
        : "Resuming takes over all machine traffic again. Continue?";
    if (MessageBox.Show(this, msg, "LocalEgress", MessageBoxButtons.YesNo,
                        MessageBoxIcon.Question) != DialogResult.Yes) return;
    // keep using the existing elevated stop / start call for now; later this can switch to the "direct" preset
}
```

### 6. Tray text

Add one line where the tray is refreshed (`NotifyIcon.Text` must stay at 63 characters or fewer; `TrayText()` already handles it):

```csharp
trayIcon.Text = ov.TrayText();   // e.g. "LocalEgress takeover active - ... down 1.2 MB/s up 96.0 KB/s"
```

The tray context menu can also get "Copy exit IP": `Clipboard.SetText(ov.ExitIp)` (disabled while `ExitIp` is empty).

### 7. Cleanup

Delete the old `https://api64.ipify.org` call and the "test exit IP" button handler so only one implementation remains.

## Design trade-offs

**IP lookup**

- `req.Proxy` is deliberately left unset: we want the path the app really takes - the TUN or the system proxy.
- Two probes run together: a foreign endpoint (through the proxy, i.e. the exit IP) and a domestic endpoint (direct, i.e. your broadband IP). Equal values mean no split routing or a direct upstream; different values mean split routing is working.
- Several fallback endpoints are tried in order; on failure the **specific reason** is shown (TLS / DNS / timeout / HTTP status code) instead of a bare "fail".
- Lookups run on state change and on manual refresh only, never on a poll loop. To keep it fully offline: `ov.AutoIpCheck = false`.
- The endpoints are third-party services and can be replaced: anything that returns the IP in its body works.

**Speed**

- Reads the Meta adapter byte counters and takes the delta every second. The TUN carries all machine traffic, so this number is the machine-wide rate.
- When the TUN is not up it falls back to the physical adapter that holds the default gateway.
- Meta and the physical adapter are never counted together: while the TUN works, proxied traffic shows up once on each adapter and would be double counted.
- Sampling runs on its own thread and the UI only reads the result; nothing is painted while the window is hidden in the tray, but the tray text keeps its data.
- Small differences against Task Manager are normal (it counts the physical adapter and includes the encapsulation overhead).

**Never block the UI** (the 1.0.1 lesson)

- The panel contains no `Process.Start`, no synchronous network request and no `sc.exe` call.
- All background results return through `BeginInvoke` with a generation counter that discards stale results.
- Fonts and timers are released in `Dispose`; the sparkline is redrawn by the same control instead of allocating new objects.

## Optional: keep the lookup endpoints in the config

Add this to `config/localegress.json` (defaults in code apply when the block is absent):

```json
"ui": {
  "auto_ip_check": true,
  "ip_check_timeout_ms": 6000,
  "ip_check_proxy": ["https://api.ipify.org", "https://ifconfig.me/ip", "https://icanhazip.com"],
  "ip_check_direct": ["https://4.ipw.cn", "https://myip.ipip.net"]
}
```

Read them into `ov.AutoIpCheck / IpTimeoutMs / ProxyEndpoints / DirectEndpoints` before `ov.Start()`.

## Acceptance checklist

| # | Check | Expected |
|---|---|---|
| 1 | click "Refresh IP" | no TLS error any more; the exit-IP card shows the proxy exit address |
| 2 | compare with "direct IP" | shows the domestic broadband IP; different from the exit IP under the cn-direct preset |
| 3 | disconnect the upstream | status bar turns grey/amber, the exit IP falls back to the direct address, speed keeps updating (from the physical adapter) |
| 4 | download a large file | the down figure clearly rises, the sparkline lifts; same order of magnitude as Task Manager |
| 5 | leave the window open for 10 minutes | GUI CPU is about 0 in Task Manager, handles and GDI objects do not keep growing |
| 6 | minimize to tray and reopen | responds immediately, no stall |
| 7 | 125% / 150% scaling | text stays crisp, layout does not overlap |
| 8 | when a lookup fails | the card shows a red "Lookup failed" with the specific reason |

## Instruction block for a local coding assistant (ready to paste)

> Integrate `NetKit.cs` and `OverviewPanel.cs` into the LocalEgress GUI project. Constraints:
> 1. C# 5 (csc, .NET Framework 4.8); no string interpolation, no `?.`, no `nameof`, no expression-bodied members.
> 2. The first line of `Main` calls `LocalEgress.Ui.Tls.Enable()`; put `LocalEgress.Gui.exe.config` next to the exe and include it in package.ps1 and SHA256SUMS.
> 3. Replace the overview page with `OverviewPanel`; keep the existing "background thread reads status.json -> BeginInvoke updates the UI" structure and call `SetStatus` on the UI thread.
> 4. The UI thread must never start processes, make synchronous network requests or call `sc.exe`.
> 5. Remove the old ipify call and the "test exit IP" button logic.
> 6. The main button shows a confirmation dialog that states the impact before running the existing elevated CLI call.
> 7. Use `OverviewPanel.TrayText()` for the tray text.
> 8. When done, build `demo.exe` with `/define:DEMO` and take screenshots first, then build the release version, verify item by item against the acceptance checklist in `INTEGRATION.md`, and report the results plus any raw error output.
