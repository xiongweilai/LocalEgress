// Quality.cs — "is my upstream actually any good?"
//   ProxyProbe      : one end-to-end request THROUGH the upstream (SOCKS5 or HTTP CONNECT), classifying failures
//   UpstreamMonitor : samples every N seconds, keeps 24 h in memory, appends daily CSV files, prunes after 30 days
//   QualityStats    : uptime %, average / P95 latency, outage list
//   QualityPanel    : summary, 24 h timeline, outage list, export / copy report
// The probe connects to the upstream's local port directly (127.0.0.1:port), so it never goes through the TUN
// and can not loop. Only no-auth SOCKS5 / plain HTTP upstreams are probed (username/password is a follow-up).
// C# 5 / .NET Framework 4.8.

using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Drawing;
using System.Globalization;
using System.IO;
using System.Net;
using System.Net.Security;
using System.Net.Sockets;
using System.Security.Authentication;
using System.Security.Cryptography.X509Certificates;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading;
using System.Windows.Forms;

namespace LocalEgress.Ui
{
    // ------------------------------------------------------------------ probe

    public sealed class ProbeResult
    {
        public bool Ok;
        public long Ms;
        public string Stage = "ok";   // ok | port | handshake | remote
        public string Error;
    }

    internal sealed class ProbeException : Exception
    {
        public readonly string Stage;
        public ProbeException(string stage, string message) : base(message) { Stage = stage; }
    }

    public sealed class BandwidthResult
    {
        public bool Ok;
        public long Kbps;
        public long Bytes;
        public long Ms;
        public string Error;
    }

    public static class ProxyProbe
    {
        public static ProbeResult Probe(string type, string host, int port, string targetHost, int targetPort,
                                        string path, int timeoutMs)
        {
            ProbeResult r = new ProbeResult();
            Stopwatch sw = Stopwatch.StartNew();
            TcpClient tc = new TcpClient();
            try
            {
                try
                {
                    IAsyncResult ar = tc.BeginConnect(host, port, null, null);
                    if (!ar.AsyncWaitHandle.WaitOne(timeoutMs))
                        throw new ProbeException("port", "timed out connecting to the upstream port");
                    tc.EndConnect(ar);
                }
                catch (ProbeException) { throw; }
                catch (Exception ex) { throw new ProbeException("port", "the upstream port is unreachable: " + ex.Message); }

                tc.ReceiveTimeout = timeoutMs;
                tc.SendTimeout = timeoutMs;
                NetworkStream s = tc.GetStream();

                if (string.Equals(type, "socks5", StringComparison.OrdinalIgnoreCase))
                    Socks5Connect(s, targetHost, targetPort);
                else
                    HttpConnect(s, targetHost, targetPort);

                byte[] req = Encoding.ASCII.GetBytes("GET " + path + " HTTP/1.1\r\nHost: " + targetHost
                    + "\r\nUser-Agent: curl/8.0\r\nConnection: close\r\n\r\n");
                s.Write(req, 0, req.Length);
                string line = ReadLine(s);
                int code = StatusCode(line);
                if (code >= 200 && code < 400)
                {
                    r.Ok = true;
                    r.Stage = "ok";
                }
                else
                {
                    throw new ProbeException("remote", "unexpected answer from the target: " + (line ?? "no response"));
                }
            }
            catch (ProbeException pe)
            {
                r.Ok = false;
                r.Stage = pe.Stage;
                r.Error = pe.Message;
            }
            catch (Exception ex)
            {
                r.Ok = false;
                r.Stage = "remote";
                r.Error = ex.Message;
            }
            finally
            {
                tc.Close();
            }
            sw.Stop();
            r.Ms = sw.ElapsedMilliseconds;
            return r;
        }

        /// <summary>Read the exit IP through a no-auth SOCKS5/HTTP upstream. Returns "?" on failure.</summary>
        public static string GetExitIp(string type, string host, int port, int timeoutMs)
        {
            TcpClient tc = new TcpClient();
            NetworkStream s = null;
            try
            {
                IAsyncResult ar = tc.BeginConnect(host, port, null, null);
                if (!ar.AsyncWaitHandle.WaitOne(timeoutMs)) return "?";
                tc.EndConnect(ar);
                tc.ReceiveTimeout = timeoutMs;
                tc.SendTimeout = timeoutMs;
                s = tc.GetStream();
                if (string.Equals(type, "socks5", StringComparison.OrdinalIgnoreCase))
                    Socks5Connect(s, "api.ipify.org", 80);
                else
                    HttpConnect(s, "api.ipify.org", 80);

                byte[] req = Encoding.ASCII.GetBytes("GET / HTTP/1.1\r\nHost: api.ipify.org\r\nUser-Agent: LocalEgress/1.1\r\nConnection: close\r\n\r\n");
                s.Write(req, 0, req.Length);
                string line = ReadLine(s);
                if (StatusCode(line) < 200 || StatusCode(line) >= 400) return "?";
                for (int i = 0; i < 64; i++)
                {
                    string l = ReadLine(s);
                    if (string.IsNullOrEmpty(l)) break;
                }
                StringBuilder sb = new StringBuilder();
                byte[] buf = new byte[256];
                int total = 0;
                while (total < 128)
                {
                    int k;
                    try { k = s.Read(buf, 0, buf.Length); }
                    catch (IOException) { break; }
                    if (k <= 0) break;
                    sb.Append(Encoding.ASCII.GetString(buf, 0, k));
                    total += k;
                }
                string body = sb.ToString().Trim();
                int nl = body.IndexOfAny(new char[] { '\r', '\n' });
                if (nl >= 0) body = body.Substring(0, nl).Trim();
                if (body.Length > 0 && body.Length <= 64) return body;
                return "?";
            }
            catch { return "?"; }
            finally
            {
                try { if (s != null) s.Dispose(); } catch { }
                try { tc.Close(); } catch { }
            }
        }

        /// <summary>Download a bounded body THROUGH the upstream and report KB/s. Used by the quality page.</summary>
        public static BandwidthResult Measure(string type, string host, int port, string targetHost, int targetPort,
                                              string path, int bytes, int timeoutMs)
        {
            BandwidthResult r = new BandwidthResult();
            Stopwatch sw = Stopwatch.StartNew();
            TcpClient tc = new TcpClient();
            Stream st = null;
            try
            {
                IAsyncResult ar = tc.BeginConnect(host, port, null, null);
                if (!ar.AsyncWaitHandle.WaitOne(timeoutMs)) throw new ProbeException("port", "timed out connecting to the upstream port");
                tc.EndConnect(ar);
                tc.ReceiveTimeout = timeoutMs;
                tc.SendTimeout = timeoutMs;
                NetworkStream ns = tc.GetStream();
                if (string.Equals(type, "socks5", StringComparison.OrdinalIgnoreCase))
                    Socks5Connect(ns, targetHost, targetPort);
                else
                    HttpConnect(ns, targetHost, targetPort);

                if (targetPort == 443)
                {
                    SslStream ssl = new SslStream(ns, false);
                    ssl.AuthenticateAsClient(targetHost);
                    st = ssl;
                }
                else st = ns;
                st.ReadTimeout = timeoutMs;
                st.WriteTimeout = timeoutMs;

                byte[] req = Encoding.ASCII.GetBytes("GET " + path + " HTTP/1.1\r\nHost: " + targetHost
                    + "\r\nUser-Agent: LocalEgress/1.1\r\nAccept: */*\r\nConnection: close\r\n\r\n");
                st.Write(req, 0, req.Length);
                string line = ReadLine(st);
                int code = StatusCode(line);
                if (code < 200 || code >= 400) throw new ProbeException("remote", "unexpected answer from the target: " + (line ?? "no response"));
                for (int i = 0; i < 64; i++)
                {
                    string l = ReadLine(st);
                    if (string.IsNullOrEmpty(l)) break;
                }

                byte[] buf = new byte[16384];
                long total = 0;
                long started = sw.ElapsedMilliseconds;
                while (total < bytes)
                {
                    int k;
                    try { k = st.Read(buf, 0, buf.Length); }
                    catch (IOException) { break; }
                    if (k <= 0) break;
                    total += k;
                }
                long elapsed = Math.Max(1, sw.ElapsedMilliseconds - started);
                r.Bytes = total;
                r.Ms = elapsed;
                r.Kbps = (long)(total / 1024.0 * 1000.0 / elapsed);
                r.Ok = total > 0;
                if (!r.Ok) r.Error = "no data received";
            }
            catch (ProbeException pe) { r.Error = pe.Message; }
            catch (Exception ex) { r.Error = ex.Message; }
            finally
            {
                try { if (st != null) st.Dispose(); } catch (Exception) { }
                tc.Close();
            }
            sw.Stop();
            if (r.Ms == 0) r.Ms = sw.ElapsedMilliseconds;
            return r;
        }

        /// <summary>Async wrapper for UI buttons. The callback runs on a pool thread.</summary>
        public static void ProbeAsync(string type, string host, int port, Action<ProbeResult> done)
        {
            ThreadPool.QueueUserWorkItem(delegate(object o)
            {
                ProbeResult r = Probe(type, host, port, "cp.cloudflare.com", 80, "/generate_204", 6000);
                done(r);
            });
        }


        private static void Socks5Connect(NetworkStream s, string host, int port)
        {
            s.Write(new byte[] { 5, 1, 0 }, 0, 3);
            byte[] b = ReadExact(s, 2);
            if (b[0] != 5 || b[1] != 0)
                throw new ProbeException("handshake", "the SOCKS5 handshake failed (authentication required, or not SOCKS5)");

            byte[] hostBytes = Encoding.ASCII.GetBytes(host);
            List<byte> req = new List<byte>();
            req.Add(5); req.Add(1); req.Add(0); req.Add(3);
            req.Add((byte)hostBytes.Length);
            req.AddRange(hostBytes);
            req.Add((byte)(port >> 8));
            req.Add((byte)(port & 0xFF));
            byte[] arr = req.ToArray();
            s.Write(arr, 0, arr.Length);

            byte[] h = ReadExact(s, 4);
            if (h[1] != 0)
                throw new ProbeException("remote", "the upstream could not reach the target (SOCKS5 code " + h[1].ToString(CultureInfo.InvariantCulture) + ")");
            int len;
            if (h[3] == 1) len = 4;
            else if (h[3] == 4) len = 16;
            else len = ReadExact(s, 1)[0];
            ReadExact(s, len + 2);
        }

        private static void HttpConnect(NetworkStream s, string host, int port)
        {
            string target = host + ":" + port.ToString(CultureInfo.InvariantCulture);
            byte[] req = Encoding.ASCII.GetBytes("CONNECT " + target + " HTTP/1.1\r\nHost: " + target + "\r\n\r\n");
            s.Write(req, 0, req.Length);
            string first = ReadLine(s);
            int code = StatusCode(first);
            for (int i = 0; i < 64; i++)
            {
                string l = ReadLine(s);
                if (string.IsNullOrEmpty(l)) break;
            }
            if (code == 407) throw new ProbeException("handshake", "the HTTP proxy wants authentication");
            if (code != 200)
                throw new ProbeException(code == 0 ? "handshake" : "remote",
                    "HTTP proxy answered " + (code == 0 ? "with an invalid response" : code.ToString(CultureInfo.InvariantCulture)));
        }

        private static byte[] ReadExact(NetworkStream s, int n)
        {
            byte[] buf = new byte[n];
            int got = 0;
            try
            {
                while (got < n)
                {
                    int k = s.Read(buf, got, n - got);
                    if (k <= 0) throw new ProbeException("remote", "the upstream closed the connection");
                    got += k;
                }
            }
            catch (IOException)
            {
                throw new ProbeException("remote", "the upstream did not answer in time");
            }
            return buf;
        }

        private static string ReadLine(Stream s)
        {
            StringBuilder sb = new StringBuilder();
            try
            {
                for (int i = 0; i < 1024; i++)
                {
                    int b = s.ReadByte();
                    if (b < 0) break;
                    if (b == '\n') break;
                    if (b != '\r') sb.Append((char)b);
                }
            }
            catch (IOException)
            {
                throw new ProbeException("remote", "the upstream did not answer in time");
            }
            return sb.ToString();
        }

        private static int StatusCode(string line)
        {
            if (string.IsNullOrEmpty(line)) return 0;
            string[] p = line.Split(' ');
            int code;
            if (p.Length >= 2 && int.TryParse(p[1], out code)) return code;
            return 0;
        }
    }

    // ------------------------------------------------------------------ monitor

    public sealed class QualitySample
    {
        public long T;          // UTC ticks
        public bool Ok;
        public int Ms;
        public string Stage;    // ok | port | handshake | remote
    }

    public sealed class UpstreamMonitor : IDisposable
    {
        // Set before Start(); Reconfigure() may change the target later.
        public string Type = "socks5";
        public string Host = "127.0.0.1";
        public int Port = 11808;
        public string TargetHost = "cp.cloudflare.com";
        public string TargetPath = "/generate_204";
        public int IntervalSec = 30;
        public int TimeoutMs = 5000;
        public int BandwidthEverySec = 300;

        private readonly string _dir;
        private readonly object _lock = new object();
        private readonly List<QualitySample> _ring = new List<QualitySample>();
        private System.Threading.Timer _timer;
        private System.Threading.Timer _bwTimer;
        private int _busy;
        private int _bwBusy;
        private long _bwAt, _bwKbps, _bwBytes;
        private int _bwMs;
        private string _bwError;
        private DateTime _lastCleanup = DateTime.MinValue;

        public UpstreamMonitor(string dataDir) { _dir = dataDir; }

        public string Describe()
        {
            return Type + " " + Host + ":" + Port.ToString(CultureInfo.InvariantCulture);
        }

        public void Reconfigure(string type, string host, int port)
        {
            Type = type;
            Host = host;
            Port = port;
        }

        public void Start()
        {
            if (_timer != null) return;
            LoadHistory();
            int period = Math.Max(5, IntervalSec) * 1000;
            _timer = new System.Threading.Timer(new TimerCallback(Tick), null, 2000, period);
            int bwPeriod = Math.Max(60, BandwidthEverySec) * 1000;
            _bwTimer = new System.Threading.Timer(new TimerCallback(BandwidthTick), null, 20000, bwPeriod);
        }

        public void Dispose()
        {
            System.Threading.Timer t = _timer;
            _timer = null;
            if (t != null) t.Dispose();
            System.Threading.Timer b = _bwTimer;
            _bwTimer = null;
            if (b != null) b.Dispose();
        }

        public string BandwidthText()
        {
            lock (_lock)
            {
                if (_bwAt == 0) return "pending (every 5 minutes)";
                if (!string.IsNullOrEmpty(_bwError)) return "failed: " + _bwError;
                if (_bwKbps >= 1024) return (_bwKbps / 1024.0).ToString("0.0", CultureInfo.InvariantCulture) + " MB/s";
                return _bwKbps.ToString(CultureInfo.InvariantCulture) + " KB/s";
            }
        }

        private void BandwidthTick(object state)
        {
            if (Interlocked.Exchange(ref _bwBusy, 1) == 1) return;
            try
            {
                BandwidthResult br = ProxyProbe.Measure(Type, Host, Port, "speed.cloudflare.com", 443,
                    "/__down?bytes=1048576", 1048576, 25000);
                long now = DateTime.UtcNow.Ticks;
                lock (_lock)
                {
                    _bwAt = now;
                    _bwKbps = br.Kbps;
                    _bwBytes = br.Bytes;
                    _bwMs = (int)Math.Min(br.Ms, int.MaxValue);
                    _bwError = br.Ok ? null : (br.Error == null ? "unknown error" : br.Error);
                }
                AppendBandwidth(now, br);
            }
            catch (Exception) { }
            finally { Interlocked.Exchange(ref _bwBusy, 0); }
        }

        private void AppendBandwidth(long utcTicks, BandwidthResult br)
        {
            try
            {
                Directory.CreateDirectory(_dir);
                DateTime local = new DateTime(utcTicks, DateTimeKind.Utc).ToLocalTime();
                string f = Path.Combine(_dir, "upstream-bandwidth-" + local.ToString("yyyyMMdd", CultureInfo.InvariantCulture) + ".csv");
                string line = local.ToString("yyyy-MM-dd HH:mm:ss", CultureInfo.InvariantCulture) + ","
                    + br.Kbps.ToString(CultureInfo.InvariantCulture) + "," + br.Ms.ToString(CultureInfo.InvariantCulture)
                    + "," + br.Bytes.ToString(CultureInfo.InvariantCulture) + ","
                    + (br.Ok ? "ok" : (br.Error == null ? "err" : br.Error.Replace(",", " "))) + "\r\n";
                File.AppendAllText(f, line, new UTF8Encoding(false));
            }
            catch (Exception) { }
        }

        public QualitySample[] Snapshot()
        {
            lock (_lock) { return _ring.ToArray(); }
        }

        private void Tick(object state)
        {
            if (Interlocked.Exchange(ref _busy, 1) == 1) return;
            try
            {
                ProbeResult pr = ProxyProbe.Probe(Type, Host, Port, TargetHost, 80, TargetPath, TimeoutMs);
                QualitySample s = new QualitySample();
                s.T = DateTime.UtcNow.Ticks;
                s.Ok = pr.Ok;
                s.Ms = (int)Math.Min(pr.Ms, (long)int.MaxValue);
                s.Stage = pr.Ok ? "ok" : (pr.Stage ?? "remote");
                Add(s);
                Append(s);
                Cleanup();
            }
            catch (Exception) { }
            finally { Interlocked.Exchange(ref _busy, 0); }
        }

        private void Add(QualitySample s)
        {
            long cutoff = DateTime.UtcNow.AddHours(-24).Ticks;
            lock (_lock)
            {
                _ring.Add(s);
                while (_ring.Count > 0 && _ring[0].T < cutoff) _ring.RemoveAt(0);
            }
        }

        private string FileFor(DateTime local)
        {
            return Path.Combine(_dir, "upstream-quality-" + local.ToString("yyyyMMdd", CultureInfo.InvariantCulture) + ".csv");
        }

        private void Append(QualitySample s)
        {
            try
            {
                Directory.CreateDirectory(_dir);
                DateTime local = new DateTime(s.T, DateTimeKind.Utc).ToLocalTime();
                string line = local.ToString("yyyy-MM-dd HH:mm:ss", CultureInfo.InvariantCulture) + ","
                    + (s.Ok ? "1" : "0") + "," + s.Ms.ToString(CultureInfo.InvariantCulture) + "," + s.Stage + "\r\n";
                File.AppendAllText(FileFor(local), line, new UTF8Encoding(false));
            }
            catch (Exception) { }
        }

        private void LoadHistory()
        {
            try
            {
                long cutoff = DateTime.UtcNow.AddHours(-24).Ticks;
                List<QualitySample> loaded = new List<QualitySample>();
                DateTime now = DateTime.Now;
                string[] files = new string[] { FileFor(now.AddDays(-1)), FileFor(now) };
                foreach (string f in files)
                {
                    if (!File.Exists(f)) continue;
                    foreach (string line in File.ReadAllLines(f))
                    {
                        string[] p = line.Split(',');
                        if (p.Length < 4) continue;
                        DateTime t;
                        if (!DateTime.TryParseExact(p[0], "yyyy-MM-dd HH:mm:ss", CultureInfo.InvariantCulture,
                                                    DateTimeStyles.AssumeLocal, out t)) continue;
                        long ticks = t.ToUniversalTime().Ticks;
                        if (ticks < cutoff) continue;
                        int ms;
                        int.TryParse(p[2], out ms);
                        QualitySample s = new QualitySample();
                        s.T = ticks;
                        s.Ok = p[1] == "1";
                        s.Ms = ms;
                        s.Stage = p[3].Trim();
                        loaded.Add(s);
                    }
                }
                loaded.Sort(delegate(QualitySample a, QualitySample b) { return a.T.CompareTo(b.T); });
                lock (_lock) { _ring.InsertRange(0, loaded); }
            }
            catch (Exception) { }
        }

        private void Cleanup()
        {
            if ((DateTime.Now - _lastCleanup).TotalMinutes < 60) return;
            _lastCleanup = DateTime.Now;
            try
            {
                foreach (string f in Directory.GetFiles(_dir, "upstream-quality-*.csv"))
                {
                    if ((DateTime.Now - File.GetLastWriteTime(f)).TotalDays > 30) File.Delete(f);
                }
                foreach (string f in Directory.GetFiles(_dir, "upstream-bandwidth-*.csv"))
                {
                    if ((DateTime.Now - File.GetLastWriteTime(f)).TotalDays > 30) File.Delete(f);
                }
            }
            catch (Exception) { }
        }
    }

    // ------------------------------------------------------------------ stats and report

    public sealed class Outage
    {
        public DateTime Start;
        public DateTime End;
        public int Samples;
        public string Stage;
        public bool Ongoing;
        public TimeSpan Duration { get { return End - Start; } }
    }

    public sealed class QualityStats
    {
        public int Total;
        public int Ok;
        public int Blips;           // single failed samples (not counted as outages)
        public double UptimePct;
        public int AvgMs;
        public int P95Ms;
        public DateTime From;
        public DateTime To;
        public List<Outage> Outages = new List<Outage>();

        private static DateTime ToLocal(long ticks)
        {
            return new DateTime(ticks, DateTimeKind.Utc).ToLocalTime();
        }

        /// <summary>An outage = 2 or more consecutive failed samples.</summary>
        public static QualityStats Compute(QualitySample[] samples)
        {
            QualityStats st = new QualityStats();
            st.Total = samples.Length;
            if (samples.Length == 0) return st;
            st.From = ToLocal(samples[0].T);
            st.To = ToLocal(samples[samples.Length - 1].T);

            List<int> lat = new List<int>();
            int run = 0;
            int runStart = 0;
            Dictionary<string, int> stages = new Dictionary<string, int>();

            for (int i = 0; i <= samples.Length; i++)
            {
                bool failed = i < samples.Length && !samples[i].Ok;
                if (i < samples.Length && samples[i].Ok)
                {
                    st.Ok++;
                    lat.Add(samples[i].Ms);
                }
                if (failed)
                {
                    if (run == 0)
                    {
                        runStart = i;
                        stages.Clear();
                    }
                    run++;
                    string key = samples[i].Stage ?? "remote";
                    int c;
                    stages.TryGetValue(key, out c);
                    stages[key] = c + 1;
                }
                else if (run > 0)
                {
                    if (run >= 2)
                    {
                        Outage o = new Outage();
                        o.Start = ToLocal(samples[runStart].T);
                        o.Samples = run;
                        o.Ongoing = (i == samples.Length);
                        o.End = o.Ongoing ? DateTime.Now : ToLocal(samples[i].T);
                        o.Stage = Dominant(stages);
                        st.Outages.Add(o);
                    }
                    else
                    {
                        st.Blips++;
                    }
                    run = 0;
                }
            }

            st.UptimePct = st.Total > 0 ? st.Ok * 100.0 / st.Total : 0;
            if (lat.Count > 0)
            {
                long sum = 0;
                foreach (int v in lat) sum += v;
                st.AvgMs = (int)(sum / lat.Count);
                lat.Sort();
                int idx = (int)Math.Ceiling(0.95 * lat.Count) - 1;
                if (idx < 0) idx = 0;
                st.P95Ms = lat[idx];
            }
            return st;
        }

        private static string Dominant(Dictionary<string, int> d)
        {
            string best = "remote";
            int max = -1;
            foreach (KeyValuePair<string, int> kv in d)
            {
                if (kv.Value > max) { max = kv.Value; best = kv.Key; }
            }
            return best;
        }

        public static string StageText(string stage)
        {
            switch (stage)
            {
                case "port": return "the local proxy port is unreachable (the program is not running or not listening)";
                case "handshake": return "the upstream rejected the request (authentication or protocol)";
                case "remote": return "outbound failed (the proxy runs, but its upstream line cannot reach the internet)";
                default: return "OK";
            }
        }

        public static string FormatDuration(TimeSpan t)
        {
            if (t.TotalHours >= 1)
                return ((int)t.TotalHours).ToString(CultureInfo.InvariantCulture) + " h " + t.Minutes.ToString(CultureInfo.InvariantCulture) + " min";
            if (t.TotalMinutes >= 1)
                return t.Minutes.ToString(CultureInfo.InvariantCulture) + " min " + t.Seconds.ToString(CultureInfo.InvariantCulture) + " s";
            return ((int)t.TotalSeconds).ToString(CultureInfo.InvariantCulture) + " s";
        }

        public string Summary()
        {
            if (Total == 0) return "no data yet";
            return "uptime over the last 24 h " + UptimePct.ToString("0.0", CultureInfo.InvariantCulture) + "%"
                + ", average " + AvgMs.ToString(CultureInfo.InvariantCulture) + " ms"
                + ", " + Outages.Count.ToString(CultureInfo.InvariantCulture) + " outages"
                + ", " + Blips.ToString(CultureInfo.InvariantCulture) + " single-probe failures";
        }

        public string BuildReport(string upstreamDesc, string targetHost, int intervalSec)
        {
            StringBuilder sb = new StringBuilder();
            string nl = "\r\n";
            sb.Append("LocalEgress upstream quality report").Append(nl);
            sb.Append("Generated: ").Append(DateTime.Now.ToString("yyyy-MM-dd HH:mm:ss", CultureInfo.InvariantCulture)).Append(nl);
            if (Total > 0)
                sb.Append("Window: ").Append(From.ToString("yyyy-MM-dd HH:mm", CultureInfo.InvariantCulture))
                  .Append(" to ").Append(To.ToString("yyyy-MM-dd HH:mm", CultureInfo.InvariantCulture))
                  .Append(" (").Append(Total.ToString(CultureInfo.InvariantCulture)).Append(" probes)").Append(nl);
            sb.Append("Method: every ").Append(intervalSec.ToString(CultureInfo.InvariantCulture))
              .Append(" s, one HTTP request through the local upstream proxy (").Append(upstreamDesc).Append(") to ").Append(targetHost)
              .Append(", recording success and latency.").Append(nl);
            sb.Append("Failure classes:").Append(nl);
            sb.Append("  - port: the local proxy is not running or not listening.").Append(nl);
            sb.Append("  - handshake: the proxy refused the request.").Append(nl);
            sb.Append("  - remote: the proxy runs, but its upstream line cannot reach the internet.").Append(nl).Append(nl);
            sb.Append("Summary").Append(nl);
            sb.Append("  uptime: ").Append(UptimePct.ToString("0.0", CultureInfo.InvariantCulture)).Append("%").Append(nl);
            sb.Append("  average: ").Append(AvgMs.ToString(CultureInfo.InvariantCulture)).Append(" ms; P95: ")
              .Append(P95Ms.ToString(CultureInfo.InvariantCulture)).Append(" ms").Append(nl);
            sb.Append("  outages (2 or more failures in a row): ").Append(Outages.Count.ToString(CultureInfo.InvariantCulture))
              .Append("; single-probe failures: ").Append(Blips.ToString(CultureInfo.InvariantCulture)).Append(nl).Append(nl);
            sb.Append("Outage log").Append(nl);
            if (Outages.Count == 0) sb.Append("  none").Append(nl);
            for (int i = 0; i < Outages.Count; i++)
            {
                Outage o = Outages[i];
                sb.Append("  ").Append((i + 1).ToString(CultureInfo.InvariantCulture)).Append(". ")
                  .Append(o.Start.ToString("MM-dd HH:mm:ss", CultureInfo.InvariantCulture))
                  .Append(" from ").Append(FormatDuration(o.Duration)).Append(o.Ongoing ? " (still ongoing)" : "")
                  .Append(", cause: ").Append(StageText(o.Stage)).Append(nl);
            }
            sb.Append(nl).Append("Note: this report is written by the local program; the raw rows are upstream-quality-*.csv under data.").Append(nl);
            return sb.ToString();
        }
    }

    // ------------------------------------------------------------------ UI

    internal sealed class TimelineBar : Control
    {
        private QualitySample[] _samples = new QualitySample[0];

        public TimelineBar()
        {
            SetStyle(ControlStyles.AllPaintingInWmPaint | ControlStyles.UserPaint
                     | ControlStyles.OptimizedDoubleBuffer | ControlStyles.ResizeRedraw, true);
            BackColor = Color.White;
        }

        public void SetData(QualitySample[] s)
        {
            _samples = s ?? new QualitySample[0];
            Invalidate();
        }

        protected override void OnPaint(PaintEventArgs e)
        {
            Graphics g = e.Graphics;
            g.Clear(BackColor);
            const int n = 96;                // 96 buckets of 15 minutes
            int[] ok = new int[n];
            int[] fail = new int[n];
            DateTime from = DateTime.Now.AddHours(-24);
            foreach (QualitySample s in _samples)
            {
                DateTime t = new DateTime(s.T, DateTimeKind.Utc).ToLocalTime();
                double off = (t - from).TotalSeconds;
                if (off < 0 || off >= 86400) continue;
                int b = (int)(off / 900.0);
                if (b >= n) b = n - 1;
                if (s.Ok) ok[b]++; else fail[b]++;
            }

            int labelH = Font.Height + 2;
            int barH = Height - labelH - 2;
            float w = (Width - 2) / (float)n;
            for (int i = 0; i < n; i++)
            {
                Color c;
                if (ok[i] + fail[i] == 0) c = Color.FromArgb(230, 230, 230);
                else if (fail[i] == 0) c = Theme.Good;
                else if (ok[i] == 0) c = Theme.Bad;
                else c = Theme.Warn;
                using (Brush b = new SolidBrush(c))
                {
                    g.FillRectangle(b, 1 + i * w, 1, Math.Max(1f, w - 1f), barH);
                }
            }
            using (Brush tb = new SolidBrush(Theme.Muted))
            {
                g.DrawString("24 h ago", Font, tb, 0, barH + 3);
                SizeF sz = g.MeasureString("now", Font);
                g.DrawString("now", Font, tb, Width - sz.Width, barH + 3);
                string mid = "12 h ago";
                SizeF ms = g.MeasureString(mid, Font);
                g.DrawString(mid, Font, tb, (Width - ms.Width) / 2f, barH + 3);
            }
        }
    }

    public sealed class QualityPanel : UserControl
    {
        private readonly UpstreamMonitor _mon;
        private readonly System.Windows.Forms.Timer _timer;
        private Label _uptime, _avg, _p95, _outages, _bw, _note;
        private TimelineBar _bar;
        private ListView _list;
        private QualityStats _last;

        public QualityPanel(UpstreamMonitor monitor)
        {
            _mon = monitor;
            Padding = new Padding(16);

            TableLayoutPanel root = new TableLayoutPanel();
            root.Dock = DockStyle.Fill;
            root.ColumnCount = 1;
            root.ColumnStyles.Add(new ColumnStyle(SizeType.Percent, 100f));

            FlowLayoutPanel stats = new FlowLayoutPanel();
            stats.AutoSize = true;
            stats.Dock = DockStyle.Fill;
            stats.Controls.Add(MakeStat("Uptime (24 h)", out _uptime));
            stats.Controls.Add(MakeStat("Average latency", out _avg));
            stats.Controls.Add(MakeStat("P95 latency", out _p95));
            stats.Controls.Add(MakeStat("Outages", out _outages));
            stats.Controls.Add(MakeStat("Download (1 MB)", out _bw));
            root.Controls.Add(stats, 0, 0);

            _bar = new TimelineBar();
            _bar.Height = 48;
            _bar.Dock = DockStyle.Fill;
            _bar.Margin = new Padding(0, 8, 0, 8);
            root.Controls.Add(_bar, 0, 1);

            _list = Theme.MakeList("Started", "Duration", "Cause");
            _list.Columns[0].Width = 150;
            _list.Columns[1].Width = 120;
            _list.Columns[2].Width = 420;
            _list.Height = 180;
            root.Controls.Add(_list, 0, 2);

            FlowLayoutPanel buttons = new FlowLayoutPanel();
            buttons.AutoSize = true;
            buttons.Dock = DockStyle.Fill;
            Button export = new Button();
            export.Text = "Export report...";
            export.Width = 110;
            export.Height = 30;
            export.Click += delegate(object s, EventArgs e) { Export(); };
            Button copy = new Button();
            copy.Text = "Copy summary";
            copy.Width = 90;
            copy.Height = 30;
            copy.Click += delegate(object s, EventArgs e) { CopySummary(); };
            buttons.Controls.Add(export);
            buttons.Controls.Add(copy);
            root.Controls.Add(buttons, 0, 3);

            _note = new Label();
            _note.AutoSize = true;
            _note.ForeColor = Theme.Muted;
            _note.Margin = new Padding(0, 8, 0, 0);
            root.Controls.Add(_note, 0, 4);

            root.RowStyles.Add(new RowStyle(SizeType.AutoSize));
            root.RowStyles.Add(new RowStyle(SizeType.Absolute, 56f));
            root.RowStyles.Add(new RowStyle(SizeType.Percent, 100f));
            root.RowStyles.Add(new RowStyle(SizeType.AutoSize));
            root.RowStyles.Add(new RowStyle(SizeType.AutoSize));
            Controls.Add(root);

            _timer = new System.Windows.Forms.Timer();
            _timer.Interval = 5000;
            _timer.Tick += delegate(object s, EventArgs e) { if (Visible) RefreshView(); };
        }

        private Control MakeStat(string caption, out Label value)
        {
            Panel p = new Panel();
            p.Width = 150;
            p.Height = 56;
            p.Margin = new Padding(0, 0, 12, 0);
            Label cap = new Label();
            cap.Text = caption;
            cap.ForeColor = Theme.Muted;
            cap.Dock = DockStyle.Top;
            cap.Height = 20;
            Label val = new Label();
            val.Text = "-";
            val.Dock = DockStyle.Fill;
            val.Font = new Font(SystemFonts.MessageBoxFont.FontFamily, 15f, FontStyle.Bold);
            val.TextAlign = ContentAlignment.MiddleLeft;
            p.Controls.Add(val);
            p.Controls.Add(cap);
            value = val;
            return p;
        }

        public void Start()
        {
            _timer.Start();
            RefreshView();
        }

        public void Stop() { _timer.Stop(); }

        public void RefreshView()
        {
            QualitySample[] samples = _mon.Snapshot();
            QualityStats st = QualityStats.Compute(samples);
            _last = st;
            _bar.SetData(samples);

            if (st.Total == 0)
            {
                _uptime.Text = "-";
                _avg.Text = "-";
                _p95.Text = "-";
                _outages.Text = "-";
            }
            else
            {
                _uptime.Text = st.UptimePct.ToString("0.0", CultureInfo.InvariantCulture) + "%";
                _uptime.ForeColor = st.UptimePct >= 99 ? Theme.Good : (st.UptimePct >= 95 ? Theme.Warn : Theme.Bad);
                _avg.Text = st.AvgMs.ToString(CultureInfo.InvariantCulture) + " ms";
                _p95.Text = st.P95Ms.ToString(CultureInfo.InvariantCulture) + " ms";
                _outages.Text = st.Outages.Count.ToString(CultureInfo.InvariantCulture);
                _outages.ForeColor = st.Outages.Count == 0 ? Theme.Good : Theme.Warn;
            }

            _list.BeginUpdate();
            _list.Items.Clear();
            for (int i = st.Outages.Count - 1; i >= 0; i--)
            {
                Outage o = st.Outages[i];
                ListViewItem it = new ListViewItem(o.Start.ToString("MM-dd HH:mm:ss", CultureInfo.InvariantCulture));
                it.SubItems.Add(QualityStats.FormatDuration(o.Duration) + (o.Ongoing ? " (ongoing)" : ""));
                it.SubItems.Add(QualityStats.StageText(o.Stage));
                _list.Items.Add(it);
            }
            _list.EndUpdate();

            string bt = _mon.BandwidthText();
            _bw.Text = bt;
            _bw.ForeColor = bt.StartsWith("failed", StringComparison.Ordinal) ? Theme.Bad
                          : (bt.StartsWith("pending", StringComparison.Ordinal) ? Theme.Muted : Theme.Good);

            _note.Text = "Probe: every " + _mon.IntervalSec.ToString(CultureInfo.InvariantCulture) + " s through the upstream ("
                + _mon.Describe() + ") to " + _mon.TargetHost + "; green=ok, yellow=partly failing, red=all failing, grey=no data."
                + " Bandwidth: a 1 MB download through the upstream every " + Math.Max(60, _mon.BandwidthEverySec).ToString(CultureInfo.InvariantCulture)
                + " s.";
        }

        private void Export()
        {
            if (_last == null) RefreshView();
            SaveFileDialog dlg = new SaveFileDialog();
            dlg.Filter = "Text files (*.txt)|*.txt";
            dlg.FileName = "LocalEgress-upstream-report-" + DateTime.Now.ToString("yyyyMMdd", CultureInfo.InvariantCulture) + ".txt";
            if (dlg.ShowDialog(this) != DialogResult.OK) return;
            try
            {
                string text = _last.BuildReport(_mon.Describe(), _mon.TargetHost, _mon.IntervalSec);
                text += "\r\nBandwidth (latest): " + _mon.BandwidthText() + "; sampled every "
                    + Math.Max(60, _mon.BandwidthEverySec).ToString(CultureInfo.InvariantCulture) + " s.\r\n";
                File.WriteAllText(dlg.FileName, text, new UTF8Encoding(true));
            }
            catch (Exception ex)
            {
                MessageBox.Show(this, "Export failed: " + ex.Message, "LocalEgress");
            }
        }

        private void CopySummary()
        {
            if (_last == null) RefreshView();
            try { Clipboard.SetText(_last.Summary()); }
            catch (Exception) { }
        }

        protected override void Dispose(bool disposing)
        {
            if (disposing && _timer != null) _timer.Dispose();
            base.Dispose(disposing);
        }
    }

    // ------------------------------------------------------------------
    // GeoLookup: "which country does this exit IP belong to?" — an estimate, cheaply.
    //   * Key-free, plain-text/JSON endpoints only, tried in order until one answers.
    //   * Short timeouts (2.5 s by default) and silent failure: the overview keeps showing the IP
    //     and simply omits the label, so a blocked geo endpoint never looks like a broken proxy.
    //   * One lookup per *IP*, cached in-process; a failed IP is not retried for 30 minutes, so a
    //     60-second IP refresh cannot turn into a request storm against a free service.
    //   * The result is a registration/geo estimate, not the device's physical location: callers must
    //     label it as an estimate and name the source.
    // ------------------------------------------------------------------
    public sealed class GeoResult
    {
        public bool Ok;
        public string Code = "";      // ISO-3166-1 alpha-2, upper case
        public string Source = "";    // host that answered, for the "estimate" caption
        public string Error = "";
    }

    public static class GeoLookup
    {
        private static readonly object Gate = new object();
        private static readonly Dictionary<string, GeoResult> Cache = new Dictionary<string, GeoResult>(StringComparer.OrdinalIgnoreCase);
        private static readonly Dictionary<string, DateTime> FailedAt = new Dictionary<string, DateTime>(StringComparer.OrdinalIgnoreCase);
        private const int FailedRetryMinutes = 30;

        public static void QueryAsync(string ip, int timeoutMs, Action<GeoResult> done)
        {
            if (string.IsNullOrEmpty(ip) || done == null) return;
            GeoResult cached = GetCached(ip);
            if (cached != null) { done(cached); return; }
            if (timeoutMs < 1000) timeoutMs = 2500;

            ThreadPool.QueueUserWorkItem(delegate(object o)
            {
                GeoResult r = Lookup(ip, timeoutMs);
                done(r);
            });
        }

        private static GeoResult GetCached(string ip)
        {
            lock (Gate)
            {
                GeoResult r;
                if (Cache.TryGetValue(ip, out r) && r.Ok) return r;
                DateTime when;
                if (FailedAt.TryGetValue(ip, out when) && (DateTime.UtcNow - when).TotalMinutes < FailedRetryMinutes)
                    return new GeoResult { Ok = false, Error = "skipped (recent failure)" };
                return null;
            }
        }

        private static void Remember(string ip, GeoResult r)
        {
            lock (Gate)
            {
                if (r.Ok) { Cache[ip] = r; FailedAt.Remove(ip); }
                else FailedAt[ip] = DateTime.UtcNow;
            }
        }

        private static GeoResult Lookup(string ip, int timeoutMs)
        {
            GeoResult r = new GeoResult();
            // api.country.is: tiny JSON, no key, HTTPS.
            r = Try("https://api.country.is/" + ip, "api.country.is", "\"country\"\\s*:\\s*\"([A-Za-z]{2})\"", timeoutMs);
            if (r.Ok) { Remember(ip, r); return r; }
            // ip-api.com: free tier is HTTP only; fields= keeps the body to a few bytes.
            r = Try("http://ip-api.com/json/" + ip + "?fields=countryCode", "ip-api.com", "\"countryCode\"\\s*:\\s*\"([A-Za-z]{2})\"", timeoutMs);
            if (r.Ok) { Remember(ip, r); return r; }
            // ipapi.co: plain two-letter body.
            r = Try("https://ipapi.co/" + ip + "/country/", "ipapi.co", "^\\s*([A-Za-z]{2})\\s*$", timeoutMs);
            Remember(ip, r);
            return r;
        }

        private static GeoResult Try(string url, string source, string pattern, int timeoutMs)
        {
            GeoResult r = new GeoResult();
            try
            {
                HttpWebRequest req = (HttpWebRequest)WebRequest.Create(url);
                req.Method = "GET";
                req.Timeout = timeoutMs;
                req.ReadWriteTimeout = timeoutMs;
                req.KeepAlive = false;
                req.UserAgent = "LocalEgress/1.1";
                req.AutomaticDecompression = DecompressionMethods.GZip | DecompressionMethods.Deflate;
                string body;
                using (HttpWebResponse resp = (HttpWebResponse)req.GetResponse())
                {
                    if ((int)resp.StatusCode < 200 || (int)resp.StatusCode >= 300)
                    {
                        r.Error = source + " HTTP " + (int)resp.StatusCode;
                        return r;
                    }
                    using (StreamReader rd = new StreamReader(resp.GetResponseStream(), Encoding.ASCII))
                    {
                        char[] buf = new char[512];
                        int n = rd.Read(buf, 0, buf.Length);
                        body = n > 0 ? new string(buf, 0, n) : "";
                    }
                }
                Match m = Regex.Match(body, pattern, RegexOptions.IgnoreCase | RegexOptions.Multiline);
                if (!m.Success) { r.Error = source + " unrecognised response"; return r; }
                string code = m.Groups[1].Value.Trim().ToUpperInvariant();
                if (code.Length != 2 || !char.IsLetter(code[0]) || !char.IsLetter(code[1]))
                {
                    r.Error = source + " invalid country code";
                    return r;
                }
                r.Ok = true;
                r.Code = code;
                r.Source = source;
                return r;
            }
            catch (Exception ex)
            {
                r.Error = source + ": " + ex.Message;
                return r;
            }
        }

        /// <summary>Chinese short name for a country code; falls back to the code itself.</summary>
        public static string CountryName(string code)
        {
            switch ((code ?? "").ToUpperInvariant())
            {
                case "SG": return "Singapore";
                case "US": return "United States";
                case "JP": return "Japan";
                case "HK": return "Hong Kong";
                case "TW": return "Taiwan";
                case "MO": return "Macau";
                case "KR": return "South Korea";
                case "GB": return "United Kingdom";
                case "DE": return "Germany";
                case "FR": return "France";
                case "NL": return "Netherlands";
                case "CA": return "Canada";
                case "AU": return "Australia";
                case "NZ": return "New Zealand";
                case "RU": return "Russia";
                case "IN": return "India";
                case "BR": return "Brazil";
                case "TR": return "Turkey";
                case "AE": return "United Arab Emirates";
                case "SA": return "Saudi Arabia";
                case "MY": return "Malaysia";
                case "TH": return "Thailand";
                case "VN": return "Vietnam";
                case "PH": return "Philippines";
                case "ID": return "Indonesia";
                case "IT": return "Italy";
                case "ES": return "Spain";
                case "SE": return "Sweden";
                case "CH": return "Switzerland";
                case "PL": return "Poland";
                case "UA": return "Ukraine";
                case "AR": return "Argentina";
                case "MX": return "Mexico";
                case "ZA": return "South Africa";
                case "IE": return "Ireland";
                case "FI": return "Finland";
                case "NO": return "Norway";
                case "DK": return "Denmark";
                case "AT": return "Austria";
                case "CZ": return "Czechia";
                case "PT": return "Portugal";
                case "RO": return "Romania";
                case "IL": return "Israel";
                case "EG": return "Egypt";
                case "NG": return "Nigeria";
                case "PK": return "Pakistan";
                case "KH": return "Cambodia";
                case "MN": return "Mongolia";
                case "KZ": return "Kazakhstan";
                case "CL": return "Chile";
                default: return (code ?? "").ToUpperInvariant();
            }
        }
    }
}
