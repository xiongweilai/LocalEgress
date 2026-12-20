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
        // Drop file: <timestamp, who>. Only the service consumes it; everyone else just asks.
        public static string RecoveryRequestFile { get { return Path.Combine(DataDir, "recovery-request.json"); } }
        public static string ProxyBackupFile { get { return Path.Combine(DataDir, "proxy-backup.json"); } }
        public static string MihomoDir { get { return Path.Combine(Root, "bin", "mihomo"); } }
        public static string MihomoExe { get { return Path.Combine(MihomoDir, "mihomo.exe"); } }
        public static string GeneratedConfig { get { return Path.Combine(MihomoDir, "config.generated.yaml"); } }
        public static string ScriptsDir { get { return Path.Combine(Root, "scripts"); } }
    }

    public static class VersionConflictGuard
    {
        private static readonly string[] ProcessNames = new string[] { "LocalEgress.Gui", "LocalEgress.Tray", "LocalEgress.Service" };

        public static string[] FindOtherVersions(string currentVersion)
        {
            List<string> conflicts = new List<string>();
            int self = Process.GetCurrentProcess().Id;
            foreach (string name in ProcessNames)
            {
                Process[] processes;
                try { processes = Process.GetProcessesByName(name); }
                catch { continue; }
                foreach (Process process in processes)
                {
                    try
                    {
                        if (process.Id == self) continue;
                        string path = "";
                        string version = "";
                        try
                        {
                            path = Path.GetFullPath(process.MainModule.FileName);
                            version = ReadVersionForPath(path);
                        }
                        catch { }
                        if (!string.Equals(version, currentVersion, StringComparison.OrdinalIgnoreCase))
                        {
                            string label = string.IsNullOrEmpty(version) ? "version unknown" : ("version " + version);
                            string location = string.IsNullOrEmpty(path) ? "path unreadable" : path;
                            conflicts.Add(Path.GetFileName(name + ".exe") + " PID " + process.Id + "（" + label + "） " + location);
                        }
                    }
                    finally { process.Dispose(); }
                }
            }
            return conflicts.ToArray();
        }

        private static string ReadVersionForPath(string executablePath)
        {
            DirectoryInfo directory = new DirectoryInfo(Path.GetDirectoryName(executablePath));
            for (int i = 0; directory != null && i < 6; i++, directory = directory.Parent)
            {
                string versionFile = Path.Combine(directory.FullName, "VERSION");
                if (!File.Exists(versionFile)) continue;
                try { return File.ReadAllText(versionFile, Encoding.UTF8).Trim().Trim('\uFEFF'); }
                catch { return ""; }
            }
            return "";
        }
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
    public class TrafficRule
    {
        public string id;
        public string name;
        public bool enabled = true;
        public string process;
        public string source_cidr;
        public string target_type;
        public string target;
        public string ports;
        public string action;
        public string profile_id;
    }
    public class ProxyProfile
    {
        public string id;
        public string name;
        public string type;
        public string host;
        public int port;
        public bool udp = true;
    }
    public class RulesConfig
    {
        public string preset; public string[] direct_processes; public string[] proxy_processes;
        public CustomRule[] custom;
        public TrafficRule[] traffic_rules;
    }
    public class GeoConfig { public string source; public bool auto_update; }
    public class ProxyPolicy
    {
        public string mode; public string when_tun_healthy; public string when_tun_down;
        public string when_upstream_down; public bool restore_on_exit; public bool backup_original;
    }
    public class SupervisorConfig
    {
        public int upstream_interval_s; public int upstream_fail_threshold;
        public int health_interval_s; public string health_target; public int fail_threshold;
        public int start_timeout_s; public int[] restart_backoff_s; public int max_failures_in_10min;
        public int log_rotate_mb; public int log_keep;
        // false (default) = when the discovered node CIDRs change, only log + re-render the yaml; the new
        // route-exclude-address is applied at the next natural TUN start. true = old behaviour: rebuild
        // the whole TUN immediately (minutes of downtime on a large route table) — opt in only if you know
        // you need the new exclusion right away.
        public bool node_cidr_rebuild;
        // Windows Mobile Hotspot (ICS) and a whole-machine TUN cannot both forward DIRECT traffic on this
        // host: with SharedAccess on, every unbound/pinned DIRECT dial still ends up in the TUN and dies
        // (verified 5-way A/B: tun.enable=false -> baidu 200/0.11s; tun.enable=true with gVisor|system|mixed
        // and interface-name set or empty -> DIRECT i/o timeout, PROXY fine). So while a hotspot is active we
        // temporarily yield the TUN and let the user-session proxy guard carry the browser.
        // null (absent from config\localegress.json) = enabled.
        public bool? hotspot_compat;
        public bool HotspotCompatEnabled { get { return !hotspot_compat.HasValue || hotspot_compat.Value; } }
        // Port for the phone-facing proxy that hotspot mode opens on the hotspot adapter's own address
        // (never 0.0.0.0). 0 or absent = 8899. It is a second inbound listener inside the running mihomo,
        // so the PC's own system proxy (xray 11808 during hotspot mode) is untouched.
        public int hotspot_proxy_port;
        public int HotspotProxyPort { get { return hotspot_proxy_port > 0 ? hotspot_proxy_port : 8899; } }
        // The physical egress adapter is pinned into `interface-name` at render time. When the machine
        // changes network while the TUN is up (Wi-Fi <-> Ethernet, unplug/replug, VPN up), that name goes
        // stale and mihomo fails every DIRECT dial with "interface not found" while the TUN still looks
        // healthy. The supervisor watches for a *stable* change (3 consecutive checks) and then re-renders
        // the yaml and reloads it through the loopback controller (PUT /configs?force=true): no TUN
        // teardown, no service restart. null (absent) = enabled.
        public bool? interface_rewire;
        public bool InterfaceRewireEnabled { get { return !interface_rewire.HasValue || interface_rewire.Value; } }
    }
    public class GovernorConfig { public int poll_ms; public int tun_health_interval_s; public bool flush_dns; }
    public class DoctorConfig { public bool redact_paths; }
    public class ControllerConfig { public bool enabled; public int port; public bool find_process; }

    public class Config
    {
        public int version;
        public PathsConfig paths;
        public UpstreamConfig upstream;
        public ProxyProfile[] proxy_profiles;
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
            if (proxy_profiles == null) proxy_profiles = new ProxyProfile[0];
            if (rules.traffic_rules == null) rules.traffic_rules = new TrafficRule[0];
            HashSet<string> profileIds = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            foreach (ProxyProfile profile in proxy_profiles)
            {
                if (profile == null) throw new InvalidDataException("proxy_profiles contains null");
                if (string.IsNullOrWhiteSpace(profile.id) || !Regex.IsMatch(profile.id, "^[A-Za-z0-9_-]{1,32}$"))
                    throw new InvalidDataException("proxy profile id invalid");
                if (!profileIds.Add(profile.id)) throw new InvalidDataException("proxy profile id duplicated: " + profile.id);
                if (string.IsNullOrWhiteSpace(profile.name)) throw new InvalidDataException("proxy profile name missing");
                if (profile.type != "socks5" && profile.type != "http") throw new InvalidDataException("proxy profile type invalid: " + profile.name);
                if (!ValidProxyHost(profile.host)) throw new InvalidDataException("proxy profile host invalid: " + profile.name);
                if (profile.port < 1 || profile.port > 65535) throw new InvalidDataException("proxy profile port out of range: " + profile.name);
            }
            if (rules.direct_processes != null)
            {
                foreach (string process in rules.direct_processes)
                    if (!string.IsNullOrWhiteSpace(process) && process.IndexOfAny(new char[] { ',', '(', ')', '"', '\'', '\r', '\n', '\t', '/', '\\' }) >= 0)
                        throw new InvalidDataException("rules.direct_processes contains an invalid process name");
            }
            foreach (TrafficRule rule in rules.traffic_rules)
            {
                if (rule == null) throw new InvalidDataException("traffic_rules contains null");
                if (string.IsNullOrWhiteSpace(rule.name)) throw new InvalidDataException("traffic rule name missing");
                if (string.IsNullOrWhiteSpace(rule.action) ||
                    (rule.action != "proxy" && rule.action != "direct" && rule.action != "block" && rule.action != "profile"))
                    throw new InvalidDataException("traffic rule action invalid: " + rule.name);
                bool hasMatch = false;
                if (!string.IsNullOrWhiteSpace(rule.process))
                {
                    if (rule.process.IndexOfAny(new char[] { ',', '(', ')', '"', '\'', '\r', '\n', '\t', '/', '\\' }) >= 0)
                        throw new InvalidDataException("traffic rule process invalid: " + rule.name);
                    hasMatch = true;
                }
                if (!string.IsNullOrWhiteSpace(rule.source_cidr))
                {
                    if (!ValidCidr(rule.source_cidr)) throw new InvalidDataException("traffic rule source CIDR invalid: " + rule.name);
                    hasMatch = true;
                }
                if (!string.IsNullOrWhiteSpace(rule.target_type))
                {
                    if (rule.target_type != "domain" && rule.target_type != "domain-suffix" && rule.target_type != "ip-cidr")
                        throw new InvalidDataException("traffic rule target type invalid: " + rule.name);
                    if (string.IsNullOrWhiteSpace(rule.target) || rule.target.IndexOfAny(new char[] { ',', '(', ')', '\r', '\n' }) >= 0)
                        throw new InvalidDataException("traffic rule target invalid: " + rule.name);
                    if (rule.target_type == "ip-cidr" && !ValidCidr(rule.target))
                        throw new InvalidDataException("traffic rule target CIDR invalid: " + rule.name);
                    if (rule.target_type != "ip-cidr" && rule.target.IndexOfAny(new char[] { ' ', '\t', '*', '?', '\r', '\n' }) >= 0)
                        throw new InvalidDataException("traffic rule domain invalid: " + rule.name);
                    hasMatch = true;
                }
                if (!string.IsNullOrWhiteSpace(rule.ports))
                {
                    if (!ValidPortList(rule.ports)) throw new InvalidDataException("traffic rule ports invalid: " + rule.name);
                    hasMatch = true;
                }
                if (rule.enabled && !hasMatch) throw new InvalidDataException("enabled traffic rule needs at least one match: " + rule.name);
                if (rule.action == "profile" && !profileIds.Contains(rule.profile_id ?? ""))
                    throw new InvalidDataException("traffic rule profile missing: " + rule.name);
            }
            string[] presets = new string[] { "cn-direct", "global", "direct", "browser-only" };
            if (Array.IndexOf(presets, rules.preset) < 0) throw new InvalidDataException("rules.preset invalid");
            if (dns == null || dns.mode != "fake-ip") throw new InvalidDataException("only dns.mode=fake-ip is supported");
            if (proxy_policy == null) throw new InvalidDataException("missing proxy_policy");
            if (proxy_policy.mode != "managed" && proxy_policy.mode != "respect-user") throw new InvalidDataException("proxy_policy.mode invalid");
            if (supervisor == null) throw new InvalidDataException("missing supervisor");
            if (supervisor.restart_backoff_s == null || supervisor.restart_backoff_s.Length == 0) supervisor.restart_backoff_s = new int[] { 5, 15, 60 };
            if (supervisor.health_target == null) supervisor.health_target = "1.1.1.1:443";
            if (supervisor.upstream_interval_s <= 0) supervisor.upstream_interval_s = 15;
            if (supervisor.upstream_fail_threshold <= 0) supervisor.upstream_fail_threshold = 3;
            if (supervisor.health_interval_s <= 0) supervisor.health_interval_s = 60;
            if (ip == null) ip = new IpConfig();
            if (controller == null) controller = new ControllerConfig();
            if (controller.port < 1 || controller.port > 65535) controller.port = 9090;
            if (controller.enabled && controller.port < 1) throw new InvalidDataException("controller.port out of range");
        }

        private static bool ValidCidr(string value)
        {
            try
            {
                string[] parts = value.Split('/');
                IPAddress address;
                if (parts.Length != 2 || !IPAddress.TryParse(parts[0], out address)) return false;
                int bits;
                if (!int.TryParse(parts[1], out bits)) return false;
                int max = address.AddressFamily == AddressFamily.InterNetwork ? 32 : 128;
                return bits >= 0 && bits <= max;
            }
            catch { return false; }
        }

        private static bool ValidProxyHost(string value)
        {
            if (string.IsNullOrWhiteSpace(value)) return false;
            string host = value.Trim();
            IPAddress address;
            if (IPAddress.TryParse(host, out address)) return true;
            if (host.Length > 253 || host.IndexOfAny(new char[] { '"', '\'', ',', '/', '\\', ':', ' ', '\t', '\r', '\n' }) >= 0) return false;
            string[] labels = host.Split('.');
            foreach (string label in labels)
            {
                if (label.Length < 1 || label.Length > 63 || label[0] == '-' || label[label.Length - 1] == '-') return false;
                for (int i = 0; i < label.Length; i++)
                {
                    char c = label[i];
                    if (!(char.IsLetterOrDigit(c) || c == '-')) return false;
                }
            }
            return true;
        }

        private static bool ValidPortList(string value)
        {
            string[] items = value.Split(new char[] { ',', ';' }, StringSplitOptions.RemoveEmptyEntries);
            if (items.Length == 0) return false;
            foreach (string raw in items)
            {
                string[] range = raw.Trim().Split('-');
                int first, last;
                if (range.Length < 1 || range.Length > 2 || !int.TryParse(range[0].Trim(), out first)) return false;
                last = first;
                if (range.Length == 2 && !int.TryParse(range[1].Trim(), out last)) return false;
                if (first < 1 || last > 65535 || first > last) return false;
            }
            return true;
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
                    if (keep < 1) keep = 1;              // never end up with zero rotated copies
                    if (keep > 20) keep = 20;            // bounded: 20 x maxMb is the hard ceiling per area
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
        public static bool IsPublicRoutableIPv4(IPAddress ip)
        {
            if (ip == null || ip.AddressFamily != AddressFamily.InterNetwork) return false;
            byte[] b = ip.GetAddressBytes();
            if (b[0] == 0) return false;                                // 0.0.0.0/8
            if (b[0] == 10) return false;                               // 10.0.0.0/8
            if (b[0] == 100 && b[1] >= 64 && b[1] <= 127) return false; // 100.64.0.0/10 (CGNAT)
            if (b[0] == 127) return false;                              // 127.0.0.0/8 (loopback)
            if (b[0] == 169 && b[1] == 254) return false;               // 169.254.0.0/16 (link-local)
            if (b[0] == 172 && b[1] >= 16 && b[1] <= 31) return false;  // 172.16.0.0/12
            if (b[0] == 192 && b[1] == 0 && b[2] == 0) return false;    // 192.0.0.0/24
            if (b[0] == 192 && b[1] == 168) return false;               // 192.168.0.0/16
            if (b[0] == 198 && (b[1] == 18 || b[1] == 19)) return false;// 198.18.0.0/15 (Fake-IP)
            if (b[0] >= 224) return false;                              // 224.0.0.0/4 multicast + 240.0.0.0/4 reserved
            return true;
        }
        // Node-CIDR discovery: only the *tunnel* peer matters, because route-exclude-address has to keep
        // that one IP out of the TUN (otherwise xray's traffic to its node is captured by TUN, handed to
        // the upstream, and loops).
        //
        // The old version took every established peer of the local upstream plus every direct_process
        // (mihomo / xray / SpeedLink). Under a "smart" route those processes also open dozens of
        // short-lived direct sockets to CN CDNs, so the discovered set changed on almost every poll and
        // the watcher rebuilt the whole TUN for it — watcher.log 2026-12-19 18:17:08 and 18:28:54,
        // ~5 minutes of broken routing each time.
        //
        // Narrowing rules:
        //   1. tier 1 = PIDs listening on upstream.port (the process that owns the tunnel);
        //      tier 2 = direct_processes, only when tier 1 yields nothing;
        //   2. peer must be a public IPv4 on a plausible proxy port;
        //   3. the socket must be at least NodeCidrMinAgeSec old — the tunnel is opened when the tunnel
        //      process starts and stays, while CDN sockets come and go within seconds;
        //   4. at most NodeCidrLimit peers, oldest first.
        private const int NodeCidrLimit = 2;
        private const int NodeCidrMinAgeSec = 120;

        public static string[] DiscoverUpstreamNodeCidrs(Config cfg)
        {
            HashSet<string> result = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            try
            {
                if (cfg == null || cfg.upstream == null || cfg.upstream.port < 1) return new string[0];
                int port = cfg.upstream.port;
                string procFilter = "";
                if (cfg.rules != null && cfg.rules.direct_processes != null)
                {
                    List<string> names = new List<string>();
                    foreach (string p in cfg.rules.direct_processes)
                    {
                        if (string.IsNullOrWhiteSpace(p)) continue;
                        string clean = p.Trim();
                        if (clean.EndsWith(".exe", StringComparison.OrdinalIgnoreCase)) clean = clean.Substring(0, clean.Length - 4);
                        clean = clean.Replace("'", "''");
                        if (clean.Length > 0) names.Add("'" + clean + "'");
                    }
                    if (names.Count > 0) procFilter = string.Join(",", names.ToArray());
                }
                // public IPv4 + plausible proxy port + long-lived socket
                string peerFilter = "Where-Object { $_.RemoteAddress -match '^(\\d{1,3}\\.){3}\\d{1,3}$' } "
                    + "| Where-Object { $_.RemoteAddress -notmatch '^(127\\.|10\\.|169\\.254\\.|0\\.)' } "
                    + "| Where-Object { $_.RemoteAddress -notmatch '^(192\\.168\\.|198\\.1[89]\\.)' } "
                    + "| Where-Object { $_.RemoteAddress -notmatch '^172\\.(1[6-9]|2[0-9]|3[01])\\.' } "
                    + "| Where-Object { $_.RemotePort -in @(443,8443,80,8080,1080,3128,8081,4443,2053,2054,2083,2087,2096,8388) } "
                    + "| Where-Object { $_.CreationTime -lt (Get-Date).AddSeconds(-" + NodeCidrMinAgeSec + ") }";

                string ps = "$ErrorActionPreference='SilentlyContinue'; "
                    + "function Peers($ids) { "
                    + "if (-not $ids -or $ids.Count -eq 0) { return @() }; "
                    + "return @(Get-NetTCPConnection -State Established | Where-Object { $ids -contains $_.OwningProcess } | "
                    + peerFilter + " | Sort-Object CreationTime | Select-Object -ExpandProperty RemoteAddress) }; "
                    + "$listen = @(Get-NetTCPConnection -LocalPort " + port + " -State Listen | Select-Object -ExpandProperty OwningProcess -Unique); "
                    + "$r = @(Peers $listen); ";
                if (!string.IsNullOrEmpty(procFilter))
                {
                    // Fallback tier: only when the listener owns no qualifying peer (e.g. the real tunnel
                    // is held by a helper process instead of the one that accepts on upstream.port).
                    ps += "if ($r.Count -eq 0) { $pids = @(); "
                        + "foreach ($n in @(" + procFilter + ")) { $gp = Get-Process -Name $n -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Id; if ($gp) { $pids += $gp } }; "
                        + "$r = @(Peers $pids) }; ";
                }
                ps += "$r | Select-Object -Unique | Select-Object -First " + NodeCidrLimit;

                string raw = Capture("powershell.exe", "-NoProfile -ExecutionPolicy Bypass -EncodedCommand " + Convert.ToBase64String(Encoding.Unicode.GetBytes(ps)));
                if (!string.IsNullOrEmpty(raw))
                {
                    string[] lines = raw.Split(new char[] { '\r', '\n' }, StringSplitOptions.RemoveEmptyEntries);
                    foreach (string line in lines)
                    {
                        if (result.Count >= NodeCidrLimit) break;
                        IPAddress ip;
                        if (IPAddress.TryParse(line.Trim(), out ip) && IsPublicRoutableIPv4(ip))
                        {
                            result.Add(ip.ToString() + "/32");
                        }
                    }
                }
            }
            catch { }
            List<string> sorted = new List<string>(result);
            sorted.Sort(StringComparer.OrdinalIgnoreCase);
            return sorted.ToArray();
        }
        public static NetworkInterface TunAdapter(Config cfg)
        {
            foreach (NetworkInterface ni in NetworkInterface.GetAllNetworkInterfaces())
            {
                if (ni.Name == cfg.tun.adapter_name && ni.OperationalStatus == OperationalStatus.Up) return ni;
            }
            return null;
        }

        // Windows Mobile Hotspot (ICS / SharedAccess) always gives the sharing adapter the fixed subnet
        // 192.168.137.0/24 with 192.168.137.1 on it. That address is the signal we watch: no adapter name
        // is hard-coded, and nothing else on a normal machine owns .1 of that subnet.
        // Returns the adapter name when a hotspot is live, null otherwise.
        public static string HotspotAdapter(Config cfg)
        {
            string address; int prefix;
            return HotspotAdapter(cfg, out address, out prefix);
        }

        // Same probe, but also hands back the address and prefix to bind the LAN proxy on (never 0.0.0.0).
        public static string HotspotAdapter(Config cfg, out string address, out int prefixLength)
        {
            address = ""; prefixLength = 0;
            string tunName = cfg != null && cfg.tun != null ? (cfg.tun.adapter_name ?? "") : "";
            foreach (NetworkInterface ni in NetworkInterface.GetAllNetworkInterfaces())
            {
                if (ni.OperationalStatus != OperationalStatus.Up) continue;
                if (ni.NetworkInterfaceType == NetworkInterfaceType.Loopback) continue;
                if (ni.NetworkInterfaceType == NetworkInterfaceType.Tunnel) continue;
                if (!string.IsNullOrEmpty(tunName) && string.Equals(ni.Name, tunName, StringComparison.OrdinalIgnoreCase)) continue;
                string desc = (ni.Description ?? "").ToLowerInvariant();
                if (desc.Contains("wintun") || desc.Contains("wireguard") || desc.Contains("teredo") || desc.Contains("isatap")) continue;
                try
                {
                    foreach (UnicastIPAddressInformation ua in ni.GetIPProperties().UnicastAddresses)
                    {
                        if (ua.Address == null || ua.Address.AddressFamily != AddressFamily.InterNetwork) continue;
                        byte[] b = ua.Address.GetAddressBytes();
                        if (b[0] == 192 && b[1] == 168 && b[2] == 137 && b[3] == 1)
                        {
                            address = ua.Address.ToString();
                            prefixLength = ua.PrefixLength > 0 ? ua.PrefixLength : 24;
                            return ni.Name;
                        }
                    }
                }
                catch { }
            }
            return null;
        }

        /// <summary>"192.168.137.0/24" for a hotspot address + prefix (never a wildcard).</summary>
        public static string SubnetCidr(string address, int prefixLength)
        {
            IPAddress ip;
            if (!IPAddress.TryParse(address, out ip) || ip.AddressFamily != AddressFamily.InterNetwork) return "";
            if (prefixLength < 8 || prefixLength > 30) prefixLength = 24;
            byte[] b = ip.GetAddressBytes();
            uint v = ((uint)b[0] << 24) | ((uint)b[1] << 16) | ((uint)b[2] << 8) | b[3];
            uint mask = prefixLength == 0 ? 0u : 0xFFFFFFFFu << (32 - prefixLength);
            v &= mask;
            return ((v >> 24) & 0xFF) + "." + ((v >> 16) & 0xFF) + "." + ((v >> 8) & 0xFF) + "." + (v & 0xFF) + "/" + prefixLength;
        }

        /// <summary>True when something is really listening on that port (specific address or wildcard).</summary>
        public static bool PortListening(int port)
        {
            if (port < 1) return false;
            try
            {
                foreach (IPEndPoint ep in IPGlobalProperties.GetIPGlobalProperties().GetActiveTcpListeners())
                    if (ep.Port == port) return true;
            }
            catch { }
            return false;
        }

        // One row of the read-only "what is listening on this machine" view (Upstream page).
        // Deliberately descriptive only: nothing here is ever fed back into the recovery whitelist, so an
        // unknown listener shows up as "other" and stays untouched.
        public sealed class Listener
        {
            public string Address = "";
            public int Port;
            public int Pid;
            public string Process = "";
        }

        /// <summary>
        /// Every TCP listener with its owning process. Route table + process name come from one
        /// PowerShell pass (Get-NetTCPConnection), so there is no per-port process lookup storm.
        /// Falls back to the in-process API (no PID) when the cmdlet is unavailable.
        /// </summary>
        public static Listener[] Listeners(out string error)
        {
            error = "";
            List<Listener> rows = new List<Listener>();
            try
            {
                string ps = "$ErrorActionPreference='SilentlyContinue'; $ProgressPreference='SilentlyContinue'; "
                    + "Get-NetTCPConnection -State Listen | ForEach-Object { "
                    + "  $n=''; try { $n=(Get-Process -Id $_.OwningProcess -ErrorAction Stop).ProcessName } catch { } "
                    + "  \"$($_.LocalAddress)|$($_.LocalPort)|$($_.OwningProcess)|$n\" }";
                string raw = Capture("powershell.exe", "-NoProfile -ExecutionPolicy Bypass -EncodedCommand "
                    + Convert.ToBase64String(Encoding.Unicode.GetBytes(ps)));
                if (!string.IsNullOrEmpty(raw))
                {
                    foreach (string line in raw.Split(new char[] { '\r', '\n' }, StringSplitOptions.RemoveEmptyEntries))
                    {
                        string[] p = line.Trim().Split('|');
                        if (p.Length < 3) continue;
                        Listener l = new Listener();
                        l.Address = p[0].Trim();
                        int port, pid;
                        if (!int.TryParse(p[1].Trim(), out port) || port < 1) continue;
                        l.Port = port;
                        if (int.TryParse(p[2].Trim(), out pid) && pid > 0) l.Pid = pid;
                        if (p.Length > 3) l.Process = p[3].Trim();
                        rows.Add(l);
                    }
                }
            }
            catch (Exception ex) { error = ex.Message; }

            if (rows.Count == 0)
            {
                // Native fallback: addresses and ports only, owner unknown.
                try
                {
                    foreach (IPEndPoint ep in IPGlobalProperties.GetIPGlobalProperties().GetActiveTcpListeners())
                    {
                        Listener l = new Listener();
                        l.Address = ep.Address.ToString();
                        l.Port = ep.Port;
                        l.Pid = 0;
                        l.Process = "";
                        rows.Add(l);
                    }
                }
                catch (Exception ex) { error = ex.Message; }
            }

            // Stable order: wildcard/loopback first by port, the way a person reads a port list.
            rows.Sort(delegate(Listener a, Listener b)
            {
                if (a.Port != b.Port) return a.Port.CompareTo(b.Port);
                return string.CompareOrdinal(a.Address, b.Address);
            });
            return rows.ToArray();
        }

        /// <summary>
        /// Maintains the one inbound rule that lets only the hotspot subnet reach the hotspot proxy:
        /// TCP, LocalPort=port, RemoteAddress=subnet, Allow. Converged by name, so repeated entries never
        /// pile up rules. Returns true when the rule is in place afterwards.
        /// </summary>
        public static bool EnsureHotspotFirewall(int port, string subnetCidr, out string error)
        {
            error = "";
            if (port < 1 || string.IsNullOrEmpty(subnetCidr)) { error = "invalid port or subnet"; return false; }
            string name = "LocalEgress-Hotspot-" + port;
            string script = "$ErrorActionPreference='Stop'; $ProgressPreference='SilentlyContinue'; "
                + "$name='" + name + "'; $sub='" + subnetCidr + "'; $port=" + port + "; "
                + "$old=@(Get-NetFirewallRule -DisplayName $name -ErrorAction SilentlyContinue); "
                + "$ok=$false; "
                + "foreach($r in $old){ $pf=$r|Get-NetFirewallPortFilter; $af=$r|Get-NetFirewallAddressFilter; "
                + "  if($r.Enabled -eq 'True' -and $r.Action -eq 'Allow' -and $r.Direction -eq 'Inbound' -and \"$($pf.Protocol)\" -eq 'TCP' -and \"$($pf.LocalPort)\" -eq \"$port\" -and (($af.RemoteAddress -join ',') -eq $sub)){ $ok=$true } }; "
                + "if(-not $ok){ foreach($r in $old){ Remove-NetFirewallRule -InputObject $r -ErrorAction SilentlyContinue }; "
                + "  New-NetFirewallRule -DisplayName $name -Direction Inbound -Action Allow -Protocol TCP -LocalPort $port -RemoteAddress $sub -Profile Any -Description 'LocalEgress hotspot compat proxy (auto)' | Out-Null }; "
                + "if(@(Get-NetFirewallRule -DisplayName $name -ErrorAction SilentlyContinue).Count -ge 1){ exit 0 } else { exit 1 }";
            string encoded = Convert.ToBase64String(Encoding.Unicode.GetBytes(script));
            int code = Run("powershell.exe", "-NoProfile -ExecutionPolicy Bypass -EncodedCommand " + encoded);
            if (code == 0) return true;
            error = "New-NetFirewallRule exit " + code;
            return false;
        }

        /// <summary>Removes every rule the hotspot mode ever created (idempotent, name-scoped).</summary>
        public static void RemoveHotspotFirewall(int port)
        {
            string script = "$ProgressPreference='SilentlyContinue'; "
                + "Get-NetFirewallRule -DisplayName 'LocalEgress-Hotspot-*' -ErrorAction SilentlyContinue | Remove-NetFirewallRule -ErrorAction SilentlyContinue; "
                + "exit 0";
            if (port > 0) { /* names carry the port; the wildcard sweep covers all of them */ }
            string encoded = Convert.ToBase64String(Encoding.Unicode.GetBytes(script));
            Run("powershell.exe", "-NoProfile -ExecutionPolicy Bypass -EncodedCommand " + encoded);
        }
        // One resolved physical egress path: the gateway we lease a /32 route for *and* the adapter
        // name we hand to mihomo as `interface-name`.
        public sealed class OutboundPath
        {
            public string Gateway;
            public string InterfaceName;
            public int InterfaceIndex;
            public string Source;
            public override string ToString()
            {
                return (string.IsNullOrEmpty(InterfaceName) ? "?" : InterfaceName)
                    + " gw=" + (string.IsNullOrEmpty(Gateway) ? "?" : Gateway)
                    + " ifIndex=" + InterfaceIndex + " (" + Source + ")";
            }
        }

        private static OutboundPath cachedOutbound;
        private static string cachedOutboundTun = "\u0000";
        private static DateTime cachedOutboundAt = DateTime.MinValue;

        // Resolves the adapter that actually carries default-route traffic, TUN excluded.
        //
        // This matters because mihomo's `tun.auto-detect-interface` does its own detection and, when
        // Windows Mobile Hotspot is on, the ICS adapter (WLAN 3 / 192.168.137.1, InterfaceMetric tied
        // with the physical NIC) can win that detection. mihomo then binds its DIRECT sockets to the
        // hotspot adapter, which has no gateway: PROXY still works (it only dials 127.0.0.1) while every
        // DIRECT dial dies. Pinning `interface-name` removes the guesswork.
        //
        // Route table first: it is the only source that knows InterfaceMetric, and it is the only way to
        // skip the TUN itself (with auto-route on, the TUN owns the default path and a plain
        // "best interface" API would answer "Meta"). Native enumeration is the fallback.
        public static OutboundPath Outbound(Config cfg)
        {
            string tunName = cfg != null && cfg.tun != null ? (cfg.tun.adapter_name ?? "") : "";
            if (cachedOutboundAt != DateTime.MinValue
                && string.Equals(cachedOutboundTun, tunName, StringComparison.OrdinalIgnoreCase)
                && (DateTime.UtcNow - cachedOutboundAt).TotalSeconds < 5)
                return cachedOutbound;

            OutboundPath path = OutboundViaRouteTable(cfg, tunName);
            if (path == null) path = OutboundNative(cfg, tunName);

            cachedOutbound = path;
            cachedOutboundTun = tunName;
            cachedOutboundAt = DateTime.UtcNow;
            return path;
        }

        // Aliases of adapters that never carry real egress traffic. Matched against the alias because
        // that is all Get-NetRoute exposes; the native path also checks the description.
        private const string VirtualAdapterPattern =
            "vEthernet|Hyper-V|VMware|VirtualBox|WSL|Docker|TAP-|Wintun|Wi-Fi Direct|Wireless Direct|Local Area Connection|Npcap|Loopback";

        private static OutboundPath OutboundViaRouteTable(Config cfg, string tunName)
        {
            try
            {
                string tun = (tunName ?? "").Replace("'", "''");
                // Emit ifIndex + next hop only, never the adapter name: the alias is localized (a translated adapter name)
                // and a redirected powershell.exe child decodes its stdout with the OEM code page, so a
                // non-ASCII name would come back mangled and fail the name check below.
                string ps = "$ErrorActionPreference='SilentlyContinue'; "
                    + "$r = Get-NetRoute -AddressFamily IPv4 -DestinationPrefix 0.0.0.0/0,0.0.0.0/1,128.0.0.0/1 | "
                    + "Where-Object { $_.InterfaceAlias -ne '" + tun + "' -and $_.NextHop -ne '0.0.0.0' "
                    + "-and -not ($_.InterfaceAlias -match '" + VirtualAdapterPattern + "') } | "
                    + "Sort-Object @{Expression={ [int]$_.RouteMetric + [int]$_.InterfaceMetric }},ifIndex | "
                    + "Select-Object -First 1; "
                    + "if ($r) { Write-Output ($r.ifIndex.ToString() + '|' + $r.NextHop) }";
                string raw = Capture("powershell.exe", "-NoProfile -ExecutionPolicy Bypass -EncodedCommand "
                    + Convert.ToBase64String(Encoding.Unicode.GetBytes(ps)));
                if (string.IsNullOrEmpty(raw)) return null;
                string[] lines = raw.Trim().Split(new char[] { '\r', '\n' }, StringSplitOptions.RemoveEmptyEntries);
                if (lines.Length == 0) return null;
                string[] parts = lines[0].Trim().Split('|');
                if (parts.Length < 2) return null;
                int ifIndex;
                if (!int.TryParse(parts[0].Trim(), out ifIndex) || ifIndex < 1) return null;
                string gateway = parts[1].Trim();
                IPAddress parsed;
                if (!IPAddress.TryParse(gateway, out parsed) || parsed.AddressFamily != AddressFamily.InterNetwork) return null;
                if (gateway == "0.0.0.0") return null;

                string name = InterfaceNameByIndex(ifIndex);
                if (string.IsNullOrEmpty(name)) return null;
                if (string.Equals(name, tunName, StringComparison.OrdinalIgnoreCase)) return null;
                return new OutboundPath { Gateway = gateway, InterfaceName = name, InterfaceIndex = ifIndex, Source = "route-table" };
            }
            catch (Exception ex)
            {
                try { if (cfg != null) Log.Write(cfg, "watcher", "outbound route-table lookup error: " + ex.Message); } catch { }
                return null;
            }
        }

        private static string InterfaceNameByIndex(int ifIndex)
        {
            try
            {
                foreach (NetworkInterface ni in NetworkInterface.GetAllNetworkInterfaces())
                {
                    IPv4InterfaceProperties v4 = null;
                    try { v4 = ni.GetIPProperties().GetIPv4Properties(); } catch { }
                    if (v4 == null || v4.Index != ifIndex) continue;
                    if (ni.OperationalStatus != OperationalStatus.Up) continue;
                    return ni.Name;
                }
            }
            catch { }
            return null;
        }

        private static OutboundPath OutboundNative(Config cfg, string tunName)
        {
            OutboundPath best = null;
            int bestScore = int.MaxValue;
            try
            {
                foreach (NetworkInterface ni in NetworkInterface.GetAllNetworkInterfaces())
                {
                    if (ni == null) continue;
                    if (ni.OperationalStatus != OperationalStatus.Up) continue;
                    if (ni.NetworkInterfaceType == NetworkInterfaceType.Loopback) continue;
                    if (ni.NetworkInterfaceType == NetworkInterfaceType.Tunnel) continue;
                    if (!string.IsNullOrEmpty(tunName) && string.Equals(ni.Name, tunName, StringComparison.OrdinalIgnoreCase)) continue;

                    string meta = ((ni.Name ?? "") + " " + (ni.Description ?? "")).ToLowerInvariant();
                    if (Regex.IsMatch(meta, "(^|[^a-z])(vethernet|hyper-v|vmware|virtualbox|wsl|docker|tap-|wintun|wi-fi direct|wireless direct|local area connection|hosted network)"))
                        continue;

                    IPInterfaceProperties props = null;
                    try { props = ni.GetIPProperties(); } catch { continue; }
                    if (props == null) continue;

                    bool hasIpv4 = false;
                    bool hasGateway = false;
                    foreach (UnicastIPAddressInformation ua in props.UnicastAddresses)
                    {
                        if (ua == null || ua.Address == null || ua.Address.AddressFamily != AddressFamily.InterNetwork) continue;
                        hasIpv4 = true;
                        byte[] b = ua.Address.GetAddressBytes();
                        // 198.18.0.0/15 is the TUN's fake-ip range; never treat it as a real egress.
                        if (b[0] == 198 && (b[1] == 18 || b[1] == 19)) { hasIpv4 = false; break; }
                    }
                    if (!hasIpv4) continue;
                    // The hotspot / ICS private side (e.g. 192.168.137.1) has an IPv4 address but no
                    // gateway; requiring one is what keeps it out of the egress choice.
                    foreach (GatewayIPAddressInformation gw in props.GatewayAddresses)
                    {
                        if (gw == null || gw.Address == null) continue;
                        if (gw.Address.AddressFamily != AddressFamily.InterNetwork) continue;
                        if (gw.Address.ToString() == "0.0.0.0") continue;
                        hasGateway = true;
                        break;
                    }
                    if (!hasGateway) continue;

                    int score = (ni.NetworkInterfaceType == NetworkInterfaceType.Ethernet || ni.NetworkInterfaceType == NetworkInterfaceType.Wireless80211) ? 0 : 10000;
                    if (meta.Contains("virtual") || meta.Contains("pseudo")) score += 5000;

                    int ifIndex = 9999;
                    try
                    {
                        IPv4InterfaceProperties v4 = props.GetIPv4Properties();
                        if (v4 != null) ifIndex = v4.Index;
                    }
                    catch { }
                    score += ifIndex;

                    foreach (GatewayIPAddressInformation gw in props.GatewayAddresses)
                    {
                        if (gw == null || gw.Address == null) continue;
                        if (gw.Address.AddressFamily != AddressFamily.InterNetwork) continue;
                        string gwStr = gw.Address.ToString();
                        if (gwStr == "0.0.0.0") continue;
                        if (score < bestScore)
                        {
                            bestScore = score;
                            best = new OutboundPath { Gateway = gwStr, InterfaceName = ni.Name, InterfaceIndex = ifIndex, Source = "native" };
                        }
                        break;
                    }
                }
            }
            catch (Exception ex)
            {
                try { if (cfg != null) Log.Write(cfg, "watcher", "gateway native lookup error: " + ex.Message); } catch { }
            }
            return best;
        }

        public static string Gateway(Config cfg)
        {
            OutboundPath path = Outbound(cfg);
            if (path != null && !string.IsNullOrEmpty(path.Gateway)) return path.Gateway;

            try { if (cfg != null) Log.Write(cfg, "watcher", "outbound path unresolved"); } catch { }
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
                    if (p.HasExited && p.ExitCode != 0 && string.IsNullOrWhiteSpace(output) && !string.IsNullOrWhiteSpace(error))
                        return "capture failed (exit " + p.ExitCode + "): " + error;
                    return output;
                }
            }
            catch (Exception ex) { return "capture failed: " + ex.Message; }
        }
        private static int RunPowerShell(string script)
        {
            string encoded = Convert.ToBase64String(Encoding.Unicode.GetBytes(script));
            return Run("powershell.exe", "-NoProfile -ExecutionPolicy Bypass -EncodedCommand " + encoded);
        }
        private static int RouteQuery(string gateway, int ifIndex)
        {
            IPAddress address;
            if (!IPAddress.TryParse(gateway, out address) || address.AddressFamily != AddressFamily.InterNetwork || ifIndex < 1) return 2;
            string script = "$ErrorActionPreference='Stop'; $ProgressPreference='SilentlyContinue'; try { $r=Get-NetRoute -AddressFamily IPv4 -DestinationPrefix '" + address + "/32' -InterfaceIndex " + ifIndex + " -NextHop '0.0.0.0' -RouteMetric 1 -ErrorAction Stop; if($r){exit 0}else{exit 1} } catch { if($_.Exception.Message -match 'No MSFT_NetRoute|No matching|not found|does not exist'){exit 1}; exit 2 }";
            return RunPowerShell(script);
        }
        public static bool RouteExists(string gateway, int ifIndex)
        {
            // Unknown is treated as present so callers fail closed instead of adding or dropping routes.
            return RouteQuery(gateway, ifIndex) != 1;
        }
        public static bool AddRoute(string gateway, int ifIndex)
        {
            IPAddress address;
            if (!IPAddress.TryParse(gateway, out address) || address.AddressFamily != AddressFamily.InterNetwork || ifIndex < 1) return false;
            if (RouteQuery(address.ToString(), ifIndex) != 1) return false;
            int code = Run("route.exe", "add " + address + " mask 255.255.255.255 0.0.0.0 if " + ifIndex + " metric 1");
            return code == 0 && RouteQuery(address.ToString(), ifIndex) == 0;
        }
        public static bool DeleteRoute(string gateway, int ifIndex)
        {
            IPAddress address;
            if (!IPAddress.TryParse(gateway, out address) || address.AddressFamily != AddressFamily.InterNetwork || ifIndex < 1) return true;
            int before = RouteQuery(address.ToString(), ifIndex);
            if (before == 1) return true;
            if (before != 0) return false;
            Run("route.exe", "delete " + address + " mask 255.255.255.255 0.0.0.0 if " + ifIndex + " metric 1");
            return RouteQuery(address.ToString(), ifIndex) == 1;
        }
        // Deletes every IPv4 route for <gateway>/32 sitting on <ifIndex>, whatever its next hop or metric.
        // Sweeps the legacy "protect the gateway" route older builds added to the TUN: on Windows that
        // route is a black hole (the gateway is captured by the TUN, mihomo does not proxy a LAN target and
        // the packet dies), verified by hand - ping/HTTP to the router failed until the route was deleted.
        // Returns the number of routes removed, or -1 when the query itself failed.
        public static int DeleteRoutesOnInterface(string gateway, int ifIndex)
        {
            IPAddress address;
            if (!IPAddress.TryParse(gateway, out address) || address.AddressFamily != AddressFamily.InterNetwork || ifIndex < 1) return 0;
            string script = "$ErrorActionPreference='Stop'; $ProgressPreference='SilentlyContinue'; "
                + "$r=@(Get-NetRoute -AddressFamily IPv4 -DestinationPrefix '" + address + "/32' -InterfaceIndex " + ifIndex + " -ErrorAction SilentlyContinue); "
                + "if($r.Count -eq 0){ '0'; exit 0 }; $n=0; foreach($x in $r){ try { $x | Remove-NetRoute -Confirm:$false -ErrorAction Stop | Out-Null; $n++ } catch {} }; $n";
            string encoded = Convert.ToBase64String(Encoding.Unicode.GetBytes(script));
            string output = Capture("powershell.exe", "-NoProfile -ExecutionPolicy Bypass -EncodedCommand " + encoded);
            int n;
            if (int.TryParse((output ?? "").Trim(), out n)) return n;
            return -1;
        }
        /// <summary>Condenses a Capture() failure payload into one short line (drops the CLIXML prelude
        /// PowerShell writes to stderr when a child process is started without a real console).</summary>
        private static string CaptureFailureDetail(string text)
        {
            if (string.IsNullOrEmpty(text)) return "(no output)";
            string s = text.Trim();
            int clixml = s.IndexOf("<CLIXML", StringComparison.OrdinalIgnoreCase);
            if (clixml > 0) s = s.Substring(0, clixml).Trim();
            s = s.Replace("\r", " ").Replace("\n", " ");
            while (s.IndexOf("  ", StringComparison.Ordinal) >= 0) s = s.Replace("  ", " ");
            if (s.Length > 400) s = s.Substring(0, 400) + "…";
            return s;
        }

        public static RouteEntry[] RouteSnapshot()
        {
            string script = "$ErrorActionPreference='Stop'; $ProgressPreference='SilentlyContinue'; $r=@(Get-NetRoute -ErrorAction Stop | ForEach-Object { [pscustomobject]@{ destinationPrefix=[string]$_.DestinationPrefix; nextHop=[string]$_.NextHop; interfaceIndex=[int]$_.InterfaceIndex; routeMetric=[int]$_.RouteMetric; policyStore=[string]$_.PolicyStore } }); ConvertTo-Json -InputObject $r -Compress -Depth 5";
            string raw = Capture("powershell.exe", "-NoProfile -ExecutionPolicy Bypass -EncodedCommand " + Convert.ToBase64String(Encoding.Unicode.GetBytes(script)));
            string json = raw == null ? "" : raw.Trim();
            // Capture() reports non-zero exits as "capture failed (exit N): <stderr>", so the old
            // "capture failed:" prefix test never matched and the raw CLIXML blob was fed to the JSON
            // parser ("invalid JSON primitive: <"). Match the bare prefix and pass the stderr through readably.
            if (json.Length == 0 || json.StartsWith("capture failed", StringComparison.OrdinalIgnoreCase))
                throw new InvalidDataException("could not snapshot the Windows route table: " + CaptureFailureDetail(json));
            RouteEntry[] routes = new JavaScriptSerializer().Deserialize<RouteEntry[]>(json);
            if (routes == null) routes = new RouteEntry[0];
            foreach (RouteEntry route in routes) if (string.IsNullOrEmpty(route.policyStore)) route.policyStore = "ActiveStore";
            return routes;
        }
        public static RouteEntry[] RoutesAddedOnInterface(RouteEntry[] baseline, RouteEntry[] current, int ifIndex)
        {
            HashSet<string> existing = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            if (baseline != null) foreach (RouteEntry route in baseline) if (route != null) existing.Add(RouteKey(route));
            List<RouteEntry> added = new List<RouteEntry>();
            if (current != null)
            {
                foreach (RouteEntry route in current)
                {
                    if (route == null || route.interfaceIndex != ifIndex) continue;
                    if (!existing.Contains(RouteKey(route))) added.Add(route);
                }
            }
            return added.ToArray();
        }
        public static bool HasRouteEntry(RouteEntry[] routes, RouteEntry expected)
        {
            if (routes == null || expected == null) return false;
            string key = RouteKey(expected);
            foreach (RouteEntry route in routes) if (route != null && string.Equals(RouteKey(route), key, StringComparison.OrdinalIgnoreCase)) return true;
            return false;
        }
        public static bool HasRouteAtDestination(RouteEntry[] routes, RouteEntry expected)
        {
            if (routes == null || expected == null) return false;
            string prefix = expected.destinationPrefix ?? "";
            string store = expected.policyStore ?? "ActiveStore";
            foreach (RouteEntry route in routes)
            {
                if (route == null) continue;
                string routeStore = string.IsNullOrEmpty(route.policyStore) ? "ActiveStore" : route.policyStore;
                if (route.interfaceIndex == expected.interfaceIndex
                    && string.Equals(route.destinationPrefix ?? "", prefix, StringComparison.OrdinalIgnoreCase)
                    && string.Equals(routeStore, store, StringComparison.OrdinalIgnoreCase)) return true;
            }
            return false;
        }
        public static RouteEntry[] MergeRouteEntries(RouteEntry[] first, RouteEntry[] second)
        {
            List<RouteEntry> merged = new List<RouteEntry>();
            if (first != null) merged.AddRange(first);
            if (second != null)
            {
                foreach (RouteEntry route in second) if (route != null && !HasRouteEntry(merged.ToArray(), route)) merged.Add(route);
            }
            return merged.ToArray();
        }
        private static string RouteKey(RouteEntry route)
        {
            return (route.destinationPrefix ?? "").ToLowerInvariant() + "|" + (route.nextHop ?? "").ToLowerInvariant() + "|"
                + route.interfaceIndex + "|" + route.routeMetric + "|" + (route.policyStore ?? "").ToLowerInvariant();
        }
        private static int RouteEntryQuery(RouteEntry route)
        {
            if (route == null || string.IsNullOrEmpty(route.destinationPrefix) || string.IsNullOrEmpty(route.nextHop)
                || route.interfaceIndex < 1 || route.routeMetric < 0) return 2;
            string prefix = route.destinationPrefix.Replace("'", "''");
            string nextHop = route.nextHop.Replace("'", "''");
            string store = (route.policyStore ?? "ActiveStore").Replace("'", "''");
            string family = prefix.IndexOf(':') >= 0 ? "IPv6" : "IPv4";
            string script = "$ErrorActionPreference='Stop'; $ProgressPreference='SilentlyContinue'; try { $r=Get-NetRoute -AddressFamily " + family + " -DestinationPrefix '" + prefix + "' -InterfaceIndex " + route.interfaceIndex
                + " -NextHop '" + nextHop + "' -RouteMetric " + route.routeMetric + " -ErrorAction Stop | Where-Object { $storeName=[string]$_.PolicyStore; if(-not $storeName){$storeName='ActiveStore'}; $storeName -eq '" + store + "' }; if($r){exit 0}else{exit 1} } catch { if($_.Exception.Message -match 'No MSFT_NetRoute|No matching|not found|does not exist'){exit 1}; exit 2 }";
            return RunPowerShell(script);
        }
        public static bool RouteEntryExists(RouteEntry route) { return RouteEntryQuery(route) != 1; }
        public static bool RouteEntryVariantExists(RouteEntry route)
        {
            if (route == null || string.IsNullOrEmpty(route.destinationPrefix) || route.interfaceIndex < 1) return false;
            string prefix = route.destinationPrefix.Replace("'", "''");
            string store = (route.policyStore ?? "ActiveStore").Replace("'", "''");
            string family = prefix.IndexOf(':') >= 0 ? "IPv6" : "IPv4";
            string script = "$ErrorActionPreference='Stop'; $ProgressPreference='SilentlyContinue'; try { $r=Get-NetRoute -AddressFamily " + family + " -DestinationPrefix '" + prefix + "' -InterfaceIndex " + route.interfaceIndex
                + " -ErrorAction Stop | Where-Object { $storeName=[string]$_.PolicyStore; if(-not $storeName){$storeName='ActiveStore'}; $storeName -eq '" + store + "' }; if($r){exit 0}else{exit 1} } catch { if($_.Exception.Message -match 'No MSFT_NetRoute|No matching|not found|does not exist'){exit 1}; exit 2 }";
            return RunPowerShell(script) == 0;
        }
        public static bool DeleteRouteEntry(RouteEntry route)
        {
            int before = RouteEntryQuery(route);
            if (before == 1) return true;
            if (before != 0) return false;
            string prefix = route.destinationPrefix.Replace("'", "''");
            string nextHop = route.nextHop.Replace("'", "''");
            string store = (route.policyStore ?? "ActiveStore").Replace("'", "''");
            string family = prefix.IndexOf(':') >= 0 ? "IPv6" : "IPv4";
            string script = "$ErrorActionPreference='Stop'; $ProgressPreference='SilentlyContinue'; $r=Get-NetRoute -AddressFamily " + family + " -DestinationPrefix '" + prefix + "' -InterfaceIndex " + route.interfaceIndex
                + " -NextHop '" + nextHop + "' -RouteMetric " + route.routeMetric + " -ErrorAction Stop | Where-Object { $storeName=[string]$_.PolicyStore; if(-not $storeName){$storeName='ActiveStore'}; $storeName -eq '" + store + "' }; if(-not $r){exit 1}; $r | Remove-NetRoute -Confirm:$false -ErrorAction Stop";
            if (RunPowerShell(script) != 0) return false;
            return RouteEntryQuery(route) == 1;
        }
        public static void FlushDns() { Run("ipconfig.exe", "/flushdns"); }
        public static bool GetTunIpv6Binding(Config cfg, out bool enabled)
        {
            enabled = false;
            string name = (cfg.tun.adapter_name ?? "").Replace("'", "''");
            string script = "$ProgressPreference='SilentlyContinue'; $b=Get-NetAdapterBinding -Name '" + name + "' -ComponentID 'ms_tcpip6' -ErrorAction SilentlyContinue | Select-Object -First 1; if($null -eq $b){exit 3}; if($b.Enabled){Write-Output 'enabled'}else{Write-Output 'disabled'}";
            string result = Capture("powershell.exe", "-NoProfile -ExecutionPolicy Bypass -EncodedCommand " + Convert.ToBase64String(Encoding.Unicode.GetBytes(script))).Trim();
            if (string.Equals(result, "enabled", StringComparison.OrdinalIgnoreCase)) { enabled = true; return true; }
            if (string.Equals(result, "disabled", StringComparison.OrdinalIgnoreCase)) { enabled = false; return true; }
            return false;
        }
        public static bool SetTunIpv6Binding(Config cfg, bool enabled)
        {
            string name = (cfg.tun.adapter_name ?? "").Replace("'", "''");
            string command = enabled ? "Enable-NetAdapterBinding" : "Disable-NetAdapterBinding";
            string script = "$ErrorActionPreference='Stop'; " + command + " -Name '" + name + "' -ComponentID 'ms_tcpip6' -ErrorAction Stop | Out-Null";
            return RunPowerShell(script) == 0;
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
            int wanted = cfg != null && cfg.controller != null ? cfg.controller.port : 9090;
            if (wanted < 1 || wanted > 65535) wanted = 9090;

            // Reuse an existing entry when it already points at the configured port: once mihomo is
            // running it owns that port, so "port busy" must NOT be read as "choose another port". The
            // old code did that and rotated url + secret on every render while the running mihomo kept
            // the old ones, so every controller call (reload, /connections) answered 401.
            ControllerInfo ci = Load();
            if (ci != null)
            {
                if (ci.port == wanted)
                {
                    ProtectFile(FilePath);
                    return ci;
                }
                // Valid entry, different port. Follow the config only when the configured port is free
                // (nothing to collide with); keep the secret so a still-running mihomo stays reachable
                // until the next apply. When the port is taken, leave the stored entry alone instead of
                // flip-flopping between two ports on every render.
                if (IsFree(wanted))
                {
                    ControllerInfo moved = new ControllerInfo();
                    moved.port = wanted;
                    moved.url = "http://127.0.0.1:" + wanted;
                    moved.secret = ci.secret;
                    Renderer.AtomicWriteText(FilePath, new JavaScriptSerializer().Serialize(moved));
                    ProtectFile(FilePath);
                    return moved;
                }
                ProtectFile(FilePath);
                return ci;
            }
            int port = FindFree(wanted);
            ci = new ControllerInfo();
            ci.port = port;
            ci.url = "http://127.0.0.1:" + port;
            ci.secret = NewSecret();
            Renderer.AtomicWriteText(FilePath, new JavaScriptSerializer().Serialize(ci));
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
        private static readonly string[] BaseExcludeCidrs = new string[] {
            "127.0.0.0/8", "10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16", "169.254.0.0/16"
        };
        private static readonly string[] PinnedProxySuffixes = new string[] {
            "google.com", "googleapis.com", "gstatic.com", "googleusercontent.com"
        };

        public static void AtomicWriteText(string destPath, string content)
        {
            string dir = Path.GetDirectoryName(destPath);
            if (!string.IsNullOrEmpty(dir)) Directory.CreateDirectory(dir);
            string tmpPath = destPath + ".tmp";
            File.WriteAllText(tmpPath, content, new UTF8Encoding(false));
            if (File.Exists(destPath)) File.Replace(tmpPath, destPath, null);
            else File.Move(tmpPath, destPath);
        }

        // Returns the adapter name to pin, or "" to leave mihomo on auto-detect.
        // Validated against the live adapter table because a name mihomo cannot resolve is worse than
        // no name at all: `mihomo -t` still passes and then every DIRECT dial fails.
        public static string OutboundInterfaceForMihomo(Config cfg)
        {
            try
            {
                Probes.OutboundPath path = Probes.Outbound(cfg);
                if (path == null || string.IsNullOrEmpty(path.InterfaceName)) return "";
                if (cfg != null && cfg.tun != null
                    && string.Equals(path.InterfaceName, cfg.tun.adapter_name, StringComparison.OrdinalIgnoreCase))
                    return "";
                foreach (NetworkInterface ni in NetworkInterface.GetAllNetworkInterfaces())
                {
                    if (!string.Equals(ni.Name, path.InterfaceName, StringComparison.OrdinalIgnoreCase)) continue;
                    if (ni.OperationalStatus != OperationalStatus.Up) continue;
                    if (ni.NetworkInterfaceType == NetworkInterfaceType.Loopback) continue;
                    if (ni.NetworkInterfaceType == NetworkInterfaceType.Tunnel) continue;
                    return ni.Name;
                }
                return "";
            }
            catch { return ""; }
        }

        public static string Render(Config cfg)
        {
            return Render(cfg, Probes.DiscoverUpstreamNodeCidrs(cfg));
        }

        /// <summary>
        /// The adapter name currently written into the generated yaml's top-level `interface-name`.
        /// Empty when the line is a comment (nothing pinned) or the file is missing. Used to decide
        /// whether the live egress adapter still matches what mihomo was started with.
        /// </summary>
        public static string PinnedInterface()
        {
            try
            {
                if (!File.Exists(AppPaths.GeneratedConfig)) return "";
                foreach (string line in File.ReadAllLines(AppPaths.GeneratedConfig))
                {
                    string t = line.Trim();
                    if (t.StartsWith("#")) continue;
                    if (!t.StartsWith("interface-name:", StringComparison.OrdinalIgnoreCase)) continue;
                    string v = t.Substring("interface-name:".Length).Trim().Trim('"').Trim();
                    return v;
                }
            }
            catch { }
            return "";
        }

        public static string Render(Config cfg, string[] nodeExcludeCidrs)
        {
            Directory.CreateDirectory(AppPaths.MihomoDir);
            List<string> dynamicCidrs = new List<string>();
            if (nodeExcludeCidrs != null)
            {
                HashSet<string> seen = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
                foreach (string c in nodeExcludeCidrs)
                {
                    if (!string.IsNullOrWhiteSpace(c) && seen.Add(c.Trim())) dynamicCidrs.Add(c.Trim());
                }
                dynamicCidrs.Sort(StringComparer.OrdinalIgnoreCase);
            }

            StringBuilder sb = new StringBuilder();
            sb.AppendLine("mode: rule");
            sb.AppendLine("ipv6: " + B(cfg.ip.ipv6));
            sb.AppendLine("log-level: warning");
            // Pin the physical egress adapter. mihomo's own auto-detection can pick the Windows Mobile
            // Hotspot / ICS adapter (192.168.137.1, InterfaceMetric tied with the real NIC), which has no
            // gateway: PROXY keeps working while every DIRECT dial dies. Empty name = keep auto-detect.
            string outboundIf = OutboundInterfaceForMihomo(cfg);
            if (!string.IsNullOrEmpty(outboundIf))
                sb.AppendLine("interface-name: \"" + outboundIf + "\"");
            else
                sb.AppendLine("# interface-name: unresolved, relying on tun.auto-detect-interface");
            if (cfg.controller != null && cfg.controller.enabled)
            {
                ControllerInfo ci = ControllerStore.Ensure(cfg);
                sb.AppendLine("external-controller: 127.0.0.1:" + ci.port);
                sb.AppendLine("secret: \"" + ci.secret + "\"");
            }
            // find-process-mode is always "strict", even with the controller on. "always" makes mihomo
            // resolve the owning process of *every* connection on a whole-machine TUN (CPU + latency cost
            // for one extra column in /connections). cfg.controller.find_process is kept for config
            // compatibility and deliberately ignored here.
            sb.AppendLine("find-process-mode: strict");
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
            // Keep mihomo's per-destination finder on *as a fallback*, even though we pin above.
            // dialer precedence is: interface-name (dialer.DefaultInterface) first, finder only when that
            // is empty, so the pin still wins and the hotspot case cannot drift onto WLAN 3. The finder
            // never returns the TUN adapter name and returns "<invalid>" when detection fails, so the
            // worst case is a fast, explicit dial error instead of a packet that re-enters our own TUN
            // ("reject loopback connection" - verified on gVisor when a DIRECT dial goes out unbound).
            // A wrong `interface-name` is fatal in a way `mihomo -t` cannot see (verified: -t exits 0,
            // every DIRECT dial then fails with "interface not found"), so the name is still validated
            // against the live adapter table before it is written.
            sb.AppendLine("  auto-detect-interface: true");
            sb.AppendLine("  strict-route: " + B(cfg.tun.strict_route));
            sb.AppendLine("  route-exclude-address:");
            foreach (string cidr in BaseExcludeCidrs) sb.AppendLine("    - " + cidr);
            foreach (string cidr in dynamicCidrs) sb.AppendLine("    - " + cidr);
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
            if (cfg.proxy_profiles != null)
            {
                foreach (ProxyProfile profile in cfg.proxy_profiles)
                {
                    UpstreamConfig u = new UpstreamConfig();
                    u.type = profile.type; u.host = profile.host; u.port = profile.port; u.udp = profile.udp;
                    AppendProxy(sb, ProfileProxyName(profile.id), u);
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
            // Layer 1: proxy kernel & upstream node IP direct bypass BEFORE QUIC reject
            if (cfg.rules.direct_processes != null) foreach (string p in cfg.rules.direct_processes) sb.AppendLine("  - PROCESS-NAME," + p + ",DIRECT");
            foreach (string cidr in dynamicCidrs) sb.AppendLine("  - IP-CIDR," + cidr + ",DIRECT,no-resolve");
            sb.AppendLine("  - IP-CIDR,127.0.0.0/8,DIRECT,no-resolve");
            sb.AppendLine("  - IP-CIDR,192.168.0.0/16,DIRECT,no-resolve");
            sb.AppendLine("  - IP-CIDR,10.0.0.0/8,DIRECT,no-resolve");
            sb.AppendLine("  - IP-CIDR,172.16.0.0/12,DIRECT,no-resolve");
            // Layer 2: block app-level QUIC (UDP 443) so clients stay on stable TCP HTTP/2
            sb.AppendLine("  - AND,((NETWORK,UDP),(DST-PORT,443)),REJECT");
            if (cfg.rules.preset == "direct")
            {
                sb.AppendLine("  - MATCH,DIRECT");
            }
            else
            {
                // Layer 3: pin core Google/Gemini domains to single PROXY group before CN rules
                if (cfg.rules.preset != "browser-only")
                {
                    foreach (string suffix in PinnedProxySuffixes)
                        sb.AppendLine("  - DOMAIN-SUFFIX," + suffix + ",PROXY");
                }
                if (cfg.rules.traffic_rules != null)
                {
                    foreach (TrafficRule rule in cfg.rules.traffic_rules)
                    {
                        if (rule != null && rule.enabled) AppendTrafficRule(sb, cfg, rule);
                    }
                }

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
            }
            AtomicWriteText(AppPaths.GeneratedConfig, sb.ToString());
            if (cfg.controller != null && cfg.controller.enabled) ControllerStore.ProtectFile(AppPaths.GeneratedConfig);
            return AppPaths.GeneratedConfig;
        }

        public static string ProfileProxyName(string id) { return "LEPROFILE_" + id; }

        private static void AppendTrafficRule(StringBuilder sb, Config cfg, TrafficRule rule)
        {
            List<string> criteria = new List<string>();
            if (!string.IsNullOrWhiteSpace(rule.process)) criteria.Add("PROCESS-NAME," + rule.process.Trim());
            if (!string.IsNullOrWhiteSpace(rule.source_cidr)) criteria.Add("SRC-IP-CIDR," + rule.source_cidr.Trim());
            if (!string.IsNullOrWhiteSpace(rule.target_type))
            {
                string target = rule.target.Trim();
                if (rule.target_type == "domain") criteria.Add("DOMAIN," + target);
                else if (rule.target_type == "domain-suffix") criteria.Add("DOMAIN-SUFFIX," + target);
                else if (rule.target_type == "ip-cidr") criteria.Add("IP-CIDR," + target + ",no-resolve");
            }
            if (!string.IsNullOrWhiteSpace(rule.ports))
                criteria.Add("DST-PORT," + rule.ports.Replace(';', ',').Replace(" ", ""));
            if (criteria.Count == 0) return;

            string action;
            if (rule.action == "direct") action = "DIRECT";
            else if (rule.action == "block") action = "REJECT";
            else if (rule.action == "profile") action = ProfileProxyName(rule.profile_id);
            else action = "PROXY";

            if (criteria.Count == 1) sb.AppendLine("  - " + criteria[0] + "," + action);
            else sb.AppendLine("  - AND,((" + string.Join("),(", criteria.ToArray()) + "))," + action);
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

    public class RouteEntry
    {
        public string destinationPrefix;
        public string nextHop;
        public int interfaceIndex;
        public int routeMetric;
        public string policyStore;
    }

    public class State
    {
        public int version;
        public string leaseId;
        public string phase;
        public string completedAt;
        public string gateway;
        public string adapter;
        public int interfaceIndex;
        public string startedAt;
        public bool routeWasPresent;
        public bool routeMayHaveBeenAdded;
        public bool legacyRouteJournal;
        public RouteEntry[] routeBaseline;
        public RouteEntry[] ownedRoutes;
        public bool processPlanned;
        public string processAttemptedAt;
        public int processId;
        public long processStartUtcTicks;
        public string processPath;
        public bool ipv6Known;
        public bool ipv6WasEnabled;
        public bool ipv6ChangePlanned;
        public bool ipv6Changed;

        public static bool Exists { get { return File.Exists(AppPaths.StateFile); } }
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
            string temp = AppPaths.StateFile + ".tmp";
            File.WriteAllText(temp, new JavaScriptSerializer().Serialize(this), new UTF8Encoding(false));
            if (File.Exists(AppPaths.StateFile)) File.Replace(temp, AppPaths.StateFile, null);
            else File.Move(temp, AppPaths.StateFile);
        }
        public void SaveCompleted()
        {
            Directory.CreateDirectory(AppPaths.DataDir);
            string completed = Path.Combine(AppPaths.DataDir, "state.last.json");
            string temp = completed + ".tmp";
            File.WriteAllText(temp, new JavaScriptSerializer().Serialize(this), new UTF8Encoding(false));
            if (File.Exists(completed)) File.Replace(temp, completed, null);
            else File.Move(temp, completed);
        }
        public static bool Delete()
        {
            try { if (File.Exists(AppPaths.StateFile)) File.Delete(AppPaths.StateFile); } catch { return false; }
            try { string temp = AppPaths.StateFile + ".tmp"; if (File.Exists(temp)) File.Delete(temp); } catch { }
            return !File.Exists(AppPaths.StateFile);
        }
    }

    public class StatusSnapshot
    {
        public string time; public bool upstream; public bool adapter; public bool health;
        public int proxyEnable; public string proxyServer; public int mihomoPid;
        public string preset; public string service; public string lastError;
        public string activeUpstream; public string[] conflicts;
        public bool controller;
        // Hotspot compatibility mode: TUN deliberately yielded while a Windows Mobile Hotspot is up.
        // GUI treats this as an intentional state, not a fault.
        public bool hotspotCompat; public string hotspotAdapter;
        // "192.168.137.1:8899" while the hotspot proxy is open, empty otherwise: the address to type into
        // the phone's Wi-Fi proxy field. The phone works without it too (plain ICS direct).
        public string hotspotProxy;
        // Physical adapter mihomo is currently pinned to (empty = auto-detect). Lets the GUI show which
        // network the DIRECT path goes out of, and proves a runtime re-pin actually happened.
        public string outboundInterface;
        // Lease identity, published so nothing has to guess who owns what: the service lease this
        // snapshot belongs to, its phase, and - when recovery is blocked - the exact reason plus the
        // fact that the journal is being retained. Read-only for every other component.
        public string leaseId; public string leasePhase; public string leaseOwner;
        public bool recoveryBlocked; public string recoveryBlockedReason; public string recoveryRequestedAt;
        public void Save()
        {
            try
            {
                Renderer.AtomicWriteText(AppPaths.StatusFile, new JavaScriptSerializer().Serialize(this));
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
            bool partialTrafficRule = false;

            if (type == "process")
            {
                if (cfg.rules.direct_processes != null)
                {
                    foreach (string p in cfg.rules.direct_processes)
                    {
                        if (string.Equals(p, v, StringComparison.OrdinalIgnoreCase)) { d.action = "DIRECT"; d.matched = "direct_processes"; d.note = "exact"; return d; }
                    }
                }
                if (cfg.rules.preset == "direct") { d.action = "DIRECT"; d.matched = "preset=direct"; d.note = "preset"; return d; }
                Decision trafficDecision;
                if (TryTrafficRule(cfg, "process", v, ref partialTrafficRule, out trafficDecision)) { d = trafficDecision; return d; }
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
                if (cfg.rules.custom != null)
                {
                    foreach (CustomRule r in cfg.rules.custom)
                    {
                        if (r.type == "process" && string.Equals(r.value, v, StringComparison.OrdinalIgnoreCase))
                        {
                            d.action = r.action.ToUpperInvariant(); d.matched = "custom process:" + r.value; d.note = "exact"; return d;
                        }
                    }
                }
                d.action = "PROXY"; d.matched = "preset=" + cfg.rules.preset; d.note = "preset";
                if (partialTrafficRule) d.note = "approx (matching rule needs other fields)";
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
                if (cfg.rules.preset == "direct") { d.action = "DIRECT"; d.matched = "preset=direct"; d.note = "preset"; return d; }
                Decision trafficDecision;
                if (TryTrafficRule(cfg, "ip", v, ref partialTrafficRule, out trafficDecision)) { d = trafficDecision; return d; }
                d.action = "PROXY"; d.matched = "preset=" + cfg.rules.preset; d.note = "approx (GEOIP not evaluated)";
                if (partialTrafficRule) d.note = "approx (matching rule needs other fields)";
                return d;
            }

            // domain
            string domain = v.ToLowerInvariant();
            if (cfg.rules.preset == "direct") { d.action = "DIRECT"; d.matched = "preset=direct"; d.note = "preset"; return d; }
            Decision domainDecision;
            if (TryTrafficRule(cfg, "domain", domain, ref partialTrafficRule, out domainDecision)) { d = domainDecision; return d; }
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
            if (cfg.rules.preset == "browser-only") { d.action = "DIRECT"; d.matched = "browser-only default"; d.note = "preset"; return d; }
            if (cfg.rules.preset == "global") { d.action = "PROXY"; d.matched = "preset=global"; d.note = "preset"; return d; }
            if (domain.EndsWith(".cn") || domain.EndsWith(".xn--fiqs8s"))
            {
                d.action = "DIRECT"; d.matched = "cn-suffix"; d.note = "approx (GEOSITE not evaluated)"; return d;
            }
            d.note = partialTrafficRule ? "approx (matching rule needs other fields)" : "approx (GEOSITE not evaluated)";
            return d;
        }

        private static bool TryTrafficRule(Config cfg, string type, string value, ref bool partial, out Decision decision)
        {
            decision = null;
            if (cfg.rules.traffic_rules == null) return false;
            foreach (TrafficRule rule in cfg.rules.traffic_rules)
            {
                if (rule == null || !rule.enabled) continue;
                bool valueMatched = false;
                bool usableCondition = false;
                if (type == "process" && !string.IsNullOrWhiteSpace(rule.process))
                {
                    usableCondition = true;
                    valueMatched = string.Equals(rule.process.Trim(), value, StringComparison.OrdinalIgnoreCase);
                }
                else if (type == "domain" && (rule.target_type == "domain" || rule.target_type == "domain-suffix"))
                {
                    usableCondition = true;
                    string target = (rule.target ?? "").Trim().ToLowerInvariant();
                    valueMatched = rule.target_type == "domain" ? value == target : (value == target || value.EndsWith("." + target, StringComparison.OrdinalIgnoreCase));
                }
                else if (type == "ip" && rule.target_type == "ip-cidr")
                {
                    usableCondition = true;
                    valueMatched = IsInCidr(value, rule.target);
                }
                if (!usableCondition || !valueMatched) continue;

                bool hasOther = (!string.IsNullOrWhiteSpace(rule.process) && type != "process")
                    || !string.IsNullOrWhiteSpace(rule.source_cidr)
                    || (!string.IsNullOrWhiteSpace(rule.target_type) &&
                        !((type == "domain" && (rule.target_type == "domain" || rule.target_type == "domain-suffix"))
                          || (type == "ip" && rule.target_type == "ip-cidr")))
                    || !string.IsNullOrWhiteSpace(rule.ports);
                if (hasOther) { partial = true; continue; }

                decision = new Decision();
                if (rule.action == "direct") decision.action = "DIRECT";
                else if (rule.action == "block") decision.action = "REJECT";
                else if (rule.action == "profile") decision.action = Renderer.ProfileProxyName(rule.profile_id);
                else decision.action = "PROXY";
                decision.matched = "traffic rule:" + rule.name;
                decision.note = "exact";
                return true;
            }
            return false;
        }

        private static bool IsInCidr(string ipText, string cidr)
        {
            try
            {
                string[] parts = (cidr ?? "").Split('/');
                IPAddress ip, network;
                int bits;
                if (parts.Length != 2 || !IPAddress.TryParse(ipText, out ip) || !IPAddress.TryParse(parts[0], out network)
                    || !int.TryParse(parts[1], out bits)) return false;
                byte[] a = ip.GetAddressBytes();
                byte[] n = network.GetAddressBytes();
                if (a.Length != n.Length || bits < 0 || bits > a.Length * 8) return false;
                int full = bits / 8;
                int remain = bits % 8;
                for (int i = 0; i < full; i++) if (a[i] != n[i]) return false;
                if (remain > 0)
                {
                    int mask = 0xff << (8 - remain);
                    if ((a[full] & mask) != (n[full] & mask)) return false;
                }
                return true;
            }
            catch { return false; }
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
            // LocalSystem HKCU is not the interactive user's WinINET proxy. The user-session
            // proxy guard owns that state and reports it through its own log/journal.
            try
            {
                string wh = Probes.Capture("netsh.exe", "winhttp show proxy");
                if (!string.IsNullOrEmpty(wh))
                {
                    bool hasProxy = Regex.IsMatch(wh, @"Proxy Server\(s\)\s*:\s*\S", RegexOptions.IgnoreCase) ||
                                    Regex.IsMatch(wh, @"ProxyServer\s*:\s*\S");
                    bool direct = wh.IndexOf("Direct access", StringComparison.OrdinalIgnoreCase) >= 0;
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
        private State activeLease;
        private int failCount;
        private DateTime lastFail = DateTime.MinValue;
        private bool pauseLogged;          // "paused after N failures" is logged once per pause episode
        private int healthFails;
        private DateTime lastHealth = DateTime.MinValue;
        private DateTime lastUpstreamCheck = DateTime.MinValue;
        private bool cachedUp;
        private bool cachedHealth;
        private string cachedActiveUpstream = "none";
        private int upstreamFails;
        private string[] activeNodeCidrs = new string[0];
        private string pendingNodeCidrsKey = "";
        private int pendingNodeStableCount;
        private DateTime lastNodeCheck = DateTime.MinValue;
        private string lastError = "";
        private string[] conflicts = new string[0];
        private DateTime lastConflictScan = DateTime.MinValue;
        private bool recoveryBlocked;
        private string recoveryError = "";
        private DateTime lastRecoveryAttempt = DateTime.MinValue;
        private string lastRecoveryRequest = "";     // ISO time of the last manual "retry recovery" that was honoured
        private DateTime configStamp = DateTime.MinValue;   // mtime of config\localegress.json we last loaded
        // Hotspot compatibility mode (see SupervisorConfig.hotspot_compat).
        private bool hotspotCompat;
        private string hotspotAdapter = "";
        private string hotspotAddress = "";
        private string hotspotProxy = "";      // "<hotspot ip>:<port>" while the phone-facing listener is open
        private int hotspotPrefix = 24;
        private int hotspotHits;
        private int hotspotMisses;
        private const int HotspotEnterTicks = 2;    // ~2s of a live hotspot before yielding the TUN
        private const int HotspotExitTicks = 5;     // ~5s of "no hotspot" before taking the TUN back
        // Runtime interface healing (see SupervisorConfig.interface_rewire).
        private string pinnedInterface = "";        // adapter name mihomo was told to bind DIRECT sockets to
        private string ifaceCandidate = "";         // last freshly detected name that differs from the pin
        private int ifaceHits;                      // consecutive checks that saw the same new name
        private DateTime lastIfaceCheck = DateTime.MinValue;
        private const int IfaceStableChecks = 3;    // ~30s at the 10s probe cadence

        public Supervisor(Config cfg) { this.cfg = cfg; Log.Init(cfg); }

        public void Start()
        {
            try { configStamp = File.GetLastWriteTimeUtc(AppPaths.ConfigFile); } catch { }
            conflicts = Conflicts.Detect(cfg);
            foreach (string c in conflicts) Log.Write(cfg, "watcher", "CONFLICT: " + c);
            RecoverPendingLease();
            running = true;
            if (recoveryBlocked)
            {
                lastError = recoveryError;
                lastRecoveryAttempt = DateTime.Now;
                WriteStatus("recovery-required");
                Log.Write(cfg, "watcher", "RECOVERY REQUIRED: " + recoveryError);
            }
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
            WriteStatus(recoveryBlocked ? "recovery-required" : "stopped");
            Log.Write(cfg, "watcher", "supervisor stopped");
        }

        // --- Hotspot compatibility mode -------------------------------------------------------------
        // A whole-machine TUN and Windows Mobile Hotspot (SharedAccess/ICS) cannot both forward DIRECT
        // traffic on this host (5-way A/B, hotspot on: tun.enable=false -> baidu 200/0.11s; tun.enable=true
        // with gVisor|system|mixed and interface-name set or empty -> DIRECT i/o timeout, PROXY still 200).
        // While a hotspot is up we ask mihomo to drop the TUN through the loopback controller (the process
        // and the whole service keep running); the user-session proxy guard then turns the system proxy on
        // through its existing "TUN not ready" path. The TUN comes back once the hotspot is gone and has
        // stayed gone for HotspotExitTicks.
        private void HandleHotspotCompat()
        {
            if (cfg == null || cfg.supervisor == null || !cfg.supervisor.HotspotCompatEnabled) return;
            if (recoveryBlocked) return;
            string adapter = null, address = ""; int prefix = 0;
            try { adapter = Probes.HotspotAdapter(cfg, out address, out prefix); } catch { }
            if (!string.IsNullOrEmpty(adapter))
            {
                hotspotHits++; hotspotMisses = 0;
                hotspotAddress = address;
                hotspotPrefix = prefix;
            }
            else { hotspotMisses++; hotspotHits = 0; }

            if (!hotspotCompat && hotspotHits >= HotspotEnterTicks) EnterHotspotMode(adapter);
            else if (hotspotCompat && hotspotMisses >= HotspotExitTicks) ExitHotspotMode();
        }

        private void EnterHotspotMode(string adapter)
        {
            hotspotCompat = true;
            hotspotAdapter = adapter ?? "";
            string err;

            // 1. The phone-facing listener: a second inbound inside the running mihomo, bound to the
            //    hotspot's own address (never 0.0.0.0), so the PC's own proxy path is untouched.
            int port = HotspotProxyPortOrZero(out err);
            string address = hotspotAddress;
            bool lan = false;
            string lanBody = "";
            if (port > 0 && !string.IsNullOrEmpty(address))
            {
                lanBody = "{\"tun\":{\"enable\":false},\"allow-lan\":true,\"bind-address\":\"" + address
                    + "\",\"mixed-port\":" + port + "}";
                string perr;
                if (ControllerCall("PATCH", "/configs", lanBody, out perr)
                    && WaitForLanProxy(address, port, 10, out perr)
                    && WaitForTun(false, 8, out perr))
                {
                    hotspotProxy = address + ":" + port;
                    lan = true;
                    Log.Write(cfg, "watcher", "hotspot compat: phone proxy open on " + hotspotProxy
                        + " (allow-lan=true, bind-address=" + address + ", mixed-port=" + port + ")");
                    string ferr;
                    if (!Probes.EnsureHotspotFirewall(port, Probes.SubnetCidr(address, hotspotPrefix), out ferr))
                        Log.Write(cfg, "watcher", "hotspot compat: firewall rule missing/failed (" + ferr + "); the phone will be blocked");
                    else Log.Write(cfg, "watcher", "hotspot compat: firewall allow TCP " + port + " from "
                        + Probes.SubnetCidr(address, hotspotPrefix) + " in place");
                }
                else
                {
                    hotspotProxy = "";
                    Log.Write(cfg, "watcher", "hotspot compat: phone proxy could not be opened (" + perr + "); continuing with TUN yielded only");
                }
            }
            else
            {
                Log.Write(cfg, "watcher", "hotspot compat: no usable phone-proxy port/address (" + err + "); continuing with TUN yielded only");
            }

            // 2. The TUN has to go either way (ICS + auto-route cannot both forward DIRECT here).
            //    mihomo answers 204 to PATCH /configs even when the change does not take effect, so the
            //    transition is confirmed against GET /configs instead of trusting the status code.
            if (lan)
            {
                Log.Write(cfg, "watcher", "hotspot compat: mobile hotspot on " + hotspotAdapter + ", TUN yielded via controller (service keeps running, system proxy takes over)");
            }
            else if (SetTunEnabled(false, out err) && WaitForTun(false, 10, out err))
            {
                Log.Write(cfg, "watcher", "hotspot compat: mobile hotspot on " + hotspotAdapter + ", TUN yielded via controller (service keeps running, system proxy takes over)");
            }
            else
            {
                // No controller, patch refused, or the TUN still in place: yield it the only other way left.
                Log.Write(cfg, "watcher", "hotspot compat: mobile hotspot on " + hotspotAdapter + ", controller could not yield the TUN (" + err + "), stopping the TUN instead");
                if (tunProc != null || Probes.TunAdapter(cfg) != null)
                {
                    StopTun("hotspot compat");
                    tunProc = null;
                }
            }
            cachedHealth = false;
            healthFails = 0;
        }

        private void ExitHotspotMode()
        {
            hotspotCompat = false;
            string err;
            // One PATCH closes the phone listener and hands the TUN back; both halves are then verified,
            // because mihomo answers 204 to /configs whether or not the change really took effect.
            string body = "{\"tun\":{\"enable\":true},\"allow-lan\":false,\"bind-address\":\"127.0.0.1\",\"mixed-port\":0}";
            bool sent = ControllerCall("PATCH", "/configs", body, out err);
            bool ok = sent && WaitForTun(true, 20, out err);
            bool portOpen = false;
            int lanPort = HotspotPortOf(hotspotProxy);
            try { portOpen = lanPort > 0 && Probes.PortListening(lanPort); } catch { }
            if (portOpen)
            {
                // Second, narrower attempt: the combined patch was accepted but the LAN listener survived.
                string e2;
                ControllerCall("PATCH", "/configs", "{\"allow-lan\":false,\"mixed-port\":0}", out e2);
                Thread.Sleep(800);
                try { portOpen = Probes.PortListening(lanPort); } catch { portOpen = false; }
                Log.Write(cfg, "watcher", portOpen
                    ? "hotspot compat: WARNING phone proxy still listening on port " + lanPort + " after retry"
                    : "hotspot compat: phone proxy closed on retry");
            }
            if (ok)
            {
                AdoptRestoredTun();
                Log.Write(cfg, "watcher", "hotspot compat: hotspot gone (" + hotspotAdapter + "), phone proxy closed, TUN restored via controller");
            }
            else
            {
                // A patched-in TUN would not be in the lease either; rebuild it the normal way instead.
                Log.Write(cfg, "watcher", "hotspot compat: hotspot gone (" + hotspotAdapter + "), controller restore not confirmed (" + err + "), rebuilding the TUN");
                if (tunProc != null) { StopTun("hotspot compat exit"); tunProc = null; }
            }
            try { Probes.RemoveHotspotFirewall(lanPort); } catch { }
            hotspotAdapter = "";
            hotspotProxy = "";
            hotspotAddress = "";
            cachedHealth = false;
            healthFails = 0;
            lastHealth = DateTime.MinValue;
        }

        // --- Runtime interface healing (P1) ---------------------------------------------------------
        // `interface-name` is resolved once, at render time. A laptop that moves from Wi-Fi to Ethernet (or
        // gets a hotspot/VPN adapter in between) leaves mihomo pinned to a name that no longer exists: the
        // TUN stays healthy while every DIRECT dial dies with "interface not found", which looks like an
        // "internet is broken" bug. Watch the live egress adapter instead, require the change to be stable,
        // then re-render and reload the config through the loopback controller. The TUN process is not
        // touched, so an unchanged route table keeps carrying traffic during the swap.
        private void HandleInterfaceRewire()
        {
            if (cfg == null || cfg.supervisor == null || !cfg.supervisor.InterfaceRewireEnabled) return;
            if (hotspotCompat || recoveryBlocked || tunProc == null) { ifaceHits = 0; ifaceCandidate = ""; return; }
            if (lastIfaceCheck != DateTime.MinValue && (DateTime.Now - lastIfaceCheck).TotalSeconds < 10) return;
            lastIfaceCheck = DateTime.Now;

            string detected = "";
            try
            {
                Probes.OutboundPath path = Probes.Outbound(cfg);
                if (path != null) detected = path.InterfaceName ?? "";
            }
            catch { }
            if (string.IsNullOrEmpty(detected)) { ifaceHits = 0; ifaceCandidate = ""; return; }

            if (string.IsNullOrEmpty(pinnedInterface)) pinnedInterface = Renderer.PinnedInterface();
            if (string.Equals(detected, pinnedInterface, StringComparison.OrdinalIgnoreCase))
            {
                ifaceHits = 0; ifaceCandidate = "";
                return;
            }
            if (!string.Equals(detected, ifaceCandidate, StringComparison.OrdinalIgnoreCase))
            {
                ifaceCandidate = detected;
                ifaceHits = 1;
                Log.Write(cfg, "watcher", "egress adapter changed (" + (string.IsNullOrEmpty(pinnedInterface) ? "auto-detect" : pinnedInterface)
                    + " -> " + detected + "), watching for stability (1/" + IfaceStableChecks + ")");
                return;
            }
            ifaceHits++;
            if (ifaceHits < IfaceStableChecks) return;

            // Stable change: rewrite the yaml (the render re-resolves interface-name) and hot-reload it.
            string previous = pinnedInterface;
            try { Renderer.Render(cfg, activeNodeCidrs); }
            catch (Exception ex)
            {
                Log.Write(cfg, "watcher", "egress re-pin: render failed (" + ex.Message + "); keeping " + (string.IsNullOrEmpty(previous) ? "auto-detect" : previous));
                ifaceHits = 0; ifaceCandidate = "";
                return;
            }

            string err;
            string body = "{\"path\":\"" + AppPaths.GeneratedConfig.Replace("\\", "\\\\") + "\",\"payload\":\"\"}";
            if (!ControllerCall("PUT", "/configs?force=true", body, out err))
            {
                // No controller (or it refused): the yaml is correct and applies at the next TUN start.
                Log.Write(cfg, "watcher", "egress re-pin: " + (string.IsNullOrEmpty(previous) ? "auto-detect" : previous)
                    + " -> " + detected + " rendered, but hot reload failed (" + err + "); applies at next TUN start");
                pinnedInterface = detected;
                ifaceHits = 0; ifaceCandidate = "";
                return;
            }

            string verifyErr;
            if (WaitForInterfaceName(detected, 10, out verifyErr))
            {
                pinnedInterface = detected;
                Log.Write(cfg, "watcher", "egress re-pinned at runtime: " + (string.IsNullOrEmpty(previous) ? "auto-detect" : previous)
                    + " -> " + detected + " (PUT /configs?force=true, TUN untouched)");
            }
            else
            {
                // Sent and accepted, but the live value did not follow. Do not retry-loop: the name may be
                // reported only after the next dialer rebuild; the next TUN start applies it from the file.
                pinnedInterface = detected;
                Log.Write(cfg, "watcher", "egress re-pin: reload sent, live interface-name not confirmed (" + verifyErr
                    + "); expected " + detected + ", applies at next TUN start");
            }
            if (Probes.TunAdapter(cfg) == null)
                Log.Write(cfg, "watcher", "egress re-pin: WARNING TUN adapter missing after config reload");
            ifaceHits = 0; ifaceCandidate = "";
        }

        /// <summary>Polls GET /configs until the reported interface-name matches. Unverifiable counts as success.</summary>
        private bool WaitForInterfaceName(string want, int seconds, out string error)
        {
            error = "";
            for (int i = 0; i < seconds; i++)
            {
                string got; string e;
                if (!ReadInterfaceName(out got, out e)) { error = e; Thread.Sleep(1000); continue; }
                if (string.IsNullOrEmpty(got)) { error = "config reports no interface-name (auto-detect)"; return false; }
                if (string.Equals(got, want, StringComparison.OrdinalIgnoreCase)) return true;
                error = "config still reports " + got;
                Thread.Sleep(1000);
            }
            if (string.IsNullOrEmpty(error)) error = "timeout";
            return false;
        }

        /// <summary>Top-level interface-name as reported by the controller. False when it cannot be read.</summary>
        private bool ReadInterfaceName(out string name, out string error)
        {
            name = "";
            error = "";
            ControllerInfo ci = ControllerStore.Load();
            if (ci == null) { error = "controller disabled"; return false; }
            try
            {
                HttpWebRequest req = (HttpWebRequest)WebRequest.Create(ci.url.TrimEnd('/') + "/configs");
                req.Method = "GET";
                req.Proxy = null;
                req.Timeout = 8000;
                req.KeepAlive = false;
                if (!string.IsNullOrEmpty(ci.secret)) req.Headers["Authorization"] = "Bearer " + ci.secret;
                string json;
                using (HttpWebResponse resp = (HttpWebResponse)req.GetResponse())
                using (StreamReader r = new StreamReader(resp.GetResponseStream(), Encoding.UTF8)) json = r.ReadToEnd();
                Dictionary<string, object> root = new JavaScriptSerializer().DeserializeObject(json) as Dictionary<string, object>;
                if (root == null) { error = "unexpected /configs payload"; return false; }
                object v;
                name = root.TryGetValue("interface-name", out v) && v != null ? Convert.ToString(v) : "";
                return true;
            }
            catch (Exception ex) { error = ex.Message; return false; }
        }

        private int HotspotPortOf(string proxy)
        {            if (string.IsNullOrEmpty(proxy)) return 0;
            int i = proxy.LastIndexOf(':');
            int p;
            if (i > 0 && i < proxy.Length - 1 && int.TryParse(proxy.Substring(i + 1), out p)) return p;
            return 0;
        }

        /// <summary>The configured phone-proxy port, or 0 when it would collide with a port already in use.</summary>
        private int HotspotProxyPortOrZero(out string reason)
        {
            reason = "";
            int port = cfg != null && cfg.supervisor != null ? cfg.supervisor.HotspotProxyPort : 8899;
            if (port < 1024 || port > 65535) { reason = "port " + port + " out of range"; return 0; }
            if (cfg != null && cfg.upstream != null && port == cfg.upstream.port)
            { reason = "port " + port + " is the upstream port"; return 0; }
            ControllerInfo ci = ControllerStore.Load();
            if (ci != null && port == ci.port) { reason = "port " + port + " is the controller port"; return 0; }
            return port;
        }

        /// <summary>Waits until the phone-facing listener really accepts TCP on address:port.</summary>
        private bool WaitForLanProxy(string address, int port, int seconds, out string error)
        {
            error = "";
            for (int i = 0; i < seconds; i++)
            {
                if (Probes.PortListening(port) && TcpAcceptable(address, port, 1500)) return true;
                error = "listener not up";
                Thread.Sleep(1000);
            }
            return false;
        }

        private static bool TcpAcceptable(string address, int port, int timeoutMs)
        {
            try
            {
                using (System.Net.Sockets.TcpClient c = new System.Net.Sockets.TcpClient())
                {
                    IAsyncResult ar = c.BeginConnect(address, port, null, null);
                    if (!ar.AsyncWaitHandle.WaitOne(timeoutMs)) return false;
                    c.EndConnect(ar);
                    return c.Connected;
                }
            }
            catch { return false; }
        }

        /// <summary>Re-lease a TUN that came back through the controller instead of StartTun().</summary>
        private void AdoptRestoredTun()
        {
            try
            {
                State st = activeLease;
                if (st == null) st = State.Load();
                NetworkInterface ni = Probes.TunAdapter(cfg);
                if (ni == null || st == null) return;
                int ifIndex = ni.GetIPProperties().GetIPv4Properties().Index;
                st.adapter = ni.Name;
                st.interfaceIndex = ifIndex;
                if (st.routeBaseline != null) st.ownedRoutes = Probes.RoutesAddedOnInterface(st.routeBaseline, Probes.RouteSnapshot(), ifIndex);
                st.phase = "ACTIVE";
                st.Save();
                // The legacy <gateway>/32 -> TUN route must never come back with the adapter.
                string gw = st.gateway;
                if (!string.IsNullOrEmpty(gw))
                {
                    int swept = Probes.DeleteRoutesOnInterface(gw, ifIndex);
                    if (swept > 0) Log.Write(cfg, "watcher", "removed legacy gateway /32 route after TUN restore (count=" + swept + ")");
                }
            }
            catch (Exception ex) { Log.Write(cfg, "watcher", "lease refresh after TUN restore failed: " + ex.Message); }
        }

        /// <summary>PATCH {"tun":{"enable":...}} on the loopback controller. Never through the system proxy.</summary>
        private bool SetTunEnabled(bool enable, out string error)
        {
            string body = "{\"tun\":{\"enable\":" + (enable ? "true" : "false") + "}}";
            return ControllerCall("PATCH", "/configs", body, out error);
        }

        /// <summary>One call to the mihomo loopback API. Returns true only for a 2xx status.</summary>
        private bool ControllerCall(string method, string path, string body, out string error)
        {
            error = "";
            ControllerInfo ci = ControllerStore.Load();
            if (ci == null) { error = "controller disabled"; return false; }
            try
            {
                HttpWebRequest req = (HttpWebRequest)WebRequest.Create(ci.url.TrimEnd('/') + path);
                req.Method = method;
                req.Proxy = null;                 // loopback only: never let the system proxy intercept
                req.Timeout = 8000;
                req.ReadWriteTimeout = 8000;
                req.KeepAlive = false;
                req.ServicePoint.Expect100Continue = false;
                if (!string.IsNullOrEmpty(ci.secret)) req.Headers["Authorization"] = "Bearer " + ci.secret;
                if (body != null)
                {
                    req.ContentType = "application/json";
                    byte[] payload = Encoding.UTF8.GetBytes(body);
                    req.ContentLength = payload.Length;
                    using (Stream s = req.GetRequestStream()) s.Write(payload, 0, payload.Length);
                }
                using (HttpWebResponse resp = (HttpWebResponse)req.GetResponse())
                {
                    using (StreamReader r = new StreamReader(resp.GetResponseStream(), Encoding.UTF8)) r.ReadToEnd();
                    int status = (int)resp.StatusCode;
                    if (status >= 200 && status < 300) return true;
                    error = "HTTP " + status;
                    return false;
                }
            }
            catch (WebException ex)
            {
                HttpWebResponse resp = ex.Response as HttpWebResponse;
                if (resp != null) { error = "HTTP " + (int)resp.StatusCode; resp.Close(); return false; }
                error = ex.Message;
                return false;
            }
            catch (Exception ex) { error = ex.Message; return false; }
        }

        /// <summary>Current tun.enable as reported by the controller. False when it cannot be read.</summary>
        private bool ReadTunEnabled(out bool enabled, out string error)
        {
            enabled = false;
            error = "";
            ControllerInfo ci = ControllerStore.Load();
            if (ci == null) { error = "controller disabled"; return false; }
            try
            {
                HttpWebRequest req = (HttpWebRequest)WebRequest.Create(ci.url.TrimEnd('/') + "/configs");
                req.Method = "GET";
                req.Proxy = null;
                req.Timeout = 8000;
                req.KeepAlive = false;
                if (!string.IsNullOrEmpty(ci.secret)) req.Headers["Authorization"] = "Bearer " + ci.secret;
                string json;
                using (HttpWebResponse resp = (HttpWebResponse)req.GetResponse())
                using (StreamReader r = new StreamReader(resp.GetResponseStream(), Encoding.UTF8)) json = r.ReadToEnd();
                Dictionary<string, object> root = new JavaScriptSerializer().DeserializeObject(json) as Dictionary<string, object>;
                if (root == null) { error = "unexpected /configs payload"; return false; }
                object tun; Dictionary<string, object> t = root.TryGetValue("tun", out tun) ? tun as Dictionary<string, object> : null;
                object e; if (t == null || !t.TryGetValue("enable", out e)) { error = "tun.enable missing"; return false; }
                enabled = e is bool && (bool)e;
                return true;
            }
            catch (Exception ex) { error = ex.Message; return false; }
        }

        /// <summary>Polls until the controller agrees and, when enabling, the adapter is really back.</summary>
        private bool WaitForTun(bool want, int seconds, out string error)
        {
            error = "";
            for (int i = 0; i < seconds; i++)
            {
                bool got; string e;
                if (ReadTunEnabled(out got, out e) && got == want)
                {
                    if (!want || Probes.TunAdapter(cfg) != null) return true;
                    error = "tun.enable=true but no adapter yet";
                }
                else error = e;
                Thread.Sleep(1000);
            }
            if (string.IsNullOrEmpty(error)) error = "timeout waiting for tun.enable=" + (want ? "true" : "false");
            return false;
        }

        private void Loop()
        {
            while (running)
            {
                try { Tick(); }
                catch (Exception ex) { lastError = ex.Message; Log.Write(cfg, "watcher", "tick error: " + ex.Message); }
                Thread.Sleep(1000);
            }
        }

        private void RecoverPendingLease()
        {
            if (State.Exists)
            {
                State st = State.Load();
                if (st == null)
                {
                    recoveryBlocked = true;
                    recoveryError = "state journal exists but cannot be read; refusing to change routes or processes";
                    return;
                }
                // Migrate the pre-lease journal conservatively. The old schema had no process identity,
                // so only an exact /32 route on the named TUN adapter can be reclaimed.
                if (st.version < 2)
                {
                    st.legacyRouteJournal = true;
                    st.version = 2;
                    st.phase = "RECOVERING";
                    st.interfaceIndex = FindInterfaceIndex(st.adapter);
                    st.routeWasPresent = false;
                    st.routeMayHaveBeenAdded = !string.IsNullOrEmpty(st.gateway) && st.interfaceIndex > 0;
                    st.processPlanned = true;
                }
                if (st.version < 3)
                {
                    st.legacyRouteJournal = true;
                    st.version = 3;
                    st.routeBaseline = null;
                    st.ownedRoutes = null;
                    st.Save();
                }
                if (!RestoreLease(st, "service start recovery"))
                {
                    recoveryBlocked = true;
                    recoveryError = "previous system lease could not be fully restored; journal retained at " + AppPaths.StateFile;
                }
                return;
            }

            if (Probes.TunAdapter(cfg) != null)
            {
                recoveryBlocked = true;
                recoveryError = "a TUN adapter exists without an ownership journal; refusing to adopt or terminate it";
            }
        }

        /// <summary>
        /// Manual "retry recovery" entry point for the GUI and the CLI. It only drops a request file -
        /// the service stays the single owner of routes and processes, so a user click can never race it
        /// into deleting something it does not own.
        /// </summary>
        public static string RequestRecovery(string by)
        {
            try
            {
                Directory.CreateDirectory(AppPaths.DataDir);
                RecoveryRequest req = new RecoveryRequest();
                req.requestedAt = DateTime.Now.ToString("o");
                req.requestedBy = string.IsNullOrEmpty(by) ? "user" : by;
                Renderer.AtomicWriteText(AppPaths.RecoveryRequestFile, new JavaScriptSerializer().Serialize(req));
                return "";
            }
            catch (Exception ex) { return ex.Message; }
        }

        public class RecoveryRequest { public string requestedAt; public string requestedBy; }

        private bool ConsumeRecoveryRequest()
        {
            try
            {
                string path = AppPaths.RecoveryRequestFile;
                if (!File.Exists(path)) return false;
                string by = "?";
                try
                {
                    RecoveryRequest req = new JavaScriptSerializer().Deserialize<RecoveryRequest>(File.ReadAllText(path, Encoding.UTF8));
                    if (req != null && !string.IsNullOrEmpty(req.requestedAt)) lastRecoveryRequest = req.requestedAt;
                    if (req != null && !string.IsNullOrEmpty(req.requestedBy)) by = req.requestedBy;
                }
                catch { }
                try { File.Delete(path); } catch { }
                Log.Write(cfg, "watcher", "manual recovery requested by " + by);
                return true;
            }
            catch { return false; }
        }

        private static int FindInterfaceIndex(string adapterName)        {
            if (string.IsNullOrEmpty(adapterName)) return 0;
            foreach (NetworkInterface ni in NetworkInterface.GetAllNetworkInterfaces())
            {
                if (!string.Equals(ni.Name, adapterName, StringComparison.OrdinalIgnoreCase)) continue;
                try { return ni.GetIPProperties().GetIPv4Properties().Index; } catch { return 0; }
            }
            return 0;
        }

        private bool HasLocalMihomoProcessFromAttempt(State st)
        {
            DateTime attempted = DateTime.MinValue;
            bool hasAttemptTime = st != null && !string.IsNullOrEmpty(st.processAttemptedAt)
                && DateTime.TryParse(st.processAttemptedAt, null, System.Globalization.DateTimeStyles.RoundtripKind, out attempted);
            if (!hasAttemptTime) attempted = DateTime.MinValue;
            string expected;
            try { expected = Path.GetFullPath(AppPaths.MihomoExe); } catch { return false; }
            DateTime earliest = hasAttemptTime ? attempted.ToUniversalTime().AddSeconds(-2) : DateTime.MinValue;
            DateTime latest = hasAttemptTime ? attempted.ToUniversalTime().AddSeconds(Math.Max(30, cfg.supervisor.start_timeout_s + 15)) : DateTime.MaxValue;
            foreach (Process p in Process.GetProcessesByName("mihomo"))
            {
                try
                {
                    if (string.Equals(Path.GetFullPath(p.MainModule.FileName), expected, StringComparison.OrdinalIgnoreCase)
                        && p.StartTime.ToUniversalTime() >= earliest && p.StartTime.ToUniversalTime() <= latest) return true;
                }
                catch { }
                finally { p.Dispose(); }
            }
            return false;
        }

        private bool StopJournalProcess(State st)
        {
            if (!st.processPlanned) return true;
            if (st.processId <= 0 || st.processStartUtcTicks <= 0 || string.IsNullOrEmpty(st.processPath))
            {
                if (Probes.TunAdapter(cfg) != null) return false;
                if (st.routeBaseline != null && st.interfaceIndex > 0)
                {
                    try
                    {
                        RouteEntry[] current = Probes.RouteSnapshot();
                        if (Probes.RoutesAddedOnInterface(st.routeBaseline, current, st.interfaceIndex).Length > 0) return false;
                    }
                    catch { return false; }
                }
                return !HasLocalMihomoProcessFromAttempt(st);
            }
            Process p = null;
            try { p = Process.GetProcessById(st.processId); }
            catch { return true; }
            try
            {
                if (p.HasExited) return true;
                long actualTicks = p.StartTime.ToUniversalTime().Ticks;
                string actualPath = Path.GetFullPath(p.MainModule.FileName);
                if (Math.Abs(actualTicks - st.processStartUtcTicks) > TimeSpan.TicksPerSecond * 2L
                    || !string.Equals(actualPath, Path.GetFullPath(st.processPath), StringComparison.OrdinalIgnoreCase))
                    return false;
                p.Kill();
                return p.WaitForExit(5000) || p.HasExited;
            }
            catch { return false; }
            finally { if (p != null) p.Dispose(); }
        }

        private bool CleanupOwnedRoutes(State st)
        {
            bool complete = true;
            if (st.interfaceIndex <= 0) st.interfaceIndex = FindInterfaceIndex(st.adapter);
            if (st.routeBaseline != null && st.interfaceIndex > 0)
            {
                try
                {
                    RouteEntry[] current = Probes.RouteSnapshot();
                    st.ownedRoutes = Probes.MergeRouteEntries(st.ownedRoutes, Probes.RoutesAddedOnInterface(st.routeBaseline, current, st.interfaceIndex));
                    st.Save();
                }
                catch (Exception ex)
                {
                    Log.Write(cfg, "watcher", "route snapshot/recovery query failed: " + ex.Message);
                    complete = false;
                }
            }

            if (st.ownedRoutes != null)
            {
                foreach (RouteEntry route in st.ownedRoutes)
                {
                    if (route == null) continue;
                    int currentIndex = FindInterfaceIndex(st.adapter);
                    if (currentIndex != route.interfaceIndex)
                    {
                        if (Probes.RouteEntryExists(route)) complete = false;
                        continue;
                    }
                    if (!Probes.RouteEntryExists(route) && Probes.RouteEntryVariantExists(route))
                    {
                        if (!Probes.HasRouteAtDestination(st.routeBaseline, route))
                            Log.Write(cfg, "watcher", "route changed during lease; leaving user-edited route untouched: " + route.destinationPrefix + " ifIndex=" + route.interfaceIndex);
                        continue;
                    }
                    if (!Probes.DeleteRouteEntry(route)) complete = false;
                }
            }

            // Compatibility with the old journal schema, which only recorded this explicit route.
            if (st.legacyRouteJournal && st.routeMayHaveBeenAdded && !st.routeWasPresent && !string.IsNullOrEmpty(st.gateway) && st.interfaceIndex > 0)
            {
                if (FindInterfaceIndex(st.adapter) == st.interfaceIndex)
                {
                    if (!Probes.DeleteRoute(st.gateway, st.interfaceIndex)) complete = false;
                }
                else if (Probes.RouteExists(st.gateway, st.interfaceIndex)) complete = false;
            }
            return complete;
        }

        private bool RestoreLease(State st, string reason)
        {
            if (st == null) return true;
            st.phase = "RESTORING";
            bool complete = true;
            try { st.Save(); } catch (Exception ex) { Log.Write(cfg, "watcher", "could not persist restore intent: " + ex.Message); complete = false; }
            if (!CleanupOwnedRoutes(st)) complete = false;

            if (st.ipv6Known && st.ipv6ChangePlanned)
            {
                int bindingIfIndex = FindInterfaceIndex(st.adapter);
                bool current;
                if (bindingIfIndex == st.interfaceIndex && Probes.GetTunIpv6Binding(cfg, out current))
                {
                    // Restore only while the binding still has the value LocalEgress set.
                    if (st.ipv6WasEnabled && !current)
                    {
                        if (!Probes.SetTunIpv6Binding(cfg, true)) complete = false;
                    }
                    else if (!st.ipv6WasEnabled && current)
                    {
                        Log.Write(cfg, "watcher", "IPv6 binding changed by another actor; leaving it untouched");
                    }
                }
                else if (bindingIfIndex == st.interfaceIndex) complete = false;
                else if (bindingIfIndex > 0) Log.Write(cfg, "watcher", "IPv6 restore skipped: adapter interface identity changed");
            }

            if (!StopJournalProcess(st))
            {
                Log.Write(cfg, "watcher", "owned process identity could not be verified/stopped; leaving it untouched");
                complete = false;
            }

            if (!CleanupOwnedRoutes(st)) complete = false;

            if (complete)
            {
                st.phase = "RESTORED";
                st.completedAt = DateTime.UtcNow.ToString("o");
                try { st.SaveCompleted(); }
                catch (Exception ex) { Log.Write(cfg, "watcher", "could not persist completed lease summary: " + ex.Message); complete = false; }
            }

            if (complete && State.Delete())
            {
                Probes.FlushDns();
                Log.Write(cfg, "watcher", "system lease restored: " + reason);
                return true;
            }
            complete = false;
            st.phase = "RECOVERY_REQUIRED";
            try { st.Save(); } catch { }
            return false;
        }

        /// <summary>
        /// Picks up config\localegress.json edits without restarting the service — this is what makes
        /// "reload" stick. Only the hot-reloadable sections are copied into the live instance; tun /
        /// controller / supervisor keep their startup values until a real apply. StartTun re-renders from
        /// this instance, so without this a later TUN restart would silently revert the user's last reload
        /// to whatever preset the service started with.
        /// </summary>
        private void RefreshConfigIfChanged()
        {
            try
            {
                DateTime stamp = File.GetLastWriteTimeUtc(AppPaths.ConfigFile);
                if (stamp == configStamp) return;
                configStamp = stamp;
                Config disk = Config.Load(true);
                if (disk == null) return;
                cfg.rules = disk.rules;
                cfg.upstream = disk.upstream;
                cfg.proxy_profiles = disk.proxy_profiles;
                cfg.ip = disk.ip;
                cfg.dns = disk.dns;
                Log.Write(cfg, "watcher", "config reloaded from disk (preset=" + (cfg.rules.preset ?? "?") + ")");
            }
            catch (Exception ex)
            {
                try { Log.Write(cfg, "watcher", "config reload skipped: " + ex.Message); } catch { }
            }
        }

        private void Tick()
        {
            RefreshConfigIfChanged();
            if (recoveryBlocked)
            {
                // A manual "retry recovery" from the GUI or the CLI arrives as a file drop; the service is
                // the only one that touches routes/processes, so the request just shortens the 15 s wait.
                bool manual = ConsumeRecoveryRequest();
                if (manual || (DateTime.Now - lastRecoveryAttempt).TotalSeconds >= 15)
                {
                    lastRecoveryAttempt = DateTime.Now;
                    recoveryBlocked = false;
                    recoveryError = "";
                    RecoverPendingLease();
                    if (!recoveryBlocked) Log.Write(cfg, "watcher", "pending system lease recovered");
                }
                if (recoveryBlocked)
                {
                    WriteStatus("recovery-required");
                    return;
                }
            }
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

            int upstreamInterval = cfg.supervisor.upstream_interval_s > 0 ? cfg.supervisor.upstream_interval_s : 15;            int upstreamFailThreshold = cfg.supervisor.upstream_fail_threshold > 0 ? cfg.supervisor.upstream_fail_threshold : 3;
            int healthInterval = cfg.supervisor.health_interval_s > 0 ? cfg.supervisor.health_interval_s : 60;
            bool checkedUpstreamThisTick = false;
            if (lastUpstreamCheck == DateTime.MinValue || (DateTime.Now - lastUpstreamCheck).TotalSeconds >= upstreamInterval)
            {
                lastUpstreamCheck = DateTime.Now;
                checkedUpstreamThisTick = true;
                string active = Probes.ActiveUpstream(cfg);
                bool alive = !string.Equals(active, "none", StringComparison.OrdinalIgnoreCase);
                cachedActiveUpstream = active;
                cachedUp = alive;
                if (alive) upstreamFails = 0;
                else
                {
                    upstreamFails++;
                    if (tunProc != null)
                        Log.Write(cfg, "watcher", "upstream check failed (" + upstreamFails + "/" + upstreamFailThreshold + ")");
                }
            }

            // Decide hotspot compatibility before any TUN branch below, so a live hotspot is never fought
            // by the "restore the TUN" logic (and never triggers fail counters).
            HandleHotspotCompat();
            if (hotspotCompat)
            {
                // TUN deliberately yielded: the user-session proxy guard owns browser traffic now.
                WriteStatus("running");
                return;
            }

            bool up = cachedUp;
            NetworkInterface ni = Probes.TunAdapter(cfg);

            if (tunProc == null && ni != null)
            {
                recoveryBlocked = true;
                recoveryError = "a TUN adapter appeared without an owned service process; refusing to clean it up";
                lastRecoveryAttempt = DateTime.Now;
                lastError = recoveryError;
                Log.Write(cfg, "watcher", "RECOVERY REQUIRED: " + recoveryError);
                WriteStatus("recovery-required");
                return;
            }

            if (up && tunProc == null)
            {
                if (failCount >= cfg.supervisor.max_failures_in_10min && (DateTime.Now - lastFail).TotalMinutes < 10)
                {
                    // The supervisor tick runs once a second: logging this unconditionally wrote one
                    // identical line per second into watcher.log (and rewrote status.json every second).
                    // Log the edge only; status.json still gets refreshed so the governor's freshness
                    // check (15s) keeps seeing a live "paused" state.
                    if (!pauseLogged)
                    {
                        pauseLogged = true;
                        Log.Write(cfg, "watcher", "paused after " + failCount + " failures (quiet until " + lastFail.AddMinutes(10).ToString("HH:mm:ss") + ")");
                    }
                    WriteStatus("paused");
                    return;
                }
                if (pauseLogged) { pauseLogged = false; Log.Write(cfg, "watcher", "pause window expired, resuming TUN recovery"); }
                tunProc = StartTun();
                if (tunProc == null)
                {
                    failCount++;
                    lastFail = DateTime.Now;
                    int backoff = 5;
                    int[] arr = cfg.supervisor.restart_backoff_s;
                    if (failCount <= arr.Length) backoff = arr[failCount - 1];
                    Log.Write(cfg, "watcher", "start failed (" + failCount + "), backoff " + backoff + "s");
                    for (int s = 0; s < backoff && running; s++) Thread.Sleep(1000);
                }
                else { failCount = 0; healthFails = 0; upstreamFails = 0; cachedHealth = true; lastHealth = DateTime.Now; pauseLogged = false; }
            }
            else if (!up && tunProc != null && checkedUpstreamThisTick && upstreamFails >= upstreamFailThreshold)
            {
                // Deliberately stop TUN instead of silently degrading overseas traffic to DIRECT (prevents IP leak).
                Log.Write(cfg, "watcher", "upstream confirmed gone (" + upstreamFails + "/" + upstreamFailThreshold + "), stopping TUN to avoid direct IP leak");
                StopTun("upstream gone");
                tunProc = null; failCount = 0; healthFails = 0; cachedHealth = false;
            }
            else if (tunProc != null && tunProc.HasExited)
            {
                Log.Write(cfg, "watcher", "mihomo exited unexpectedly");
                StopTun("mihomo exited");
                tunProc = null; cachedHealth = false;
            }
            else if (tunProc != null && up && (DateTime.Now - lastHealth).TotalSeconds >= healthInterval)
            {
                lastHealth = DateTime.Now;
                if (Probes.Health(cfg)) { healthFails = 0; cachedHealth = true; }
                else
                {
                    cachedHealth = false;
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
            else if (tunProc != null && up && (DateTime.Now - lastNodeCheck).TotalSeconds >= 60)
            {
                lastNodeCheck = DateTime.Now;
                string[] detected = Probes.DiscoverUpstreamNodeCidrs(cfg);
                string detectedKey = string.Join(",", detected);
                string currentKey = string.Join(",", activeNodeCidrs);
                if (detected.Length > 0 && !string.Equals(detectedKey, currentKey, StringComparison.OrdinalIgnoreCase))
                {
                    if (string.Equals(detectedKey, pendingNodeCidrsKey, StringComparison.OrdinalIgnoreCase)) pendingNodeStableCount++;
                    else { pendingNodeCidrsKey = detectedKey; pendingNodeStableCount = 1; }
                    if (pendingNodeStableCount >= 2)
                    {
                        activeNodeCidrs = detected;
                        pendingNodeCidrsKey = "";
                        pendingNodeStableCount = 0;
                        bool rebuild = cfg != null && cfg.supervisor != null && cfg.supervisor.node_cidr_rebuild;
                        if (rebuild)
                        {
                            Log.Write(cfg, "watcher", "upstream node CIDR changed (" + currentKey + " -> " + detectedKey + "), supervisor.node_cidr_rebuild=true -> reloading TUN");
                            StopTun("node cidr changed");
                            tunProc = null;
                        }
                        else
                        {
                            // Default: never tear the TUN down for this. route-exclude-address is only read
                            // when the TUN routes are created, so a rebuild is the only way to apply it —
                            // and a rebuild costs minutes on this host for an exclusion set that rarely
                            // matters. Re-render the yaml (picked up by the next natural TUN start) and log.
                            try { Renderer.Render(cfg, activeNodeCidrs); }
                            catch (Exception ex) { Log.Write(cfg, "watcher", "node CIDR re-render failed: " + ex.Message); }
                            Log.Write(cfg, "watcher", "upstream node CIDR changed (" + currentKey + " -> " + detectedKey + "); config re-rendered, TUN NOT rebuilt (applies at next TUN start; set supervisor.node_cidr_rebuild=true to rebuild immediately)");
                        }
                    }
                }
                else { pendingNodeCidrsKey = ""; pendingNodeStableCount = 0; }
            }
            if (tunProc != null) HandleInterfaceRewire();
            WriteStatus(up ? "running" : "idle");
        }

        private Process StartTun()
        {
            State st = null;
            try
            {
                string gateway = Probes.Gateway(cfg);
                IPAddress gatewayAddress;
                if (!IPAddress.TryParse(gateway, out gatewayAddress) || gatewayAddress.AddressFamily != AddressFamily.InterNetwork)
                    throw new InvalidOperationException("no IPv4 gateway available for TUN route lease");
                try
                {
                    Probes.OutboundPath path = Probes.Outbound(cfg);
                    Log.Write(cfg, "watcher", "outbound path: " + (path == null ? "unresolved" : path.ToString()));
                }
                catch { }
                activeNodeCidrs = Probes.DiscoverUpstreamNodeCidrs(cfg);
                lastNodeCheck = DateTime.Now;
                Renderer.Render(cfg, activeNodeCidrs);
                pinnedInterface = Renderer.PinnedInterface();
                int test = Probes.Run(AppPaths.MihomoExe, "-t -d \"" + AppPaths.MihomoDir + "\" -f \"" + AppPaths.GeneratedConfig + "\"");
                if (test != 0) { lastError = "mihomo -t failed"; Log.Write(cfg, "watcher", "mihomo -t failed: " + test); return null; }

                st = new State();
                st.version = 3;
                st.leaseId = Guid.NewGuid().ToString("N");
                st.phase = "PREPARING";
                st.gateway = gatewayAddress.ToString();
                st.adapter = cfg.tun.adapter_name;
                st.startedAt = DateTime.UtcNow.ToString("o");
                st.processPlanned = true;
                st.routeBaseline = Probes.RouteSnapshot();
                st.ownedRoutes = new RouteEntry[0];
                activeLease = st;
                st.Save();

                ProcessStartInfo psi = new ProcessStartInfo(AppPaths.MihomoExe, "-d \"" + AppPaths.MihomoDir + "\" -f \"" + AppPaths.GeneratedConfig + "\"");
                psi.UseShellExecute = false;
                psi.CreateNoWindow = true;
                psi.WorkingDirectory = AppPaths.MihomoDir;
                st.processAttemptedAt = DateTime.UtcNow.ToString("o");
                st.Save();
                Process p = Process.Start(psi);
                tunProc = p;
                st.processId = p.Id;
                st.processStartUtcTicks = p.StartTime.ToUniversalTime().Ticks;
                st.processPath = Path.GetFullPath(AppPaths.MihomoExe);
                st.phase = "APPLYING";
                st.Save();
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
                int ifIndex = ni.GetIPProperties().GetIPv4Properties().Index;
                st.interfaceIndex = ifIndex;
                st.adapter = ni.Name;
                st.ownedRoutes = Probes.RoutesAddedOnInterface(st.routeBaseline, Probes.RouteSnapshot(), ifIndex);
                st.Save();
                // Older builds leased <gateway>/32 -> TUN "to protect the physical gateway". On Windows that
                // route is the opposite of protection: the gateway itself gets captured by the TUN, mihomo
                // does not proxy a LAN target, and everything addressed to the router dies. We no longer add
                // it, and we sweep any copy a previous lease left behind (idempotent: 0 removed is normal).
                st.routeWasPresent = false;
                st.routeMayHaveBeenAdded = false;
                try
                {
                    int swept = Probes.DeleteRoutesOnInterface(gateway, ifIndex);
                    if (swept > 0) Log.Write(cfg, "watcher", "removed legacy gateway /32 route " + gateway + "/32 on " + ni.Name + " (count=" + swept + ")");
                    else if (swept < 0) Log.Write(cfg, "watcher", "gateway /32 sweep could not run; continuing without the route");
                }
                catch (Exception ex) { Log.Write(cfg, "watcher", "gateway /32 sweep failed: " + ex.Message); }

                if (cfg.ip.disable_ipv6_on_tun)
                {
                    bool ipv6Enabled;
                    if (Probes.GetTunIpv6Binding(cfg, out ipv6Enabled))
                    {
                        st.ipv6Known = true;
                        st.ipv6WasEnabled = ipv6Enabled;
                        if (ipv6Enabled)
                        {
                            st.ipv6ChangePlanned = true;
                            st.Save();
                            if (!Probes.SetTunIpv6Binding(cfg, false)) throw new InvalidOperationException("could not disable IPv6 binding on TUN adapter");
                            st.ipv6Changed = true;
                            Thread.Sleep(500);
                        }
                    }
                    else Log.Write(cfg, "watcher", "IPv6 binding state could not be read; leaving it unchanged");
                }

                st.phase = "ACTIVE";
                st.Save();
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
            State st = State.Load();
            if (st == null) st = activeLease;
            if (st == null)
            {
                tunProc = null;
                if (!string.IsNullOrEmpty(reason)) Log.Write(cfg, "watcher", "no owned system lease to stop: " + reason);
                return;
            }
            bool complete = RestoreLease(st, reason);
            tunProc = null;
            if (complete) activeLease = null;
            if (!complete)
            {
                recoveryBlocked = true;
                recoveryError = "system lease restore incomplete; journal retained at " + AppPaths.StateFile;
                lastRecoveryAttempt = DateTime.Now;
                lastError = recoveryError;
            }
            if (!string.IsNullOrEmpty(reason)) Log.Write(cfg, "watcher", "TUN stopped: " + reason);
        }

        private void WriteStatus(string state)
        {
            StatusSnapshot s = new StatusSnapshot();
            s.time = DateTime.Now.ToString("o");
            // Reuse cached probe results only; never dial TCP inside WriteStatus().
            s.upstream = cachedUp;
            s.adapter = Probes.TunAdapter(cfg) != null;
            s.health = s.adapter && cachedHealth;
            // This code runs as LocalSystem. Never report SYSTEM's HKCU as the interactive user's proxy.
            s.proxyEnable = -1;
            s.proxyServer = "managed by user-session proxy guard";
            s.mihomoPid = tunProc != null && !tunProc.HasExited ? tunProc.Id : 0;
            s.preset = cfg.rules.preset;
            s.service = state;
            s.lastError = lastError;
            s.activeUpstream = cachedActiveUpstream;
            s.conflicts = conflicts;
            s.controller = cfg.controller != null && cfg.controller.enabled && ControllerStore.Load() != null;
            s.hotspotCompat = hotspotCompat;
            s.hotspotAdapter = hotspotCompat ? hotspotAdapter : "";
            s.hotspotProxy = hotspotCompat ? hotspotProxy : "";
            s.outboundInterface = pinnedInterface;
            // Lease identity: this service is the only writer of status.json, so publishing its own lease
            // here is what lets the GUI, the proxy guard and a diagnostic bundle agree on "which takeover".
            State lease = activeLease;
            if (lease == null && recoveryBlocked)
            {
                try { lease = State.Load(); } catch { }
            }
            s.leaseId = lease != null ? (lease.leaseId ?? "") : "";
            s.leasePhase = lease != null ? (lease.phase ?? "") : (recoveryBlocked ? "RECOVERY_REQUIRED" : "");
            s.leaseOwner = "LocalEgress service";
            s.recoveryBlocked = recoveryBlocked;
            s.recoveryBlockedReason = recoveryBlocked ? (recoveryError ?? "") : "";
            s.recoveryRequestedAt = lastRecoveryRequest;
            if (hotspotCompat)
            {
                // Deliberately no TUN: report a clean, intentional state instead of a red failure.
                s.adapter = false;
                s.health = false;
            }
            s.Save();
        }
    }

    // ------------------------------------------------------------------
    // diag: redacted diagnostic bundle, shared by the CLI (`LocalEgress diag`) and the GUI
    // (Checks page -> export diagnostic bundle). Every file goes through one masking pass before it is written, so a bundle
    // can be handed to someone else without leaking a controller secret, a real address or a profile
    // path. The file list is produced (and optionally printed) before anything leaves the machine.
    // ------------------------------------------------------------------
    public sealed class DiagnosticBundle
    {
        public string ZipPath;
        public int FileCount;
        public long TotalBytes;
        public int RedactedSecrets;
        public int RedactedIps;
        public int RedactedPaths;
        public bool DryRun;
        public List<string[]> Files = new List<string[]>();

        private readonly Action<string> log;
        private int secrets;
        private int ips;
        private int paths;

        private DiagnosticBundle(Action<string> sink) { log = sink == null ? new Action<string>(Noop) : sink; }
        private static void Noop(string line) { }

        /// <summary>Default export directory: the desktop, falling back to the product root.</summary>
        public static string DefaultDirectory()
        {
            string dir = Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory);
            if (string.IsNullOrEmpty(dir)) dir = AppPaths.Root;
            return Path.GetFullPath(dir);
        }

        public static DiagnosticBundle Build(string outDir, int logLines, bool dryRun, Action<string> sink)
        {
            DiagnosticBundle b = new DiagnosticBundle(sink);
            return b.Run(outDir, logLines, dryRun);
        }

        private DiagnosticBundle Run(string outDir, int logLines, bool dryRun)
        {
            if (logLines < 20) logLines = 20;
            if (logLines > 5000) logLines = 5000;
            if (string.IsNullOrEmpty(outDir)) outDir = DefaultDirectory();
            outDir = Path.GetFullPath(outDir);
            DryRun = dryRun;

            string guardPath = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "LocalEgress", "proxy-guard.state.json");

            List<string[]> items = new List<string[]>();
            items.Add(new string[] { "VERSION.txt", ReadTextSafe(Path.Combine(AppPaths.Root, "VERSION")), "product version" });
            items.Add(new string[] { "status.redacted.json", ReadTextSafe(AppPaths.StatusFile), "service status (lease id / phase / recovery state)" });
            items.Add(new string[] { "state.redacted.json", ReadTextSafe(AppPaths.StateFile), "system takeover journal" });
            items.Add(new string[] { "state.last.redacted.json", ReadTextSafe(Path.Combine(AppPaths.DataDir, "state.last.json")), "last completed journal" });
            items.Add(new string[] { "localegress.redacted.json", ReadTextSafe(AppPaths.ConfigFile), "user config" });
            items.Add(new string[] { "controller.redacted.json", ReadTextSafe(Path.Combine(AppPaths.DataDir, "controller.json")), "loopback controller endpoint (secret masked)" });
            items.Add(new string[] { "generated.redacted.yaml", ReadTextSafe(AppPaths.GeneratedConfig), "rendered mihomo config" });
            string listenerNote;
            items.Add(new string[] { "listeners.txt", ListenersText(out listenerNote), listenerNote });
            items.Add(new string[] { "routes.txt", Probes.Capture("route.exe", "print -4"), "IPv4 route table" });
            items.Add(new string[] { "service.txt", Probes.Capture("sc.exe", "query LocalEgress"), "service state" });
            items.Add(new string[] { "proxy.txt", Probes.Capture("netsh.exe", "winhttp show proxy"), "WinHTTP proxy (HKCU is per user, not included)" });
            items.Add(new string[] { "guard.redacted.json", ReadTextSafe(guardPath), "user-session proxy guard lease (this account only)" });
            string[] logs = new string[] { "watcher.log", "guard.log", "upstream-switch.log" };
            foreach (string l in logs)
                items.Add(new string[] { "logs\\" + l, TailLines(Path.Combine(AppPaths.LogsDir, l), logLines), "last " + logLines + " lines" });

            string stamp = DateTime.Now.ToString("yyyyMMdd-HHmmss");
            string zip = Path.Combine(outDir, "LocalEgress-diag-" + stamp + ".zip");
            ZipPath = zip;

            log("LocalEgress diagnostic bundle");
            log("  target : " + zip);
            log("  redacts: controller secret, bearer tokens, public IPv4, LAN IPv4 (127.x and 192.168.137.x kept), user profile paths");
            log("  files  :");
            long total = 0;
            foreach (string[] it in items)
            {
                string body0 = Redact(it[1]);
                total += Encoding.UTF8.GetByteCount(body0);
                Files.Add(new string[] { it[0], body0, it[2] });
                log("    " + it[0].PadRight(30) + Encoding.UTF8.GetByteCount(body0).ToString().PadLeft(8) + " B   " + it[2]);
            }
            TotalBytes = total;
            FileCount = items.Count;
            log("  total  : " + total + " B (before zip)");
            if (dryRun)
            {
                log("dry run: nothing was written");
                return this;
            }

            Directory.CreateDirectory(outDir);

            string staging = Path.Combine(Path.GetTempPath(), "LocalEgress-diag-" + stamp);
            Directory.CreateDirectory(staging);
            try
            {
                StringBuilder manifest = new StringBuilder();
                manifest.AppendLine("LocalEgress diagnostic bundle");
                manifest.AppendLine("generated: " + DateTime.Now.ToString("o"));
                manifest.AppendLine("redacted : controller secret, bearer tokens, public IPv4, LAN IPv4 (127.x / 192.168.137.x kept), %USERPROFILE% paths");
                manifest.AppendLine();
                foreach (string[] it in Files)
                {
                    string dst = Path.Combine(staging, it[0]);
                    Directory.CreateDirectory(Path.GetDirectoryName(dst));
                    File.WriteAllText(dst, it[1], new UTF8Encoding(false));
                    manifest.AppendLine(it[0].PadRight(32) + Encoding.UTF8.GetByteCount(it[1]).ToString().PadLeft(8) + " B   " + it[2]);
                }
                manifest.AppendLine();
                manifest.AppendLine("redaction counters: secrets=" + secrets + " ipv4=" + ips + " paths=" + paths);
                File.WriteAllText(Path.Combine(staging, "manifest.txt"), manifest.ToString(), new UTF8Encoding(false));
                File.WriteAllText(Path.Combine(staging, "README.txt"),
                    "This bundle is safe to share: secrets, tokens, real addresses and user paths were replaced by placeholders.\r\n" +
                    "Placeholders: <secret>, <token>, <public-ip>, <lan-ip>, %USERPROFILE%.\r\n" +
                    "Loopback addresses and the documented hotspot prefix 192.168.137.x are kept so ports and rules stay readable.\r\n",
                    new UTF8Encoding(false));

                if (File.Exists(zip)) File.Delete(zip);
                System.IO.Compression.ZipFile.CreateFromDirectory(staging, zip, System.IO.Compression.CompressionLevel.Optimal, false);
            }
            finally
            {
                try { Directory.Delete(staging, true); } catch { }
            }
            RedactedSecrets = secrets;
            RedactedIps = ips;
            RedactedPaths = paths;
            log("bundle: " + zip);
            log("redaction counters: secrets=" + secrets + " ipv4=" + ips + " paths=" + paths);
            return this;
        }

        private static string ReadTextSafe(string path)
        {
            try { return File.Exists(path) ? File.ReadAllText(path, Encoding.UTF8) : ""; }
            catch { return ""; }
        }

        private static string TailLines(string path, int count)
        {
            try
            {
                if (!File.Exists(path)) return "";
                string[] all = File.ReadAllLines(path, Encoding.UTF8);
                int start = Math.Max(0, all.Length - count);
                StringBuilder sb = new StringBuilder();
                for (int i = start; i < all.Length; i++) sb.AppendLine(all[i]);
                return sb.ToString();
            }
            catch { return ""; }
        }

        private static string ListenersText(out string note)
        {
            note = "local TCP listeners, read-only";
            try
            {
                string err;
                Probes.Listener[] list = Probes.Listeners(out err);
                if (!string.IsNullOrEmpty(err)) note = "local TCP listeners (partial: " + err + ")";
                StringBuilder sb = new StringBuilder();
                sb.AppendLine("address".PadRight(18) + "port".PadRight(7) + "pid".PadRight(8) + "process");
                foreach (Probes.Listener l in list)
                    sb.AppendLine((l.Address ?? "").PadRight(18) + l.Port.ToString().PadRight(7) + l.Pid.ToString().PadRight(8) + (l.Process ?? ""));
                return sb.ToString();
            }
            catch (Exception ex) { note = "listeners unavailable: " + ex.Message; return ""; }
        }

        /// <summary>Masking used by every diag file. Kept deliberately conservative: unknown IPv4 is public.</summary>
        internal string Redact(string text)
        {
            if (string.IsNullOrEmpty(text)) return text ?? "";
            try
            {
                text = System.Text.RegularExpressions.Regex.Replace(text, "(\"secret\"\\s*:\\s*\")[^\"]*(\")", new System.Text.RegularExpressions.MatchEvaluator(MaskJsonSecret), System.Text.RegularExpressions.RegexOptions.IgnoreCase);
                text = System.Text.RegularExpressions.Regex.Replace(text, "(?im)^(\\s*secret\\s*:\\s*)(\".*?\"|[^\\s#]+)", new System.Text.RegularExpressions.MatchEvaluator(MaskYamlSecret));
                text = System.Text.RegularExpressions.Regex.Replace(text, "(?i)(authorization\\s*:\\s*bearer\\s+)[A-Za-z0-9\\-._=]+", new System.Text.RegularExpressions.MatchEvaluator(MaskBearer));
                text = System.Text.RegularExpressions.Regex.Replace(text, "(?i)\\b[A-Z]:\\\\Users\\\\[^\\\\\\s\"']+", new System.Text.RegularExpressions.MatchEvaluator(MaskUserPath));
                text = System.Text.RegularExpressions.Regex.Replace(text, "\\b(?:\\d{1,3}\\.){3}\\d{1,3}\\b", new System.Text.RegularExpressions.MatchEvaluator(MaskIp));
            }
            catch { }
            return text;
        }

        private string MaskJsonSecret(System.Text.RegularExpressions.Match m)
        {
            secrets++;
            return m.Groups[1].Value + "<secret>" + m.Groups[2].Value;
        }

        private string MaskYamlSecret(System.Text.RegularExpressions.Match m)
        {
            secrets++;
            return m.Groups[1].Value + "<secret>";
        }

        private string MaskBearer(System.Text.RegularExpressions.Match m)
        {
            secrets++;
            return m.Groups[1].Value + "<token>";
        }

        private string MaskUserPath(System.Text.RegularExpressions.Match m)
        {
            paths++;
            return "%USERPROFILE%";
        }

        private string MaskIp(System.Text.RegularExpressions.Match m)
        {
            return RedactIp(m.Value);
        }

        private string RedactIp(string ip)
        {
            if (ip.StartsWith("127.") || ip == "0.0.0.0" || ip == "255.255.255.255") return ip;
            if (ip.StartsWith("192.168.137.")) return ip;      // documented hotspot prefix
            string[] p = ip.Split('.');
            int a, b;
            if (p.Length != 4 || !int.TryParse(p[0], out a) || !int.TryParse(p[1], out b)) return "<public-ip>";
            bool lan = a == 10
                || (a == 192 && b == 168)
                || (a == 172 && b >= 16 && b <= 31)
                || (a == 169 && b == 254)
                || (a == 100 && b >= 64 && b <= 127);
            ips++;
            return lan ? "<lan-ip>" : "<public-ip>";
        }
    }
}
