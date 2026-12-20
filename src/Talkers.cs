// Talkers.cs — "who is using my bandwidth, and why did this site go through the proxy?"
// Talks to mihomo's REST controller (127.0.0.1 only, secret required): GET /connections.
// Needs the SERVICE-SIDE change described in INTEGRATION-2.md (task S): external-controller + secret +
// find-process-mode, and a data\controller.json the GUI can read. Until that exists the panel just says so.
// Build needs:  /r:System.Web.Extensions.dll   (Core.dll already uses JavaScriptSerializer).
// C# 5 / .NET Framework 4.8.

using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Net;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading;
using System.Web.Script.Serialization;
using System.Windows.Forms;

namespace LocalEgress.Ui
{
    public sealed class ControllerClient
    {
        public string Url = "http://127.0.0.1:9090";
        public string Secret = "";

        /// <summary>Reads data\controller.json  {"url":"http://127.0.0.1:9090","secret":"..."}; null when absent/invalid.</summary>
        public static ControllerClient FromFile(string path)
        {
            try
            {
                if (!File.Exists(path)) return null;
                string text = File.ReadAllText(path);
                Match mu = Regex.Match(text, "\"url\"\\s*:\\s*\"([^\"]*)\"");
                Match ms = Regex.Match(text, "\"secret\"\\s*:\\s*\"([^\"]*)\"");
                if (!mu.Success) return null;
                ControllerClient c = new ControllerClient();
                c.Url = mu.Groups[1].Value.TrimEnd('/');
                c.Secret = ms.Success ? ms.Groups[1].Value : "";
                // never talk to anything but loopback, whatever the file says
                Uri u = new Uri(c.Url);
                if (!u.IsLoopback) return null;
                return c;
            }
            catch (Exception) { return null; }
        }

        public string GetText(string path, int timeoutMs)
        {
            HttpWebRequest req = (HttpWebRequest)WebRequest.Create(Url + path);
            req.Proxy = null;                 // loopback: never via the system proxy
            req.Timeout = timeoutMs;
            req.ReadWriteTimeout = timeoutMs;
            req.KeepAlive = false;
            if (!string.IsNullOrEmpty(Secret)) req.Headers["Authorization"] = "Bearer " + Secret;
            using (WebResponse resp = req.GetResponse())
            using (StreamReader sr = new StreamReader(resp.GetResponseStream(), Encoding.UTF8))
            {
                return sr.ReadToEnd();
            }
        }
    }

    public sealed class ConnInfo
    {
        public string Process = "";
        public string Dest = "";
        public string Rule = "";
        public string Outbound = "";
        public bool Proxied;
        public long Up;
        public long Down;
        public double UpRate;
        public double DownRate;
    }

    public sealed class ProcStat
    {
        public string Name = "";
        public double UpRate;
        public double DownRate;
        public int Conns;
        public int Proxied;
    }

    /// <summary>Keeps the previous poll so per-connection byte counters become rates.</summary>
    public sealed class TalkerPoller
    {
        private readonly Dictionary<string, long[]> _prev = new Dictionary<string, long[]>();
        private DateTime _prevT = DateTime.MinValue;

        public void Poll(ControllerClient client, out List<ConnInfo> conns, out List<ProcStat> procs)
        {
            string json = client.GetText("/connections", 4000);
            JavaScriptSerializer js = new JavaScriptSerializer();
            js.MaxJsonLength = int.MaxValue;
            Dictionary<string, object> root = js.Deserialize<Dictionary<string, object>>(json);

            DateTime now = DateTime.UtcNow;
            double dt = _prevT == DateTime.MinValue ? 0 : (now - _prevT).TotalSeconds;
            if (dt < 0.2) dt = 0;

            conns = new List<ConnInfo>();
            Dictionary<string, ProcStat> byProc = new Dictionary<string, ProcStat>(StringComparer.OrdinalIgnoreCase);
            Dictionary<string, long[]> cur = new Dictionary<string, long[]>();

            object list;
            if (root != null && root.TryGetValue("connections", out list) && list is IEnumerable && !(list is string))
            {
                foreach (object item in (IEnumerable)list)
                {
                    Dictionary<string, object> c = item as Dictionary<string, object>;
                    if (c == null) continue;
                    Dictionary<string, object> md = null;
                    object mo;
                    if (c.TryGetValue("metadata", out mo)) md = mo as Dictionary<string, object>;

                    ConnInfo ci = new ConnInfo();
                    ci.Process = ProcessName(md);
                    ci.Dest = DestText(md);
                    string rule = Str(c, "rule");
                    string payload = Str(c, "rulePayload");
                    ci.Rule = payload.Length > 0 ? rule + "," + payload : rule;
                    ci.Outbound = FirstChain(c);
                    ci.Proxied = ci.Outbound.Length > 0
                        && !string.Equals(ci.Outbound, "DIRECT", StringComparison.OrdinalIgnoreCase);
                    ci.Up = Num(c, "upload");
                    ci.Down = Num(c, "download");

                    string id = Str(c, "id");
                    long[] p;
                    if (dt > 0)
                    {
                        if (id.Length > 0 && _prev.TryGetValue(id, out p))
                        {
                            ci.UpRate = Math.Max(0, ci.Up - p[0]) / dt;
                            ci.DownRate = Math.Max(0, ci.Down - p[1]) / dt;
                        }
                        else
                        {
                            ci.UpRate = ci.Up / dt;      // connection appeared since the last poll
                            ci.DownRate = ci.Down / dt;
                        }
                    }
                    if (id.Length > 0) cur[id] = new long[] { ci.Up, ci.Down };
                    conns.Add(ci);

                    ProcStat ps;
                    if (!byProc.TryGetValue(ci.Process, out ps))
                    {
                        ps = new ProcStat();
                        ps.Name = ci.Process;
                        byProc[ci.Process] = ps;
                    }
                    ps.UpRate += ci.UpRate;
                    ps.DownRate += ci.DownRate;
                    ps.Conns++;
                    if (ci.Proxied) ps.Proxied++;
                }
            }

            _prev.Clear();
            foreach (KeyValuePair<string, long[]> kv in cur) _prev[kv.Key] = kv.Value;
            _prevT = now;

            procs = new List<ProcStat>(byProc.Values);
            procs.Sort(delegate(ProcStat a, ProcStat b)
            {
                return (b.UpRate + b.DownRate).CompareTo(a.UpRate + a.DownRate);
            });
            conns.Sort(delegate(ConnInfo a, ConnInfo b)
            {
                int r = (b.UpRate + b.DownRate).CompareTo(a.UpRate + a.DownRate);
                if (r != 0) return r;
                return (b.Up + b.Down).CompareTo(a.Up + a.Down);
            });
        }

        private static string Str(Dictionary<string, object> d, string key)
        {
            object o;
            if (d != null && d.TryGetValue(key, out o) && o != null)
                return Convert.ToString(o, CultureInfo.InvariantCulture);
            return "";
        }

        private static long Num(Dictionary<string, object> d, string key)
        {
            object o;
            if (d != null && d.TryGetValue(key, out o) && o != null)
            {
                try { return Convert.ToInt64(o, CultureInfo.InvariantCulture); }
                catch (Exception) { }
            }
            return 0;
        }

        private static string ProcessName(Dictionary<string, object> md)
        {
            string name = Str(md, "process");
            if (name.Length > 0) return name;
            string path = Str(md, "processPath");
            if (path.Length > 0)
            {
                try { return Path.GetFileName(path); }
                catch (Exception) { return path; }
            }
            return "(unknown process)";
        }

        private static string DestText(Dictionary<string, object> md)
        {
            string host = Str(md, "host");
            if (host.Length == 0) host = Str(md, "destinationIP");
            string port = Str(md, "destinationPort");
            return port.Length > 0 ? host + ":" + port : host;
        }

        private static string FirstChain(Dictionary<string, object> c)
        {
            object o;
            if (c.TryGetValue("chains", out o) && o is IEnumerable && !(o is string))
            {
                foreach (object x in (IEnumerable)o)
                {
                    if (x != null) return Convert.ToString(x, CultureInfo.InvariantCulture);
                }
            }
            return "";
        }
    }

    public sealed class TalkersPanel : UserControl
    {
        /// <summary>Set by the host from ControllerClient.FromFile(...) (null = feature not available).</summary>
        public ControllerClient Client;

        private readonly TalkerPoller _poller = new TalkerPoller();
        private readonly System.Windows.Forms.Timer _timer = new System.Windows.Forms.Timer();
        private readonly Label _status = new Label();
        private readonly TextBox _filter = new TextBox();
        private readonly ListView _procs;
        private readonly ListView _conns;
        private List<ConnInfo> _lastConns = new List<ConnInfo>();
        private bool _busy;

        public TalkersPanel()
        {
            Padding = new Padding(16);
            TableLayoutPanel root = new TableLayoutPanel();
            root.Dock = DockStyle.Fill;
            root.ColumnCount = 1;
            root.ColumnStyles.Add(new ColumnStyle(SizeType.Percent, 100f));
            root.RowStyles.Add(new RowStyle(SizeType.AutoSize));
            root.RowStyles.Add(new RowStyle(SizeType.Percent, 38f));
            root.RowStyles.Add(new RowStyle(SizeType.Percent, 62f));

            FlowLayoutPanel top = new FlowLayoutPanel();
            top.AutoSize = true;
            top.Dock = DockStyle.Fill;
            _status.AutoSize = true;
            _status.Margin = new Padding(0, 6, 16, 0);
            Label fl = new Label();
            fl.Text = "Filter";
            fl.AutoSize = true;
            fl.Margin = new Padding(0, 6, 4, 0);
            _filter.Width = 200;
            _filter.TextChanged += delegate(object s, EventArgs e) { ShowConns(); };
            top.Controls.Add(_status);
            top.Controls.Add(fl);
            top.Controls.Add(_filter);
            root.Controls.Add(top, 0, 0);

            _procs = Theme.MakeList("Process", "↓ Down", "↑ Up", "Conns", "Proxied");
            _procs.Columns[0].Width = 180;
            root.Controls.Add(_procs, 0, 1);

            _conns = Theme.MakeList("Process", "Target", "Rule", "Egress", "↓", "↑");
            _conns.Columns[0].Width = 130;
            _conns.Columns[1].Width = 240;
            _conns.Columns[2].Width = 170;
            _conns.Columns[3].Width = 110;
            root.Controls.Add(_conns, 0, 2);

            Controls.Add(root);

            _timer.Interval = 2000;
            _timer.Tick += delegate(object s, EventArgs e) { PollOnce(); };
        }

        public void Start()
        {
            ShowAvailability();
            _timer.Start();
        }

        public void Stop() { _timer.Stop(); }

        private void ShowAvailability()
        {
            if (Client == null)
            {
                _status.Text = "Connection stats are off: the service must enable external-controller (see INTEGRATION.md, task S).";
                _status.ForeColor = Theme.Muted;
            }
        }

        private void PollOnce()
        {
            if (!Visible) return;                       // only work while the tab is on screen
            ControllerClient c = Client;
            if (c == null) { ShowAvailability(); return; }
            if (_busy) return;
            _busy = true;
            ThreadPool.QueueUserWorkItem(delegate(object state)
            {
                List<ConnInfo> conns = null;
                List<ProcStat> procs = null;
                string error = null;
                try { _poller.Poll(c, out conns, out procs); }
                catch (Exception ex) { error = ex.Message; }
                Post(delegate
                {
                    _busy = false;
                    if (error != null)
                    {
                        _status.Text = "Connection stats unavailable: " + error;
                        _status.ForeColor = Theme.Bad;
                        return;
                    }
                    _status.Text = conns.Count.ToString(CultureInfo.InvariantCulture) + " connections, refreshed every 2 s";
                    _status.ForeColor = Theme.Muted;
                    _lastConns = conns;
                    ShowProcs(procs);
                    ShowConns();
                });
            });
        }

        private void ShowProcs(List<ProcStat> procs)
        {
            _procs.BeginUpdate();
            _procs.Items.Clear();
            int n = 0;
            foreach (ProcStat p in procs)
            {
                if (n++ >= 30) break;
                ListViewItem it = new ListViewItem(p.Name);
                it.SubItems.Add(Fmt.Rate(p.DownRate));
                it.SubItems.Add(Fmt.Rate(p.UpRate));
                it.SubItems.Add(p.Conns.ToString(CultureInfo.InvariantCulture));
                it.SubItems.Add(p.Conns == 0 ? "-" : (p.Proxied * 100 / p.Conns).ToString(CultureInfo.InvariantCulture) + "%");
                _procs.Items.Add(it);
            }
            _procs.EndUpdate();
        }

        private void ShowConns()
        {
            string f = _filter.Text.Trim();
            _conns.BeginUpdate();
            _conns.Items.Clear();
            int n = 0;
            foreach (ConnInfo c in _lastConns)
            {
                if (f.Length > 0
                    && c.Process.IndexOf(f, StringComparison.OrdinalIgnoreCase) < 0
                    && c.Dest.IndexOf(f, StringComparison.OrdinalIgnoreCase) < 0
                    && c.Rule.IndexOf(f, StringComparison.OrdinalIgnoreCase) < 0) continue;
                if (n++ >= 80) break;
                ListViewItem it = new ListViewItem(c.Process);
                it.SubItems.Add(c.Dest);
                it.SubItems.Add(c.Rule);
                it.SubItems.Add(c.Outbound);
                it.SubItems.Add(Fmt.Rate(c.DownRate));
                it.SubItems.Add(Fmt.Rate(c.UpRate));
                if (c.Proxied) it.ForeColor = Theme.Warn;   // proxied connections stand out
                _conns.Items.Add(it);
            }
            _conns.EndUpdate();
        }

        private void Post(Action a)
        {
            if (IsDisposed || !IsHandleCreated) return;
            try { BeginInvoke(a); }
            catch (InvalidOperationException) { }
        }

        protected override void Dispose(bool disposing)
        {
            if (disposing) _timer.Dispose();
            base.Dispose(disposing);
        }
    }
}
