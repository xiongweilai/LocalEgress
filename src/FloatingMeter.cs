// FloatingMeter.cs — small always-on-top ↓/↑ speed window. Drag it anywhere; double-click or the right-click menu hides it.
// Reuses the SpeedMeter that OverviewPanel already runs (OverviewPanel.Meter), so it adds no extra sampling.
// C# 5 / .NET Framework 4.8.

using System;
using System.Drawing;
using System.Globalization;
using System.IO;
using System.Runtime.InteropServices;
using System.Windows.Forms;

namespace LocalEgress.Ui
{
    public sealed class FloatingMeter : Form
    {
        [DllImport("user32.dll")]
        private static extern bool ReleaseCapture();

        [DllImport("user32.dll")]
        private static extern IntPtr SendMessage(IntPtr hWnd, int msg, int wParam, int lParam);

        private const int WM_NCLBUTTONDOWN = 0xA1;
        private const int HTCAPTION = 2;
        private const int WS_EX_TOOLWINDOW = 0x80;        // keep it out of Alt-Tab
        private const int WS_EX_NOACTIVATE = 0x08000000;  // never steal focus

        private readonly SpeedMeter _meter;
        private readonly string _posFile;
        private readonly Label _down = new Label();
        private readonly Label _up = new Label();
        private readonly System.Windows.Forms.Timer _t = new System.Windows.Forms.Timer();
        private ContextMenuStrip _menu;   // one strip owned by the window, shared by the form and both labels

        /// <param name="meter">shared meter (OverviewPanel.Meter)</param>
        /// <param name="positionFile">where to remember the window position, e.g. data\floating.pos</param>
        public FloatingMeter(SpeedMeter meter, string positionFile)
        {
            _meter = meter;
            _posFile = positionFile;

            FormBorderStyle = FormBorderStyle.None;
            StartPosition = FormStartPosition.Manual;
            TopMost = true;
            ShowInTaskbar = false;
            BackColor = Color.FromArgb(30, 30, 30);
            Opacity = 0.9;
            ClientSize = new Size(170, 52);

            Font f = new Font(SystemFonts.MessageBoxFont.FontFamily, 10f, FontStyle.Bold);
            _down.AutoSize = false;
            _down.SetBounds(10, 5, 150, 20);
            _down.ForeColor = Color.FromArgb(90, 170, 255);
            _down.Font = f;
            _down.Text = "↓ 0 B/s";
            _up.AutoSize = false;
            _up.SetBounds(10, 27, 150, 20);
            _up.ForeColor = Color.FromArgb(90, 210, 120);
            _up.Font = f;
            _up.Text = "↑ 0 B/s";
            Controls.Add(_down);
            Controls.Add(_up);

            MouseEventHandler drag = delegate(object s, MouseEventArgs e)
            {
                if (e.Button != MouseButtons.Left) return;
                ReleaseCapture();
                SendMessage(Handle, WM_NCLBUTTONDOWN, HTCAPTION, 0);
            };
            MouseDown += drag;
            _down.MouseDown += drag;
            _up.MouseDown += drag;
            EventHandler hide = delegate(object s, EventArgs e) { Hide(); };
            DoubleClick += hide;
            _down.DoubleClick += hide;
            _up.DoubleClick += hide;

            ContextMenuStrip menu = new ContextMenuStrip();
            AddOpacity(menu, "Opacity 100%", 1.0);
            AddOpacity(menu, "Opacity 80%", 0.8);
            AddOpacity(menu, "Opacity 60%", 0.6);
            menu.Items.Add(new ToolStripSeparator());
            ToolStripMenuItem hideItem = new ToolStripMenuItem("Hide");
            hideItem.Click += hide;
            menu.Items.Add(hideItem);
            _menu = menu;
            ContextMenuStrip = menu;
            _down.ContextMenuStrip = menu;
            _up.ContextMenuStrip = menu;

            Location = LoadPosition();

            _t.Interval = 1000;
            _t.Tick += delegate(object s, EventArgs e) { UpdateText(); };
            _t.Start();
        }

        private void AddOpacity(ContextMenuStrip menu, string text, double value)
        {
            ToolStripMenuItem item = new ToolStripMenuItem(text);
            item.Click += delegate(object s, EventArgs e) { Opacity = value; };
            menu.Items.Add(item);
        }

        public void Toggle()
        {
            if (Visible) Hide();
            else Show();
        }

        protected override bool ShowWithoutActivation { get { return true; } }

        protected override CreateParams CreateParams
        {
            get
            {
                CreateParams cp = base.CreateParams;
                cp.ExStyle |= WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
                return cp;
            }
        }

        private void UpdateText()
        {
            if (!Visible || _meter == null) return;
            double[] d, u;
            string nic;
            _meter.Snapshot(out d, out u, out nic);
            double cd = d.Length > 0 ? d[d.Length - 1] : 0;
            double cu = u.Length > 0 ? u[u.Length - 1] : 0;
            _down.Text = "↓ " + Fmt.Rate(cd);
            _up.Text = "↑ " + Fmt.Rate(cu);
        }

        protected override void OnResizeEnd(EventArgs e)
        {
            base.OnResizeEnd(e);   // also raised when a drag-move ends
            SavePosition();
        }

        private Point LoadPosition()
        {
            try
            {
                if (File.Exists(_posFile))
                {
                    string[] p = File.ReadAllText(_posFile).Trim().Split(',');
                    int x, y;
                    if (p.Length >= 2 && int.TryParse(p[0], out x) && int.TryParse(p[1], out y))
                    {
                        Point probe = new Point(x + 10, y + 10);
                        foreach (Screen s in Screen.AllScreens)
                        {
                            if (s.WorkingArea.Contains(probe)) return new Point(x, y);
                        }
                    }
                }
            }
            catch (Exception) { }
            Rectangle wa = Screen.PrimaryScreen.WorkingArea;
            return new Point(wa.Right - Width - 20, wa.Bottom - Height - 20);
        }

        private void SavePosition()
        {
            try
            {
                string dir = Path.GetDirectoryName(_posFile);
                if (!string.IsNullOrEmpty(dir)) Directory.CreateDirectory(dir);
                File.WriteAllText(_posFile, Left.ToString(CultureInfo.InvariantCulture) + ","
                                            + Top.ToString(CultureInfo.InvariantCulture));
            }
            catch (Exception) { }
        }

        protected override void Dispose(bool disposing)
        {
            if (disposing)
            {
                _t.Dispose();
                // The strip is shared by the form and both labels but owned by nobody else: without
                // this it was never disposed, and a disposed control kept pointing at a live strip.
                if (_menu != null)
                {
                    _down.ContextMenuStrip = null;
                    _up.ContextMenuStrip = null;
                    ContextMenuStrip = null;
                    _menu.Dispose();
                    _menu = null;
                }
            }
            base.Dispose(disposing);
        }
    }
}
