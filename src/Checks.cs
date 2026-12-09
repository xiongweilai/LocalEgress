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
using System.Net;
using System.Net.NetworkInformation;
using System.Text;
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
        public string[] DirectEndpoints = new string[] { "https://4.ipw.cn", "https://myip.ipip.net" };
        public string[] Ipv6Endpoints = new string[] { "https://api6.ipify.org", "https://v6.ident.me" };
    }

    public static class NetChecks
    {
        /// <summary>Blocking; call from a worker thread. report() is invoked on the calling thread for each result.</summary>
        public static void Run(CheckOptions o, Action<CheckItem> report)
        {
            bool tunUp = IsAdapterUp(o.TunName);
            report(new CheckItem("TUN 网卡", tunUp ? CheckLevel.Pass : CheckLevel.Warn,
                tunUp ? o.TunName + " 已启用，流量由 LocalEgress 接管"
                      : o.TunName + " 未启用，流量没有被接管（暂停、上游不通或服务未运行）"));

            report(CheckDns(o, tunUp));
            report(CheckSplit(o, tunUp));
            report(CheckIpv6(o, tunUp));
            report(CheckSystemProxy(tunUp));

            LocalInfo li = LocalInfo.Get(o.TunName);
            report(new CheckItem("系统 DNS 服务器", CheckLevel.Info,
                li.Dns + "（接管时由 mihomo 劫持 53 端口，这里显示的是网卡配置）"));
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
            const string name = "DNS 接管";
            if (!tunUp) return new CheckItem(name, CheckLevel.Info, "TUN 未启用，已跳过");

            // a random name can not be in any cache; in fake-ip mode mihomo still answers instantly
            string host = Guid.NewGuid().ToString("N").Substring(0, 12) + ".example.com";
            IPAddress[] addrs = null;
            Exception err = null;
            bool finished = TryRun(delegate
            {
                try { addrs = Dns.GetHostAddresses(host); }
                catch (Exception ex) { err = ex; }
            }, 5000);

            if (!finished) return new CheckItem(name, CheckLevel.Warn, "解析超时：DNS 可能不通");
            if (addrs != null)
            {
                StringBuilder sb = new StringBuilder();
                foreach (IPAddress a in addrs)
                {
                    string s = a.ToString();
                    if (s.StartsWith(o.FakeIpPrefix, StringComparison.Ordinal))
                        return new CheckItem(name, CheckLevel.Pass, "DNS 已被 mihomo 接管（返回 fake-ip " + s + "）");
                    if (sb.Length > 0) sb.Append(", ");
                    sb.Append(s);
                }
                return new CheckItem(name, CheckLevel.Warn,
                    "解析结果是真实地址 " + sb.ToString() + "：DNS 可能没有经过 mihomo，存在 DNS 泄漏风险");
            }
            return new CheckItem(name, CheckLevel.Warn,
                "随机域名解析失败（" + (err == null ? "未知" : err.GetType().Name) + "）：接管时应返回 fake-ip，说明 DNS 可能没有被接管");
        }

        private static CheckItem CheckSplit(CheckOptions o, bool tunUp)
        {
            const string name = "出口与直连 IP";
            IpResult proxy = IpProbe.Query(o.ProxyEndpoints, o.TimeoutMs);
            IpResult direct = IpProbe.Query(o.DirectEndpoints, o.TimeoutMs);

            if (!proxy.Ok && !direct.Ok)
                return new CheckItem(name, CheckLevel.Fail, "两路都查询失败：" + proxy.Error + " / " + direct.Error);
            if (!proxy.Ok)
                return new CheckItem(name, CheckLevel.Fail, "经代理访问外网失败：" + proxy.Error + "（直连 IP " + direct.Ip + "）");
            if (!direct.Ok)
                return new CheckItem(name, CheckLevel.Warn, "出口 IP " + proxy.Ip + "；直连查询失败：" + direct.Error);
            if (!tunUp)
                return new CheckItem(name, CheckLevel.Info, "TUN 未启用：出口 " + proxy.Ip + "，直连 " + direct.Ip);
            if (proxy.Ip == direct.Ip)
                return new CheckItem(name, CheckLevel.Warn,
                    "两者相同（" + proxy.Ip + "）：可能当前是全部直连，或上游出口就是本机宽带");
            return new CheckItem(name, CheckLevel.Pass,
                "出口 " + proxy.Ip + "，直连 " + direct.Ip + "：分流生效");
        }

        private static CheckItem CheckIpv6(CheckOptions o, bool tunUp)
        {
            const string name = "IPv6 泄漏";
            IpResult r = IpProbe.Query(o.Ipv6Endpoints, o.TimeoutMs);
            bool reachable = r.Ok && r.Ip != null && r.Ip.IndexOf(':') >= 0;
            if (!reachable)
                return new CheckItem(name, CheckLevel.Pass, "没有可用的 IPv6 出网路径，不会产生 IPv6 泄漏");
            if (!tunUp)
                return new CheckItem(name, CheckLevel.Info, "TUN 未启用；本机可用 IPv6 出网（" + r.Ip + "）");
            return new CheckItem(name, CheckLevel.Warn,
                "本机可以直接用 IPv6 出网（" + r.Ip + "）：IPv6 流量不经过代理，可能暴露真实地址。"
                + "需要避免时，请关闭网卡的 IPv6 或让 IPv6 也进入 TUN。");
        }

        private static CheckItem CheckSystemProxy(bool tunUp)
        {
            const string name = "系统代理";
            int enable = 0;
            try
            {
                object v = Microsoft.Win32.Registry.GetValue(
                    @"HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Internet Settings", "ProxyEnable", 0);
                if (v != null) enable = Convert.ToInt32(v, CultureInfo.InvariantCulture);
            }
            catch (Exception) { }

            if (tunUp && enable == 0)
                return new CheckItem(name, CheckLevel.Pass, "系统代理关闭，全部流量由 TUN 处理");
            if (tunUp)
                return new CheckItem(name, CheckLevel.Info, "系统代理已开启：浏览器可能走系统代理而不是 TUN");
            if (enable == 1)
                return new CheckItem(name, CheckLevel.Info, "TUN 未启用，系统代理作为降级方案已开启");
            return new CheckItem(name, CheckLevel.Info, "TUN 未启用，系统代理也关闭：当前为直连");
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
            _run.Text = "开始检查";
            _run.Width = 110;
            _run.Height = 30;
            _run.Click += delegate(object s, EventArgs e) { Start(); };
            _summary.AutoSize = true;
            _summary.Margin = new Padding(12, 8, 0, 0);
            _summary.Text = "点击“开始检查”。检查会访问第三方 IP 查询服务。";
            top.Controls.Add(_run);
            top.Controls.Add(_summary);
            root.Controls.Add(top, 0, 0);

            _list = Theme.MakeList("结果", "项目", "说明");
            _list.Columns[0].Width = 70;
            _list.Columns[1].Width = 130;
            _list.Columns[2].Width = 560;
            root.Controls.Add(_list, 0, 1);

            _copy.Text = "复制结果";
            _copy.Width = 100;
            _copy.Height = 30;
            _copy.Margin = new Padding(0, 8, 0, 0);
            _copy.Click += delegate(object s, EventArgs e) { CopyResults(); };
            root.Controls.Add(_copy, 0, 2);

            Controls.Add(root);
        }

        public void Start()
        {
            if (_running) return;
            _running = true;
            _run.Enabled = false;
            _items.Clear();
            _list.Items.Clear();
            _summary.Text = "检查中…（最长约 30 秒）";
            CheckOptions o = Options;
            ThreadPool.QueueUserWorkItem(delegate(object state)
            {
                try
                {
                    NetChecks.Run(o, delegate(CheckItem item) { Post(delegate { AddItem(item); }); });
                }
                catch (Exception ex)
                {
                    CheckItem fail = new CheckItem("检查", CheckLevel.Fail, "检查过程出错：" + ex.Message);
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
                case CheckLevel.Pass: text = "通过"; color = Theme.Good; break;
                case CheckLevel.Warn: text = "警告"; color = Theme.Warn; break;
                case CheckLevel.Fail: text = "失败"; color = Theme.Bad; break;
                default: text = "信息"; color = Theme.Muted; break;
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
            _summary.Text = pass.ToString(CultureInfo.InvariantCulture) + " 项通过，"
                + warn.ToString(CultureInfo.InvariantCulture) + " 项警告，"
                + fail.ToString(CultureInfo.InvariantCulture) + " 项失败";
            _summary.ForeColor = fail > 0 ? Theme.Bad : (warn > 0 ? Theme.Warn : Theme.Good);
            _run.Enabled = true;
            _running = false;
        }

        private void CopyResults()
        {
            StringBuilder sb = new StringBuilder();
            sb.Append("LocalEgress 网络检查 ").Append(DateTime.Now.ToString("yyyy-MM-dd HH:mm:ss", CultureInfo.InvariantCulture)).Append("\r\n");
            foreach (CheckItem i in _items)
                sb.Append("[").Append(i.Level.ToString()).Append("] ").Append(i.Name).Append("：").Append(i.Message).Append("\r\n");
            try { Clipboard.SetText(sb.ToString()); }
            catch (Exception) { }
        }

        private void Post(Action a)
        {
            if (IsDisposed || !IsHandleCreated) return;
            try { BeginInvoke(a); }
            catch (InvalidOperationException) { }
        }
    }
}
