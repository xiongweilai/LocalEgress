using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Drawing;
using System.IO;
using System.Text;
using System.Runtime.InteropServices;
using System.Security.AccessControl;
using System.Security.Principal;
using System.Threading;
using System.Web.Script.Serialization;
using System.Windows.Forms;
using LocalEgress.Ui;

namespace LocalEgress
{
    public class MainForm : Form
    {
        private readonly bool startHidden;
        private Config cfg;
        private readonly string dataDir;
        private readonly string uiDataDir;
        private readonly string floatingState;

        private TabControl tabs;
        private OverviewPanel ov;
        private UpstreamPage upPage;
        private SettingsPage setPage;
        private QualityPanel quality;
        private CheckPanel checks;
        private TalkersPanel talkers;
        private TextBox txtLogs;
        private Label toast;
        private Panel statusBar;

        private UpstreamMonitor monitor;
        private PauseScheduler pause;
        private FloatingMeter fm;

        private NotifyIcon tray;
        private MenuItem miCopyIp;
        private MenuItem miResume;
        private Icon iconGreen, iconYellow, iconGray, iconRed;
        private Color lastColor = Color.Empty;

        private System.Windows.Forms.Timer statusTimer;
        private System.Windows.Forms.Timer logTimer;
        private System.Windows.Forms.Timer toastTimer;

        private bool exiting;
        private volatile bool refreshing;
        private volatile bool refreshingLogs;
        private string lastServiceRaw = "";
        private DateTime upstreamDownSince = DateTime.MinValue;
        private bool upstreamDownNotified;
        private volatile bool autoDetecting;
        private DateTime lastAutoDetect = DateTime.MinValue;

        public MainForm(bool hidden)
        {
            startHidden = hidden;
            cfg = Config.Load(true);
            dataDir = AppPaths.DataDir;
            uiDataDir = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "LocalEgress");
            floatingState = Path.Combine(uiDataDir, "floating.state");
            Directory.CreateDirectory(dataDir);
            Directory.CreateDirectory(uiDataDir);

            AutoScaleDimensions = new SizeF(96F, 96F);
            AutoScaleMode = AutoScaleMode.Dpi;
            Font = SystemFonts.MessageBoxFont;
            Text = "LocalEgress " + ReadVersion();
            Width = 900;
            Height = 640;
            StartPosition = FormStartPosition.CenterScreen;
            ShowInTaskbar = !hidden;

            monitor = new UpstreamMonitor(uiDataDir);
            ApplyMonitorConfig();
            pause = new PauseScheduler(Path.Combine(uiDataDir, "pause.until"));

            BuildUi();
            iconGreen = MakeIcon(Color.FromArgb(46, 204, 113));
            iconYellow = MakeIcon(Color.FromArgb(241, 196, 15));
            iconGray = MakeIcon(Color.FromArgb(149, 165, 166));
            iconRed = MakeIcon(Color.FromArgb(196, 43, 28));
            BuildTray();

            monitor.Start();
            quality.Start();
            talkers.Start();
            pause.Elapsed += new EventHandler(delegate
            {
                RunElevated("start");
                Toast("暂停结束，已恢复接管。", false);
            });
            pause.Start();

            statusTimer = new System.Windows.Forms.Timer();
            statusTimer.Interval = 3000;
            statusTimer.Tick += new EventHandler(delegate { RefreshStatus(); });
            statusTimer.Start();

            logTimer = new System.Windows.Forms.Timer();
            logTimer.Interval = 3000;
            logTimer.Tick += new EventHandler(delegate { RefreshLogs(); });
            logTimer.Start();

            toastTimer = new System.Windows.Forms.Timer();
            toastTimer.Interval = 6000;
            toastTimer.Tick += new EventHandler(delegate { toastTimer.Stop(); if (toast != null) toast.Text = ""; });

            Shown += new EventHandler(delegate
            {
                if (startHidden) { Hide(); }
                RefreshStatus();
                RestoreFloating();
            });
            FormClosing += new FormClosingEventHandler(OnClosing);
        }

        [DllImport("user32.dll")] private static extern uint GetDpiForWindow(IntPtr hwnd);
        protected override void OnShown(EventArgs e)
        {
            base.OnShown(e);
            BeginInvoke(new Action(delegate
            {
                try
                {
                    uint dpi = GetDpiForWindow(Handle);
                    float s = dpi / 96f;
                    if (s > 1.01f)
                    {
                        Width = (int)(900 * s);
                        Height = (int)(640 * s);
                    }
                }
                catch { }
            }));
        }

        protected override void OnLoad(EventArgs e)
        {
            base.OnLoad(e);
            uint dpi = GetDpiForWindow(Handle);
            float s = dpi / 96f;
            if (s > 1.01f)
            {
                Width = (int)(900 * s);
                Height = (int)(640 * s);
            }
        }

        private static string ReadVersion()
        {
            try
            {
                string p = Path.Combine(AppPaths.Root, "VERSION");
                if (File.Exists(p)) return File.ReadAllText(p, Encoding.UTF8).Trim();
            }
            catch { }
            return "1.0.3";
        }

        private void ApplyMonitorConfig()
        {
            monitor.Type = cfg.upstream.type;
            monitor.Host = cfg.upstream.host;
            monitor.Port = cfg.upstream.port;
            monitor.IntervalSec = 30;
        }

        // ---------------------------------------------------------------- UI

        private void BuildUi()
        {
            tabs = new TabControl();
            tabs.Dock = DockStyle.Fill;

            TabPage overview = new TabPage("概览");
            TabPage upstream = new TabPage("上游");
            TabPage qualityTab = new TabPage("质量");
            TabPage checkTab = new TabPage("检查");
            TabPage talkersTab = new TabPage("连接");
            TabPage logs = new TabPage("日志");
            TabPage settings = new TabPage("设置");
            tabs.TabPages.Add(overview);
            tabs.TabPages.Add(upstream);
            tabs.TabPages.Add(qualityTab);
            tabs.TabPages.Add(checkTab);
            tabs.TabPages.Add(talkersTab);
            tabs.TabPages.Add(logs);
            tabs.TabPages.Add(settings);

            ov = new OverviewPanel();
            ov.AdapterName = cfg.tun.adapter_name;
            ov.Dock = DockStyle.Fill;
            ov.Tag = "keep";
            ov.PauseResumeClicked += new EventHandler(OnPauseResume);
            overview.Controls.Add(ov);
            ov.Start();

            upPage = new UpstreamPage();
            upPage.Dock = DockStyle.Fill;
            upPage.SaveClicked += new EventHandler(OnUpstreamSave);
            upstream.Controls.Add(upPage);
            LoadUpstreamPage();

            quality = new QualityPanel(monitor);
            quality.Dock = DockStyle.Fill;
            qualityTab.Controls.Add(quality);

            checks = new CheckPanel();
            checks.Dock = DockStyle.Fill;
            checks.Options.TunName = cfg.tun.adapter_name;
            checks.Options.FakeIpPrefix = FakeIpPrefix();
            checkTab.Controls.Add(checks);

            talkers = new TalkersPanel();
            talkers.Dock = DockStyle.Fill;
            StatusSnapshot startup = ReadStatus();
            if (startup != null && startup.controller)
                talkers.Client = ControllerClient.FromFile(Path.Combine(dataDir, "controller.json"));
            talkersTab.Controls.Add(talkers);

            txtLogs = new TextBox();
            txtLogs.Dock = DockStyle.Fill;
            txtLogs.Multiline = true;
            txtLogs.ReadOnly = true;
            txtLogs.ScrollBars = ScrollBars.Both;
            txtLogs.Font = new Font("Consolas", 9);
            txtLogs.Tag = "mono";
            logs.Controls.Add(txtLogs);
            Theme.ApplyFont(logs);

            setPage = new SettingsPage();
            setPage.Dock = DockStyle.Fill;
            setPage.SaveClicked += new EventHandler(OnSettingsSave);
            settings.Controls.Add(setPage);
            LoadSettingsPage();

            statusBar = new Panel();
            statusBar.Dock = DockStyle.Bottom;
            statusBar.Height = 26;
            statusBar.BackColor = SystemColors.ControlLight;
            toast = new Label();
            toast.Dock = DockStyle.Fill;
            toast.TextAlign = ContentAlignment.MiddleLeft;
            toast.Padding = new Padding(10, 0, 0, 0);
            statusBar.Controls.Add(toast);

            Controls.Add(tabs);
            Controls.Add(statusBar);

            Theme.ApplyFont(upstream);
            Theme.ApplyFont(settings);
        }

        private string FakeIpPrefix()
        {
            try
            {
                string r = cfg.dns.fake_ip_range;      // "198.18.0.1/16"
                string[] p = r.Split('.');
                if (p.Length >= 2) return p[0] + "." + p[1] + ".";
            }
            catch { }
            return "198.18.";
        }

        private Label AddLabel(Control parent, string text, int x, int y)
        {
            Label l = new Label();
            l.Text = text; l.Left = x; l.Top = y; l.AutoSize = true;
            parent.Controls.Add(l);
            return l;
        }

        private Button AddButton(Control parent, string text, int x, int y, EventHandler onClick)
        {
            Button b = new Button();
            b.Text = text; b.Left = x; b.Top = y; b.Width = 90; b.Height = 30;
            b.Click += onClick;
            parent.Controls.Add(b);
            return b;
        }

        private void BuildTray()
        {
            tray = new NotifyIcon();
            tray.Visible = true;
            tray.Text = "LocalEgress";
            tray.Icon = iconGray;
            ContextMenu menu = new ContextMenu();
            menu.MenuItems.Add("显示窗口", new EventHandler(delegate { ShowWindow(); }));
            menu.MenuItems.Add("直连 5 分钟", new EventHandler(delegate { PauseFor(5); }));
            menu.MenuItems.Add("直连 15 分钟", new EventHandler(delegate { PauseFor(15); }));
            menu.MenuItems.Add("直连 30 分钟", new EventHandler(delegate { PauseFor(30); }));
            miResume = new MenuItem("恢复接管", new EventHandler(delegate { ResumeNow(); }));
            menu.MenuItems.Add(miResume);
            menu.MenuItems.Add("-");
            menu.MenuItems.Add("悬浮网速", new EventHandler(delegate { ToggleFloat(); }));
            miCopyIp = new MenuItem("复制出口 IP", new EventHandler(delegate { CopyExitIp(); }));
            miCopyIp.Enabled = false;
            menu.MenuItems.Add(miCopyIp);
            menu.MenuItems.Add("-");
            menu.MenuItems.Add("退出", new EventHandler(delegate { exiting = true; Cleanup(); tray.Visible = false; Close(); Application.Exit(); }));
            menu.Popup += new EventHandler(delegate
            {
                if (miCopyIp != null) miCopyIp.Enabled = ov != null && !string.IsNullOrEmpty(ov.ExitIp);
                if (miResume != null) miResume.Enabled = pause != null && pause.Pending;
            });
            tray.ContextMenu = menu;
            tray.DoubleClick += new EventHandler(delegate { ShowWindow(); });
        }

        private void ShowWindow()
        {
            Show();
            WindowState = FormWindowState.Normal;
            ShowInTaskbar = true;
            Activate();
        }

        private void OnClosing(object sender, FormClosingEventArgs e)
        {
            if (!exiting)
            {
                e.Cancel = true;
                Hide();
                ShowInTaskbar = false;
            }
            else
            {
                Cleanup();
            }
        }

        private void Cleanup()
        {
            try { if (statusTimer != null) statusTimer.Stop(); } catch { }
            try { if (logTimer != null) logTimer.Stop(); } catch { }
            try { if (toastTimer != null) toastTimer.Stop(); } catch { }
            try { if (ov != null) ov.Stop(); } catch { }
            try { if (quality != null) quality.Stop(); } catch { }
            try { if (talkers != null) talkers.Stop(); } catch { }
            try { if (monitor != null) monitor.Dispose(); } catch { }
            try { if (pause != null) pause.Dispose(); } catch { }
            try { if (fm != null && !fm.IsDisposed) fm.Dispose(); } catch { }
        }

        private static Icon MakeIcon(Color color)
        {
            Bitmap bmp = new Bitmap(16, 16);
            using (Graphics g = Graphics.FromImage(bmp))
            {
                g.Clear(Color.Transparent);
                using (Brush b = new SolidBrush(color)) { g.FillEllipse(b, 1, 1, 14, 14); }
                using (Pen p = new Pen(Color.FromArgb(60, 60, 60))) { g.DrawEllipse(p, 1, 1, 14, 14); }
            }
            return Icon.FromHandle(bmp.GetHicon());
        }

        // ---------------------------------------------------------------- config pages

        private void LoadUpstreamPage()
        {
            UpstreamModel m = new UpstreamModel();
            m.Type = cfg.upstream.type;
            m.Host = cfg.upstream.host;
            m.Port = cfg.upstream.port;
            m.AutoDetect = cfg.upstream.auto_detect;
            m.Fallbacks = new List<string>();
            if (cfg.upstream.fallbacks != null)
            {
                foreach (UpstreamConfig fb in cfg.upstream.fallbacks) m.Fallbacks.Add(fb.host + ":" + fb.port);
            }
            upPage.Load(m);
        }

        private void LoadSettingsPage()
        {
            SettingsModel m = new SettingsModel();
            m.Preset = cfg.rules.preset;
            m.ProxyMode = cfg.proxy_policy.mode;
            m.AllowIpv6 = cfg.ip.ipv6;
            m.DisableTunIpv6 = cfg.ip.disable_ipv6_on_tun;
            setPage.Load(m);
        }

        private void ReloadPagesFromConfig()
        {
            try
            {
                cfg = Config.Load(true);
                LoadUpstreamPage();
                LoadSettingsPage();
                checks.Options.TunName = cfg.tun.adapter_name;
                checks.Options.FakeIpPrefix = FakeIpPrefix();
                ApplyMonitorConfig();
            }
            catch (Exception ex) { Toast("重新载入配置失败：" + ex.Message, true); }
        }

        private static string CandidateKey(string type, string host, int port)
        {
            return (type ?? "").ToLowerInvariant() + "|" + host + ":" + port;
        }

        private static string[] AddConfirmed(string[] existing, string type, string host, int port)
        {
            string key = CandidateKey(type, host, port);
            List<string> list = new List<string>();
            if (existing != null)
            {
                foreach (string s in existing)
                {
                    if (!string.IsNullOrEmpty(s) && !list.Contains(s)) list.Add(s);
                }
            }
            if (!list.Contains(key)) list.Add(key);
            return list.ToArray();
        }

        private bool IsConfirmed(UpstreamCandidate c)
        {
            if (cfg.upstream.confirmed == null) return false;
            string key = CandidateKey(c.Type, c.Host, c.Port);
            foreach (string s in cfg.upstream.confirmed)
                if (string.Equals(s, key, StringComparison.OrdinalIgnoreCase)) return true;
            return false;
        }

        private static List<UpstreamConfig> ParseFallbacks(string type, List<string> lines)
        {
            List<UpstreamConfig> list = new List<UpstreamConfig>();
            foreach (string raw in lines)
            {
                string s = raw == null ? "" : raw.Trim();
                if (s.Length == 0) continue;
                int idx = s.LastIndexOf(':');
                if (idx <= 0) continue;
                int port;
                if (!int.TryParse(s.Substring(idx + 1), out port)) continue;
                UpstreamConfig fb = new UpstreamConfig();
                fb.type = type;
                fb.host = s.Substring(0, idx);
                fb.port = port;
                fb.udp = true;
                fb.health_timeout_ms = 500;
                list.Add(fb);
            }
            return list;
        }

        private void SaveConfigFile()
        {
            File.WriteAllText(AppPaths.ConfigFile, new JavaScriptSerializer().Serialize(cfg), new UTF8Encoding(false));
        }

        private void OnUpstreamSave(object sender, EventArgs e)
        {
            string err = upPage.Validate();
            if (err != null) { Toast(err, true); return; }
            UpstreamModel m = upPage.Collect();
            FileSnapshot snap;
            try { snap = FileSnapshot.Take(AppPaths.ConfigFile); }
            catch (Exception ex) { Toast("无法备份配置：" + ex.Message, true); return; }

            SetBusy(true);
            ThreadPool.QueueUserWorkItem(delegate(object state)
            {
                bool ok = false;
                try
                {
                    cfg.upstream.type = m.Type;
                    cfg.upstream.host = m.Host;
                    cfg.upstream.port = m.Port;
                    cfg.upstream.auto_detect = m.AutoDetect;
                    cfg.upstream.confirmed = AddConfirmed(cfg.upstream.confirmed, m.Type, m.Host, m.Port);
                    cfg.upstream.fallbacks = ParseFallbacks(m.Type, m.Fallbacks).ToArray();
                    SaveConfigFile();
                    ok = RunElevatedWait("apply");
                }
                catch (Exception) { ok = false; }

                try
                {
                    BeginInvoke(new Action(delegate
                    {
                        SetBusy(false);
                        if (!ok) { RevertAsync(snap, "应用失败，已恢复到修改前的设置。"); return; }
                        bool keep = ConfirmDialog.Ask(this, "确认设置", "设置已应用。网络是否正常？", 30);
                        if (keep)
                        {
                            upPage.MarkSaved();
                            monitor.Reconfigure(m.Type, m.Host, m.Port);
                            Toast("设置已保留。", false);
                        }
                        else RevertAsync(snap, "已恢复到修改前的设置。");
                    }));
                }
                catch (Exception) { }
            });
        }

        private void OnSettingsSave(object sender, EventArgs e)
        {
            SettingsModel m = setPage.Collect();
            FileSnapshot snap;
            try { snap = FileSnapshot.Take(AppPaths.ConfigFile); }
            catch (Exception ex) { Toast("无法备份配置：" + ex.Message, true); return; }

            SetBusy(true);
            ThreadPool.QueueUserWorkItem(delegate(object state)
            {
                bool ok = false;
                try
                {
                    cfg.rules.preset = m.Preset;
                    cfg.proxy_policy.mode = m.ProxyMode;
                    cfg.ip.ipv6 = m.AllowIpv6;
                    cfg.ip.disable_ipv6_on_tun = m.DisableTunIpv6;
                    SaveConfigFile();
                    ok = RunElevatedWait("apply");
                }
                catch (Exception) { ok = false; }

                try
                {
                    BeginInvoke(new Action(delegate
                    {
                        SetBusy(false);
                        if (!ok) { RevertAsync(snap, "应用失败，已恢复到修改前的设置。"); return; }
                        bool keep = ConfirmDialog.Ask(this, "确认设置", "设置已应用。网络是否正常？", 30);
                        if (keep) { setPage.MarkSaved(); Toast("设置已保留。", false); }
                        else RevertAsync(snap, "已恢复到修改前的设置。");
                    }));
                }
                catch (Exception) { }
            });
        }

        private void RevertAsync(FileSnapshot snap, string message)
        {
            SetBusy(true);
            ThreadPool.QueueUserWorkItem(delegate(object state)
            {
                try { snap.Restore(); RunElevatedWait("apply"); }
                catch (Exception) { }
                try
                {
                    BeginInvoke(new Action(delegate
                    {
                        SetBusy(false);
                        ReloadPagesFromConfig();
                        Toast(message, true);
                    }));
                }
                catch (Exception) { }
            });
        }

        private void SetBusy(bool busy)
        {
            if (upPage != null) upPage.Enabled = !busy;
            if (setPage != null) setPage.Enabled = !busy;
            if (busy) Toast("正在应用设置…", false);
        }

        // ---------------------------------------------------------------- pause / float

        private void PauseFor(int minutes)
        {
            try { pause.Cancel(); } catch { }
            RunElevated("stop");
            pause.Begin(minutes);
            Toast("已暂停 " + minutes + " 分钟，到点会自动恢复接管。", false);
        }

        private void ResumeNow()
        {
            try { pause.Cancel(); } catch { }
            RunElevated("start");
            Toast("已恢复接管。", false);
        }

        private void OnPauseResume(object sender, EventArgs e)
        {
            bool running = lastServiceRaw == "running" || lastServiceRaw == "idle";
            bool pausing = running;
            string msg = pausing
                ? "暂停后全机流量将直连，系统代理会按策略还原。继续？"
                : "恢复后将重新接管全机流量。继续？";
            if (MessageBox.Show(this, msg, "LocalEgress", MessageBoxButtons.YesNo, MessageBoxIcon.Question) != DialogResult.Yes) return;
            if (pausing) PauseFor(5); else ResumeNow();
        }

        private void ShowFloating(bool on)
        {
            if (ov == null || ov.Meter == null) return;
            if (fm == null || fm.IsDisposed) fm = new FloatingMeter(ov.Meter, Path.Combine(uiDataDir, "floating.pos"));
            if (on && !fm.Visible) fm.Show();
            if (!on && fm.Visible) fm.Hide();
            try { File.WriteAllText(floatingState, on ? "1" : "0"); } catch { }
        }

        private void RestoreFloating()
        {
            bool on = true;
            try
            {
                if (File.Exists(floatingState)) on = File.ReadAllText(floatingState).Trim() != "0";
            }
            catch { }
            if (on) BeginInvoke(new Action(delegate { ShowFloating(true); }));
        }

        private void ToggleFloat()
        {
            if (ov == null || ov.Meter == null) { Toast("网速采样尚未启动。", true); return; }
            if (fm == null || fm.IsDisposed) fm = new FloatingMeter(ov.Meter, Path.Combine(uiDataDir, "floating.pos"));
            fm.Toggle();
            try { File.WriteAllText(floatingState, fm.Visible ? "1" : "0"); } catch { }
        }

        private void CopyExitIp()
        {
            try
            {
                if (ov != null && !string.IsNullOrEmpty(ov.ExitIp)) Clipboard.SetText(ov.ExitIp);
            }
            catch { }
        }

        private void Toast(string text, bool error)
        {
            if (toast == null) return;
            toast.Text = text;
            toast.ForeColor = error ? Theme.Bad : Theme.Good;
            if (toastTimer != null) { toastTimer.Stop(); toastTimer.Start(); }
        }

        // ---------------------------------------------------------------- auto upstream

        private void MaybeAutoDetectUpstream()
        {
            if (!cfg.upstream.auto_detect || autoDetecting) return;
            if (upstreamDownSince == DateTime.MinValue) return;
            if ((DateTime.UtcNow - upstreamDownSince).TotalSeconds < 8) return;
            if ((DateTime.UtcNow - lastAutoDetect).TotalSeconds < 30) return;

            autoDetecting = true;
            lastAutoDetect = DateTime.UtcNow;
            ThreadPool.QueueUserWorkItem(delegate(object state)
            {
                UpstreamCandidate best = null;
                try
                {
                    List<UpstreamCandidate> found = UpstreamDiscovery.Scan(700);
                    foreach (UpstreamCandidate c in found)
                    {
                        if (IsConfirmed(c)) { best = c; break; }
                    }
                }
                catch { }

                if (best == null)
                {
                    autoDetecting = false;
                    return;
                }
                if (string.Equals(best.Type, cfg.upstream.type, StringComparison.OrdinalIgnoreCase)
                    && best.Host == cfg.upstream.host && best.Port == cfg.upstream.port)
                {
                    autoDetecting = false;
                    return;
                }
                string from = cfg.upstream.type + " " + cfg.upstream.host + ":" + cfg.upstream.port;

                FileSnapshot snap = null;
                bool ok = false;
                try
                {
                    snap = FileSnapshot.Take(AppPaths.ConfigFile);
                    cfg.upstream.type = best.Type;
                    cfg.upstream.host = best.Host;
                    cfg.upstream.port = best.Port;
                    SaveConfigFile();
                    ok = RunElevatedWait("apply");
                }
                catch (Exception) { ok = false; }

                if (!ok)
                {
                    autoDetecting = false;
                    if (snap != null) RevertAsync(snap, "自动切换上游失败，已恢复原设置。");
                    return;
                }

                try
                {
                    string logDir = Path.Combine(dataDir, "logs");
                    Directory.CreateDirectory(logDir);
                    File.AppendAllText(Path.Combine(logDir, "upstream-switch.log"),
                        DateTime.Now.ToString("yyyy-MM-dd HH:mm:ss") + "  " + from + " -> " + best.Display + "\r\n");
                }
                catch { }

                try
                {
                    BeginInvoke(new Action(delegate
                    {
                        LoadUpstreamPage();
                        monitor.Reconfigure(best.Type, best.Host, best.Port);
                        upstreamDownSince = DateTime.MinValue;
                        upstreamDownNotified = false;
                        Toast("上游已自动切换：" + from + " -> " + best.Display, false);
                        autoDetecting = false;
                    }));
                }
                catch (Exception) { autoDetecting = false; }
            });
        }

        // ---------------------------------------------------------------- status

        private void RefreshStatus()
        {
            if (refreshing) return;
            refreshing = true;
            ThreadPool.QueueUserWorkItem(delegate(object state)
            {
                try
                {
                    StatusSnapshot s = ReadStatus();
                    string svcRaw = s == null ? "" : (s.service == null ? "" : s.service);
                    string svcText = MapService(svcRaw);
                    bool up = s != null && s.upstream;
                    bool ad = s != null && s.adapter;
                    bool health = s != null && s.health;
                    int proxy = s == null ? 0 : s.proxyEnable;
                    string active = (s == null || string.IsNullOrEmpty(s.activeUpstream)) ? "none" : s.activeUpstream;
                    string conflicts = "无";
                    bool hasConflict = false;
                    if (s != null && s.conflicts != null && s.conflicts.Length > 0)
                    {
                        hasConflict = true;
                        StringBuilder sb = new StringBuilder();
                        foreach (string c in s.conflicts) { if (sb.Length > 0) sb.Append("; "); sb.Append(c); }
                        conflicts = sb.ToString();
                    }
                    bool running = svcRaw == "running" || svcRaw == "idle";
                    bool paused = svcRaw == "paused" || svcRaw == "stopped";
                    bool pausePending = pause != null && pause.Pending;

                    StatusModel m = new StatusModel();
                    if (pausePending)
                    {
                        m.Level = StatusLevel.Off;
                        m.Paused = true;
                        m.Headline = "已暂停 · " + pause.RemainingText() + " 后自动恢复";
                        m.Detail = "直连中；点“恢复接管”立即恢复。";
                    }
                    else if (hasConflict) { m.Level = StatusLevel.Conflict; m.Headline = "检测到冲突"; }
                    else if (running && ad && health) { m.Level = StatusLevel.Protected; m.Headline = "已接管 · 全机流量经 LocalEgress"; }
                    else if (running && up && (!ad || !health)) { m.Level = StatusLevel.Degraded; m.Headline = "部分异常 · 正在恢复"; }
                    else { m.Level = StatusLevel.Off; m.Paused = paused; m.Headline = paused ? "已暂停 · 当前直连" : "未接管 · 当前直连"; }
                    if (pausePending)
                    {
                        m.Detail = "TUN " + (ad ? "正常" : "未就绪") + " · 上游 " + cfg.upstream.type + " " + cfg.upstream.host + ":" + cfg.upstream.port + " · 健康 " + (health ? "ok" : "fail");
                    }
                    else if (m.Detail.Length == 0)
                    {
                        m.Detail = "TUN " + (ad ? "正常" : "未就绪") + " · 上游 " + cfg.upstream.type + " " + cfg.upstream.host + ":" + cfg.upstream.port + " · 健康 " + (health ? "ok" : "fail");
                    }
                    m.ActiveUpstream = active;
                    m.AddDetail("服务", svcText);
                    m.AddDetail("上游", cfg.upstream.type + " " + cfg.upstream.host + ":" + cfg.upstream.port + (up ? " (通)" : " (断)"));
                    m.AddDetail("活动上游", active);
                    m.AddDetail("TUN", ad ? "Up" : "absent");
                    m.AddDetail("健康", health ? "ok" : "fail");
                    m.AddDetail("系统代理", proxy == 1 ? "开" : "关");
                    m.AddDetail("冲突", conflicts);

                    try
                    {
                        BeginInvoke(new Action(delegate
                        {
                            lastServiceRaw = svcRaw;
                            ov.SetStatus(m);
                            tray.Text = ov.TrayText();
                            bool monitorUpstream = !pausePending && (svcRaw == "running" || svcRaw == "idle");
                            if (monitorUpstream && !up)
                            {
                                if (upstreamDownSince == DateTime.MinValue) upstreamDownSince = DateTime.UtcNow;
                                if (!upstreamDownNotified && (DateTime.UtcNow - upstreamDownSince).TotalSeconds >= 60)
                                {
                                    upstreamDownNotified = true;
                                    tray.ShowBalloonTip(8000, "当前直连 · 未接管",
                                        cfg.upstream.type + " " + cfg.upstream.host + ":" + cfg.upstream.port
                                        + " 已连续 60 秒不可达；当前直连，未接管代理流量。", ToolTipIcon.Warning);
                                    Toast("上游端口已连续 60 秒不可达，当前直连，未接管代理流量。", true);
                                }
                                if (cfg.upstream.auto_detect) MaybeAutoDetectUpstream();
                            }
                            else
                            {
                                upstreamDownSince = DateTime.MinValue;
                                upstreamDownNotified = false;
                            }
                            if (miCopyIp != null) miCopyIp.Enabled = !string.IsNullOrEmpty(ov.ExitIp);
                            if (miResume != null) miResume.Enabled = pausePending;
                            int colorArgb = m.Level == StatusLevel.Protected ? Color.FromArgb(46, 204, 113).ToArgb()
                                           : (m.Level == StatusLevel.Degraded ? Color.FromArgb(241, 196, 15).ToArgb()
                                           : (m.Level == StatusLevel.Conflict ? Color.FromArgb(196, 43, 28).ToArgb() : Color.FromArgb(149, 165, 166).ToArgb()));
                            if (colorArgb != lastColor.ToArgb())
                            {
                                tray.Icon = (m.Level == StatusLevel.Protected) ? iconGreen : (m.Level == StatusLevel.Degraded ? iconYellow : (m.Level == StatusLevel.Conflict ? iconRed : iconGray));
                                lastColor = Color.FromArgb(colorArgb);
                            }
                        }));
                    }
                    catch { }
                }
                catch { }
                finally { refreshing = false; }
            });
        }

        private static string MapService(string raw)
        {
            if (raw == "running") return "运行中";
            if (raw == "idle") return "待机（上游未连接）";
            if (raw == "paused") return "已暂停";
            if (raw == "stopped") return "已停止";
            return string.IsNullOrEmpty(raw) ? "未知" : raw;
        }

        private void RefreshLogs()
        {
            if (refreshingLogs) return;
            if (tabs.SelectedTab == null || tabs.SelectedTab.Text != "日志") return;
            refreshingLogs = true;
            ThreadPool.QueueUserWorkItem(delegate(object state)
            {
                string text;
                try { text = ReadTail(Path.Combine(AppPaths.LogsDir, "watcher.log"), 200); }
                catch (Exception ex) { text = "(log read failed: " + ex.Message + ")"; }
                try
                {
                    BeginInvoke(new Action(delegate
                    {
                        if (tabs.SelectedTab != null && tabs.SelectedTab.Text == "日志") txtLogs.Text = text;
                        refreshingLogs = false;
                    }));
                }
                catch { refreshingLogs = false; }
            });
        }

        private static string ReadTail(string path, int maxLines)
        {
            if (!File.Exists(path)) return "(no log yet)";
            const int maxBytes = 262144;
            using (FileStream fs = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite))
            {
                long len = fs.Length;
                int take = (int)Math.Min(len, maxBytes);
                fs.Seek(len - take, SeekOrigin.Begin);
                using (StreamReader sr = new StreamReader(fs, Encoding.UTF8))
                {
                    string text = sr.ReadToEnd();
                    string[] lines = text.Replace("\r", "").Split('\n');
                    int start = Math.Max(0, lines.Length - maxLines);
                    StringBuilder sb = new StringBuilder();
                    for (int i = start; i < lines.Length; i++) sb.AppendLine(lines[i]);
                    return sb.ToString();
                }
            }
        }

        private static StatusSnapshot ReadStatus()
        {
            try
            {
                if (!File.Exists(AppPaths.StatusFile)) return null;
                return new JavaScriptSerializer().Deserialize<StatusSnapshot>(File.ReadAllText(AppPaths.StatusFile, Encoding.UTF8));
            }
            catch { return null; }
        }

        private void RunElevated(string args)
        {
            try
            {
                string exe = Path.Combine(AppDomain.CurrentDomain.BaseDirectory, "LocalEgress.exe");
                ProcessStartInfo psi = new ProcessStartInfo(exe, args);
                psi.UseShellExecute = true;
                psi.Verb = "runas";
                psi.WindowStyle = ProcessWindowStyle.Hidden;
                Process.Start(psi);
            }
            catch (Exception ex) { Toast("需要管理员权限：" + ex.Message, true); }
        }

        private bool RunElevatedWait(string args)
        {
            try
            {
                string exe = Path.Combine(AppDomain.CurrentDomain.BaseDirectory, "LocalEgress.exe");
                ProcessStartInfo psi = new ProcessStartInfo(exe, args);
                psi.UseShellExecute = true;
                psi.Verb = "runas";
                psi.WindowStyle = ProcessWindowStyle.Hidden;
                using (Process p = Process.Start(psi))
                {
                    if (p == null) return false;
                    if (!p.WaitForExit(90000)) { try { p.Kill(); } catch { } return false; }
                    return p.ExitCode == 0;
                }
            }
            catch (Exception) { return false; }
        }

        private static void OpenPath(string path)
        {
            try { Process.Start("explorer.exe", "\"" + path + "\""); } catch { }
        }
    }

    public static class GuiProgram
    {
        [STAThread]
        public static void Main(string[] args)
        {
            LocalEgress.Ui.Tls.Enable();
            bool hidden = args.Length > 0 && args[0] == "--tray";
            Mutex mutex = null;
            try
            {
                SecurityIdentifier world = new SecurityIdentifier(WellKnownSidType.WorldSid, null);
                MutexSecurity sec = new MutexSecurity();
                sec.AddAccessRule(new MutexAccessRule(world, MutexRights.FullControl, AccessControlType.Allow));
                bool created;
                mutex = new Mutex(true, @"Global\LocalEgressGui", out created, sec);
                if (!created) return;
            }
            catch
            {
                bool created;
                mutex = new Mutex(true, "LocalEgressGui", out created);
                if (!created) return;
            }

            // A stale GUI from an older install may still be alive; only one is allowed.
            int self = Process.GetCurrentProcess().Id;
            foreach (Process p in Process.GetProcessesByName("LocalEgress.Gui"))
            {
                if (p.Id == self) continue;
                try { p.Kill(); } catch { }
            }

            Application.EnableVisualStyles();
            Application.SetCompatibleTextRenderingDefault(false);
            Application.Run(new MainForm(hidden));
            GC.KeepAlive(mutex);
        }
    }
}
