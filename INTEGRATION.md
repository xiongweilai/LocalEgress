# LocalEgress GUI 改版补丁（1.0.2 草案）

解决三件事：**测出口 IP 失败（TLS）**、**没有实时网速**、**概览页信息层次差**。
代码是 C# 5 / .NET Framework 4.8 / WinForms，能被现有的 `csc` 编译，不需要 SDK、不需要 NuGet。

> ⚠️ 这些文件我没法在 Windows 上编译或运行，只做了人工审阅。第一次编译若有报错，把报错原文贴回来，我来改。

## 文件

| 文件 | 作用 |
|---|---|
| `src/NetKit.cs` | `Tls`（TLS 修复）、`IpProbe`（出口 IP 查询）、`SpeedMeter`（实时速度）、`LocalInfo`（本机网络信息）、`Fmt`（格式化） |
| `src/OverviewPanel.cs` | 新概览页：状态条、三块 IP 卡片、速度 + 60 秒折线、主按钮、可折叠详情 |
| `src/Demo.cs` | 独立演示程序，不连服务也能看界面效果（仅 `/define:DEMO` 时编译） |
| `src/app.manifest` | 高分屏 DPI 声明，解决界面发糊 |
| `src/LocalEgress.Gui.exe.config` | TLS 修复的第二层（运行时开关） |

## 先看效果（5 分钟）

在项目根目录的 PowerShell 里：

```powershell
$csc = "$env:WINDIR\Microsoft.NET\Framework64\v4.0.30319\csc.exe"
& $csc /nologo /define:DEMO /target:winexe /out:demo.exe `
  /r:System.Windows.Forms.dll /r:System.Drawing.dll `
  src\NetKit.cs src\OverviewPanel.cs src\Demo.cs
.\demo.exe
```

窗口每 4 秒切换一种状态（已接管 / 部分异常 / 已暂停 / 冲突），速度折线和 IP 卡片是真实数据。看过觉得方向对，再集成。

## 为什么会 "未能创建 SSL/TLS 安全通道"（教学）

1. 用裸 `csc` 编译、没有 `TargetFramework` 信息的程序，.NET Framework 会进入**旧版兼容模式**。
2. 这个模式下 `ServicePointManager.SecurityProtocol` 默认不含 TLS 1.2。
3. ipify 等站点只接受 TLS 1.2 及以上，握手直接失败，就是你看到的那句话。
4. 修法分两层，**两层都要**：
   - 代码层：程序启动第一行调用 `Tls.Enable()`；
   - 运行时层：把 `LocalEgress.Gui.exe.config` 放在 exe 旁边，声明 4.8 并打开系统默认 TLS。
5. 注意：`LocalEgress.exe`（CLI）和 Service 如果以后也要联网（例如 `update-check`），同样需要各自的 `.config` 和 `Tls.Enable()`。

## 集成步骤

### 1. 编译

把 `NetKit.cs`、`OverviewPanel.cs` 加进 GUI 的编译命令，并加上 `/win32manifest`。在现有 `build.ps1` 的 GUI 那一行改成类似：

```powershell
& $csc /nologo /optimize+ /target:winexe /out:bin\app\LocalEgress.Gui.exe `
  /win32manifest:src\app.manifest `
  /r:bin\app\LocalEgress.Core.dll /r:System.Windows.Forms.dll /r:System.Drawing.dll `
  src\Gui.cs src\NetKit.cs src\OverviewPanel.cs
Copy-Item src\LocalEgress.Gui.exe.config bin\app\ -Force
```

`package.ps1` 也要把 `bin\app\LocalEgress.Gui.exe.config` 打进包并计入 `SHA256SUMS.txt`。

### 2. 入口第一行

```csharp
[STAThread]
static void Main(string[] args)
{
    LocalEgress.Ui.Tls.Enable();   // 必须在任何网络请求之前
    // ... 原有代码
}
```

### 3. 用新面板替换"概览"页

```csharp
using LocalEgress.Ui;

// 构造窗口时（UI 线程）
OverviewPanel ov = new OverviewPanel();
ov.AdapterName = cfg.TunAdapterName;   // 配置里的 tun.adapter_name，默认 "Meta"
ov.Dock = DockStyle.Fill;
overviewTab.Controls.Clear();          // 去掉旧的 Label 和四个按钮
overviewTab.Controls.Add(ov);
ov.PauseResumeClicked += OnPauseResume;
ov.Start();

// 窗口关闭（真正退出，不是隐藏到托盘）时
ov.Stop();
```

### 4. 在现有"后台读 status.json → BeginInvoke"那一处调用 `SetStatus`

你们已有的流程不用改，只要在 UI 线程里多做这一步：

```csharp
StatusModel m = new StatusModel();
m.Level = ...;                 // 见下表
m.Headline = ...;
m.Detail = ...;
m.ActiveUpstream = status.ActiveUpstream;   // 切换上游时会触发重新查 IP
m.Paused = servicePausedOrStopped;
m.AddDetail("服务", status.Service);        // 原来概览页的每一行，逐行 AddDetail
m.AddDetail("上游", ...);
m.AddDetail("活动上游", ...);
m.AddDetail("TUN", ...);
m.AddDetail("健康", ...);
m.AddDetail("系统代理", ...);
m.AddDetail("冲突", ...);
ov.SetStatus(m);
```

状态映射建议：

| 条件 | Level | Headline |
|---|---|---|
| 有冲突项 | `Conflict` | 检测到冲突 |
| 服务运行、TUN Up、健康 ok | `Protected` | 已接管 · 全机流量经 LocalEgress |
| 服务运行、上游在线，但 TUN 非 Up 或健康失败 | `Degraded` | 部分异常 · 正在恢复 |
| 服务停止 / 已暂停 / 上游不通 | `Off` | 未接管 · 当前直连（或"已暂停"） |

`Detail`（状态条下的小字）建议：`TUN 正常 · 上游 socks5 127.0.0.1:11808 · 健康 ok`。

### 5. 主按钮：先确认再执行

```csharp
void OnPauseResume(object sender, EventArgs e)
{
    bool pausing = !servicePausedOrStopped;
    string msg = pausing
        ? "暂停后全机流量将直连，系统代理会按策略还原。继续？"
        : "恢复后将重新接管全机流量。继续？";
    if (MessageBox.Show(this, msg, "LocalEgress", MessageBoxButtons.YesNo,
                        MessageBoxIcon.Question) != DialogResult.Yes) return;
    // 先沿用现有的 stop / start 提权调用；以后可改成"切换到 direct 预设"
}
```

### 6. 托盘提示

在现有刷新处加一行（`NotifyIcon.Text` 请保持 ≤ 63 字符，`TrayText()` 已处理）：

```csharp
trayIcon.Text = ov.TrayText();   // 例如 "LocalEgress 已接管 · ... ↓1.2 MB/s ↑96.0 KB/s"
```

托盘右键菜单可顺手加"复制出口 IP"：`Clipboard.SetText(ov.ExitIp)`（`ExitIp` 为空时置灰）。

### 7. 清理

删除旧的 `https://api64.ipify.org` 调用和"测出口 IP"按钮的处理代码，避免两套逻辑。

## 各部分的设计取舍（教学）

**IP 查询**

- 不设置 `req.Proxy`：我们要看的是"应用实际走的路径"——TUN 或系统代理。
- 同时测两个：国外站点（走代理，= 出口 IP）和国内站点（直连，= 你的宽带 IP）。两者一致说明没分流或上游直连；不同说明分流在工作。
- 多个备用地址按顺序试；失败时显示**具体原因**（TLS / DNS / 超时 / HTTP 状态码），不再只有 "fail"。
- 只在状态变化时和手动点击时查询，不轮询。想完全不联网：`ov.AutoIpCheck = false`。
- 查询地址是第三方服务，可替换：只要返回文本里含有 IP 即可。

**网速**

- 读 Meta 网卡的收发字节计数，每秒取差值。TUN 接管了全机流量，所以这个数就是全机速度。
- TUN 没起来时退回到持有默认网关的物理网卡。
- 不能同时统计 Meta 和物理网卡：TUN 工作时，代理流量会在两张卡上各出现一次，会重复计数。
- 采样在独立线程，UI 只读结果；窗口隐藏到托盘时不绘制，托盘提示仍有数据。
- 与任务管理器的数字会有小差异（它统计的是物理网卡，含加密封装开销），属于正常。

**不阻塞界面**（1.0.1 的教训）

- 面板里没有任何 `Process.Start`、同步网络请求、`sc.exe` 调用。
- 所有后台结果通过 `BeginInvoke` 回到 UI 线程，并带"代号"丢弃过期结果。
- 字体、定时器在 `Dispose` 里释放；折线用同一个控件重绘，不反复创建对象。

## 可选：把查询地址放进配置

在 `config/localegress.json` 增加（没有这块时使用代码里的默认值）：

```json
"ui": {
  "auto_ip_check": true,
  "ip_check_timeout_ms": 6000,
  "ip_check_proxy": ["https://api.ipify.org", "https://ifconfig.me/ip", "https://icanhazip.com"],
  "ip_check_direct": ["https://4.ipw.cn", "https://myip.ipip.net"]
}
```

读取后赋给 `ov.AutoIpCheck / IpTimeoutMs / ProxyEndpoints / DirectEndpoints`（在 `ov.Start()` 之前）。

## 验收清单

| # | 检查 | 期望 |
|---|---|---|
| 1 | 点"刷新 IP" | 不再出现 TLS 错误；出口 IP 卡片显示代理出口地址 |
| 2 | 同时看"直连 IP" | 显示国内宽带 IP；与出口 IP 不同（cn-direct 预设下） |
| 3 | 让上游断开 | 状态条变灰/黄，出口 IP 变为直连地址，速度仍在显示（来自物理网卡） |
| 4 | 下载一个大文件 | ↓ 数值明显上升，折线抬高；与任务管理器同量级 |
| 5 | 窗口放着 10 分钟 | 任务管理器里 GUI 的 CPU ≈ 0，"句柄数"和"GDI 对象"不持续增长 |
| 6 | 最小化到托盘再打开 | 立即响应，不卡顿 |
| 7 | 125%/150% 缩放 | 文字清晰，布局不重叠 |
| 8 | 查询失败时 | 卡片显示红色"查询失败"和具体原因 |

## 给你本机编码助手的指令（可直接粘贴）

> 在 LocalEgress 的 GUI 项目中集成 `NetKit.cs` 与 `OverviewPanel.cs`。约束：
> 1. 语言 C# 5（csc，.NET Framework 4.8），不得使用字符串插值、`?.`、`nameof`、表达式体成员。
> 2. 程序入口第一行调用 `LocalEgress.Ui.Tls.Enable()`；把 `LocalEgress.Gui.exe.config` 放到 exe 旁并纳入 package.ps1 与 SHA256SUMS。
> 3. 用 `OverviewPanel` 替换概览页；保留原有"后台线程读 status.json → BeginInvoke 更新 UI"的结构，在 UI 线程里调用 `SetStatus`。
> 4. UI 线程里禁止启动进程、做同步网络请求、调用 `sc.exe`。
> 5. 删除旧的 ipify 调用与"测出口 IP"按钮逻辑。
> 6. 主按钮点击先弹确认框，写明影响范围，再走现有的提权 CLI 调用。
> 7. 托盘提示用 `OverviewPanel.TrayText()`。
> 8. 完成后先用 `/define:DEMO` 构建 `demo.exe` 截图，再构建正式版，按 `INTEGRATION.md` 的验收清单逐项验证，并把结果和报错原文回报。
