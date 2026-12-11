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
using System.Net.Security;
using System.Net.Sockets;
using System.Security.Authentication;
using System.Security.Cryptography.X509Certificates;
using System.Text;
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
                        throw new ProbeException("port", "连接上游端口超时");
                    tc.EndConnect(ar);
                }
                catch (ProbeException) { throw; }
                catch (Exception ex) { throw new ProbeException("port", "上游端口不通：" + ex.Message); }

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
                    throw new ProbeException("remote", "目标返回异常：" + (line ?? "无响应"));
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
                if (!ar.AsyncWaitHandle.WaitOne(timeoutMs)) throw new ProbeException("port", "连接上游端口超时");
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
                if (code < 200 || code >= 400) throw new ProbeException("remote", "目标返回异常：" + (line ?? "无响应"));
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
                if (!r.Ok) r.Error = "未收到数据";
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
                throw new ProbeException("handshake", "SOCKS5 握手失败（需要认证或不是 SOCKS5）");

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
                throw new ProbeException("remote", "上游无法连接目标（SOCKS5 代码 " + h[1].ToString(CultureInfo.InvariantCulture) + "）");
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
            if (code == 407) throw new ProbeException("handshake", "HTTP 代理需要认证");
            if (code != 200)
                throw new ProbeException(code == 0 ? "handshake" : "remote",
                    "HTTP 代理返回 " + (code == 0 ? "无效响应" : code.ToString(CultureInfo.InvariantCulture)));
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
                    if (k <= 0) throw new ProbeException("remote", "连接被上游关闭");
                    got += k;
                }
            }
            catch (IOException)
            {
                throw new ProbeException("remote", "上游无响应或超时");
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
                throw new ProbeException("remote", "上游无响应或超时");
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
                if (_bwAt == 0) return "待测（每 5 分钟）";
                if (!string.IsNullOrEmpty(_bwError)) return "失败：" + _bwError;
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
                    _bwError = br.Ok ? null : (br.Error == null ? "未知错误" : br.Error);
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
                case "port": return "本机代理程序端口不通（程序未运行或未监听）";
                case "handshake": return "上游拒绝请求（认证或协议问题）";
                case "remote": return "出站失败（代理程序在运行，但上游线路无法访问外网）";
                default: return "正常";
            }
        }

        public static string FormatDuration(TimeSpan t)
        {
            if (t.TotalHours >= 1)
                return ((int)t.TotalHours).ToString(CultureInfo.InvariantCulture) + " 小时 " + t.Minutes.ToString(CultureInfo.InvariantCulture) + " 分";
            if (t.TotalMinutes >= 1)
                return t.Minutes.ToString(CultureInfo.InvariantCulture) + " 分 " + t.Seconds.ToString(CultureInfo.InvariantCulture) + " 秒";
            return ((int)t.TotalSeconds).ToString(CultureInfo.InvariantCulture) + " 秒";
        }

        public string Summary()
        {
            if (Total == 0) return "暂无数据";
            return "近 24 小时在线率 " + UptimePct.ToString("0.0", CultureInfo.InvariantCulture) + "%"
                + "，平均延迟 " + AvgMs.ToString(CultureInfo.InvariantCulture) + " ms"
                + "，中断 " + Outages.Count.ToString(CultureInfo.InvariantCulture) + " 次"
                + "，偶发失败 " + Blips.ToString(CultureInfo.InvariantCulture) + " 次";
        }

        public string BuildReport(string upstreamDesc, string targetHost, int intervalSec)
        {
            StringBuilder sb = new StringBuilder();
            string nl = "\r\n";
            sb.Append("LocalEgress 上游质量报告").Append(nl);
            sb.Append("生成时间：").Append(DateTime.Now.ToString("yyyy-MM-dd HH:mm:ss", CultureInfo.InvariantCulture)).Append(nl);
            if (Total > 0)
                sb.Append("统计区间：").Append(From.ToString("yyyy-MM-dd HH:mm", CultureInfo.InvariantCulture))
                  .Append(" 至 ").Append(To.ToString("yyyy-MM-dd HH:mm", CultureInfo.InvariantCulture))
                  .Append("（共 ").Append(Total.ToString(CultureInfo.InvariantCulture)).Append(" 次探测）").Append(nl);
            sb.Append("探测方式：每 ").Append(intervalSec.ToString(CultureInfo.InvariantCulture))
              .Append(" 秒，通过本机上游代理（").Append(upstreamDesc).Append("）向 ").Append(targetHost)
              .Append(" 发起一次 HTTP 请求，记录是否成功及耗时。").Append(nl);
            sb.Append("失败类型：").Append(nl);
            sb.Append("  - 端口不通：本机代理程序未运行或未监听。").Append(nl);
            sb.Append("  - 上游拒绝：代理程序拒绝了请求。").Append(nl);
            sb.Append("  - 出站失败：代理程序正常，但上游线路无法访问外网。").Append(nl).Append(nl);
            sb.Append("汇总").Append(nl);
            sb.Append("  在线率：").Append(UptimePct.ToString("0.0", CultureInfo.InvariantCulture)).Append("%").Append(nl);
            sb.Append("  平均延迟：").Append(AvgMs.ToString(CultureInfo.InvariantCulture)).Append(" ms；P95：")
              .Append(P95Ms.ToString(CultureInfo.InvariantCulture)).Append(" ms").Append(nl);
            sb.Append("  中断（连续 2 次以上失败）：").Append(Outages.Count.ToString(CultureInfo.InvariantCulture))
              .Append(" 次；偶发单次失败：").Append(Blips.ToString(CultureInfo.InvariantCulture)).Append(" 次").Append(nl).Append(nl);
            sb.Append("中断记录").Append(nl);
            if (Outages.Count == 0) sb.Append("  无").Append(nl);
            for (int i = 0; i < Outages.Count; i++)
            {
                Outage o = Outages[i];
                sb.Append("  ").Append((i + 1).ToString(CultureInfo.InvariantCulture)).Append(". ")
                  .Append(o.Start.ToString("MM-dd HH:mm:ss", CultureInfo.InvariantCulture))
                  .Append(" 起，持续 ").Append(FormatDuration(o.Duration)).Append(o.Ongoing ? "（仍在持续）" : "")
                  .Append("，原因：").Append(StageText(o.Stage)).Append(nl);
            }
            sb.Append(nl).Append("说明：本报告由本机程序自动记录，原始数据见 data 目录下 upstream-quality-*.csv。").Append(nl);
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
                g.DrawString("24 小时前", Font, tb, 0, barH + 3);
                SizeF sz = g.MeasureString("现在", Font);
                g.DrawString("现在", Font, tb, Width - sz.Width, barH + 3);
                string mid = "12 小时前";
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
            stats.Controls.Add(MakeStat("在线率（24 小时）", out _uptime));
            stats.Controls.Add(MakeStat("平均延迟", out _avg));
            stats.Controls.Add(MakeStat("P95 延迟", out _p95));
            stats.Controls.Add(MakeStat("中断次数", out _outages));
            stats.Controls.Add(MakeStat("下载带宽（1MB）", out _bw));
            root.Controls.Add(stats, 0, 0);

            _bar = new TimelineBar();
            _bar.Height = 48;
            _bar.Dock = DockStyle.Fill;
            _bar.Margin = new Padding(0, 8, 0, 8);
            root.Controls.Add(_bar, 0, 1);

            _list = Theme.MakeList("开始时间", "持续", "原因");
            _list.Columns[0].Width = 150;
            _list.Columns[1].Width = 120;
            _list.Columns[2].Width = 420;
            _list.Height = 180;
            root.Controls.Add(_list, 0, 2);

            FlowLayoutPanel buttons = new FlowLayoutPanel();
            buttons.AutoSize = true;
            buttons.Dock = DockStyle.Fill;
            Button export = new Button();
            export.Text = "导出报告…";
            export.Width = 110;
            export.Height = 30;
            export.Click += delegate(object s, EventArgs e) { Export(); };
            Button copy = new Button();
            copy.Text = "复制摘要";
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
                it.SubItems.Add(QualityStats.FormatDuration(o.Duration) + (o.Ongoing ? "（进行中）" : ""));
                it.SubItems.Add(QualityStats.StageText(o.Stage));
                _list.Items.Add(it);
            }
            _list.EndUpdate();

            string bt = _mon.BandwidthText();
            _bw.Text = bt;
            _bw.ForeColor = bt.StartsWith("失败", StringComparison.Ordinal) ? Theme.Bad
                          : (bt.StartsWith("待测", StringComparison.Ordinal) ? Theme.Muted : Theme.Good);

            _note.Text = "探测：每 " + _mon.IntervalSec.ToString(CultureInfo.InvariantCulture) + " 秒经上游（"
                + _mon.Describe() + "）访问 " + _mon.TargetHost + "；绿=正常，黄=部分失败，红=全部失败，灰=无数据。"
                + " 带宽：每 " + Math.Max(60, _mon.BandwidthEverySec).ToString(CultureInfo.InvariantCulture)
                + " 秒经上游下载 1MB 测试。";
        }

        private void Export()
        {
            if (_last == null) RefreshView();
            SaveFileDialog dlg = new SaveFileDialog();
            dlg.Filter = "文本文件 (*.txt)|*.txt";
            dlg.FileName = "LocalEgress-upstream-report-" + DateTime.Now.ToString("yyyyMMdd", CultureInfo.InvariantCulture) + ".txt";
            if (dlg.ShowDialog(this) != DialogResult.OK) return;
            try
            {
                string text = _last.BuildReport(_mon.Describe(), _mon.TargetHost, _mon.IntervalSec);
                text += "\r\n带宽（最近）：" + _mon.BandwidthText() + "；采样间隔 "
                    + Math.Max(60, _mon.BandwidthEverySec).ToString(CultureInfo.InvariantCulture) + " 秒。\r\n";
                File.WriteAllText(dlg.FileName, text, new UTF8Encoding(true));
            }
            catch (Exception ex)
            {
                MessageBox.Show(this, "导出失败：" + ex.Message, "LocalEgress");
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
}
