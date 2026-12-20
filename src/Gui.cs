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
        private RoutingPage routingPage;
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
        // Serialises "mutate cfg + write config.json" across the user's save buttons and the background
        // auto-detect thread. Both used to mutate the same Config instance and rewrite the whole file
        // with no lock, so a save could silently drop the other side's confirmed upstreams / rules.
        private readonly object configLock = new object();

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
                Toast("Pause over, carrying traffic again.", false);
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
            toastTimer.Interval = 10000;   // long enough to read a real error message (was 6s)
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

            TabPage overview = new TabPage("Overview");
            TabPage upstream = new TabPage("Upstream");
            TabPage routingTab = new TabPage("Split routing");
            TabPage qualityTab = new TabPage("Quality");
            TabPage checkTab = new TabPage("Checks");
            TabPage talkersTab = new TabPage("Connections");
            TabPage logs = new TabPage("Log");
            TabPage settings = new TabPage("Settings");
            tabs.TabPages.Add(overview);
            tabs.TabPages.Add(upstream);
            tabs.TabPages.Add(routingTab);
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
            ov.RetryRecoveryClicked += new EventHandler(OnRetryRecovery);
            ov.PresetChangeRequested += new Action<string>(OnPresetChangeRequested);
            overview.Controls.Add(ov);
            ov.Start();

            upPage = new UpstreamPage();
            upPage.Dock = DockStyle.Fill;
            upPage.SaveClicked += new EventHandler(OnUpstreamSave);
            upPage.RefreshPortsClicked += new EventHandler(delegate { LoadListenerView(); });
            upstream.Controls.Add(upPage);
            LoadUpstreamPage();

            routingPage = new RoutingPage();
            routingPage.Dock = DockStyle.Fill;
            routingPage.SaveClicked += new EventHandler(OnRoutingSave);
            routingTab.Controls.Add(routingPage);
            LoadRoutingPage();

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
            Theme.ApplyFont(routingTab);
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
            menu.MenuItems.Add("Show window", new EventHandler(delegate { ShowWindow(); }));
            menu.MenuItems.Add("Direct for 5 minutes", new EventHandler(delegate { PauseFor(5); }));
            menu.MenuItems.Add("Direct for 15 minutes", new EventHandler(delegate { PauseFor(15); }));
            menu.MenuItems.Add("Direct for 30 minutes", new EventHandler(delegate { PauseFor(30); }));
            miResume = new MenuItem("Resume takeover", new EventHandler(delegate { ResumeNow(); }));
            menu.MenuItems.Add(miResume);
            menu.MenuItems.Add("-");
            menu.MenuItems.Add("Float meter", new EventHandler(delegate { ToggleFloat(); }));
            miCopyIp = new MenuItem("Copy exit IP", new EventHandler(delegate { CopyExitIp(); }));
            miCopyIp.Enabled = false;
            menu.MenuItems.Add(miCopyIp);
            menu.MenuItems.Add("-");
            menu.MenuItems.Add("Quit", new EventHandler(delegate { exiting = true; Cleanup(); tray.Visible = false; Close(); Application.Exit(); }));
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
            LoadListenerView();
        }

        /// <summary>
        /// Fills the read-only listener view on the Upstream page. Classification is a label only: a port
        /// that is not recognised stays "other" and is never treated as a recovery candidate.
        /// </summary>
        private void LoadListenerView()
        {
            if (upPage == null || cfg == null) return;
            List<ListenerRow> rows = new List<ListenerRow>();
            string note = "";
            try
            {
                StatusSnapshot s = ReadStatus();
                int upstreamPort = cfg.upstream != null ? cfg.upstream.port : 0;
                int controllerPort = 0;
                try { ControllerInfo ci = ControllerStore.Load(); if (ci != null) controllerPort = ci.port; } catch { }
                int hotspotPort = 0;
                string hotspotText = s != null ? (s.hotspotProxy ?? "") : "";
                if (hotspotText.Length > 0)
                {
                    int i = hotspotText.LastIndexOf(':');
                    int p;
                    if (i > 0 && i < hotspotText.Length - 1 && int.TryParse(hotspotText.Substring(i + 1), out p)) hotspotPort = p;
                }

                foreach (Probes.Listener l in Probes.Listeners(out note))
                {
                    ListenerRow r = new ListenerRow();
                    r.Address = l.Address;
                    r.Port = l.Port;
                    r.Pid = l.Pid;
                    r.Process = l.Process;
                    if (upstreamPort > 0 && l.Port == upstreamPort && IsLoopbackAddress(l.Address))
                        r.Role = "upstream exit (handed to the local proxy by LocalEgress)";
                    else if (controllerPort > 0 && l.Port == controllerPort)
                        r.Role = "controller (loopback API only)";
                    else if (hotspotPort > 0 && l.Port == hotspotPort)
                        r.Role = "hotspot proxy (hotspot adapter only, hotspot mode on)";
                    else if (l.Port == 8899)
                        r.Role = "8899 (default hotspot proxy port, not opened by compat mode right now)";
                    else
                        r.Role = "other listeners (read-only, not part of the failover allowlist)";
                    rows.Add(r);
                }
            }
            catch (Exception ex) { note = ex.Message; }
            // Recognised LocalEgress ports (upstream / controller / hotspot proxy) first, then everything
            // else by port. Sorting only changes the display order - it never changes what is recognised.
            ListenerRow.SortForDisplay(rows);
            upPage.LoadListeners(rows, note);
        }

        private static bool IsLoopbackAddress(string address)
        {
            if (string.IsNullOrEmpty(address)) return false;
            return address.StartsWith("127.", StringComparison.Ordinal) || address == "::1" || address == "0.0.0.0" || address == "::";
        }

        private static string ShortId(string id)
        {
            if (string.IsNullOrEmpty(id)) return "";
            return id.Length <= 12 ? id : id.Substring(0, 12) + "…";
        }

        /// <summary>
        /// The user-session proxy guard publishes its own lease in %LOCALAPPDATA%\LocalEgress. It is a
        /// separate owner from the service lease, so the GUI shows both instead of pretending they are one.
        /// </summary>
        private sealed class GuardState
        {
            public int version = 1;
            public string owner = "", leaseId = "", phase = "", updatedAt = "", serviceLeaseId = "", serviceLeasePhase = "", lastAction = "", lastError = "";
            public int pid = 0;
            public bool active = false, serviceLeaseMismatch = false;
            public string[] conflicts = new string[0];
        }

        private GuardState ReadGuardState()
        {
            try
            {
                string path = Path.Combine(uiDataDir, "proxy-guard.state.json");
                if (!File.Exists(path)) return null;
                FileInfo fi = new FileInfo(path);
                if ((DateTime.Now - fi.LastWriteTime).TotalMinutes > 10) return null;   // stale: guard not running
                return new JavaScriptSerializer().Deserialize<GuardState>(File.ReadAllText(path));
            }
            catch { return null; }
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

        private void LoadRoutingPage()
        {
            RoutingModel m = new RoutingModel();
            if (cfg.rules.traffic_rules != null)
                foreach (TrafficRule r in cfg.rules.traffic_rules) m.Rules.Add(r);
            if (cfg.proxy_profiles != null)
                foreach (ProxyProfile p in cfg.proxy_profiles) m.Profiles.Add(p);
            if (cfg.rules.direct_processes != null)
                foreach (string p in cfg.rules.direct_processes) m.BypassProcesses.Add(p);
            routingPage.Load(m);
        }

        private void ReloadPagesFromConfig()
        {
            try
            {
                cfg = Config.Load(true);
                LoadUpstreamPage();
                LoadRoutingPage();
                LoadSettingsPage();
                checks.Options.TunName = cfg.tun.adapter_name;
                checks.Options.FakeIpPrefix = FakeIpPrefix();
                ApplyMonitorConfig();
            }
            catch (Exception ex) { Toast("reloading the config failed: " + ex.Message, true); }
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

        /// <summary>
        /// Writes config.json atomically (tmp + File.Replace, same helper the renderer uses) and unions the
        /// on-disk "confirmed upstream" list into the in-memory one, so two writers (a user save and the
        /// background auto-detect) cannot lose each other's entries. Callers mutate cfg under configLock.
        /// </summary>
        private void SaveConfigFile()
        {
            lock (configLock)
            {
                try
                {
                    Config disk = Config.Load(true);
                    if (disk != null && disk.upstream != null)
                        cfg.upstream.confirmed = MergeConfirmed(cfg.upstream.confirmed, disk.upstream.confirmed);
                }
                catch (Exception) { }   // missing/unparsable file: write what we have
                string json = new JavaScriptSerializer().Serialize(cfg);
                Renderer.AtomicWriteText(AppPaths.ConfigFile, json);
            }
        }

        private static string[] MergeConfirmed(string[] mine, string[] theirs)
        {
            List<string> list = new List<string>();
            foreach (string[] source in new string[][] { mine, theirs })
            {
                if (source == null) continue;
                foreach (string s in source)
                    if (!string.IsNullOrEmpty(s) && !list.Exists(delegate(string x) { return string.Equals(x, s, StringComparison.OrdinalIgnoreCase); }))
                        list.Add(s);
            }
            return list.ToArray();
        }

        /// <summary>
        /// "Browsers only" only means anything when there is at least one process name to lift to PROXY.
        /// With an empty list the renderer falls through to MATCH,DIRECT while proxy-guard still turns the
        /// system proxy off (TUN healthy =&gt; Enable=0), i.e. neither TUN nor system proxy: no internet.
        /// </summary>
        private string BrowserOnlyBlocker(string preset)
        {
            if (!string.Equals(preset, "browser-only", StringComparison.OrdinalIgnoreCase)) return null;
            int usable = 0;
            if (cfg.rules != null && cfg.rules.proxy_processes != null)
                foreach (string n in cfg.rules.proxy_processes) if (!string.IsNullOrWhiteSpace(n)) usable++;
            if (usable > 0) return null;
            return "Cannot switch to Browsers only.\n\n"
                 + "That mode needs at least one browser process name and the list is empty, so everything other than the listed browsers would go direct.\n\n"
                 + "Open Split routing -> browser processes, add chrome.exe, msedge.exe and the like, then switch.";
        }

        /// <summary>
        /// Everything that can only take effect by rebuilding the TUN adapter / re-launching mihomo with
        /// new plumbing. If a save touches any of it, the change still needs the old restart path.
        /// </summary>
        private static string RestartSignature(Config c)
        {
            return (c.tun == null ? "?" : c.tun.mtu + "|" + (c.tun.adapter_name ?? "") + "|" + (c.tun.stack ?? "")
                    + "|" + (c.tun.strict_route ? "1" : "0") + "|" + (c.tun.auto_route ? "1" : "0"))
                 + "|" + (c.dns == null ? "?" : (c.dns.fake_ip_range ?? ""))
                 + "|" + (c.controller == null ? "?" : (c.controller.enabled ? "1" : "0") + "|" + c.controller.port);
        }

        /// <summary>"reload" when the change is hot-reloadable (rules / upstream / proxies / ipv6), otherwise "apply".</summary>
        private string ChooseVerb(string signatureBefore)
        {
            return string.Equals(RestartSignature(cfg), signatureBefore, StringComparison.Ordinal) ? "reload" : "apply";
        }

        /// <summary>Modal confirmation from a worker thread before a restart (10-25s of outage).</summary>
        private bool ConfirmRestart(string what)
        {
            bool yes = false;
            try
            {
                Invoke(new Action(delegate
                {
                    yes = MessageBox.Show(this,
                        what + "\n\nThis change restarts the takeover: the TUN adapter is rebuilt and the network drops for about 10-25 seconds. Continue?",
                        "LocalEgress", MessageBoxButtons.YesNo, MessageBoxIcon.Warning) == DialogResult.Yes;
                }));
            }
            catch (Exception) { return false; }
            return yes;
        }

        /// <summary>The CLI runs hidden under runas, so its message is read back from data\reload.json.</summary>
        private static string ReadReloadMessage()
        {
            try
            {
                string path = Path.Combine(AppPaths.DataDir, "reload.json");
                if (!File.Exists(path)) return null;
                Dictionary<string, object> r =
                    new JavaScriptSerializer().Deserialize<Dictionary<string, object>>(File.ReadAllText(path, Encoding.UTF8));
                if (r == null) return null;
                object ok, message;
                if (r.TryGetValue("ok", out ok) && Convert.ToBoolean(ok)) return null;
                if (!r.TryGetValue("message", out message)) return null;
                string text = Convert.ToString(message);
                return string.IsNullOrWhiteSpace(text) ? null : text;
            }
            catch (Exception) { return null; }
        }

        /// <summary>
        /// Runs the elevated verb after cfg was mutated and saved. "reload" is the normal path; "apply"
        /// (stop + start, 10-25s outage) is only used when the change touches TUN / controller plumbing,
        /// and the user is asked first. <paramref name="cancelled"/> means the user declined that restart;
        /// the snapshot has already been restored in that case.
        /// </summary>
        private bool ApplyChange(string verb, string whatNeedsRestart, FileSnapshot snap, out bool cancelled, out string reason)
        {
            cancelled = false;
            reason = null;
            if (verb == "apply" && !ConfirmRestart(whatNeedsRestart))
            {
                cancelled = true;
                try { snap.Restore(); }
                catch (Exception ex) { reason = "restoring the config file failed: " + ex.Message; }
                return false;
            }
            bool ok = RunElevatedWait(verb);
            if (!ok) reason = ReadReloadMessage();
            return ok;
        }

        private void OnUpstreamSave(object sender, EventArgs e)
        {
            string err = upPage.Validate();
            if (err != null) { Toast(err, true); return; }
            UpstreamModel m = upPage.Collect();
            FileSnapshot snap;
            try { snap = FileSnapshot.Take(AppPaths.ConfigFile); }
            catch (Exception ex) { Toast("cannot back up the config: " + ex.Message, true); return; }

            SetBusy(true);
            ThreadPool.QueueUserWorkItem(delegate(object state)
            {
                bool ok = false;
                bool cancelled = false;
                string reason = null;
                string verb = "reload";
                try
                {
                    string sig = RestartSignature(cfg);
                    lock (configLock)
                    {
                        cfg.upstream.type = m.Type;
                        cfg.upstream.host = m.Host;
                        cfg.upstream.port = m.Port;
                        cfg.upstream.auto_detect = m.AutoDetect;
                        cfg.upstream.confirmed = AddConfirmed(cfg.upstream.confirmed, m.Type, m.Host, m.Port);
                        cfg.upstream.fallbacks = ParseFallbacks(m.Type, m.Fallbacks).ToArray();
                        SaveConfigFile();
                        verb = ChooseVerb(sig);
                    }
                    ok = ApplyChange(verb, "this save touches low-level settings such as the TUN adapter or the controller port", snap, out cancelled, out reason);
                }
                catch (Exception ex) { ok = false; reason = ex.Message; }

                try
                {
                    BeginInvoke(new Action(delegate
                    {
                        SetBusy(false);
                        if (cancelled)
                        {
                            ReloadPagesFromConfig();
                            Toast(reason == null ? "Cancelled: the change needed a takeover restart and was not applied." : "Cancelled, but restoring the config file failed: " + reason, true);
                            return;
                        }
                        if (!ok) { RevertAsync(snap, "Restored the upstream settings that were in place before.", reason, verb); return; }
                        bool keep = ConfirmDialog.Ask(this, "Confirm settings", "Settings applied. Is the network working?", 30);
                        if (keep)
                        {
                            upPage.MarkSaved();
                            monitor.Reconfigure(m.Type, m.Host, m.Port);
                            Toast("Settings kept (hot reload, no drop).", false);
                        }
                        else RevertAsync(snap, "Restored the settings that were in place before.", null, verb);
                    }));
                }
                catch (Exception) { }
            });
        }

        private void OnSettingsSave(object sender, EventArgs e)
        {
            SettingsModel m = setPage.Collect();
            string blocked = BrowserOnlyBlocker(m.Preset);
            if (blocked != null) { Toast("Settings not saved: " + blocked, true); return; }
            FileSnapshot snap;
            try { snap = FileSnapshot.Take(AppPaths.ConfigFile); }
            catch (Exception ex) { Toast("cannot back up the config: " + ex.Message, true); return; }

            SetBusy(true);
            ThreadPool.QueueUserWorkItem(delegate(object state)
            {
                bool ok = false;
                bool cancelled = false;
                string reason = null;
                string verb = "reload";
                try
                {
                    string sig = RestartSignature(cfg);
                    lock (configLock)
                    {
                        cfg.rules.preset = m.Preset;
                        cfg.proxy_policy.mode = m.ProxyMode;
                        cfg.ip.ipv6 = m.AllowIpv6;
                        cfg.ip.disable_ipv6_on_tun = m.DisableTunIpv6;
                        SaveConfigFile();
                        verb = ChooseVerb(sig);
                    }
                    ok = ApplyChange(verb, "this save touches low-level settings such as the TUN adapter or the controller port", snap, out cancelled, out reason);
                }
                catch (Exception ex) { ok = false; reason = ex.Message; }

                try
                {
                    BeginInvoke(new Action(delegate
                    {
                        SetBusy(false);
                        if (cancelled)
                        {
                            ReloadPagesFromConfig();
                            Toast(reason == null ? "Cancelled: the change needed a takeover restart and was not applied." : "Cancelled, but restoring the config file failed: " + reason, true);
                            return;
                        }
                        if (!ok) { RevertAsync(snap, "Restored the settings that were in place before.", reason, verb); return; }
                        bool keep = ConfirmDialog.Ask(this, "Confirm settings", "Settings applied. Is the network working?", 30);
                        if (keep) { setPage.MarkSaved(); Toast("Settings kept (hot reload, no drop).", false); }
                        else RevertAsync(snap, "Restored the settings that were in place before.", null, verb);
                    }));
                }
                catch (Exception) { }
            });
        }

        /// <summary>
        /// Called by OverviewPanel's mode menu. The menu is a ToolStripDropDown, so this used to run
        /// synchronously inside the item's Click handler: SetBusy(true) disabled the panel and
        /// ConfirmDialog.Ask showed a modal dialog while the dropdown filter still owned the window,
        /// which is what threw ObjectDisposedException out of ToolStripDropDown.CreateHandle() /
        /// ModalMenuFilter.CloseActiveDropDown. Leave the click stack first, then do the work.
        /// </summary>
        private void OnPresetChangeRequested(string preset)
        {
            DeferOutOfMenu(delegate { ApplyPresetChange(preset); });
        }

        /// <summary>Runs <paramref name="action"/> one tick after the menu closes (no dropdown on the stack).</summary>
        private void DeferOutOfMenu(Action action)
        {
            System.Windows.Forms.Timer t = new System.Windows.Forms.Timer();
            t.Interval = 120;
            t.Tick += new EventHandler(delegate(object s, EventArgs e)
            {
                t.Stop();
                t.Dispose();
                try { action(); }
                catch (Exception ex) { Toast("the operation failed: " + ex.Message, true); }
            });
            t.Start();
        }

        private void ApplyPresetChange(string preset)
        {
            if (string.IsNullOrWhiteSpace(preset) || preset == cfg.rules.preset) return;
            string blocked = BrowserOnlyBlocker(preset);
            if (blocked != null)
            {
                MessageBox.Show(this, blocked, "LocalEgress", MessageBoxButtons.OK, MessageBoxIcon.Warning);
                return;
            }
            FileSnapshot snap;
            try { snap = FileSnapshot.Take(AppPaths.ConfigFile); }
            catch (Exception ex) { Toast("cannot back up the config: " + ex.Message, true); return; }

            SetBusy(true);
            ThreadPool.QueueUserWorkItem(delegate(object state)
            {
                bool ok = false;
                bool cancelled = false;
                string reason = null;
                string verb = "reload";
                try
                {
                    string sig = RestartSignature(cfg);
                    lock (configLock)
                    {
                        cfg.rules.preset = preset;
                        SaveConfigFile();
                        verb = ChooseVerb(sig);
                    }
                    ok = ApplyChange(verb, "this save touches low-level settings such as the TUN adapter or the controller port", snap, out cancelled, out reason);
                }
                catch (Exception ex) { ok = false; reason = ex.Message; }

                try
                {
                    BeginInvoke(new Action(delegate
                    {
                        SetBusy(false);
                        if (cancelled)
                        {
                            ReloadPagesFromConfig();
                            Toast(reason == null ? "Cancelled: the change needed a takeover restart and was not applied." : "Cancelled, but restoring the config file failed: " + reason, true);
                            return;
                        }
                        if (!ok) { RevertAsync(snap, "Restored the split mode that was in place before.", reason, verb); return; }
                        bool keep = ConfirmDialog.Ask(this, "Confirm split mode", "Switched to \"" + Names.PresetName(preset) + "\". Do your usual apps and sites reach the internet as expected?", 30);
                        if (keep)
                        {
                            LoadSettingsPage();
                            Toast("Switched to " + Names.PresetName(preset) + " (hot reload, no drop).", false);
                        }
                        else RevertAsync(snap, "Restored the split mode that was in place before.", null, verb);
                    }));
                }
                catch (Exception) { }
            });
        }

        private void OnRoutingSave(object sender, EventArgs e)
        {
            string error = routingPage.Validate();
            if (error != null) { Toast(error, true); return; }
            RoutingModel m = routingPage.Collect();
            FileSnapshot snap;
            try { snap = FileSnapshot.Take(AppPaths.ConfigFile); }
            catch (Exception ex) { Toast("cannot back up the config: " + ex.Message, true); return; }

            SetBusy(true);
            ThreadPool.QueueUserWorkItem(delegate(object state)
            {
                bool ok = false;
                bool cancelled = false;
                string reason = null;
                string verb = "reload";
                try
                {
                    string sig = RestartSignature(cfg);
                    lock (configLock)
                    {
                        cfg.rules.traffic_rules = m.Rules.ToArray();
                        cfg.proxy_profiles = m.Profiles.ToArray();
                        cfg.rules.direct_processes = m.BypassProcesses.ToArray();
                        cfg.Validate(true);
                        SaveConfigFile();
                        verb = ChooseVerb(sig);
                    }
                    ok = ApplyChange(verb, "this save touches low-level settings such as the TUN adapter or the controller port", snap, out cancelled, out reason);
                }
                catch (Exception ex) { ok = false; reason = ex.Message; }

                try
                {
                    BeginInvoke(new Action(delegate
                    {
                        SetBusy(false);
                        if (cancelled)
                        {
                            ReloadPagesFromConfig();
                            Toast(reason == null ? "Cancelled: the change needed a takeover restart and was not applied." : "Cancelled, but restoring the config file failed: " + reason, true);
                            return;
                        }
                        if (!ok) { RevertAsync(snap, "Restored the config that was in place before.", reason, verb); return; }
                        bool keep = ConfirmDialog.Ask(this, "Confirm split settings", "Split settings applied. Do your usual apps and sites reach the internet as expected?", 30);
                        if (keep) { routingPage.MarkSaved(); Toast("Split settings kept (hot reload, no drop).", false); }
                        else RevertAsync(snap, "Restored the split settings that were in place before.", null, verb);
                    }));
                }
                catch (Exception) { }
            });
        }

        /// <summary>
        /// Restores the snapshot taken before a change and re-applies it through the same channel the
        /// change used (reload stays reload — a rollback must not cost two full restarts). Neither step is
        /// guaranteed, so every outcome is reported with its real reason instead of a blanket "restored...".
        /// </summary>
        private void RevertAsync(FileSnapshot snap, string message, string applyError, string verb)
        {
            if (string.IsNullOrEmpty(verb)) verb = "reload";
            SetBusy(true);
            ThreadPool.QueueUserWorkItem(delegate(object state)
            {
                string failure = null;
                try { snap.Restore(); }
                catch (Exception ex) { failure = "restoring the config file failed: " + ex.Message; }
                if (failure == null)
                {
                    try
                    {
                        if (!RunElevatedWait(verb))
                        {
                            string why = ReadReloadMessage();
                            failure = "after the restore, re-" + (verb == "reload" ? "loading" : "applying") + " did not succeed"
                                + (why == null ? " (the service confirmed nothing)" : ": " + why);
                        }
                    }
                    catch (Exception ex) { failure = "re-applying after the restore failed: " + ex.Message; }
                }
                string text = failure == null ? message : failure + ". The backup is still there; read the log or restart the service by hand, then try again.";
                if (applyError != null) text = "apply failed: " + applyError + ". " + text;
                try
                {
                    BeginInvoke(new Action(delegate
                    {
                        SetBusy(false);
                        ReloadPagesFromConfig();
                        Toast(text, true);
                    }));
                }
                catch (Exception) { }
            });
        }

        private void SetBusy(bool busy)
        {
            if (ov != null) ov.Enabled = !busy;
            if (upPage != null) upPage.Enabled = !busy;
            if (routingPage != null) routingPage.Enabled = !busy;
            if (setPage != null) setPage.Enabled = !busy;
            if (busy) Toast("Applying settings...", false);
        }

        // ---------------------------------------------------------------- pause / float

        private void PauseFor(int minutes)
        {
            try { pause.Cancel(); } catch { }
            RunElevated("stop");
            pause.Begin(minutes);
            Toast("Paused for " + minutes + " minutes; the takeover resumes on its own.", false);
        }

        private void ResumeNow()
        {
            try { pause.Cancel(); } catch { }
            RunElevated("start");
            Toast("Carrying traffic again.", false);
        }

        private void OnPauseResume(object sender, EventArgs e)
        {
            bool running = lastServiceRaw == "running" || lastServiceRaw == "idle";
            bool pausing = running;
            string msg = pausing
                ? "Pausing sends all traffic direct and restores the system proxy per policy. Continue?"
                : "Resuming takes over all machine traffic again. Continue?";
            if (MessageBox.Show(this, msg, "LocalEgress", MessageBoxButtons.YesNo, MessageBoxIcon.Question) != DialogResult.Yes) return;
            if (pausing) PauseFor(5); else ResumeNow();
        }

        /// <summary>
        /// "Retry recovery" only asks the service. The GUI never removes routes or kills processes: the
        /// service is the sole owner of the lease, so it decides what may be reclaimed.
        /// </summary>
        private void OnRetryRecovery(object sender, EventArgs e)
        {
            string err = Supervisor.RequestRecovery("gui");
            if (!string.IsNullOrEmpty(err)) { Toast("the retry-recovery request failed: " + err, true); return; }
            Toast("Asked the service to retry recovery (no unknown route or listener is deleted).", false);
            RefreshStatus();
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
            if (ov == null || ov.Meter == null) { Toast("The bandwidth sampler has not started yet.", true); return; }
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
                    List<UpstreamCandidate> found = UpstreamDiscovery.ScanConfirmed(700, cfg.upstream.confirmed);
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
                string reason = null;
                try
                {
                    snap = FileSnapshot.Take(AppPaths.ConfigFile);
                    lock (configLock)
                    {
                        cfg.upstream.type = best.Type;
                        cfg.upstream.host = best.Host;
                        cfg.upstream.port = best.Port;
                        cfg.upstream.confirmed = AddConfirmed(cfg.upstream.confirmed, best.Type, best.Host, best.Port);
                        SaveConfigFile();
                    }
                    ok = RunElevatedWait("reload");
                    if (!ok && reason == null) reason = ReadReloadMessage();
                }
                catch (Exception ex) { ok = false; reason = ex.Message; }

                if (!ok)
                {
                    autoDetecting = false;
                    if (snap != null) RevertAsync(snap, "Restored the original upstream settings.", reason, "reload");
                    return;
                }

                try
                {
                    // Goes through the shared logger so the file rotates like watcher.log / guard.log.
                    // A GUI-side append used to grow upstream-switch.log without any ceiling.
                    Log.Write(null, "upstream-switch", from + " -> " + best.Display);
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
                        Toast("Upstream switched automatically: " + from + " -> " + best.Display, false);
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
                    int proxy = s == null ? -1 : s.proxyEnable;
                    bool recoveryRequired = (s != null && s.recoveryBlocked) || svcRaw == "recovery-required";
                    string recoveryReason = s == null ? "" : (s.recoveryBlockedReason ?? "");
                    string active = (s == null || string.IsNullOrEmpty(s.activeUpstream)) ? "none" : s.activeUpstream;
                    string conflicts = "none";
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
                    m.Preset = cfg.rules.preset;
                    if (recoveryRequired)
                    {
                        m.Level = StatusLevel.Degraded;
                        m.RecoveryBlocked = true;
                        m.RecoveryBlockedReason = recoveryReason;
                        m.Headline = "Recovery blocked - needs a decision";
                        m.Detail = (string.IsNullOrEmpty(recoveryReason) ? "the routes or processes from the last takeover are not confirmed recovered." : "reason: " + recoveryReason + ".")
                            + "The recovery record is kept; press Retry recovery to let the service try once more (it only clears this service's own lease, never unknown routes or listeners).";
                    }
                    else if (pausePending)
                    {
                        m.Level = StatusLevel.Off;
                        m.Paused = true;
                        m.Headline = "Paused - resumes automatically in " + pause.RemainingText() + " until the automatic resume";
                        m.Detail = "Direct right now; press Resume takeover to switch back immediately.";
                    }
                    else if (hasConflict) { m.Level = StatusLevel.Conflict; m.Headline = "Conflict detected"; }
                    else if (s != null && s.hotspotCompat)
                    {
                        // Deliberate state, not a fault: the hotspot and a whole-machine TUN cannot both
                        // forward DIRECT traffic on Windows, so the TUN is yielded while the hotspot is up.
                        m.Level = StatusLevel.Protected;
                        m.Headline = "Hotspot compat mode - TUN temporarily released";
                        m.Detail = "Phones go direct and the TUN returns once the hotspot is off; this machine's overseas traffic uses the system proxy ("
                            + (string.IsNullOrEmpty(s.hotspotAdapter) ? "mobile hotspot" : s.hotspotAdapter) + "）。";
                        m.HotspotProxy = s.hotspotProxy ?? "";
                    }
                    else if (running && ad && health) { m.Level = StatusLevel.Protected; m.Headline = "Carrying traffic - all machine traffic via LocalEgress"; }
                    else if (running && up && (!ad || !health)) { m.Level = StatusLevel.Degraded; m.Headline = "Partly degraded - recovering"; }
                    else { m.Level = StatusLevel.Off; m.Paused = paused; m.Headline = paused ? "Paused - direct for now" : "Not carrying traffic - direct for now"; }
                    if (pausePending)
                    {
                        m.Detail = "mode " + Names.PresetName(cfg.rules.preset) + " - TUN " + (ad ? "up" : "not ready") + " - upstream " + cfg.upstream.type + " " + cfg.upstream.host + ":" + cfg.upstream.port + " - health " + (health ? "ok" : "fail");
                    }
                    else if (m.Detail.Length == 0)
                    {
                        m.Detail = "mode " + Names.PresetName(cfg.rules.preset) + " - TUN " + (ad ? "up" : "not ready") + " - upstream " + cfg.upstream.type + " " + cfg.upstream.host + ":" + cfg.upstream.port + " - health " + (health ? "ok" : "fail");
                    }
                    m.ActiveUpstream = active;
                    m.AddDetail("Service", svcText);
                    // Lease identity: who holds the takeover, which lease, and whether the user-session
                    // proxy guard is still on the same page. Without this, two writers could diverge
                    // silently - now a mismatch is visible as a row.
                    if (s != null && !string.IsNullOrEmpty(s.leaseId))
                        m.AddDetail("Takeover lease", ShortId(s.leaseId) + " · " + (string.IsNullOrEmpty(s.leasePhase) ? "?" : s.leasePhase));
                    else if (s != null && s.recoveryBlocked)
                        m.AddDetail("Takeover lease", "RECOVERY_REQUIRED - record kept");
                    GuardState guard = ReadGuardState();
                    if (guard != null)
                    {
                        string gtext = (string.IsNullOrEmpty(guard.owner) ? "proxy-guard" : guard.owner)
                            + " · " + (string.IsNullOrEmpty(guard.phase) ? "?" : guard.phase)
                            + " · pid " + guard.pid;
                        if (guard.serviceLeaseMismatch) gtext += " - differs from the service lease (user settings kept)";
                        m.AddDetail("Proxy guardian", gtext);
                    }
                    m.AddDetail("Upstream", cfg.upstream.type + " " + cfg.upstream.host + ":" + cfg.upstream.port + (up ? " (up)" : " (down)"));
                    m.AddDetail("Active upstream", active);
                    m.AddDetail("Split mode", Names.PresetName(cfg.rules.preset));
                    m.AddDetail("TUN", ad ? "Up" : (s != null && s.hotspotCompat ? "released (hotspot compat)" : "absent"));
                    m.AddDetail("Hotspot compat", (s != null && s.hotspotCompat) ? "on" : "off");
                    m.AddDetail("Phone proxy", (s != null && !string.IsNullOrEmpty(s.hotspotProxy)) ? s.hotspotProxy : "off");
                    // Exit identity: the geo label is an estimate shown on the overview tile; repeat it here
                    // (with its source) so it can be read or copied, and show the adapter mihomo is pinned to.
                    string geoCode = ov != null ? ov.ExitCountry : "";
                    if (!string.IsNullOrEmpty(geoCode))
                        m.AddDetail("Exit country", geoCode + " " + ov.ExitCountryName + " (estimate - " + ov.ExitGeoSource + ")");
                    if (s != null && !string.IsNullOrEmpty(s.outboundInterface))
                        m.AddDetail("Egress adapter", s.outboundInterface);
                    m.AddDetail("Health", health ? "ok" : "fail");
                    m.AddDetail("System proxy", proxy < 0 ? "unknown (managed by the user session's proxy guardian)" : (proxy == 1 ? "on" : "off"));
                    m.AddDetail("Conflict", conflicts);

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
                                    tray.ShowBalloonTip(8000, "Direct right now - not carrying traffic",
                                        cfg.upstream.type + " " + cfg.upstream.host + ":" + cfg.upstream.port
                                        + " has been unreachable for 60 s; traffic is direct and the proxy is not carrying it.", ToolTipIcon.Warning);
                                    Toast("The upstream port has been unreachable for 60 s; traffic is direct and the proxy is not carrying it.", true);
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
            if (raw == "running") return "running";
            if (raw == "idle") return "idle (upstream not connected)";
            if (raw == "paused") return "paused";
            if (raw == "stopped") return "stopped";
            if (raw == "recovery-required") return "recovery incomplete";
            return string.IsNullOrEmpty(raw) ? "unknown" : raw;
        }

        private void RefreshLogs()
        {
            if (refreshingLogs) return;
            if (tabs.SelectedTab == null || tabs.SelectedTab.Text != "Log") return;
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
                        if (tabs.SelectedTab != null && tabs.SelectedTab.Text == "Log") txtLogs.Text = text;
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
            catch (Exception ex) { Toast("administrator rights are required: " + ex.Message, true); }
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
            string[] versionConflicts = VersionConflictGuard.FindOtherVersions(ReadCurrentVersion());
            if (versionConflicts.Length > 0)
            {
                Application.EnableVisualStyles();
                string message = "An older or unknown LocalEgress build is still running. To keep the two services and windows from fighting, quit LocalEgress from the old tray menu first, then run the new installer; if the old service is still running, finish the upgrade first.\r\n\r\n"
                    + string.Join("\r\n", versionConflicts);
                MessageBox.Show(message, "LocalEgress version conflict", MessageBoxButtons.OK, MessageBoxIcon.Warning);
                return;
            }
            Mutex mutex = null;
            try
            {
                SecurityIdentifier world = new SecurityIdentifier(WellKnownSidType.WorldSid, null);
                MutexSecurity sec = new MutexSecurity();
                sec.AddAccessRule(new MutexAccessRule(world, MutexRights.FullControl, AccessControlType.Allow));
                bool created;
                mutex = new Mutex(true, @"Global\LocalEgressGui", out created, sec);
                if (!created)
                {
                    MessageBox.Show("This LocalEgress build is already running. Use the existing window, or quit that instance first.", "LocalEgress is already running", MessageBoxButtons.OK, MessageBoxIcon.Information);
                    return;
                }
            }
            catch
            {
                bool created;
                mutex = new Mutex(true, "LocalEgressGui", out created);
                if (!created)
                {
                    MessageBox.Show("This LocalEgress build is already running. Use the existing window, or quit that instance first.", "LocalEgress is already running", MessageBoxButtons.OK, MessageBoxIcon.Information);
                    return;
                }
            }

            Application.EnableVisualStyles();
            Application.SetCompatibleTextRenderingDefault(false);
            Application.Run(new MainForm(hidden));
            GC.KeepAlive(mutex);
        }

        private static string ReadCurrentVersion()
        {
            try
            {
                string path = Path.Combine(AppPaths.Root, "VERSION");
                if (File.Exists(path)) return File.ReadAllText(path, Encoding.UTF8).Trim().Trim('\uFEFF');
            }
            catch { }
            return "unknown";
        }
    }
}
