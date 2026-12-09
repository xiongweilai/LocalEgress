using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Drawing;
using System.IO;
using System.Net;
using System.Net.NetworkInformation;
using System.Text;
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

        private TabControl tabs;
        private OverviewPanel ov;
        private MenuItem miCopyIp;
        private string lastServiceRaw = "";
        private TextBox txtHost, txtFallbacks, txtLogs;
        private NumericUpDown numPort;
        private ComboBox cmbType, cmbPreset, cmbMode;
        private CheckBox chkIpv6, chkDisableV6;
        private NotifyIcon tray;
        private System.Windows.Forms.Timer statusTimer;
        private System.Windows.Forms.Timer logTimer;
        private bool exiting;
        private volatile bool refreshing;
        private volatile bool refreshingLogs;
        private Icon iconGreen, iconYellow, iconGray, iconRed;
        private Color lastColor = Color.Empty;

        public MainForm(bool hidden)
        {
            startHidden = hidden;
            cfg = Config.Load();
            Text = "LocalEgress " + ReadVersion();
            Width = 800;
            Height = 580;
            StartPosition = FormStartPosition.CenterScreen;
            ShowInTaskbar = !hidden;

            BuildUi();
            iconGreen = MakeIcon(Color.FromArgb(46, 204, 113));
            iconYellow = MakeIcon(Color.FromArgb(241, 196, 15));
            iconGray = MakeIcon(Color.FromArgb(149, 165, 166));
            iconRed = MakeIcon(Color.FromArgb(196, 43, 28));
            BuildTray();

            statusTimer = new System.Windows.Forms.Timer();
            statusTimer.Interval = 3000;
            statusTimer.Tick += new EventHandler(delegate { RefreshStatus(); });
            statusTimer.Start();

            logTimer = new System.Windows.Forms.Timer();
            logTimer.Interval = 3000;
            logTimer.Tick += new EventHandler(delegate { RefreshLogs(); });
            logTimer.Start();

            Shown += new EventHandler(delegate
            {
                if (startHidden) { Hide(); }
                RefreshStatus();
            });
            FormClosing += new FormClosingEventHandler(OnClosing);
        }

        private static string ReadVersion()
        {
            try
            {
                string p = Path.Combine(AppPaths.Root, "VERSION");
                if (File.Exists(p)) return File.ReadAllText(p, Encoding.UTF8).Trim();
            }
            catch { }
            return "1.0.0";
        }

        private void BuildUi()
        {
            tabs = new TabControl();
            tabs.Dock = DockStyle.Fill;
            Controls.Add(tabs);

            TabPage overview = new TabPage("概览");
            TabPage upstream = new TabPage("上游");
            TabPage logs = new TabPage("日志");
            TabPage settings = new TabPage("设置");
            tabs.TabPages.Add(overview);
            tabs.TabPages.Add(upstream);
            tabs.TabPages.Add(logs);
            tabs.TabPages.Add(settings);

            // Overview
            ov = new OverviewPanel();
            ov.AdapterName = cfg.tun.adapter_name;
            ov.Dock = DockStyle.Fill;
            ov.PauseResumeClicked += new EventHandler(OnPauseResume);
            overview.Controls.Add(ov);
            ov.Start();

            // Upstream
            AddLabel(upstream, "类型", 20, 25);
            cmbType = new ComboBox();
            cmbType.Items.AddRange(new object[] { "socks5", "http" });
            cmbType.Left = 110; cmbType.Top = 20; cmbType.Width = 120;
            upstream.Controls.Add(cmbType);

            AddLabel(upstream, "地址", 20, 65);
            txtHost = new TextBox();
            txtHost.Left = 110; txtHost.Top = 60; txtHost.Width = 240;
            upstream.Controls.Add(txtHost);

            AddLabel(upstream, "端口", 20, 105);
            numPort = new NumericUpDown();
            numPort.Minimum = 1; numPort.Maximum = 65535;
            numPort.Left = 110; numPort.Top = 100; numPort.Width = 120;
            upstream.Controls.Add(numPort);

            AddLabel(upstream, "备用上游\n(每行 host:port)", 20, 145);
            txtFallbacks = new TextBox();
            txtFallbacks.Left = 110; txtFallbacks.Top = 140; txtFallbacks.Width = 400; txtFallbacks.Height = 90;
            txtFallbacks.Multiline = true; txtFallbacks.ScrollBars = ScrollBars.Vertical;
            upstream.Controls.Add(txtFallbacks);

            AddButton(upstream, "测试主上游", 110, 250, delegate { TestUpstream(); });
            AddButton(upstream, "保存并应用", 230, 250, delegate { SaveUpstream(); });

            // Logs
            txtLogs = new TextBox();
            txtLogs.Left = 10; txtLogs.Top = 10; txtLogs.Width = 760; txtLogs.Height = 380;
            txtLogs.Multiline = true; txtLogs.ReadOnly = true; txtLogs.ScrollBars = ScrollBars.Both;
            txtLogs.Font = new Font("Consolas", 9);
            logs.Controls.Add(txtLogs);
            AddButton(logs, "打开日志目录", 10, 400, delegate { OpenPath(AppPaths.LogsDir); });
            AddButton(logs, "生成诊断包", 150, 400, delegate { RunElevated("doctor"); });

            // Settings
            AddLabel(settings, "规则预设", 20, 25);
            cmbPreset = new ComboBox();
            cmbPreset.Items.AddRange(new object[] { "cn-direct", "global", "direct", "browser-only" });
            cmbPreset.Left = 130; cmbPreset.Top = 20; cmbPreset.Width = 180;
            settings.Controls.Add(cmbPreset);

            AddLabel(settings, "代理策略", 20, 65);
            cmbMode = new ComboBox();
            cmbMode.Items.AddRange(new object[] { "managed", "respect-user" });
            cmbMode.Left = 130; cmbMode.Top = 60; cmbMode.Width = 180;
            settings.Controls.Add(cmbMode);

            chkIpv6 = new CheckBox();
            chkIpv6.Text = "允许 IPv6（mihomo）"; chkIpv6.Left = 20; chkIpv6.Top = 100; chkIpv6.Width = 240;
            settings.Controls.Add(chkIpv6);

            chkDisableV6 = new CheckBox();
            chkDisableV6.Text = "禁用 TUN 网卡 IPv6（推荐）"; chkDisableV6.Left = 20; chkDisableV6.Top = 130; chkDisableV6.Width = 280;
            settings.Controls.Add(chkDisableV6);

            AddButton(settings, "保存并应用", 20, 180, delegate { SaveSettings(); });

            LoadConfigIntoUi();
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
            menu.MenuItems.Add("启动服务", new EventHandler(delegate { RunElevated("start"); }));
            menu.MenuItems.Add("停止服务", new EventHandler(delegate { RunElevated("stop"); }));
            miCopyIp = new MenuItem("复制出口 IP", new EventHandler(delegate { CopyExitIp(); }));
            miCopyIp.Enabled = false;
            menu.MenuItems.Add(miCopyIp);
            menu.MenuItems.Add("-");
            menu.MenuItems.Add("退出", new EventHandler(delegate { exiting = true; if (ov != null) ov.Stop(); tray.Visible = false; Close(); Application.Exit(); }));
            menu.Popup += new EventHandler(delegate { if (miCopyIp != null) miCopyIp.Enabled = ov != null && !string.IsNullOrEmpty(ov.ExitIp); });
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
                if (ov != null) ov.Stop();
            }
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

        private void LoadConfigIntoUi()
        {
            cmbType.SelectedItem = cfg.upstream.type;
            txtHost.Text = cfg.upstream.host;
            numPort.Value = Math.Max(1, Math.Min(65535, cfg.upstream.port));
            if (cfg.upstream.fallbacks != null)
            {
                StringBuilder sb = new StringBuilder();
                foreach (UpstreamConfig fb in cfg.upstream.fallbacks) sb.AppendLine(fb.host + ":" + fb.port);
                txtFallbacks.Text = sb.ToString();
            }
            cmbPreset.SelectedItem = cfg.rules.preset;
            cmbMode.SelectedItem = cfg.proxy_policy.mode;
            chkIpv6.Checked = cfg.ip.ipv6;
            chkDisableV6.Checked = cfg.ip.disable_ipv6_on_tun;
        }

        private void SaveUpstream()
        {
            cfg.upstream.type = Convert.ToString(cmbType.SelectedItem);
            cfg.upstream.host = txtHost.Text.Trim();
            cfg.upstream.port = (int)numPort.Value;
            List<UpstreamConfig> fbs = new List<UpstreamConfig>();
            foreach (string line in txtFallbacks.Lines)
            {
                string s = line.Trim();
                if (s.Length == 0) continue;
                int idx = s.LastIndexOf(':');
                if (idx <= 0) continue;
                int port;
                if (!int.TryParse(s.Substring(idx + 1), out port)) continue;
                UpstreamConfig fb = new UpstreamConfig();
                fb.type = cfg.upstream.type;
                fb.host = s.Substring(0, idx);
                fb.port = port;
                fb.udp = true;
                fb.health_timeout_ms = 500;
                fbs.Add(fb);
            }
            cfg.upstream.fallbacks = fbs.ToArray();
            ApplyConfig();
        }

        private void SaveSettings()
        {
            cfg.rules.preset = Convert.ToString(cmbPreset.SelectedItem);
            cfg.proxy_policy.mode = Convert.ToString(cmbMode.SelectedItem);
            cfg.ip.ipv6 = chkIpv6.Checked;
            cfg.ip.disable_ipv6_on_tun = chkDisableV6.Checked;
            ApplyConfig();
        }

        private void ApplyConfig()
        {
            try
            {
                cfg.Validate();
                File.WriteAllText(AppPaths.ConfigFile, new JavaScriptSerializer().Serialize(cfg), new UTF8Encoding(false));
                RunElevated("apply");
                MessageBox.Show("已保存并提交应用（服务会重启，约 10 秒）");
            }
            catch (Exception ex)
            {
                MessageBox.Show("配置无效: " + ex.Message);
            }
        }

        private void TestUpstream()
        {
            string host = txtHost.Text.Trim();
            int port = (int)numPort.Value;
            bool ok = Probes.Tcp(host, port, 800);
            MessageBox.Show(ok ? "主上游可连接" : "主上游连接失败", "测试");
        }

        private void OnPauseResume(object sender, EventArgs e)
        {
            bool running = lastServiceRaw == "running" || lastServiceRaw == "idle";
            bool pausing = running;
            string msg = pausing
                ? "暂停后全机流量将直连，系统代理会按策略还原。继续？"
                : "恢复后将重新接管全机流量。继续？";
            if (MessageBox.Show(this, msg, "LocalEgress", MessageBoxButtons.YesNo, MessageBoxIcon.Question) != DialogResult.Yes) return;
            RunElevated(pausing ? "stop" : "start");
        }

        private void CopyExitIp()
        {
            try
            {
                if (ov != null && !string.IsNullOrEmpty(ov.ExitIp)) Clipboard.SetText(ov.ExitIp);
            }
            catch { }
        }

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

                    StatusModel m = new StatusModel();
                    if (hasConflict) { m.Level = StatusLevel.Conflict; m.Headline = "检测到冲突"; }
                    else if (running && ad && health) { m.Level = StatusLevel.Protected; m.Headline = "已接管 · 全机流量经 LocalEgress"; }
                    else if (running && up && (!ad || !health)) { m.Level = StatusLevel.Degraded; m.Headline = "部分异常 · 正在恢复"; }
                    else { m.Level = StatusLevel.Off; m.Headline = paused ? "已暂停 · 当前直连" : "未接管 · 当前直连"; }
                    m.Paused = paused;
                    m.Detail = "TUN " + (ad ? "正常" : "未就绪") + " · 上游 " + cfg.upstream.type + " " + cfg.upstream.host + ":" + cfg.upstream.port + " · 健康 " + (health ? "ok" : "fail");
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
                        BeginInvoke(new MethodInvoker(delegate
                        {
                            lastServiceRaw = svcRaw;
                            ov.SetStatus(m);
                            tray.Text = ov.TrayText();
                            if (miCopyIp != null) miCopyIp.Enabled = !string.IsNullOrEmpty(ov.ExitIp);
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
                    BeginInvoke(new MethodInvoker(delegate
                    {
                        if (tabs.SelectedTab != null && tabs.SelectedTab.Text == "日志")
                        {
                            txtLogs.Text = text;
                            txtLogs.SelectionStart = txtLogs.TextLength;
                            txtLogs.ScrollToCaret();
                        }
                    }));
                }
                catch { }
                finally { refreshingLogs = false; }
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

        private static int ProxyEnable()
        {
            try
            {
                Microsoft.Win32.RegistryKey k = Microsoft.Win32.Registry.CurrentUser.OpenSubKey(@"SOFTWARE\Microsoft\Windows\CurrentVersion\Internet Settings");
                return k == null ? 0 : Convert.ToInt32(k.GetValue("ProxyEnable", 0));
            }
            catch { return 0; }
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
            catch (Exception ex) { MessageBox.Show("需要管理员权限: " + ex.Message); }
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
            bool created;
            Mutex mutex = new Mutex(true, "LocalEgressGui", out created);
            if (!created) return;
            Application.EnableVisualStyles();
            Application.SetCompatibleTextRenderingDefault(false);
            Application.Run(new MainForm(hidden));
        }
    }
}
