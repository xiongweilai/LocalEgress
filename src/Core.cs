using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Net;
using System.Net.NetworkInformation;
using System.Net.Sockets;
using System.Reflection;
using System.Security.Cryptography;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading;
using System.Web.Script.Serialization;

namespace LocalEgress
{
    public static class AppPaths
    {
        public static string Root
        {
            get
            {
                string env = Environment.GetEnvironmentVariable("LOCALEGRESS_ROOT");
                if (!string.IsNullOrEmpty(env)) return env;
                string exe = Assembly.GetExecutingAssembly().Location;
                string dir = Path.GetDirectoryName(exe);
                return Path.GetFullPath(Path.Combine(dir, "..", ".."));
            }
        }
        public static string ConfigFile { get { return Path.Combine(Root, "config", "localegress.json"); } }
        public static string DataDir { get { return Path.Combine(Root, "data"); } }
        public static string LogsDir { get { return Path.Combine(DataDir, "logs"); } }
        public static string StateFile { get { return Path.Combine(DataDir, "state.json"); } }
        public static string StatusFile { get { return Path.Combine(DataDir, "status.json"); } }
        public static string ProxyBackupFile { get { return Path.Combine(DataDir, "proxy-backup.json"); } }
        public static string MihomoDir { get { return Path.Combine(Root, "bin", "mihomo"); } }
        public static string MihomoExe { get { return Path.Combine(MihomoDir, "mihomo.exe"); } }
        public static string GeneratedConfig { get { return Path.Combine(MihomoDir, "config.generated.yaml"); } }
        public static string ScriptsDir { get { return Path.Combine(Root, "scripts"); } }
    }

    public class PathsConfig { public string root; public string data; }
    public class UpstreamConfig
    {
        public string type; public string host; public int port; public bool udp;
        public string username; public string password_dpapi; public int health_timeout_ms;
        public bool auto_detect;
        public string[] confirmed;
        public UpstreamConfig[] fallbacks;
    }
    public class TunConfig
    {
        public bool enabled; public string adapter_name; public string stack; public int mtu;
        public bool auto_route; public bool strict_route; public string[] dns_hijack;
    }
    public class IpConfig { public bool ipv6; public bool disable_ipv6_on_tun; }
    public class DnsConfig
    {
        public string mode; public string fake_ip_range; public string[] direct_dns;
        public string gateway_route; public string[] fake_ip_filter;
    }
    public class CustomRule { public string type; public string value; public string action; }
    public class RulesConfig
    {
        public string preset; public string[] direct_processes; public string[] proxy_processes;
        public CustomRule[] custom;
    }
    public class GeoConfig { public string source; public bool auto_update; }
    public class ProxyPolicy
    {
        public string mode; public string when_tun_healthy; public string when_tun_down;
        public string when_upstream_down; public bool restore_on_exit; public bool backup_original;
    }
    public class SupervisorConfig
    {
        public int health_interval_s; public string health_target; public int fail_threshold;
        public int start_timeout_s; public int[] restart_backoff_s; public int max_failures_in_10min;
        public int log_rotate_mb; public int log_keep;
    }
    public class GovernorConfig { public int poll_ms; public int tun_health_interval_s; public bool flush_dns; }
    public class DoctorConfig { public bool redact_paths; }
    public class ControllerConfig { public bool enabled; public int port; public bool find_process; }

    public class Config
    {
        public int version;
        public PathsConfig paths;
        public UpstreamConfig upstream;
        public TunConfig tun;
        public IpConfig ip;
        public DnsConfig dns;
        public RulesConfig rules;
        public GeoConfig geo;
        public ProxyPolicy proxy_policy;
        public SupervisorConfig supervisor;
        public GovernorConfig governor;
        public DoctorConfig doctor;
        public ControllerConfig controller;

        public static Config Load()
        {
            return Load(false);
        }

        public static Config Load(bool lenient)
        {
            if (!File.Exists(AppPaths.ConfigFile)) throw new FileNotFoundException("config not found: " + AppPaths.ConfigFile);
            string json = File.ReadAllText(AppPaths.ConfigFile, Encoding.UTF8);
            JavaScriptSerializer ser = new JavaScriptSerializer();
            Config c = ser.Deserialize<Config>(json);
            if (c == null) throw new InvalidDataException("config parse failed");
            if (c.version != 1) throw new InvalidDataException("unsupported config version: " + c.version);
            c.Validate(lenient);
            return c;
        }

        public void Validate()
        {
            Validate(false);
        }

        public void Validate(bool lenient)
        {
            if (upstream == null) throw new InvalidDataException("missing upstream");
            if (!lenient && upstream.type != "socks5" && upstream.type != "http") throw new InvalidDataException("upstream.type invalid");
            if (upstream.port < 1 || upstream.port > 65535) throw new InvalidDataException("upstream.port out of range");
            if (upstream.fallbacks != null)
            {
                foreach (UpstreamConfig fb in upstream.fallbacks)
                {
                    if (fb == null) throw new InvalidDataException("upstream.fallbacks contains null");
                    if (!lenient && fb.type != "socks5" && fb.type != "http") throw new InvalidDataException("fallback.type invalid");
                    if (fb.port < 1 || fb.port > 65535) throw new InvalidDataException("fallback.port out of range");
                    if (string.IsNullOrEmpty(fb.host)) throw new InvalidDataException("fallback.host missing");
                }
            }
            if (tun == null) throw new InvalidDataException("missing tun");
            if (tun.mtu < 1280 || tun.mtu > 9000) throw new InvalidDataException("tun.mtu out of range");
            if (rules == null) throw new InvalidDataException("missing rules");
            string[] presets = new string[] { "cn-direct", "global", "direct", "browser-only" };
            if (Array.IndexOf(presets, rules.preset) < 0) throw new InvalidDataException("rules.preset invalid");
            if (dns == null || dns.mode != "fake-ip") throw new InvalidDataException("only dns.mode=fake-ip is supported");
            if (proxy_policy == null) throw new InvalidDataException("missing proxy_policy");
            if (proxy_policy.mode != "managed" && proxy_policy.mode != "respect-user") throw new InvalidDataException("proxy_policy.mode invalid");
            if (supervisor == null) throw new InvalidDataException("missing supervisor");
            if (supervisor.restart_backoff_s == null || supervisor.restart_backoff_s.Length == 0) supervisor.restart_backoff_s = new int[] { 5, 15, 60 };
            if (supervisor.health_target == null) supervisor.health_target = "1.1.1.1:443";
            if (ip == null) ip = new IpConfig();
            if (controller == null) controller = new ControllerConfig();
            if (controller.port < 1 || controller.port > 65535) controller.port = 9090;
            if (controller.enabled && controller.port < 1) throw new InvalidDataException("controller.port out of range");
        }
    }

    public static class Log
    {
        private static readonly object gate = new object();
        public static void Write(string area, string msg)
        {
            Write(ConfigStatic, area, msg);
        }
        // area logger uses AppPaths and a default rotation; config body passed by Supervisor
        private static Config ConfigStatic;
        public static void Init(Config cfg) { ConfigStatic = cfg; }
        public static void Write(Config cfg, string area, string msg)
        {
            try
            {
                lock (gate)
                {
                    Directory.CreateDirectory(AppPaths.LogsDir);
                    string file = Path.Combine(AppPaths.LogsDir, area + ".log");
                    int maxMb = cfg != null && cfg.supervisor != null ? cfg.supervisor.log_rotate_mb : 10;
                    int keep = cfg != null && cfg.supervisor != null ? cfg.supervisor.log_keep : 3;
                    if (maxMb <= 0) maxMb = 10;
                    if (File.Exists(file) && new FileInfo(file).Length > (long)maxMb * 1024 * 1024)
                    {
                        for (int i = keep - 1; i >= 1; i--)
                        {
                            string src = file + "." + i;
                            if (File.Exists(src))
                            {
                                string dst = file + "." + (i + 1);
                                if (File.Exists(dst)) File.Delete(dst);
                                File.Move(src, dst);
                            }
                        }
                        string first = file + ".1";
                        if (File.Exists(first)) File.Delete(first);
                        File.Move(file, first);
                    }
                    string line = DateTime.Now.ToString("yyyy-MM-dd HH:mm:ss") + " " + msg + "\r\n";
                    File.AppendAllText(file, line, new UTF8Encoding(false));
                }
            }
            catch { }
        }
    }

    public static class Probes
    {
        public static bool Tcp(string host, int port, int timeoutMs)
        {
            try
            {
                using (TcpClient c = new TcpClient())
                {
                    IAsyncResult ar = c.BeginConnect(host, port, null, null);
                    bool ok = ar.AsyncWaitHandle.WaitOne(timeoutMs);
                    if (!ok) return false;
                    c.EndConnect(ar);
                    return c.Connected;
                }
            }
            catch { return false; }
        }
        public static bool UpstreamOne(Config cfg, UpstreamConfig u)
        {
            if (u == null || string.IsNullOrEmpty(u.host)) return false;
            int timeout = u.health_timeout_ms > 0 ? u.health_timeout_ms : 800;
            return Tcp(u.host, u.port, timeout);
        }
        public static bool Upstream(Config cfg)
        {
            if (UpstreamOne(cfg, cfg.upstream)) return true;
            if (cfg.upstream.fallbacks != null)
            {
                foreach (UpstreamConfig fb in cfg.upstream.fallbacks)
                {
                    if (UpstreamOne(cfg, fb)) return true;
                }
            }
            return false;
        }
        public static string ActiveUpstream(Config cfg)
        {
            if (UpstreamOne(cfg, cfg.upstream)) return cfg.upstream.type + " " + cfg.upstream.host + ":" + cfg.upstream.port;
            if (cfg.upstream.fallbacks != null)
            {
                int idx = 2;
                foreach (UpstreamConfig fb in cfg.upstream.fallbacks)
                {
                    if (UpstreamOne(cfg, fb)) return "fallback-" + idx + " " + fb.type + " " + fb.host + ":" + fb.port;
                    idx++;
                }
            }
            return "none";
        }
        public static bool Health(Config cfg)
        {
            string target = cfg.supervisor.health_target;
            int idx = target.LastIndexOf(':');
            if (idx < 0) return false;
            string host = target.Substring(0, idx);
            int port = int.Parse(target.Substring(idx + 1));
            return Tcp(host, port, 6000);
        }
        public static NetworkInterface TunAdapter(Config cfg)
        {
            foreach (NetworkInterface ni in NetworkInterface.GetAllNetworkInterfaces())
            {
                if (ni.Name == cfg.tun.adapter_name && ni.OperationalStatus == OperationalStatus.Up) return ni;
            }
            return null;
        }
        public static string Gateway(Config cfg)
        {
            foreach (NetworkInterface ni in NetworkInterface.GetAllNetworkInterfaces())
            {
                if (ni.Name == cfg.tun.adapter_name) continue;
                if (ni.OperationalStatus != OperationalStatus.Up) continue;
                if (ni.NetworkInterfaceType == NetworkInterfaceType.Loopback) continue;
                try
                {
                    foreach (GatewayIPAddressInformation gw in ni.GetIPProperties().GatewayAddresses)
                    {
                        if (gw.Address == null) continue;
                        string s = gw.Address.ToString();
                        if (s == "0.0.0.0" || s == "::") continue;
                        return s;
                    }
                }
                catch { }
            }
            return null;
        }
        public static int Run(string exe, string args)
        {
            try
            {
                ProcessStartInfo psi = new ProcessStartInfo(exe, args);
                psi.UseShellExecute = false;
                psi.CreateNoWindow = true;
                psi.RedirectStandardOutput = true;
                psi.RedirectStandardError = true;
                using (Process p = Process.Start(psi))
                {
                    p.WaitForExit(15000);
                    return p.HasExited ? p.ExitCode : -1;
                }
            }
            catch { return -1; }
        }
        public static string Capture(string exe, string args)
        {
            try
            {
                ProcessStartInfo psi = new ProcessStartInfo(exe, args);
                psi.UseShellExecute = false;
                psi.CreateNoWindow = true;
                psi.RedirectStandardOutput = true;
                psi.RedirectStandardError = true;
                using (Process p = Process.Start(psi))
                {
                    string output = p.StandardOutput.ReadToEnd();
                    string error = p.StandardError.ReadToEnd();
                    p.WaitForExit(15000);
                    return output + error;
                }
            }
            catch (Exception ex) { return "capture failed: " + ex.Message; }
        }
        public static void AddRoute(string gateway, int ifIndex)
        {
            if (string.IsNullOrEmpty(gateway)) return;
            Run("route.exe", "delete " + gateway + " mask 255.255.255.255");
            Run("route.exe", "add " + gateway + " mask 255.255.255.255 0.0.0.0 if " + ifIndex + " metric 1");
        }
        public static void DeleteRoute(string gateway)
        {
            if (string.IsNullOrEmpty(gateway)) return;
            Run("route.exe", "delete " + gateway + " mask 255.255.255.255");
        }
        public static void FlushDns() { Run("ipconfig.exe", "/flushdns"); }
        public static void DisableTunIpv6(Config cfg)
        {
            string cmd = "Disable-NetAdapterBinding -Name '" + cfg.tun.adapter_name + "' -ComponentID 'ms_tcpip6' -ErrorAction SilentlyContinue";
            Run("powershell.exe", "-NoProfile -ExecutionPolicy Bypass -Command \"" + cmd + "\"");
        }
    }

    public sealed class ControllerInfo
    {
        public string url; public string secret; public int port;
    }

    public static class ControllerStore
    {
        public static string FilePath { get { return Path.Combine(AppPaths.DataDir, "controller.json"); } }

        public static ControllerInfo Load()
        {
            try
            {
                if (!File.Exists(FilePath)) return null;
                ControllerInfo ci = new JavaScriptSerializer().Deserialize<ControllerInfo>(File.ReadAllText(FilePath, Encoding.UTF8));
                if (ci == null || string.IsNullOrEmpty(ci.secret) || ci.port < 1) return null;
                Uri u = new Uri(ci.url);
                if (!u.IsLoopback) return null;
                return ci;
            }
            catch (Exception) { return null; }
        }

        /// <summary>Creates or reuses data\controller.json. Only loopback URLs and a random 32-byte secret.</summary>
        public static ControllerInfo Ensure(Config cfg)
        {
            Directory.CreateDirectory(AppPaths.DataDir);
            ControllerInfo ci = Load();
            if (ci != null && IsFree(ci.port))
            {
                ProtectFile(FilePath);
                return ci;
            }
            int start = cfg != null && cfg.controller != null ? cfg.controller.port : 9090;
            int port = FindFree(start);
            ci = new ControllerInfo();
            ci.port = port;
            ci.url = "http://127.0.0.1:" + port;
            ci.secret = NewSecret();
            File.WriteAllText(FilePath, new JavaScriptSerializer().Serialize(ci), new UTF8Encoding(false));
            ProtectFile(FilePath);
            return ci;
        }

        public static bool IsFree(int port)
        {
            try
            {
                TcpListener l = new TcpListener(IPAddress.Loopback, port);
                l.Start();
                l.Stop();
                return true;
            }
            catch (Exception) { return false; }
        }

        private static int FindFree(int start)
        {
            for (int p = start; p < start + 50 && p <= 65535; p++) if (IsFree(p)) return p;
            return start;
        }

        private static string NewSecret()
        {
            byte[] b = new byte[32];
            using (RNGCryptoServiceProvider r = new RNGCryptoServiceProvider()) { r.GetBytes(b); }
            StringBuilder sb = new StringBuilder();
            for (int i = 0; i < b.Length; i++) sb.Append(b[i].ToString("x2"));
            return sb.ToString();
        }

        public static void ProtectFile(string path)
        {
            try { Probes.Run("icacls.exe", "\"" + path + "\" /inheritance:r /grant:r *S-1-5-18:F *S-1-5-32-544:F"); }
            catch (Exception) { }
        }
    }

    public static class Renderer
    {
        public static string Render(Config cfg)
        {
            Directory.CreateDirectory(AppPaths.MihomoDir);
            StringBuilder sb = new StringBuilder();
            sb.AppendLine("mode: rule");
            sb.AppendLine("ipv6: " + B(cfg.ip.ipv6));
            sb.AppendLine("log-level: warning");
            if (cfg.controller != null && cfg.controller.enabled)
            {
                ControllerInfo ci = ControllerStore.Ensure(cfg);
                sb.AppendLine("external-controller: 127.0.0.1:" + ci.port);
                sb.AppendLine("secret: \"" + ci.secret + "\"");
                if (cfg.controller.find_process) sb.AppendLine("find-process-mode: always");
            }
            sb.AppendLine();
            sb.AppendLine("dns:");
            sb.AppendLine("  enable: true");
            sb.AppendLine("  ipv6: " + B(cfg.ip.ipv6));
            sb.AppendLine("  enhanced-mode: fake-ip");
            sb.AppendLine("  fake-ip-range: " + cfg.dns.fake_ip_range);
            sb.AppendLine("  use-hosts: false");
            sb.AppendLine("  respect-rules: false");
            sb.AppendLine("  fake-ip-filter:");
            if (cfg.dns.fake_ip_filter != null) foreach (string f in cfg.dns.fake_ip_filter) sb.AppendLine("    - \"" + f + "\"");
            sb.AppendLine("  nameserver:");
            if (cfg.dns.direct_dns != null) foreach (string n in cfg.dns.direct_dns) sb.AppendLine("    - \"" + n + "\"");
            sb.AppendLine();
            sb.AppendLine("tun:");
            sb.AppendLine("  enable: true");
            sb.AppendLine("  stack: " + cfg.tun.stack);
            sb.AppendLine("  interface-name: \"" + cfg.tun.adapter_name + "\"");
            sb.AppendLine("  mtu: " + cfg.tun.mtu);
            sb.AppendLine("  dns-hijack:");
            if (cfg.tun.dns_hijack != null) foreach (string h in cfg.tun.dns_hijack) sb.AppendLine("    - \"" + h + "\"");
            sb.AppendLine("  auto-route: " + B(cfg.tun.auto_route));
            sb.AppendLine("  auto-detect-interface: true");
            sb.AppendLine("  strict-route: " + B(cfg.tun.strict_route));
            sb.AppendLine();
            sb.AppendLine("proxies:");
            AppendProxy(sb, "Upstream", cfg.upstream);
            if (cfg.upstream.fallbacks != null)
            {
                int i = 2;
                foreach (UpstreamConfig fb in cfg.upstream.fallbacks)
                {
                    AppendProxy(sb, "Upstream-" + i, fb);
                    i++;
                }
            }
            sb.AppendLine();
            sb.AppendLine("proxy-groups:");
            sb.AppendLine("  - name: \"PROXY\"");
            sb.AppendLine("    type: " + (cfg.upstream.fallbacks != null && cfg.upstream.fallbacks.Length > 0 ? "fallback" : "select"));
            sb.AppendLine("    proxies:");
            sb.AppendLine("      - \"Upstream\"");
            if (cfg.upstream.fallbacks != null)
            {
                int i = 2;
                foreach (UpstreamConfig fb in cfg.upstream.fallbacks) { sb.AppendLine("      - \"Upstream-" + i + "\""); i++; }
            }
            if (cfg.upstream.fallbacks == null || cfg.upstream.fallbacks.Length == 0)
            {
                sb.AppendLine("      - \"DIRECT\"");
            }
            if (cfg.upstream.fallbacks != null && cfg.upstream.fallbacks.Length > 0)
            {
                sb.AppendLine("    url: \"https://www.gstatic.com/generate_204\"");
                sb.AppendLine("    interval: 300");
            }
            sb.AppendLine();
            sb.AppendLine("rules:");
            if (cfg.rules.direct_processes != null) foreach (string p in cfg.rules.direct_processes) sb.AppendLine("  - PROCESS-NAME," + p + ",DIRECT");
            sb.AppendLine("  - IP-CIDR,127.0.0.0/8,DIRECT,no-resolve");
            sb.AppendLine("  - IP-CIDR,192.168.0.0/16,DIRECT,no-resolve");
            sb.AppendLine("  - IP-CIDR,10.0.0.0/8,DIRECT,no-resolve");
            sb.AppendLine("  - IP-CIDR,172.16.0.0/12,DIRECT,no-resolve");
            if (cfg.rules.preset == "cn-direct")
            {
                sb.AppendLine("  - GEOSITE,cn,DIRECT");
                sb.AppendLine("  - GEOIP,CN,DIRECT,no-resolve");
            }
            else if (cfg.rules.preset == "browser-only")
            {
                if (cfg.rules.proxy_processes != null) foreach (string p in cfg.rules.proxy_processes) sb.AppendLine("  - PROCESS-NAME," + p + ",PROXY");
            }
            if (cfg.rules.custom != null)
            {
                foreach (CustomRule r in cfg.rules.custom)
                {
                    string act = r.action.ToUpperInvariant();
                    if (r.type == "domain") sb.AppendLine("  - DOMAIN," + r.value + "," + act);
                    else if (r.type == "domain-suffix") sb.AppendLine("  - DOMAIN-SUFFIX," + r.value + "," + act);
                    else if (r.type == "process") sb.AppendLine("  - PROCESS-NAME," + r.value + "," + act);
                    else if (r.type == "ip-cidr") sb.AppendLine("  - IP-CIDR," + r.value + "," + act + ",no-resolve");
                }
            }
            if (cfg.rules.preset == "cn-direct" || cfg.rules.preset == "global") sb.AppendLine("  - MATCH,PROXY");
            else sb.AppendLine("  - MATCH,DIRECT");
            File.WriteAllText(AppPaths.GeneratedConfig, sb.ToString(), new UTF8Encoding(false));
            if (cfg.controller != null && cfg.controller.enabled) ControllerStore.ProtectFile(AppPaths.GeneratedConfig);
            return AppPaths.GeneratedConfig;
        }
        private static string B(bool b) { return b ? "true" : "false"; }

        private static void AppendProxy(StringBuilder sb, string name, UpstreamConfig u)
        {
            sb.AppendLine("  - name: \"" + name + "\"");
            sb.AppendLine("    type: " + u.type);
            sb.AppendLine("    server: \"" + u.host + "\"");
            sb.AppendLine("    port: " + u.port);
            if (u.type == "socks5") sb.AppendLine("    udp: " + B(u.udp));
            if (!string.IsNullOrEmpty(u.username))
            {
                sb.AppendLine("    username: \"" + u.username + "\"");
                sb.AppendLine("    password: \"" + u.password_dpapi + "\"");
            }
        }
    }

    public class State
    {
        public string gateway; public string adapter; public string startedAt;
        public static State Load()
        {
            try
            {
                if (!File.Exists(AppPaths.StateFile)) return null;
                return new JavaScriptSerializer().Deserialize<State>(File.ReadAllText(AppPaths.StateFile, Encoding.UTF8));
            }
            catch { return null; }
        }
        public void Save()
        {
            Directory.CreateDirectory(AppPaths.DataDir);
            File.WriteAllText(AppPaths.StateFile, new JavaScriptSerializer().Serialize(this), new UTF8Encoding(false));
        }
    }

    public class StatusSnapshot
    {
        public string time; public bool upstream; public bool adapter; public bool health;
        public int proxyEnable; public string proxyServer; public int mihomoPid;
        public string preset; public string service; public string lastError;
        public string activeUpstream; public string[] conflicts;
        public bool controller;
        public void Save()
        {
            try
            {
                Directory.CreateDirectory(AppPaths.DataDir);
                File.WriteAllText(AppPaths.StatusFile, new JavaScriptSerializer().Serialize(this), new UTF8Encoding(false));
            }
            catch { }
        }
    }

    public static class RulesEngine
    {
        public class Decision
        {
            public string action; public string matched; public string note;
        }
        public static Decision Evaluate(Config cfg, string type, string value)
        {
            Decision d = new Decision();
            d.action = "PROXY"; d.matched = "MATCH"; d.note = "approx";
            if (string.IsNullOrEmpty(value)) { d.note = "empty value"; return d; }
            string v = value.Trim();

            if (type == "process")
            {
                if (cfg.rules.direct_processes != null)
                {
                    foreach (string p in cfg.rules.direct_processes)
                    {
                        if (string.Equals(p, v, StringComparison.OrdinalIgnoreCase)) { d.action = "DIRECT"; d.matched = "direct_processes"; d.note = "exact"; return d; }
                    }
                }
                if (cfg.rules.preset == "browser-only")
                {
                    if (cfg.rules.proxy_processes != null)
                    {
                        foreach (string p in cfg.rules.proxy_processes)
                        {
                            if (string.Equals(p, v, StringComparison.OrdinalIgnoreCase)) { d.action = "PROXY"; d.matched = "proxy_processes"; d.note = "exact"; return d; }
                        }
                    }
                    d.action = "DIRECT"; d.matched = "browser-only default"; d.note = "preset";
                    return d;
                }
                if (cfg.rules.preset == "direct") { d.action = "DIRECT"; d.matched = "preset=direct"; d.note = "preset"; }
                else { d.action = "PROXY"; d.matched = "preset=" + cfg.rules.preset; d.note = "preset"; }
                return d;
            }

            if (type == "ip")
            {
                string[] parts = v.Split('.');
                if (parts.Length == 4)
                {
                    int a, b;
                    if (int.TryParse(parts[0], out a) && int.TryParse(parts[1], out b))
                    {
                        bool priv = a == 10 || a == 127 || (a == 192 && b == 168) || (a == 172 && b >= 16 && b <= 31) || a == 0;
                        if (priv) { d.action = "DIRECT"; d.matched = "private"; d.note = "exact"; return d; }
                    }
                }
                if (cfg.rules.preset == "direct") { d.action = "DIRECT"; d.matched = "preset=direct"; }
                else { d.action = "PROXY"; d.matched = "preset=" + cfg.rules.preset; d.note = "approx (GEOIP not evaluated)"; }
                return d;
            }

            // domain
            string domain = v.ToLowerInvariant();
            if (cfg.rules.custom != null)
            {
                foreach (CustomRule r in cfg.rules.custom)
                {
                    bool hit = false;
                    if (r.type == "domain" && domain == r.value.ToLowerInvariant()) hit = true;
                    else if (r.type == "domain-suffix" && (domain == r.value.ToLowerInvariant() || domain.EndsWith("." + r.value.ToLowerInvariant()))) hit = true;
                    if (hit) { d.action = r.action.ToUpperInvariant(); d.matched = "custom " + r.type + ":" + r.value; d.note = "exact"; return d; }
                }
            }
            if (cfg.rules.preset == "direct") { d.action = "DIRECT"; d.matched = "preset=direct"; d.note = "preset"; return d; }
            if (cfg.rules.preset == "browser-only") { d.action = "DIRECT"; d.matched = "browser-only default"; d.note = "preset"; return d; }
            if (cfg.rules.preset == "global") { d.action = "PROXY"; d.matched = "preset=global"; d.note = "preset"; return d; }
            if (domain.EndsWith(".cn") || domain.EndsWith(".中国"))
            {
                d.action = "DIRECT"; d.matched = "cn-suffix"; d.note = "approx (GEOSITE not evaluated)"; return d;
            }
            d.note = "approx (GEOSITE not evaluated)";
            return d;
        }
    }

    public static class Conflicts
    {
        public static string[] Detect(Config cfg)
        {
            List<string> items = new List<string>();
            try
            {
                foreach (NetworkInterface ni in NetworkInterface.GetAllNetworkInterfaces())
                {
                    if (ni.Name == cfg.tun.adapter_name) continue;
                    if (ni.OperationalStatus != OperationalStatus.Up) continue;
                    if (ni.NetworkInterfaceType == NetworkInterfaceType.Loopback) continue;
                    string name = (ni.Name ?? "").ToLowerInvariant();
                    string desc = (ni.Description ?? "").ToLowerInvariant();
                    if (desc.Contains("teredo") || desc.Contains("isatap") || name.Contains("teredo")) continue;
                    if (ni.NetworkInterfaceType == NetworkInterfaceType.Tunnel || name.Contains("tun") || name.Contains("tap") || desc.Contains("wireguard") || desc.Contains("wintun"))
                    {
                        items.Add("other-tun: " + ni.Name + " (" + ni.Description + ")");
                    }
                }
            }
            catch { }
            foreach (string p in new string[] { "wireguard", "openvpn", "tailscale", "zerotier", "netbird", "twingate" })
            {
                try { if (Process.GetProcessesByName(p).Length > 0) items.Add("vpn-process: " + p); } catch { }
            }
            try
            {
                Microsoft.Win32.RegistryKey k = Microsoft.Win32.Registry.CurrentUser.OpenSubKey(@"SOFTWARE\Microsoft\Windows\CurrentVersion\Internet Settings");
                if (k != null)
                {
                    int en = Convert.ToInt32(k.GetValue("ProxyEnable", 0));
                    string srv = Convert.ToString(k.GetValue("ProxyServer", ""));
                    string expected = cfg.upstream.host + ":" + cfg.upstream.port;
                    if (en == 1 && !string.IsNullOrEmpty(srv) && srv != expected) items.Add("system-proxy: " + srv);
                }
            }
            catch { }
            try
            {
                string wh = Probes.Capture("netsh.exe", "winhttp show proxy");
                if (!string.IsNullOrEmpty(wh))
                {
                    bool hasProxy = Regex.IsMatch(wh, @"Proxy Server\(s\)\s*:\s*\S", RegexOptions.IgnoreCase) ||
                                    Regex.IsMatch(wh, @"代理服务器\s*[:：]\s*\S");
                    bool direct = wh.IndexOf("Direct access", StringComparison.OrdinalIgnoreCase) >= 0 || wh.IndexOf("直接访问", StringComparison.OrdinalIgnoreCase) >= 0;
                    if (hasProxy && !direct) items.Add("winhttp-proxy: configured");
                }
            }
            catch { }
            try
            {
                Microsoft.Win32.RegistryKey k = Microsoft.Win32.Registry.LocalMachine.OpenSubKey(@"SOFTWARE\Policies\Microsoft\Windows\CurrentVersion\Internet Settings");
                if (k != null && Convert.ToInt32(k.GetValue("ProxySettingsPerUser", 1)) == 0) items.Add("managed-policy: ProxySettingsPerUser=0");
            }
            catch { }
            return items.ToArray();
        }
    }

    public class Supervisor
    {
        private readonly Config cfg;
        private Thread thread;
        private volatile bool running;
        private Process tunProc;
        private int failCount;
        private DateTime lastFail = DateTime.MinValue;
        private int healthFails;
        private DateTime lastHealth = DateTime.MinValue;
        private string lastError = "";
        private string[] conflicts = new string[0];
        private DateTime lastConflictScan = DateTime.MinValue;

        public Supervisor(Config cfg) { this.cfg = cfg; Log.Init(cfg); }

        public void Start()
        {
            running = true;
            conflicts = Conflicts.Detect(cfg);
            foreach (string c in conflicts) Log.Write(cfg, "watcher", "CONFLICT: " + c);
            thread = new Thread(Loop);
            thread.IsBackground = true;
            thread.Start();
            Log.Write(cfg, "watcher", "supervisor started");
        }
        public void Stop()
        {
            running = false;
            try { if (thread != null) thread.Join(5000); } catch { }
            StopTun("service stop");
            WriteStatus("stopped");
            Log.Write(cfg, "watcher", "supervisor stopped");
        }

        private void Loop()
        {
            Adopt();
            while (running)
            {
                try { Tick(); }
                catch (Exception ex) { lastError = ex.Message; Log.Write(cfg, "watcher", "tick error: " + ex.Message); }
                Thread.Sleep(1000);
            }
        }

        private void Adopt()
        {
            if (!Probes.Upstream(cfg)) return;
            NetworkInterface ni = Probes.TunAdapter(cfg);
            Process[] ps = Process.GetProcessesByName("mihomo");
            if (ni != null && ps.Length > 0)
            {
                tunProc = ps[0];
                if (cfg.ip.disable_ipv6_on_tun) Probes.DisableTunIpv6(cfg);
                Log.Write(cfg, "watcher", "adopted existing mihomo pid=" + tunProc.Id + " adapter=" + ni.Name);
            }
        }

        private void Tick()
        {
            if ((DateTime.Now - lastConflictScan).TotalMinutes >= 10)
            {
                lastConflictScan = DateTime.Now;
                string[] found = Conflicts.Detect(cfg);
                if (found.Length != conflicts.Length)
                {
                    foreach (string c in found) Log.Write(cfg, "watcher", "CONFLICT: " + c);
                }
                conflicts = found;
            }

            bool up = Probes.Upstream(cfg);
            NetworkInterface ni = Probes.TunAdapter(cfg);

            if (up && tunProc == null)
            {
                if (failCount >= cfg.supervisor.max_failures_in_10min && (DateTime.Now - lastFail).TotalMinutes < 10)
                {
                    Log.Write(cfg, "watcher", "paused after " + failCount + " failures");
                    WriteStatus("paused");
                    return;
                }
                tunProc = StartTun();
                if (tunProc == null)
                {
                    failCount++;
                    lastFail = DateTime.Now;
                    int backoff = 5;
                    int[] arr = cfg.supervisor.restart_backoff_s;
                    if (failCount <= arr.Length) backoff = arr[failCount - 1];
                    Log.Write(cfg, "watcher", "start failed (" + failCount + "), backoff " + backoff + "s");
                    Thread.Sleep(backoff * 1000);
                }
                else { failCount = 0; healthFails = 0; }
            }
            else if (!up && tunProc != null)
            {
                Log.Write(cfg, "watcher", "upstream gone, stopping TUN");
                StopTun("upstream gone");
                tunProc = null; failCount = 0; healthFails = 0;
            }
            else if (tunProc != null && tunProc.HasExited)
            {
                Log.Write(cfg, "watcher", "mihomo exited unexpectedly");
                StopTun("mihomo exited");
                tunProc = null;
            }
            else if (!up && tunProc == null && ni != null)
            {
                Log.Write(cfg, "watcher", "orphan TUN adapter, cleaning");
                StopTun("orphan adapter");
            }
            else if (tunProc != null && up && (DateTime.Now - lastHealth).TotalSeconds >= cfg.supervisor.health_interval_s)
            {
                lastHealth = DateTime.Now;
                if (Probes.Health(cfg)) healthFails = 0;
                else
                {
                    healthFails++;
                    Log.Write(cfg, "watcher", "health failed (" + healthFails + "/" + cfg.supervisor.fail_threshold + ")");
                    if (healthFails >= cfg.supervisor.fail_threshold)
                    {
                        Log.Write(cfg, "watcher", "TUN unhealthy, restarting");
                        StopTun("health threshold");
                        tunProc = null; healthFails = 0; failCount++; lastFail = DateTime.Now;
                    }
                }
            }
            WriteStatus(up ? "running" : "idle");
        }

        private Process StartTun()
        {
            try
            {
                // clean stale wintun via pnputil is handled by PowerShell in v2; C# path skips it for now
                string gateway = Probes.Gateway(cfg);
                Renderer.Render(cfg);
                int test = Probes.Run(AppPaths.MihomoExe, "-t -d \"" + AppPaths.MihomoDir + "\" -f \"" + AppPaths.GeneratedConfig + "\"");
                if (test != 0) { lastError = "mihomo -t failed"; Log.Write(cfg, "watcher", "mihomo -t failed: " + test); return null; }

                ProcessStartInfo psi = new ProcessStartInfo(AppPaths.MihomoExe, "-d \"" + AppPaths.MihomoDir + "\" -f \"" + AppPaths.GeneratedConfig + "\"");
                psi.UseShellExecute = false;
                psi.CreateNoWindow = true;
                psi.WorkingDirectory = AppPaths.MihomoDir;
                Process p = Process.Start(psi);
                Log.Write(cfg, "watcher", "mihomo started pid=" + p.Id);

                NetworkInterface ni = null;
                for (int i = 0; i < cfg.supervisor.start_timeout_s; i++)
                {
                    Thread.Sleep(1000);
                    if (p.HasExited) break;
                    ni = Probes.TunAdapter(cfg);
                    if (ni != null) break;
                }
                if (ni == null)
                {
                    Log.Write(cfg, "watcher", "TUN adapter not created");
                    StopTun("adapter timeout");
                    return null;
                }
                if (cfg.ip.disable_ipv6_on_tun) { Probes.DisableTunIpv6(cfg); Thread.Sleep(500); }
                int ifIndex = ni.GetIPProperties().GetIPv4Properties().Index;
                Probes.AddRoute(gateway, ifIndex);
                new State { gateway = gateway, adapter = ni.Name, startedAt = DateTime.Now.ToString("o") }.Save();
                Thread.Sleep(4000);
                if (Probes.Health(cfg))
                {
                    Log.Write(cfg, "watcher", "TUN healthy adapter=" + ni.Name + " ifIndex=" + ifIndex);
                    return p;
                }
                Log.Write(cfg, "watcher", "TUN health failed, rollback");
                StopTun("health failed");
                return null;
            }
            catch (Exception ex)
            {
                lastError = ex.Message;
                Log.Write(cfg, "watcher", "start error: " + ex.Message);
                StopTun("start exception");
                return null;
            }
        }

        private void StopTun(string reason)
        {
            try { if (tunProc != null && !tunProc.HasExited) tunProc.Kill(); } catch { }
            try { foreach (Process p in Process.GetProcessesByName("mihomo")) { try { p.Kill(); } catch { } } } catch { }
            State st = State.Load();
            Probes.DeleteRoute(st != null ? st.gateway : null);
            Probes.FlushDns();
            if (!string.IsNullOrEmpty(reason)) Log.Write(cfg, "watcher", "TUN stopped: " + reason);
        }

        private void WriteStatus(string state)
        {
            StatusSnapshot s = new StatusSnapshot();
            s.time = DateTime.Now.ToString("o");
            s.upstream = Probes.Upstream(cfg);
            s.adapter = Probes.TunAdapter(cfg) != null;
            s.health = s.adapter && Probes.Health(cfg);
            try
            {
                Microsoft.Win32.RegistryKey k = Microsoft.Win32.Registry.CurrentUser.OpenSubKey(@"SOFTWARE\Microsoft\Windows\CurrentVersion\Internet Settings");
                s.proxyEnable = k == null ? 0 : (int)(k.GetValue("ProxyEnable", 0) ?? 0);
                s.proxyServer = k == null ? "" : (string)(k.GetValue("ProxyServer", "") ?? "");
            }
            catch { }
            s.mihomoPid = tunProc != null && !tunProc.HasExited ? tunProc.Id : 0;
            s.preset = cfg.rules.preset;
            s.service = state;
            s.lastError = lastError;
            s.activeUpstream = Probes.ActiveUpstream(cfg);
            s.conflicts = conflicts;
            s.controller = cfg.controller != null && cfg.controller.enabled && ControllerStore.Load() != null;
            s.Save();
        }
    }
}
