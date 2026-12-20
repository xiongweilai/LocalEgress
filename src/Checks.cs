// Checks.cs — one-click leak / consistency check with traffic-light results.
//   1. TUN adapter up?                      4. IPv6 reachable directly (possible bypass)?
//   2. DNS handled by mihomo (fake-ip)?     5. System proxy consistent with TUN?
//   3. Exit IP vs direct IP (split works?)  6. DNS servers in use (info)
// Everything runs on a worker thread; results are reported one by one. No process spawning.
// C# 5 / .NET Framework 4.8.

using System;
using System.Collections.Generic;
using System.Drawing;
using System.Globalization;
using System.IO;
using System.Net;
using System.Net.NetworkInformation;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading;
using System.Windows.Forms;

namespace LocalEgress.Ui
{
    public enum CheckLevel { Pass, Warn, Fail, Info }

    public sealed class CheckItem
    {
        public string Name;
        public CheckLevel Level;
        public string Message;

        public CheckItem(string name, CheckLevel level, string message)
        {
            Name = name;
            Level = level;
            Message = message;
        }
    }

    public sealed class CheckOptions
    {
        public string TunName = "Meta";
        public string FakeIpPrefix = "198.18.";   // first two octets of dns.fake_ip_range
        public int TimeoutMs = 6000;
        public string[] ProxyEndpoints = new string[] { "https://api.ipify.org", "https://ifconfig.me/ip", "https://icanhazip.com" };
        public string[] DirectEndpoints = new string[] { "https://ip.3322.net", "https://myip.ipip.net" };
        public string[] Ipv6Endpoints = new string[] { "https://api6.ipify.org", "https://v6.ident.me" };
    }

    public static class NetChecks
    {
        /// <summary>Blocking; call from a worker thread. report() is invoked on the calling thread for each result.</summary>
        public static void Run(CheckOptions o, Action<CheckItem> report)
        {
            bool tunUp = IsAdapterUp(o.TunName);
            report(new CheckItem("TUN adapter", tunUp ? CheckLevel.Pass : CheckLevel.Warn,
                tunUp ? o.TunName + " is up, LocalEgress carries the traffic"
                      : o.TunName + " is not up, traffic is not carried (paused, upstream down, or service not running)"));

            report(CheckDns(o, tunUp));
            report(CheckSplit(o, tunUp));
            report(CheckIpv6(o, tunUp));
            report(CheckSystemProxy(tunUp));

            LocalInfo li = LocalInfo.Get(o.TunName);
            report(new CheckItem("System DNS servers", CheckLevel.Info,
                li.Dns + " (mihomo hijacks port 53 while carrying traffic; this is the adapter setting)"));
        }

        private static bool IsAdapterUp(string name)
        {
            try
            {
                foreach (NetworkInterface nic in NetworkInterface.GetAllNetworkInterfaces())
                {
                    if (string.Equals(nic.Name, name, StringComparison.OrdinalIgnoreCase)
                        && nic.OperationalStatus == OperationalStatus.Up) return true;
                }
            }
            catch (Exception) { }
            return false;
        }

        private static CheckItem CheckDns(CheckOptions o, bool tunUp)
        {
            const string name = "DNS handling";
            if (!tunUp) return new CheckItem(name, CheckLevel.Info, "TUN is not up, skipped");

            // a random name can not be in any cache; in fake-ip mode mihomo still answers instantly
            string host = Guid.NewGuid().ToString("N").Substring(0, 12) + ".example.com";
            IPAddress[] addrs = null;
            Exception err = null;
            bool finished = TryRun(delegate
            {
                try { addrs = Dns.GetHostAddresses(host); }
                catch (Exception ex) { err = ex; }
            }, 5000);

            if (!finished) return new CheckItem(name, CheckLevel.Warn, "lookup timed out: DNS may be broken");
            if (addrs != null)
            {
                StringBuilder sb = new StringBuilder();
                foreach (IPAddress a in addrs)
                {
                    string s = a.ToString();
                    if (s.StartsWith(o.FakeIpPrefix, StringComparison.Ordinal))
                        return new CheckItem(name, CheckLevel.Pass, "DNS is handled by mihomo (returned fake-ip " + s + ")");
                    if (sb.Length > 0) sb.Append(", ");
                    sb.Append(s);
                }
                return new CheckItem(name, CheckLevel.Warn,
                    "the lookup returned the real address " + sb.ToString() + ": DNS may bypass mihomo, which risks a DNS leak");
            }
            return new CheckItem(name, CheckLevel.Warn,
                "the random name failed to resolve (" + (err == null ? "unknown" : err.GetType().Name) + "): while carrying traffic this should return fake-ip, so DNS may not be handled");
        }

        private static CheckItem CheckSplit(CheckOptions o, bool tunUp)
        {
            const string name = "Exit and direct IP";
            IpResult proxy = IpProbe.Query(o.ProxyEndpoints, o.TimeoutMs);
            IpResult direct = IpProbe.Query(o.DirectEndpoints, o.TimeoutMs);

            if (!proxy.Ok && !direct.Ok)
                return new CheckItem(name, CheckLevel.Fail, "both lookups failed: " + proxy.Error + " / " + direct.Error);
            if (!proxy.Ok)
                return new CheckItem(name, CheckLevel.Fail, "the proxied request failed: " + proxy.Error + " (direct IP " + direct.Ip + ")");
            if (!direct.Ok)
                return new CheckItem(name, CheckLevel.Warn, "exit IP " + proxy.Ip + "; the direct lookup failed: " + direct.Error);
            if (!tunUp)
                return new CheckItem(name, CheckLevel.Info, "TUN is not up: exit " + proxy.Ip + ", direct " + direct.Ip);
            if (proxy.Ip == direct.Ip)
                return new CheckItem(name, CheckLevel.Warn,
                    "both are the same (" + proxy.Ip + "): either everything goes direct, or the upstream exit is this machine's own line");
            return new CheckItem(name, CheckLevel.Pass,
                "exit " + proxy.Ip + ", direct " + direct.Ip + ": split routing is working");
        }

        private static CheckItem CheckIpv6(CheckOptions o, bool tunUp)
        {
            const string name = "IPv6 egress";

            List<string> local = PhysicalGlobalIpv6(o);
            if (local.Count == 0)
                return new CheckItem(name, CheckLevel.Pass,
                    "no physical adapter holds a global IPv6 address (no public IPv6 here), so IPv6 egress is not a concern");

            IpResult r = IpProbe.Query(o.Ipv6Endpoints, o.TimeoutMs);
            bool reachable = r.Ok && r.Ip != null && r.Ip.IndexOf(':') >= 0;
            if (!reachable)
                return new CheckItem(name, CheckLevel.Pass,
                    "a global IPv6 address exists, but IPv6 egress failed"
                    + (r.Error == null ? "" : " (" + r.Error + ")") + ", there is no IPv6 egress path");

            IpResult exit = IpProbe.Query(o.ProxyEndpoints, o.TimeoutMs);
            if (!exit.Ok || string.IsNullOrEmpty(exit.Ip))
                return new CheckItem(name, CheckLevel.Info,
                    "IPv6 egress seen at " + r.Ip + "; the IPv4 exit lookup failed, so ownership cannot be compared");

            IpOwner v6 = LookupOwner(r.Ip, o.TimeoutMs);
            IpOwner v4 = LookupOwner(exit.Ip, o.TimeoutMs);
            string basis;
            bool same;
            if (!CompareOwner(v4, v6, out same, out basis))
                return new CheckItem(name, CheckLevel.Info,
                    "IPv6 egress seen at " + r.Ip + "; ownership unconfirmed (exit " + exit.Ip
                    + (v4.Org == null ? "" : " " + v4.Org) + "；IPv6 " + (v6.Org == null ? "" : v6.Org) + "）");

            string prefix = tunUp ? "" : "TUN is not up; ";
            if (same)
                return new CheckItem(name, CheckLevel.Pass,
                    prefix + "IPv6 egress seen at " + r.Ip + ", the same owner as exit " + exit.Ip
                    + " (" + basis + "), nothing suspicious");
            return new CheckItem(name, CheckLevel.Warn,
                prefix + "IPv6 egress seen at " + r.Ip + ", owned by someone else than the exit (exit " + exit.Ip
                + " is " + (v4.Org == null ? "unknown" : v4.Org) + "; IPv6 is "
                + (v6.Org == null ? "unknown" : v6.Org) + ")");
        }

        private sealed class IpOwner
        {
            public bool Ok;
            public string Org;
            public string Asn;
            public string Country;
        }

        private static IpOwner LookupOwner(string ip, int timeoutMs)
        {
            IpOwner o = new IpOwner();
            try
            {
                HttpWebRequest req = (HttpWebRequest)WebRequest.Create("https://ipinfo.io/" + ip + "/json");
                req.Timeout = timeoutMs;
                req.ReadWriteTimeout = timeoutMs;
                req.UserAgent = "LocalEgress/1.1";
                using (WebResponse resp = req.GetResponse())
                using (StreamReader sr = new StreamReader(resp.GetResponseStream(), Encoding.UTF8))
                {
                    string json = sr.ReadToEnd();
                    Match org = Regex.Match(json, "\"org\"\\s*:\\s*\"([^\"]*)\"");
                    if (org.Success) o.Org = org.Groups[1].Value;
                    Match asn = Regex.Match(o.Org == null ? "" : o.Org, "AS\\d+");
                    if (asn.Success) o.Asn = asn.Value;
                    Match country = Regex.Match(json, "\"country\"\\s*:\\s*\"([^\"]*)\"");
                    if (country.Success) o.Country = country.Groups[1].Value;
                    o.Ok = !string.IsNullOrEmpty(o.Org);
                }
            }
            catch (Exception) { o.Ok = false; }
            return o;
        }

        private static bool CompareOwner(IpOwner a, IpOwner b, out bool same, out string basis)
        {
            same = false;
            basis = null;
            if (a == null || b == null || !a.Ok || !b.Ok) return false;
            if (!string.IsNullOrEmpty(a.Asn) && !string.IsNullOrEmpty(b.Asn))
            {
                same = string.Equals(a.Asn, b.Asn, StringComparison.OrdinalIgnoreCase);
                basis = a.Asn + " " + a.Org;
                return true;
            }
            same = string.Equals(a.Org, b.Org, StringComparison.OrdinalIgnoreCase);
            basis = a.Org;
            return true;
        }

        /// <summary>Global unicast IPv6 on a physical Ethernet/Wi-Fi NIC, excluding TUN/virtual/loopback.</summary>
        private static List<string> PhysicalGlobalIpv6(CheckOptions o)
        {
            List<string> list = new List<string>();
            try
            {
                foreach (NetworkInterface nic in NetworkInterface.GetAllNetworkInterfaces())
                {
                    if (nic.OperationalStatus != OperationalStatus.Up) continue;
                    if (string.Equals(nic.Name, o.TunName, StringComparison.OrdinalIgnoreCase)) continue;
                    if (nic.NetworkInterfaceType != NetworkInterfaceType.Ethernet
                        && nic.NetworkInterfaceType != NetworkInterfaceType.Wireless80211) continue;
                    string desc = (nic.Name + " " + nic.Description).ToLowerInvariant();
                    string[] skip = new string[] { "virtual", "vmware", "hyper-v", "vethernet", "tap", "tun",
                        "wsl", "docker", "vpn", "tailscale", "zerotier", "loopback", "bluetooth", "meta" };
                    bool bad = false;
                    foreach (string s in skip) { if (desc.IndexOf(s, StringComparison.Ordinal) >= 0) { bad = true; break; } }
                    if (bad) continue;

                    foreach (UnicastIPAddressInformation ua in nic.GetIPProperties().UnicastAddresses)
                    {
                        IPAddress a = ua.Address;
                        if (a.AddressFamily != System.Net.Sockets.AddressFamily.InterNetworkV6) continue;
                        if (a.IsIPv6LinkLocal || a.IsIPv6SiteLocal || a.IsIPv6Multicast || a.IsIPv6Teredo) continue;
                        byte[] b = a.GetAddressBytes();
                        if (b.Length != 16 || (b[0] & 0xE0) != 0x20) continue;   // 2000::/3 global unicast
                        string s = a.ToString();
                        if (!list.Contains(s)) list.Add(s);
                    }
                }
            }
            catch (Exception) { }
            return list;
        }

        private static CheckItem CheckSystemProxy(bool tunUp)
        {
            const string name = "System proxy";
            int enable = 0;
            try
            {
                object v = Microsoft.Win32.Registry.GetValue(
                    @"HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Internet Settings", "ProxyEnable", 0);
                if (v != null) enable = Convert.ToInt32(v, CultureInfo.InvariantCulture);
            }
            catch (Exception) { }

            if (tunUp && enable == 0)
                return new CheckItem(name, CheckLevel.Pass, "the system proxy is off, TUN carries everything");
            if (tunUp)
                return new CheckItem(name, CheckLevel.Info, "the system proxy is on: browsers may use it instead of TUN");
            if (enable == 1)
                return new CheckItem(name, CheckLevel.Info, "TUN is not up, the system proxy is on as the fallback");
            return new CheckItem(name, CheckLevel.Info, "TUN is not up and the system proxy is off: everything is direct");
        }

        private static bool TryRun(Action a, int ms)
        {
            Thread t = new Thread(new ThreadStart(delegate
            {
                try { a(); }
                catch (Exception) { }
            }));
            t.IsBackground = true;
            t.Start();
            return t.Join(ms);
        }
    }

    public sealed class CheckPanel : UserControl
    {
        public CheckOptions Options = new CheckOptions();

        private readonly ListView _list;
        private readonly Button _run = new Button();
        private readonly Button _copy = new Button();
        private readonly Button _diag = new Button();
        private readonly Label _summary = new Label();
        private readonly List<CheckItem> _items = new List<CheckItem>();
        private bool _running;

        public CheckPanel()
        {
            Padding = new Padding(16);
            TableLayoutPanel root = new TableLayoutPanel();
            root.Dock = DockStyle.Fill;
            root.ColumnCount = 1;
            root.ColumnStyles.Add(new ColumnStyle(SizeType.Percent, 100f));
            root.RowStyles.Add(new RowStyle(SizeType.AutoSize));
            root.RowStyles.Add(new RowStyle(SizeType.Percent, 100f));
            root.RowStyles.Add(new RowStyle(SizeType.AutoSize));

            FlowLayoutPanel top = new FlowLayoutPanel();
            top.AutoSize = true;
            top.Dock = DockStyle.Fill;
            _run.Text = "Run checks";
            _run.Width = 110;
            _run.Height = 30;
            _run.Click += delegate(object s, EventArgs e) { Start(); };
            _summary.AutoSize = true;
            _summary.Margin = new Padding(12, 8, 0, 0);
            _summary.Text = "Press Run checks. The checks query third-party IP services.";
            top.Controls.Add(_run);
            top.Controls.Add(_summary);
            root.Controls.Add(top, 0, 0);

            _list = Theme.MakeList("Result", "Item", "Detail");
            _list.Columns[0].Width = 70;
            _list.Columns[1].Width = 130;
            _list.Columns[2].Width = 560;
            root.Controls.Add(_list, 0, 1);

            FlowLayoutPanel bottom = new FlowLayoutPanel();
            bottom.AutoSize = true;
            bottom.Dock = DockStyle.Fill;
            _copy.Text = "Copy results";
            _copy.Width = 100;
            _copy.Height = 30;
            _copy.Margin = new Padding(0, 8, 8, 0);
            _copy.Click += delegate(object s, EventArgs e) { CopyResults(); };
            bottom.Controls.Add(_copy);
            _diag.Text = "Export diag bundle";
            _diag.Width = 130;
            _diag.Height = 30;
            _diag.Margin = new Padding(0, 8, 8, 0);
            ToolTip tip = new ToolTip();
            tip.SetToolTip(_diag, "Packs state, log tails, listeners and routes into a redacted zip that is safe to hand to someone else");
            _diag.Click += delegate(object s, EventArgs e) { ExportDiag(); };
            bottom.Controls.Add(_diag);
            Label diagNote = new Label();
            diagNote.AutoSize = true;
            diagNote.Margin = new Padding(4, 14, 0, 0);
            diagNote.ForeColor = Theme.Muted;
            diagNote.Text = "the bundle is redacted (secret, tokens, real IPs, user paths) and safe to share";
            bottom.Controls.Add(diagNote);
            root.Controls.Add(bottom, 0, 2);

            Controls.Add(root);
        }

        public void Start()
        {
            if (_running) return;
            _running = true;
            _run.Enabled = false;
            _items.Clear();
            _list.Items.Clear();
            _summary.Text = "running... (up to about 30 s)";
            CheckOptions o = Options;
            ThreadPool.QueueUserWorkItem(delegate(object state)
            {
                try
                {
                    NetChecks.Run(o, delegate(CheckItem item) { Post(delegate { AddItem(item); }); });
                }
                catch (Exception ex)
                {
                    CheckItem fail = new CheckItem("Checks", CheckLevel.Fail, "the run failed: " + ex.Message);
                    Post(delegate { AddItem(fail); });
                }
                Post(delegate { Finish(); });
            });
        }

        private void AddItem(CheckItem item)
        {
            _items.Add(item);
            string text;
            Color color;
            switch (item.Level)
            {
                case CheckLevel.Pass: text = "pass"; color = Theme.Good; break;
                case CheckLevel.Warn: text = "warn"; color = Theme.Warn; break;
                case CheckLevel.Fail: text = "fail"; color = Theme.Bad; break;
                default: text = "info"; color = Theme.Muted; break;
            }
            ListViewItem it = new ListViewItem(text);
            it.ForeColor = color;
            it.SubItems.Add(item.Name);
            it.SubItems.Add(item.Message);
            _list.Items.Add(it);
        }

        private void Finish()
        {
            int pass = 0, warn = 0, fail = 0;
            foreach (CheckItem i in _items)
            {
                if (i.Level == CheckLevel.Pass) pass++;
                else if (i.Level == CheckLevel.Warn) warn++;
                else if (i.Level == CheckLevel.Fail) fail++;
            }
            _summary.Text = pass.ToString(CultureInfo.InvariantCulture) + " passed, "
                + warn.ToString(CultureInfo.InvariantCulture) + " warned, "
                + fail.ToString(CultureInfo.InvariantCulture) + " failed";
            _summary.ForeColor = fail > 0 ? Theme.Bad : (warn > 0 ? Theme.Warn : Theme.Good);
            _run.Enabled = true;
            _running = false;
        }

        private void CopyResults()
        {
            StringBuilder sb = new StringBuilder();
            sb.Append("LocalEgress network checks ").Append(DateTime.Now.ToString("yyyy-MM-dd HH:mm:ss", CultureInfo.InvariantCulture)).Append("\r\n");
            foreach (CheckItem i in _items)
                sb.Append("[").Append(i.Level.ToString()).Append("] ").Append(i.Name).Append("：").Append(i.Message).Append("\r\n");
            try { Clipboard.SetText(sb.ToString()); }
            catch (Exception) { }
        }

        /// <summary>
        /// Export the same redacted bundle the CLI writes (Core.DiagnosticBundle) to a directory the user
        /// picks. Runs off the UI thread; the dialog reports the path and the file count, never the content.
        /// </summary>
        private void ExportDiag()
        {
            string dir;
            using (FolderBrowserDialog dlg = new FolderBrowserDialog())
            {
                dlg.Description = "Choose where to write the diagnostic bundle";
                dlg.ShowNewFolderButton = true;
                try { dlg.SelectedPath = DiagnosticBundle.DefaultDirectory(); } catch (Exception) { }
                if (dlg.ShowDialog(this) != DialogResult.OK) return;
                dir = dlg.SelectedPath;
            }
            _diag.Enabled = false;
            _diag.Text = "exporting...";
            ThreadPool.QueueUserWorkItem(delegate(object state)
            {
                DiagnosticBundle result = null;
                string error = null;
                try { result = DiagnosticBundle.Build(dir, 200, false, null); }
                catch (Exception ex) { error = ex.Message; }
                Post(delegate
                {
                    _diag.Enabled = true;
                    _diag.Text = "Export diag bundle";
                    if (error != null || result == null)
                    {
                        MessageBox.Show(this, "export failed: " + (error ?? "unknown error"), "LocalEgress",
                            MessageBoxButtons.OK, MessageBoxIcon.Warning);
                        return;
                    }
                    MessageBox.Show(this,
                        "Redacted diagnostic bundle written:\r\n" + result.ZipPath + "\r\n\r\n"
                        + result.FileCount.ToString(CultureInfo.InvariantCulture)
                        + " files, about " + (result.TotalBytes / 1024).ToString(CultureInfo.InvariantCulture) + " KB raw\r\n"
                        + "Redacted: controller secret, Bearer tokens, public/LAN IPs, user paths",
                        "Diagnostic bundle exported", MessageBoxButtons.OK, MessageBoxIcon.Information);
                });
            });
        }

        private void Post(Action a)
        {
            if (IsDisposed || !IsHandleCreated) return;
            try { BeginInvoke(a); }
            catch (InvalidOperationException) { }
        }
    }
}
