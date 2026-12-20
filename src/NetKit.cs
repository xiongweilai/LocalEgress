// NetKit.cs — TLS fix, exit-IP probe, live speed meter, local network info.
// Target: .NET Framework 4.8, compiled with csc (C# 5 syntax only: no ?., no $"", no nameof, no => members).
// None of these helpers spawn processes or block the UI thread when used as documented.

using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Net;
using System.Net.NetworkInformation;
using System.Net.Sockets;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading;

namespace LocalEgress.Ui
{
    // ------------------------------------------------------------------
    // 1. TLS: fixes "could not create the SSL/TLS secure channel".
    //    Apps built with plain csc (no TargetFramework attribute) run in legacy mode and may
    //    not offer TLS 1.2. Call Tls.Enable() once at startup (first line of Main).
    //    app.config (shipped next to this file) is the second layer of the same fix.
    // ------------------------------------------------------------------
    public static class Tls
    {
        private static bool _done;

        public static void Enable()
        {
            if (_done) return;
            SecurityProtocolType tls12 = (SecurityProtocolType)3072;   // Tls12
            SecurityProtocolType tls13 = (SecurityProtocolType)12288;  // Tls13 (needs OS support)
            try
            {
                ServicePointManager.SecurityProtocol = tls12 | tls13;
            }
            catch (Exception)
            {
                ServicePointManager.SecurityProtocol = tls12;
            }
            ServicePointManager.Expect100Continue = false;
            _done = true;
        }
    }

    // ------------------------------------------------------------------
    // 2. Exit-IP probe
    // ------------------------------------------------------------------
    public sealed class IpResult
    {
        public string Ip;        // null when failed
        public string Source;    // endpoint that answered (or the last one tried)
        public string Error;     // human readable reason when Ip == null
        public long Ms;

        public bool Ok { get { return Ip != null; } }
    }

    public static class IpProbe
    {
        private static readonly Regex V4 = new Regex(
            @"(?<![\d.])(?:(?:25[0-5]|2[0-4]\d|1?\d?\d)\.){3}(?:25[0-5]|2[0-4]\d|1?\d?\d)(?![\d.])",
            RegexOptions.Compiled);
        private static readonly Regex V6 = new Regex(
            @"(?<![0-9a-fA-F:])(?:[0-9a-fA-F]{0,4}:){2,7}[0-9a-fA-F]{0,4}(?![0-9a-fA-F:])",
            RegexOptions.Compiled);

        /// <summary>Tries each endpoint in order; returns the first success, otherwise the last failure.
        /// A short second pass is made before giving up (see the comment inside).
        /// Blocking — call from a worker thread (see QueryAsync).</summary>
        public static IpResult Query(IList<string> urls, int timeoutMs)
        {
            IpResult last = new IpResult();
            last.Error = "no query endpoint is available";
            if (urls == null || urls.Count == 0) return last;
            for (int i = 0; i < urls.Count; i++)
            {
                last = QueryOne(urls[i], timeoutMs);
                if (last.Ok) return last;
            }
            // One short second pass: a cold DNS lookup or a single TLS reset used to leave
            // "lookup failed / timed out" pinned on the card until the panel state happened to change. The retry
            // uses half the per-endpoint budget and is capped at ~2x the budget overall, so a dead
            // endpoint still cannot stall the probe.
            int retryMs = Math.Max(1500, timeoutMs / 2);
            long cap = (long)timeoutMs * 2;
            Stopwatch budget = Stopwatch.StartNew();
            for (int i = 0; i < urls.Count; i++)
            {
                if (budget.ElapsedMilliseconds > cap) break;
                last = QueryOne(urls[i], retryMs);
                if (last.Ok) return last;
            }
            return last;
        }

        public static void QueryAsync(IList<string> urls, int timeoutMs, Action<IpResult> done)
        {
            // copy so the caller may change its array afterwards
            List<string> copy = new List<string>();
            if (urls != null) copy.AddRange(urls);
            ThreadPool.QueueUserWorkItem(delegate(object state)
            {
                IpResult r;
                try { r = Query(copy, timeoutMs); }
                catch (Exception ex)
                {
                    r = new IpResult();
                    r.Error = ex.GetType().Name + ": " + ex.Message;
                }
                if (done != null) done(r);   // runs on a pool thread: marshal to UI with BeginInvoke
            });
        }

        private static IpResult QueryOne(string url, int timeoutMs)
        {
            IpResult r = new IpResult();
            r.Source = url;
            Stopwatch sw = Stopwatch.StartNew();
            try
            {
                Tls.Enable();
                HttpWebRequest req = (HttpWebRequest)WebRequest.Create(url);
                req.Timeout = timeoutMs;
                req.ReadWriteTimeout = timeoutMs;
                req.UserAgent = "curl/8.0";      // plain-text IP services answer curl with just the address
                req.KeepAlive = false;
                // Deliberately NOT setting req.Proxy: we want the path real applications get
                // (TUN, or the system proxy when the governor turned it on).
                using (WebResponse resp = req.GetResponse())
                using (Stream s = resp.GetResponseStream())
                {
                    string text = ReadSome(s, 4096);
                    r.Ip = Extract(text);
                    if (r.Ip == null) r.Error = "the response carried no IP address";
                }
            }
            catch (WebException ex)
            {
                r.Error = Describe(ex);
            }
            catch (Exception ex)
            {
                r.Error = ex.GetType().Name + ": " + ex.Message;
            }
            sw.Stop();
            r.Ms = sw.ElapsedMilliseconds;
            return r;
        }

        private static string ReadSome(Stream s, int max)
        {
            byte[] buf = new byte[max];
            int total = 0;
            while (total < max)
            {
                int n = s.Read(buf, total, max - total);
                if (n <= 0) break;
                total += n;
            }
            return Encoding.UTF8.GetString(buf, 0, total);
        }

        public static string Extract(string text)
        {
            if (string.IsNullOrEmpty(text)) return null;
            Match m4 = V4.Match(text);
            if (m4.Success) return m4.Value;
            foreach (Match m6 in V6.Matches(text))
            {
                IPAddress ip;
                if (IPAddress.TryParse(m6.Value, out ip) && ip.AddressFamily == AddressFamily.InterNetworkV6)
                    return ip.ToString();
            }
            return null;
        }

        private static string Describe(WebException ex)
        {
            switch (ex.Status)
            {
                case WebExceptionStatus.SecureChannelFailure:
                    return "TLS handshake failed (confirm TLS 1.2 is on: Tls.Enable() and app.config)";
                case WebExceptionStatus.TrustFailure:
                    return "certificate not trusted (check the clock or the certificate store)";
                case WebExceptionStatus.Timeout:
                    return "timed out";
                case WebExceptionStatus.NameResolutionFailure:
                    return "DNS lookup failed";
                case WebExceptionStatus.ConnectFailure:
                    return "connection failed (unreachable, or refused by the upstream)";
                case WebExceptionStatus.ProtocolError:
                    HttpWebResponse hr = ex.Response as HttpWebResponse;
                    return hr != null ? "HTTP " + ((int)hr.StatusCode).ToString(CultureInfo.InvariantCulture) : "HTTP error";
                default:
                    return ex.Status.ToString() + ": " + ex.Message;
            }
        }
    }

    // ------------------------------------------------------------------
    // 3. Live speed meter (reads interface counters once per second on its own thread)
    // ------------------------------------------------------------------
    public sealed class SpeedMeter : IDisposable
    {
        public const int Capacity = 60;   // seconds kept for the sparkline

        private readonly string _preferred;
        private readonly object _lock = new object();
        private readonly List<double> _down = new List<double>();
        private readonly List<double> _up = new List<double>();
        private Timer _timer;
        private NetworkInterface _nic;
        private string _nicId;
        private string _nicName;
        private int _tick;
        private bool _hasPrev;
        private long _prevRx, _prevTx, _prevTs;
        private long _totalRx, _totalTx;

        /// <param name="preferredAdapter">Name of the TUN adapter (config tun.adapter_name, default "Meta").
        /// Counting on the TUN adapter measures all system traffic once; counting on the physical
        /// adapter while TUN is up would double count proxied traffic.</param>
        public SpeedMeter(string preferredAdapter)
        {
            _preferred = string.IsNullOrEmpty(preferredAdapter) ? "Meta" : preferredAdapter;
        }

        public void Start()
        {
            if (_timer != null) return;
            _timer = new Timer(new TimerCallback(Tick), null, 500, 1000);
        }

        public void Dispose()
        {
            Timer t = _timer;
            _timer = null;
            if (t != null) t.Dispose();
        }

        /// <summary>Copies the last samples (oldest first, bytes/second) and the interface being measured.</summary>
        public void Snapshot(out double[] down, out double[] up, out string interfaceName)
        {
            lock (_lock)
            {
                down = _down.ToArray();
                up = _up.ToArray();
                interfaceName = _nicName;
            }
        }

        public void Totals(out long rxBytes, out long txBytes)
        {
            lock (_lock) { rxBytes = _totalRx; txBytes = _totalTx; }
        }

        private void Tick(object state)
        {
            try
            {
                _tick++;
                NetworkInterface nic = Pick();
                if (nic == null)
                {
                    Push(0, 0, null);
                    _hasPrev = false;
                    return;
                }

                IPInterfaceStatistics st = nic.GetIPStatistics();   // 64-bit counters on Vista+
                long rx = st.BytesReceived;
                long tx = st.BytesSent;
                long ts = Stopwatch.GetTimestamp();

                if (_hasPrev && _nicId == nic.Id)
                {
                    double dt = (ts - _prevTs) / (double)Stopwatch.Frequency;
                    if (dt > 0.2)
                    {
                        long drx = rx - _prevRx;
                        long dtx = tx - _prevTx;
                        if (drx < 0) drx += 4294967296L;   // defensive: 32-bit wrap
                        if (dtx < 0) dtx += 4294967296L;
                        lock (_lock) { _totalRx += drx; _totalTx += dtx; }
                        Push(drx / dt, dtx / dt, nic.Name);
                    }
                    else
                    {
                        return;
                    }
                }
                else
                {
                    Push(0, 0, nic.Name);
                }

                _hasPrev = true;
                _nicId = nic.Id;
                _prevRx = rx;
                _prevTx = tx;
                _prevTs = ts;
            }
            catch (Exception)
            {
                // an adapter vanished between calls (TUN restart): re-resolve next tick
                _nic = null;
                _hasPrev = false;
            }
        }

        private void Push(double down, double up, string name)
        {
            lock (_lock)
            {
                _down.Add(down);
                _up.Add(up);
                while (_down.Count > Capacity) _down.RemoveAt(0);
                while (_up.Count > Capacity) _up.RemoveAt(0);
                _nicName = name;
            }
        }

        private NetworkInterface Pick()
        {
            if (_nic != null && (_tick % 10) != 0)
            {
                try
                {
                    if (_nic.OperationalStatus == OperationalStatus.Up) return _nic;
                }
                catch (Exception) { }
            }
            _nic = Resolve(_preferred);
            return _nic;
        }

        /// <summary>The TUN adapter when Up, otherwise the physical adapter that owns the IPv4 default gateway.</summary>
        public static NetworkInterface Resolve(string preferred)
        {
            NetworkInterface[] all = NetworkInterface.GetAllNetworkInterfaces();
            foreach (NetworkInterface nic in all)
            {
                if (string.Equals(nic.Name, preferred, StringComparison.OrdinalIgnoreCase)
                    && nic.OperationalStatus == OperationalStatus.Up)
                    return nic;
            }
            return FindPhysical(all, preferred);
        }

        public static NetworkInterface FindPhysical(NetworkInterface[] all, string excludeName)
        {
            NetworkInterface best = null;
            foreach (NetworkInterface nic in all)
            {
                if (nic.OperationalStatus != OperationalStatus.Up) continue;
                if (nic.NetworkInterfaceType == NetworkInterfaceType.Loopback) continue;
                if (nic.NetworkInterfaceType == NetworkInterfaceType.Tunnel) continue;
                if (string.Equals(nic.Name, excludeName, StringComparison.OrdinalIgnoreCase)) continue;
                IPInterfaceProperties props = nic.GetIPProperties();
                foreach (GatewayIPAddressInformation g in props.GatewayAddresses)
                {
                    if (g.Address.AddressFamily == AddressFamily.InterNetwork
                        && !g.Address.Equals(IPAddress.Any))
                    {
                        if (best == null) best = nic;
                    }
                }
            }
            return best;
        }
    }

    // ------------------------------------------------------------------
    // 4. Local network info (no internet needed — always available)
    // ------------------------------------------------------------------
    public sealed class LocalInfo
    {
        public string Adapter = "-";
        public string Ipv4 = "-";
        public string Gateway = "-";
        public string Dns = "-";
        public string Ipv6 = "none";
        public string TunIpv4 = "-";

        public static LocalInfo Get(string tunName)
        {
            LocalInfo li = new LocalInfo();
            try
            {
                NetworkInterface[] all = NetworkInterface.GetAllNetworkInterfaces();
                NetworkInterface phys = SpeedMeter.FindPhysical(all, tunName);
                if (phys != null)
                {
                    li.Adapter = phys.Name;
                    IPInterfaceProperties p = phys.GetIPProperties();
                    foreach (UnicastIPAddressInformation u in p.UnicastAddresses)
                    {
                        if (u.Address.AddressFamily == AddressFamily.InterNetwork && li.Ipv4 == "-")
                            li.Ipv4 = u.Address.ToString();
                        if (u.Address.AddressFamily == AddressFamily.InterNetworkV6
                            && !u.Address.IsIPv6LinkLocal && !u.Address.IsIPv6Teredo)
                            li.Ipv6 = "yes";
                    }
                    foreach (GatewayIPAddressInformation g in p.GatewayAddresses)
                    {
                        if (g.Address.AddressFamily == AddressFamily.InterNetwork
                            && !g.Address.Equals(IPAddress.Any) && li.Gateway == "-")
                            li.Gateway = g.Address.ToString();
                    }
                    List<string> dns = new List<string>();
                    foreach (IPAddress d in p.DnsAddresses)
                    {
                        if (d.AddressFamily == AddressFamily.InterNetwork) dns.Add(d.ToString());
                    }
                    if (dns.Count > 0) li.Dns = string.Join(", ", dns.ToArray());
                }
                foreach (NetworkInterface nic in all)
                {
                    if (!string.Equals(nic.Name, tunName, StringComparison.OrdinalIgnoreCase)) continue;
                    if (nic.OperationalStatus != OperationalStatus.Up) continue;
                    foreach (UnicastIPAddressInformation u in nic.GetIPProperties().UnicastAddresses)
                    {
                        if (u.Address.AddressFamily == AddressFamily.InterNetwork)
                        {
                            li.TunIpv4 = u.Address.ToString();
                            break;
                        }
                    }
                }
            }
            catch (Exception) { }
            return li;
        }
    }

    // ------------------------------------------------------------------
    // 5. Formatting
    // ------------------------------------------------------------------
    public static class Fmt
    {
        private static readonly string[] Units = new string[] { "B/s", "KB/s", "MB/s", "GB/s" };

        public static string Rate(double bytesPerSecond)
        {
            double v = bytesPerSecond < 0 ? 0 : bytesPerSecond;
            int i = 0;
            while (v >= 1024.0 && i < Units.Length - 1) { v /= 1024.0; i++; }
            string num = i == 0 ? v.ToString("0", CultureInfo.InvariantCulture)
                                : v.ToString("0.0", CultureInfo.InvariantCulture);
            return num + " " + Units[i];
        }

        public static string Bytes(long b)
        {
            string[] u = new string[] { "B", "KB", "MB", "GB", "TB" };
            double v = b < 0 ? 0 : b;
            int i = 0;
            while (v >= 1024.0 && i < u.Length - 1) { v /= 1024.0; i++; }
            return (i == 0 ? v.ToString("0", CultureInfo.InvariantCulture)
                           : v.ToString("0.0", CultureInfo.InvariantCulture)) + " " + u[i];
        }
    }
}
