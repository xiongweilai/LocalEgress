using System;
using System.Diagnostics;
using System.Drawing;
using System.IO;
using System.Text;
using System.Threading;
using System.Web.Script.Serialization;
using System.Windows.Forms;

namespace LocalEgress
{
    public static class Tray
    {
        private static NotifyIcon icon;
        private static System.Windows.Forms.Timer timer;
        private static Mutex mutex;

        [STAThread]
        public static void Main()
        {
            string currentVersion = "unknown";
            try
            {
                string versionPath = Path.Combine(AppPaths.Root, "VERSION");
                if (File.Exists(versionPath)) currentVersion = File.ReadAllText(versionPath, Encoding.UTF8).Trim().Trim('\uFEFF');
            }
            catch { }
            string[] conflicts = VersionConflictGuard.FindOtherVersions(currentVersion);
            if (conflicts.Length > 0)
            {
                Application.EnableVisualStyles();
                string message = "An older or unknown LocalEgress build is still running. Choose Quit from that build's tray menu first, then start this one.\r\n\r\n"
                    + string.Join("\r\n", conflicts);
                MessageBox.Show(message, "LocalEgress version conflict", MessageBoxButtons.OK, MessageBoxIcon.Warning);
                return;
            }
            bool created;
            mutex = new Mutex(true, "LocalEgressTray", out created);
            if (!created)
            {
                MessageBox.Show("The LocalEgress tray for this build is already running.", "LocalEgress is already running", MessageBoxButtons.OK, MessageBoxIcon.Information);
                return;
            }

            icon = new NotifyIcon();
            icon.Visible = true;
            icon.Text = "LocalEgress";
            ContextMenu menu = new ContextMenu();
            menu.MenuItems.Add("Open logs", new EventHandler(delegate { Open(AppPaths.LogsDir); }));
            menu.MenuItems.Add("Open config", new EventHandler(delegate { Open(AppPaths.ConfigFile); }));
            menu.MenuItems.Add("-");
            menu.MenuItems.Add("Quit", new EventHandler(delegate { icon.Visible = false; Application.Exit(); }));
            icon.ContextMenu = menu;

            timer = new System.Windows.Forms.Timer();
            timer.Interval = 3000;
            timer.Tick += new EventHandler(delegate { Update(); });
            timer.Start();
            Update();
            Application.Run();
        }

        private static void Open(string path)
        {
            try { Process.Start("explorer.exe", "\"" + path + "\""); } catch { }
        }

        private static void Update()
        {
            bool upstream = false, adapter = false, health = false, hotspotCompat = false;
            string service = "unknown";
            try
            {
                if (File.Exists(AppPaths.StatusFile))
                {
                    string json = File.ReadAllText(AppPaths.StatusFile, Encoding.UTF8);
                    StatusSnapshot s = new JavaScriptSerializer().Deserialize<StatusSnapshot>(json);
                    if (s != null)
                    {
                        upstream = s.upstream; adapter = s.adapter; health = s.health; service = s.service;
                        hotspotCompat = s.hotspotCompat;
                    }
                }
            }
            catch { }

            Color color;
            string text;
            if (hotspotCompat) { color = Color.FromArgb(52, 152, 219); text = "Hotspot compat mode (TUN released)"; }
            else if (upstream && adapter && health) { color = Color.FromArgb(46, 204, 113); text = "TUN healthy"; }
            else if (upstream) { color = Color.FromArgb(241, 196, 15); text = "Upstream up, TUN unhealthy"; }
            else { color = Color.FromArgb(149, 165, 166); text = "Not carrying traffic"; }

            icon.Icon = MakeIcon(color);
            string tip = "LocalEgress: " + text + " (" + service + ")";
            icon.Text = tip.Length > 63 ? tip.Substring(0, 63) : tip;
        }

        [System.Runtime.InteropServices.DllImport("user32.dll", SetLastError = true)]
        private static extern bool DestroyIcon(IntPtr handle);

        /// <summary>
        /// Icons are built once per colour and cached. The old code called bmp.GetHicon() every 3
        /// seconds (timer.Tick) and never released the HICON or the Bitmap, so the tray leaked two
        /// native handles per tick — roughly 8 hours of uptime was enough to approach the 10,000
        /// USER-handle limit and make CreateHandle() fail process-wide.
        /// </summary>
        private static readonly System.Collections.Generic.Dictionary<int, Icon> iconCache =
            new System.Collections.Generic.Dictionary<int, Icon>();

        private static Icon MakeIcon(Color color)
        {
            int key = color.ToArgb();
            Icon cached;
            if (iconCache.TryGetValue(key, out cached)) return cached;

            Bitmap bmp = new Bitmap(16, 16);
            IntPtr handle = IntPtr.Zero;
            try
            {
                using (Graphics g = Graphics.FromImage(bmp))
                {
                    g.Clear(Color.Transparent);
                    using (Brush b = new SolidBrush(color)) { g.FillEllipse(b, 1, 1, 14, 14); }
                    using (Pen p = new Pen(Color.FromArgb(60, 60, 60))) { g.DrawEllipse(p, 1, 1, 14, 14); }
                }
                handle = bmp.GetHicon();
                using (Icon temp = Icon.FromHandle(handle))
                {
                    // Clone() owns a private copy of the handle, so the temporary HICON can go at once.
                    cached = (Icon)temp.Clone();
                }
            }
            finally
            {
                if (handle != IntPtr.Zero) DestroyIcon(handle);
                bmp.Dispose();
            }
            iconCache[key] = cached;
            return cached;
        }
    }
}
