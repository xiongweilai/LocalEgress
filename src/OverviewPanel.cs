// OverviewPanel.cs — redesigned Overview page: status banner, exit/direct/local IP tiles,
// live speed with 60 s sparkline, one primary action, collapsible details.
// C# 5 / .NET Framework 4.8 / WinForms, built entirely in code (no designer files).
//
// Threading rules (learned from the 1.0.1 freeze):
//   * SetStatus / Start / Stop are called on the UI thread.
//   * Nothing here starts a process or does network I/O on the UI thread.
//   * Speed sampling and IP queries run on pool threads and marshal results with BeginInvoke.

using System;
using System.Collections.Generic;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Windows.Forms;

namespace LocalEgress.Ui
{
    public enum StatusLevel { Protected, Degraded, Off, Conflict }

    /// <summary>What the GUI knows about the service. Fill it from status.json; the panel does not care which fields exist.</summary>
    public sealed class StatusModel
    {
        public StatusLevel Level = StatusLevel.Off;
        public string Headline = "";        // e.g. "Carrying traffic - all machine traffic via LocalEgress"
        public string Detail = "";          // e.g. "TUN healthy - upstream socks5 127.0.0.1:11808 - health ok"
        public string ActiveUpstream = "";  // used only to decide when to re-check the IP
        public string Preset = "cn-direct";
        public bool Paused;                 // true -> the primary button reads "Resume takeover"
        // "192.168.137.1:8899" while hotspot compat mode has the phone proxy open; empty otherwise.
        // Shown verbatim in the banner so nobody has to remember the address.
        public string HotspotProxy = "";
        // Recovery is blocked: the service kept its journal and refuses to touch routes/processes it
        // cannot prove it owns. The banner says why and offers a single explicit retry.
        public bool RecoveryBlocked;
        public string RecoveryBlockedReason = "";
        public List<KeyValuePair<string, string>> Details = new List<KeyValuePair<string, string>>();

        public void AddDetail(string key, string value)
        {
            Details.Add(new KeyValuePair<string, string>(key, value));
        }
    }

    // ------------------------------------------------------------------
    // Sparkline: two lines (download / upload), no external dependencies
    // ------------------------------------------------------------------
    public sealed class Sparkline : Control
    {
        private double[] _down = new double[0];
        private double[] _up = new double[0];
        public Color DownColor = Color.FromArgb(0, 120, 212);
        public Color UpColor = Color.FromArgb(16, 137, 62);

        public Sparkline()
        {
            SetStyle(ControlStyles.AllPaintingInWmPaint | ControlStyles.UserPaint
                     | ControlStyles.OptimizedDoubleBuffer | ControlStyles.ResizeRedraw, true);
            BackColor = Color.White;
        }

        public void SetData(double[] down, double[] up)
        {
            _down = down ?? new double[0];
            _up = up ?? new double[0];
            Invalidate();
        }

        protected override void OnPaint(PaintEventArgs e)
        {
            Graphics g = e.Graphics;
            g.Clear(BackColor);
            g.SmoothingMode = SmoothingMode.AntiAlias;

            Rectangle r = new Rectangle(0, 0, Width - 1, Height - 1);
            using (Pen border = new Pen(Color.FromArgb(225, 225, 225)))
            {
                g.DrawRectangle(border, r);
            }

            double max = 1024.0;   // never scale below 1 KB/s so idle noise stays flat
            for (int i = 0; i < _down.Length; i++) if (_down[i] > max) max = _down[i];
            for (int i = 0; i < _up.Length; i++) if (_up[i] > max) max = _up[i];

            int pad = 6;
            float w = Width - 2 * pad;
            float h = Height - 2 * pad - 12;
            float top = pad + 12;

            using (Pen grid = new Pen(Color.FromArgb(238, 238, 238)))
            {
                g.DrawLine(grid, pad, top + h / 2f, pad + w, top + h / 2f);
            }

            DrawSeries(g, _down, max, pad, top, w, h, DownColor, true);
            DrawSeries(g, _up, max, pad, top, w, h, UpColor, false);

            using (Brush b = new SolidBrush(Color.FromArgb(120, 120, 120)))
            {
                g.DrawString("peak " + Fmt.Rate(max), Font, b, pad, 1);
            }
        }

        private static void DrawSeries(Graphics g, double[] data, double max, float x0, float y0,
                                       float w, float h, Color color, bool fill)
        {
            if (data.Length < 2) return;
            float step = w / (SpeedMeter.Capacity - 1);
            float xStart = x0 + w - step * (data.Length - 1);   // right-aligned: newest sample at the right edge
            PointF[] pts = new PointF[data.Length];
            for (int i = 0; i < data.Length; i++)
            {
                float x = xStart + step * i;
                float y = y0 + h - (float)(data[i] / max) * h;
                pts[i] = new PointF(x, y);
            }
            if (fill)
            {
                PointF[] poly = new PointF[pts.Length + 2];
                Array.Copy(pts, poly, pts.Length);
                poly[pts.Length] = new PointF(pts[pts.Length - 1].X, y0 + h);
                poly[pts.Length + 1] = new PointF(pts[0].X, y0 + h);
                using (Brush b = new SolidBrush(Color.FromArgb(36, color)))
                {
                    g.FillPolygon(b, poly);
                }
            }
            using (Pen p = new Pen(color, 1.6f))
            {
                g.DrawLines(p, pts);
            }
        }
    }

    // ------------------------------------------------------------------
    // Tile: caption / big value / small sub line
    // ------------------------------------------------------------------
    internal sealed class Tile : Panel
    {
        private readonly Label _cap;
        private readonly Label _val;
        private readonly Label _sub;
        private string _badge = "";          // painted in the top-right corner; empty = nothing drawn

        public Tile(string caption, Font capFont, Font valFont, Font subFont)
        {
            BackColor = Color.White;
            Padding = new Padding(12, 10, 12, 10);
            Margin = new Padding(0, 0, 8, 0);
            Dock = DockStyle.Fill;
            SetStyle(ControlStyles.OptimizedDoubleBuffer | ControlStyles.AllPaintingInWmPaint, true);

            _sub = MakeLabel(subFont, Color.FromArgb(110, 110, 110));
            _val = MakeLabel(valFont, Color.FromArgb(32, 32, 32));
            _cap = MakeLabel(capFont, Color.FromArgb(110, 110, 110));
            _cap.Text = caption;
            _val.Text = "-";
            _sub.Text = " ";
            _sub.Height = subFont.Height + 4;
            _val.Height = valFont.Height + 8;
            _cap.Height = capFont.Height + 4;

            // docked-top controls stack in reverse add order
            Controls.Add(_sub);
            Controls.Add(_val);
            Controls.Add(_cap);

            Height = _cap.Height + _val.Height + _sub.Height + Padding.Vertical;
            MinimumSize = new Size(0, Height);

            // The badge lives in the caption row's right end. It is drawn by the caption label itself
            // (parent paints first, then children), so there is no extra handle and no z-order race.
            _cap.Paint += delegate(object sender, PaintEventArgs e) { DrawBadge(e.Graphics); };
        }

        private static Label MakeLabel(Font f, Color c)
        {
            Label l = new Label();
            l.Dock = DockStyle.Top;
            l.AutoSize = false;
            l.AutoEllipsis = true;
            l.Font = f;
            l.ForeColor = c;
            l.TextAlign = ContentAlignment.MiddleLeft;
            return l;
        }

        public void Set(string value, string sub, bool error)
        {
            _val.Text = value;
            _val.ForeColor = error ? Color.FromArgb(196, 43, 28) : Color.FromArgb(32, 32, 32);
            _sub.Text = string.IsNullOrEmpty(sub) ? " " : sub;
        }

        /// <summary>
        /// Corner badge, e.g. the country code of an exit IP. Painted in OnPaint instead of being a child
        /// label: no extra window handle, no z-order race with the docked labels, and nothing reflows when
        /// it appears (the overview repaints every second).
        /// </summary>
        public void SetBadge(string text)
        {
            string want = (text ?? "").Trim();
            if (string.Equals(_badge, want, StringComparison.Ordinal)) return;
            _badge = want;
            // Reserve room at the right end of the caption so long captions ellipsize instead of
            // running underneath the badge.
            _cap.Padding = new Padding(0, 0, _badge.Length > 0 ? 52 : 0, 0);
            _cap.Invalidate();
        }

        private void DrawBadge(Graphics g)
        {
            if (_badge.Length == 0 || _cap == null) return;

            Size textSize = TextRenderer.MeasureText(g, _badge, _cap.Font, Size.Empty, TextFormatFlags.NoPadding);
            int w = textSize.Width + 10;
            int h = _cap.Height - 6;
            if (h < 14) h = 14;
            int x = _cap.Width - w;
            if (x < 8) return;                     // too narrow: skip rather than cover the caption
            Rectangle box = new Rectangle(x, (_cap.Height - h) / 2, w, h);

            using (SolidBrush fill = new SolidBrush(Color.FromArgb(235, 244, 252)))
            using (Pen edge = new Pen(Color.FromArgb(0, 90, 158)))
            {
                g.FillRectangle(fill, box);
                g.DrawRectangle(edge, box);
            }
            TextRenderer.DrawText(g, _badge, _cap.Font, box, Color.FromArgb(0, 90, 158),
                TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter | TextFormatFlags.NoPadding);
        }

        protected override void OnPaint(PaintEventArgs e)
        {
            base.OnPaint(e);
            using (Pen p = new Pen(Color.FromArgb(225, 225, 225)))
            {
                e.Graphics.DrawRectangle(p, 0, 0, Width - 1, Height - 1);
            }
        }
    }

    // ------------------------------------------------------------------
    // OverviewPanel
    // ------------------------------------------------------------------
    public sealed class OverviewPanel : UserControl
    {
        // ---- configuration (set before Start()) ----
        public string AdapterName = "Meta";
        public bool AutoIpCheck = true;     // false => only the "Refresh IP" button queries (privacy-friendly)
        public int IpTimeoutMs = 6000;
        public int IpRetrySeconds = 60;     // retry interval after a failure (0 = no automatic retry)
        // Replaceable. Plain-text services only; the response just has to contain an IP address.
        public string[] ProxyEndpoints = new string[] { "https://api.ipify.org", "https://ifconfig.me/ip", "https://icanhazip.com" };
        public string[] DirectEndpoints = new string[] { "https://ip.3322.net", "https://myip.ipip.net" };

        public event EventHandler PauseResumeClicked;
        public event EventHandler RetryRecoveryClicked;
        public event Action<string> PresetChangeRequested;

        // ---- state ----
        private SpeedMeter _meter;
        private System.Windows.Forms.Timer _ui;
        private System.Windows.Forms.Timer _ipRetry;   // retries a failed probe once the state key stops changing
        private string _ipKey = "";
        private int _ipGen;
        private string _headlineText = "";
        private string _detailsKey = "";
        private string _lastExitIp = "";
        private string _proxyValue = "";               // IP currently painted in the proxy tile
        private string _proxySubBase = "";             // "<source> · <ms> ms", without the geo suffix
        private string _geoIp = "";                    // IP the current label belongs to (one lookup per IP)
        private string _geoCode = "";                  // "SG" / "US" … empty = unknown, tile shows no badge
        private string _geoSource = "";                // host that answered the geo query
        private bool _ipFailed;                        // last probe attempt failed: keep retrying in the background
        private string _currentPreset = "";            // to tick the right entry when the mode menu is reused
        private string _hotspotProxyText = "";         // last phone-proxy address painted in the banner
        private ContextMenuStrip _modeMenu;            // created once; never disposed inside its own Closed event

        // ---- controls ----
        private Panel _banner, _bar;
        private Label _headline, _detail;
        private Label _hotspot;                      // big phone-proxy line, visible only in hotspot mode
        private Button _btnHotspotCopy;
        private Tile _tProxy, _tDirect, _tLocal;
        private Label _down, _up, _src;
        private Sparkline _spark;
        private Button _btnPause, _btnRefresh, _btnDetails, _btnMode, _btnRetry;
        private TableLayoutPanel _details;
        private Font _fHead, _fBig, _fCap, _fSub, _fSpeed;

        public OverviewPanel()
        {
            Font baseFont = SystemFonts.MessageBoxFont;
            Font = baseFont;
            BackColor = SystemColors.Control;
            Padding = new Padding(16);

            _fHead = new Font(baseFont.FontFamily, 14f, FontStyle.Bold);
            _fBig = new Font(baseFont.FontFamily, 14f, FontStyle.Bold);
            _fCap = new Font(baseFont.FontFamily, 9f, FontStyle.Regular);
            _fSub = new Font(baseFont.FontFamily, 8.5f, FontStyle.Regular);
            _fSpeed = new Font(baseFont.FontFamily, 18f, FontStyle.Bold);

            TableLayoutPanel root = new TableLayoutPanel();
            root.Dock = DockStyle.Fill;
            root.ColumnCount = 1;
            root.ColumnStyles.Add(new ColumnStyle(SizeType.Percent, 100f));
            root.AutoScroll = true;

            // ---- banner ----
            _banner = new Panel();
            _banner.Dock = DockStyle.Fill;
            _banner.MinimumSize = new Size(0, 76);
            _banner.Height = 76;
            _banner.Margin = new Padding(0, 0, 0, 12);
            _bar = new Panel();
            _bar.Dock = DockStyle.Left;
            _bar.Width = 6;
            _headline = new Label();
            _headline.Font = _fHead;
            _headline.AutoSize = false;
            _headline.AutoEllipsis = true;
            _headline.SetBounds(20, 10, 700, 28);
            _headline.Anchor = AnchorStyles.Top | AnchorStyles.Left | AnchorStyles.Right;
            _detail = new Label();
            _detail.Font = _fSub;
            _detail.ForeColor = Color.FromArgb(80, 80, 80);
            _detail.AutoSize = false;
            _detail.AutoEllipsis = true;
            _detail.SetBounds(20, 42, 700, 22);
            _detail.Anchor = AnchorStyles.Top | AnchorStyles.Left | AnchorStyles.Right;
            _banner.Controls.Add(_headline);
            _banner.Controls.Add(_detail);

            // Hotspot mode: the one line the user is supposed to act on, plus a one-click copy of the
            // address, so the phone setup never depends on remembering anything.
            _hotspot = new Label();
            _hotspot.Font = new Font(baseFont.FontFamily, 12.5f, FontStyle.Bold);
            _hotspot.ForeColor = Color.FromArgb(0, 90, 158);
            _hotspot.AutoSize = false;
            _hotspot.AutoEllipsis = true;
            _hotspot.SetBounds(20, 74, 620, 28);
            _hotspot.Anchor = AnchorStyles.Top | AnchorStyles.Left | AnchorStyles.Right;
            _hotspot.Visible = false;
            _banner.Controls.Add(_hotspot);

            _btnHotspotCopy = new Button();
            _btnHotspotCopy.Text = "Copy address";
            _btnHotspotCopy.Font = _fSub;
            _btnHotspotCopy.SetBounds(660, 72, 96, 28);
            _btnHotspotCopy.Anchor = AnchorStyles.Top | AnchorStyles.Right;
            _btnHotspotCopy.Visible = false;
            _btnHotspotCopy.Click += delegate
            {
                string proxy = _hotspotProxyText;
                if (string.IsNullOrEmpty(proxy)) return;
                try
                {
                    Clipboard.SetText(proxy);
                    _btnHotspotCopy.Text = "Copied";
                }
                catch { _btnHotspotCopy.Text = "Copy failed"; }
                System.Windows.Forms.Timer t = new System.Windows.Forms.Timer();
                t.Interval = 1500;
                t.Tick += delegate
                {
                    t.Stop(); t.Dispose();
                    _btnHotspotCopy.Text = "Copy address";
                };
                t.Start();
            };
            _banner.Controls.Add(_btnHotspotCopy);
            _banner.Controls.Add(_bar);
            root.Controls.Add(_banner, 0, 0);

            // ---- tiles ----
            TableLayoutPanel tiles = new TableLayoutPanel();
            tiles.Dock = DockStyle.Fill;
            tiles.AutoSize = true;
            tiles.ColumnCount = 3;
            tiles.RowCount = 1;
            tiles.ColumnStyles.Add(new ColumnStyle(SizeType.Percent, 34f));
            tiles.ColumnStyles.Add(new ColumnStyle(SizeType.Percent, 33f));
            tiles.ColumnStyles.Add(new ColumnStyle(SizeType.Percent, 33f));
            tiles.Margin = new Padding(0, 0, 0, 12);
            _tProxy = new Tile("Exit IP (via proxy)", _fCap, _fBig, _fSub);
            _tDirect = new Tile("Direct IP (CN sites)", _fCap, _fBig, _fSub);
            _tLocal = new Tile("This machine", _fCap, _fBig, _fSub);
            tiles.Controls.Add(_tProxy, 0, 0);
            tiles.Controls.Add(_tDirect, 1, 0);
            tiles.Controls.Add(_tLocal, 2, 0);
            root.Controls.Add(tiles, 0, 1);

            // ---- speed ----
            TableLayoutPanel speed = new TableLayoutPanel();
            speed.Dock = DockStyle.Fill;
            speed.AutoSize = true;
            speed.ColumnCount = 3;
            speed.RowCount = 2;
            speed.ColumnStyles.Add(new ColumnStyle(SizeType.AutoSize));
            speed.ColumnStyles.Add(new ColumnStyle(SizeType.AutoSize));
            speed.ColumnStyles.Add(new ColumnStyle(SizeType.Percent, 100f));
            speed.Margin = new Padding(0, 0, 0, 12);
            _down = new Label();
            _down.Font = _fSpeed;
            _down.ForeColor = Color.FromArgb(0, 120, 212);
            _down.AutoSize = true;
            _down.Margin = new Padding(0, 0, 24, 0);
            _down.Text = "↓ 0 B/s";
            _up = new Label();
            _up.Font = _fSpeed;
            _up.ForeColor = Color.FromArgb(16, 137, 62);
            _up.AutoSize = true;
            _up.Text = "↑ 0 B/s";
            _src = new Label();
            _src.Font = _fSub;
            _src.ForeColor = Color.FromArgb(110, 110, 110);
            _src.AutoSize = true;
            _src.Anchor = AnchorStyles.Right | AnchorStyles.Bottom;
            _src.Text = "";
            _spark = new Sparkline();
            _spark.Font = _fSub;
            _spark.Height = 96;
            _spark.Dock = DockStyle.Fill;
            _spark.Margin = new Padding(0, 6, 0, 0);
            speed.Controls.Add(_down, 0, 0);
            speed.Controls.Add(_up, 1, 0);
            speed.Controls.Add(_src, 2, 0);
            speed.Controls.Add(_spark, 0, 1);
            speed.SetColumnSpan(_spark, 3);
            root.Controls.Add(speed, 0, 2);

            // ---- actions ----
            FlowLayoutPanel actions = new FlowLayoutPanel();
            actions.Dock = DockStyle.Fill;
            actions.AutoSize = true;
            actions.WrapContents = false;
            actions.Margin = new Padding(0, 0, 0, 8);
            _btnPause = MakeButton("Pause takeover", 120);
            _btnRefresh = MakeButton("Refresh IP", 96);
            _btnDetails = MakeButton("Show details", 96);
            _btnMode = MakeButton("Mode: CN direct", 150);
            _btnRetry = MakeButton("Retry recovery", 96);
            _btnRetry.Visible = false;
            _btnRetry.Click += delegate(object s, EventArgs e)
            {
                EventHandler h = RetryRecoveryClicked;
                if (h != null) h(this, EventArgs.Empty);
            };
            _btnMode.Click += delegate(object s, EventArgs e) { ShowModeMenu(); };
            _btnPause.Click += delegate(object s, EventArgs e)
            {
                EventHandler h = PauseResumeClicked;
                if (h != null) h(this, EventArgs.Empty);
            };
            _btnRefresh.Click += delegate(object s, EventArgs e) { QueryIps(); };
            _btnDetails.Click += delegate(object s, EventArgs e)
            {
                _details.Visible = !_details.Visible;
                _btnDetails.Text = _details.Visible ? "Hide details" : "Show details";
            };
            actions.Controls.Add(_btnMode);
            actions.Controls.Add(_btnPause);
            actions.Controls.Add(_btnRetry);
            actions.Controls.Add(_btnRefresh);
            actions.Controls.Add(_btnDetails);
            root.Controls.Add(actions, 0, 3);

            // ---- details (collapsed by default) ----
            _details = new TableLayoutPanel();
            _details.Dock = DockStyle.Fill;
            _details.AutoSize = true;
            _details.ColumnCount = 2;
            _details.ColumnStyles.Add(new ColumnStyle(SizeType.Absolute, 110f));
            _details.ColumnStyles.Add(new ColumnStyle(SizeType.Percent, 100f));
            _details.Visible = false;
            root.Controls.Add(_details, 0, 4);

            for (int i = 0; i < 5; i++) root.RowStyles.Add(new RowStyle(SizeType.AutoSize));

            Controls.Add(root);

            _ui = new System.Windows.Forms.Timer();
            _ui.Interval = 1000;
            _ui.Tick += OnUiTick;

            // A failed probe must not stay pinned on screen forever: retry on its own clock.
            _ipRetry = new System.Windows.Forms.Timer();
            _ipRetry.Interval = Math.Max(10, IpRetrySeconds) * 1000;
            _ipRetry.Tick += OnIpRetryTick;

            ApplyLevel(StatusLevel.Off);
            _headline.Text = "Reading state...";
        }

        private static Button MakeButton(string text, int width)
        {
            Button b = new Button();
            b.Text = text;
            b.Width = width;
            b.Height = 32;
            b.Margin = new Padding(0, 0, 8, 0);
            b.FlatStyle = FlatStyle.System;
            return b;
        }

        /// <summary>
        /// Builds the mode menu once and reuses it. Disposing a ContextMenuStrip from inside its own
        /// Closed event is what made ToolStripDropDown.CreateHandle() / ModalMenuFilter.CloseActiveDropDown
        /// throw ObjectDisposedException (the strip is torn down while the dropdown filter still owns it),
        /// so the strip now lives as long as the panel and is disposed exactly once in Dispose().
        /// </summary>
        private void ShowModeMenu()
        {
            if (_modeMenu == null)
            {
                ContextMenuStrip menu = new ContextMenuStrip();
                menu.ShowImageMargin = false;
                string[,] choices = new string[,] { { "cn-direct", "CN direct" }, { "global", "Global proxy" }, { "direct", "Full direct" }, { "browser-only", "Browsers only" } };
                for (int i = 0; i < choices.GetLength(0); i++)
                {
                    string value = choices[i, 0];
                    ToolStripMenuItem item = new ToolStripMenuItem(choices[i, 1]);
                    item.Tag = value;
                    item.Click += delegate
                    {
                        Action<string> h = PresetChangeRequested;
                        if (h != null) h(value);
                    };
                    menu.Items.Add(item);
                }
                _modeMenu = menu;
            }
            foreach (ToolStripItem entry in _modeMenu.Items)
            {
                ToolStripMenuItem mi = entry as ToolStripMenuItem;
                if (mi != null) mi.Checked = string.Equals(mi.Tag as string, _currentPreset, StringComparison.OrdinalIgnoreCase);
            }
            _modeMenu.Show(_btnMode, 0, _btnMode.Height);
        }

        /// <summary>Background retry for the two IP cards after a failed probe.</summary>
        private void OnIpRetryTick(object sender, EventArgs e)
        {
            if (!_ipFailed || !AutoIpCheck || !Visible || !IsHandleCreated) return;
            QueryIps();
        }

        // ---------------------------------------------------------------- public API

        public void Start()
        {
            if (_meter == null)
            {
                _meter = new SpeedMeter(AdapterName);
                _meter.Start();
            }
            _ui.Start();
            if (IpRetrySeconds > 0) _ipRetry.Start();
        }

        public void Stop()
        {
            _ui.Stop();
            if (_ipRetry != null) _ipRetry.Stop();
            if (_meter != null)
            {
                _meter.Dispose();
                _meter = null;
            }
        }

        /// <summary>The running speed meter (null before Start). Shared with FloatingMeter.</summary>
        public SpeedMeter Meter { get { return _meter; } }

        /// <summary>Last successfully detected exit IP (empty when unknown). Handy for the tray menu "Copy IP".</summary>
        public string ExitIp { get { return _lastExitIp; } }

        /// <summary>Short text for NotifyIcon.Text (kept under 63 characters).</summary>
        public string TrayText()
        {
            string s = "LocalEgress " + _headlineText;
            if (_meter != null)
            {
                double[] d, u;
                string nic;
                _meter.Snapshot(out d, out u, out nic);
                if (d.Length > 0)
                    s += " ↓" + Fmt.Rate(d[d.Length - 1]) + " ↑" + Fmt.Rate(u[u.Length - 1]);
            }
            return s.Length > 63 ? s.Substring(0, 63) : s;
        }

        /// <summary>Call on the UI thread whenever status.json has been re-read.</summary>
        public void SetStatus(StatusModel m)
        {
            if (m == null) return;
            _currentPreset = m.Preset ?? "";
            ApplyLevel(m.Level);
            _headlineText = m.Headline ?? "";
            _headline.Text = _headlineText;
            _detail.Text = m.Detail ?? "";
            ApplyHotspot(m.HotspotProxy);
            _btnMode.Text = "Mode: " + Names.PresetName(m.Preset);
            _btnPause.Text = m.Paused ? "Resume takeover" : "Pause takeover";
            // Only offered when the service itself says recovery is blocked: the button just asks the
            // service to retry, it never deletes routes or listeners on its own.
            if (_btnRetry.Visible != m.RecoveryBlocked) _btnRetry.Visible = m.RecoveryBlocked;
            RebuildDetails(m);

            string key = m.Level.ToString() + "|" + (m.ActiveUpstream ?? "") + "|" + (m.Paused ? "p" : "r");
            if (key != _ipKey)
            {
                _ipKey = key;
                _ipFailed = false;      // a state change earns a fresh probe (and clears the retry latch)
                if (AutoIpCheck) QueryIps();
                else RefreshLocalOnly();
            }
        }

        // ---------------------------------------------------------------- internals

        /// <summary>Shows/hides the hotspot banner line. Grows the banner only while it is needed.</summary>
        private void ApplyHotspot(string proxy)
        {
            string p = proxy ?? "";
            bool on = p.Length > 0;
            if (p != _hotspotProxyText)
            {
                _hotspotProxyText = p;
                _hotspot.Text = on ? ("Phone wants the proxy: set the Wi-Fi proxy to " + p + " (leave it blank to stay direct)") : "";
            }
            _hotspot.Visible = on;
            _btnHotspotCopy.Visible = on;
            int h = on ? 112 : 76;
            if (_banner.MinimumSize.Height != h)
            {
                _banner.MinimumSize = new Size(0, h);
                _banner.Height = h;
            }
        }

        private void ApplyLevel(StatusLevel level)
        {
            Color c;
            switch (level)
            {
                case StatusLevel.Protected: c = Color.FromArgb(16, 137, 62); break;
                case StatusLevel.Degraded: c = Color.FromArgb(202, 118, 0); break;
                case StatusLevel.Conflict: c = Color.FromArgb(196, 43, 28); break;
                default: c = Color.FromArgb(122, 122, 122); break;
            }
            _bar.BackColor = c;
            _banner.BackColor = Color.FromArgb(
                (255 * 88 + c.R * 12) / 100, (255 * 88 + c.G * 12) / 100, (255 * 88 + c.B * 12) / 100);
        }

        private void RebuildDetails(StatusModel m)
        {
            System.Text.StringBuilder sb = new System.Text.StringBuilder();
            foreach (KeyValuePair<string, string> kv in m.Details) sb.Append(kv.Key).Append('=').Append(kv.Value).Append(';');
            string key = sb.ToString();
            if (key == _detailsKey) return;   // unchanged: avoid flicker
            _detailsKey = key;

            _details.SuspendLayout();
            // Dispose the old labels instead of just dropping the references: Controls.Clear() leaves the
            // native windows alive until GC finalises them, leaking ~14 USER handles per repaint and
            // starving the process of handles (CreateHandle / dropdown failures) after a few hours.
            Control[] stale = new Control[_details.Controls.Count];
            _details.Controls.CopyTo(stale, 0);
            foreach (Control old in stale) old.Dispose();
            _details.Controls.Clear();
            _details.RowStyles.Clear();
            _details.RowCount = m.Details.Count;
            for (int i = 0; i < m.Details.Count; i++)
            {
                Label k = new Label();
                k.Text = m.Details[i].Key;
                k.ForeColor = Color.FromArgb(110, 110, 110);
                k.AutoSize = true;
                k.Margin = new Padding(0, 3, 8, 3);
                Label v = new Label();
                v.Text = m.Details[i].Value;
                v.AutoSize = true;
                v.Margin = new Padding(0, 3, 0, 3);
                _details.RowStyles.Add(new RowStyle(SizeType.AutoSize));
                _details.Controls.Add(k, 0, i);
                _details.Controls.Add(v, 1, i);
            }
            _details.ResumeLayout();
        }

        private void OnUiTick(object sender, EventArgs e)
        {
            if (!Visible || _meter == null) return;   // hidden in tray: skip drawing work
            double[] d, u;
            string nic;
            _meter.Snapshot(out d, out u, out nic);
            double cd = d.Length > 0 ? d[d.Length - 1] : 0;
            double cu = u.Length > 0 ? u[u.Length - 1] : 0;
            _down.Text = "↓ " + Fmt.Rate(cd);
            _up.Text = "↑ " + Fmt.Rate(cu);
            _src.Text = nic == null ? "no usable adapter" : "source: " + nic;
            _spark.SetData(d, u);
        }

        private void RefreshLocalOnly()
        {
            string tun = AdapterName;
            System.Threading.ThreadPool.QueueUserWorkItem(delegate(object o)
            {
                LocalInfo li = LocalInfo.Get(tun);
                Post(delegate { ShowLocal(li); });
            });
        }

        /// <summary>Re-checks exit IP, direct IP and local info in the background. Safe to call repeatedly.</summary>
        public void QueryIps()
        {
            int gen = ++_ipGen;   // results from older generations are dropped
            _ipFailed = false;    // cleared now; re-latched below if either probe still fails
            _tProxy.Set("querying...", " ", false);
            _tProxy.SetBadge("");
            _tDirect.Set("querying...", " ", false);
            string tun = AdapterName;
            int timeout = IpTimeoutMs;

            System.Threading.ThreadPool.QueueUserWorkItem(delegate(object o)
            {
                LocalInfo li = LocalInfo.Get(tun);
                Post(delegate { if (gen == _ipGen) ShowLocal(li); });
            });

            IpProbe.QueryAsync(ProxyEndpoints, timeout, delegate(IpResult r)
            {
                Post(delegate
                {
                    if (gen != _ipGen) return;
                    if (r.Ok)
                    {
                        _lastExitIp = r.Ip;
                        _proxyValue = r.Ip;
                        _proxySubBase = HostOf(r.Source) + " · " + r.Ms + " ms";
                        PaintProxy();
                        QueryGeo(r.Ip, timeout, gen);
                    }
                    else
                    {
                        _ipFailed = true;   // keep the 60s retry alive instead of pinning the failure forever
                        _proxyValue = "";
                        _geoCode = "";
                        _tProxy.SetBadge("");
                        _tProxy.Set("lookup failed", r.Error, true);
                    }
                });
            });

            IpProbe.QueryAsync(DirectEndpoints, timeout, delegate(IpResult r)
            {
                Post(delegate
                {
                    if (gen != _ipGen) return;
                    if (r.Ok) _tDirect.Set(r.Ip, HostOf(r.Source) + " · " + r.Ms + " ms", false);
                    else
                    {
                        _ipFailed = true;
                        _tDirect.Set("lookup failed", r.Error, true);
                    }
                });
            });
        }

        /// <summary>Country/region of the exit IP, as a code ("SG"). Empty when unknown.</summary>
        public string ExitCountry { get { return _geoCode; } }

        /// <summary>Chinese short name for <see cref="ExitCountry"/>, or the code itself.</summary>
        public string ExitCountryName { get { return string.IsNullOrEmpty(_geoCode) ? "" : GeoLookup.CountryName(_geoCode); } }

        /// <summary>Host that answered the geo query; empty when there is no label.</summary>
        public string ExitGeoSource { get { return _geoSource; } }

        private void PaintProxy()
        {
            if (string.IsNullOrEmpty(_proxyValue)) return;
            string sub = _proxySubBase;
            if (!string.IsNullOrEmpty(_geoCode))
            {
                // Must read as an estimate. The source host lives in the details row instead of the tile:
                // the tile line is narrow and "… (api.country.is)" was being ellipsized mid-word.
                sub += " - country estimate " + GeoLookup.CountryName(_geoCode);
            }
            _tProxy.Set(_proxyValue, sub, false);
            _tProxy.SetBadge(_geoCode);
        }

        /// <summary>
        /// One geo lookup per exit IP, off the UI thread, silent on failure (the IP stays, the badge just
        /// does not appear) and never retried for the same IP in this session.
        /// </summary>
        private void QueryGeo(string ip, int timeoutMs, int gen)
        {
            if (string.IsNullOrEmpty(ip)) return;
            if (string.Equals(ip, _geoIp, StringComparison.OrdinalIgnoreCase)) return;
            _geoIp = ip;
            _geoCode = "";
            _geoSource = "";
            _tProxy.SetBadge("");
            GeoLookup.QueryAsync(ip, Math.Min(timeoutMs, 3000), delegate(GeoResult g)
            {
                Post(delegate
                {
                    if (gen != _ipGen) return;
                    if (!string.Equals(ip, _lastExitIp, StringComparison.OrdinalIgnoreCase)) return;
                    if (g == null || !g.Ok) return;   // estimate unavailable: keep the tile exactly as it was
                    _geoCode = g.Code;
                    _geoSource = g.Source;
                    PaintProxy();
                });
            });
        }

        private void ShowLocal(LocalInfo li)
        {
            string sub = "gateway " + li.Gateway + " - DNS " + li.Dns + " - IPv6 " + li.Ipv6
                         + (li.TunIpv4 != "-" ? " · TUN " + li.TunIpv4 : "");
            _tLocal.Set(li.Ipv4, sub, false);
        }

        private static string HostOf(string url)
        {
            try { return new Uri(url).Host; }
            catch (Exception) { return url; }
        }

        private void Post(Action a)
        {
            if (IsDisposed || !IsHandleCreated) return;
            try { BeginInvoke(a); }
            catch (InvalidOperationException) { }   // handle destroyed while closing
        }

        protected override void Dispose(bool disposing)
        {
            if (disposing)
            {
                Stop();
                if (_ui != null) _ui.Dispose();
                if (_ipRetry != null) _ipRetry.Dispose();
                if (_modeMenu != null) { _modeMenu.Dispose(); _modeMenu = null; }
                if (_fHead != null) _fHead.Dispose();
                if (_fBig != null) _fBig.Dispose();
                if (_fCap != null) _fCap.Dispose();
                if (_fSub != null) _fSub.Dispose();
                if (_fSpeed != null) _fSpeed.Dispose();
            }
            base.Dispose(disposing);
        }
    }
}
