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
            bool created;
            mutex = new Mutex(true, "LocalEgressTray", out created);
            if (!created) return;

            icon = new NotifyIcon();
            icon.Visible = true;
            icon.Text = "LocalEgress";
            ContextMenu menu = new ContextMenu();
            menu.MenuItems.Add("打开日志", new EventHandler(delegate { Open(AppPaths.LogsDir); }));
            menu.MenuItems.Add("打开配置", new EventHandler(delegate { Open(AppPaths.ConfigFile); }));
            menu.MenuItems.Add("-");
            menu.MenuItems.Add("退出", new EventHandler(delegate { icon.Visible = false; Application.Exit(); }));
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
            bool upstream = false, adapter = false, health = false;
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
                    }
                }
            }
            catch { }

            Color color;
            string text;
            if (upstream && adapter && health) { color = Color.FromArgb(46, 204, 113); text = "TUN 健康"; }
            else if (upstream) { color = Color.FromArgb(241, 196, 15); text = "上游在，TUN 异常"; }
            else { color = Color.FromArgb(149, 165, 166); text = "未接管"; }

            icon.Icon = MakeIcon(color);
            string tip = "LocalEgress: " + text + " (" + service + ")";
            icon.Text = tip.Length > 63 ? tip.Substring(0, 63) : tip;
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
    }
}
