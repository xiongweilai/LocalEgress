// UpstreamDiscovery.cs — 扫描本机监听端口，实测哪些能作为无认证 HTTP/SOCKS5 上游。
// 仅用于 GUI 的“检测本机代理”和断线上游自动切换；不修改配置，调用方决定是否采用。
// C# 5 / .NET Framework 4.8.

using System;
using System.Collections.Generic;
using System.Net;
using System.Net.NetworkInformation;

namespace LocalEgress.Ui
{
    public sealed class UpstreamCandidate
    {
        public string Type = "socks5";
        public string Host = "127.0.0.1";
        public int Port;
        public long Ms;
        public string ExitIp = "?";
        public string Display { get { return Type + " " + Host + ":" + Port + " (" + Ms + " ms, exit " + ExitIp + ")"; } }
        public string Key { get { return Type + "|" + Host + ":" + Port; } }
    }

    public static class UpstreamDiscovery
    {
        // 常见本地代理端口；先测这些，避免每次把所有监听端口都扫一遍。
        private static readonly int[] Common =
        {
            1080, 1081, 1086, 1087, 1088, 1089,
            2080, 2081, 2082, 2086, 2087,
            7890, 7891, 7892, 7897,
            8080, 8081, 8888, 8889,
            11808, 11809,
            10808, 10809, 10810, 10811, 10812, 10813, 10814, 10815, 10816,
            20170, 20171, 20172, 20173
        };

        /// <summary>返回所有探测成功的候选，按延迟从低到高排序；最多扫描常见端口，找不到再扫全部监听端口。</summary>
        public static List<UpstreamCandidate> Scan(int timeoutMs)
        {
            List<int> listening = ListeningPorts();
            List<int> common = new List<int>();
            for (int i = 0; i < listening.Count; i++)
            {
                if (IsCommon(listening[i])) common.Add(listening[i]);
            }

            List<UpstreamCandidate> found = ProbePorts(common, timeoutMs);
            if (found.Count == 0 && common.Count != listening.Count)
                found = ProbePorts(listening, timeoutMs);

            found.Sort(delegate(UpstreamCandidate a, UpstreamCandidate b)
            {
                int c = a.Ms.CompareTo(b.Ms);
                if (c != 0) return c;
                return string.Compare(a.Type, b.Type, StringComparison.OrdinalIgnoreCase);
            });
            return found;
        }

        public static UpstreamCandidate FindBest(int timeoutMs)
        {
            List<UpstreamCandidate> list = Scan(timeoutMs);
            return list.Count == 0 ? null : list[0];
        }

        private static bool IsCommon(int port)
        {
            for (int i = 0; i < Common.Length; i++)
                if (Common[i] == port) return true;
            return false;
        }

        private static List<int> ListeningPorts()
        {
            List<int> list = new List<int>();
            HashSet<int> seen = new HashSet<int>();
            try
            {
                IPEndPoint[] eps = IPGlobalProperties.GetIPGlobalProperties().GetActiveTcpListeners();
                for (int i = 0; i < eps.Length; i++)
                {
                    IPAddress a = eps[i].Address;
                    bool local = IPAddress.IsLoopback(a);
                    if (!local) continue;
                    int p = eps[i].Port;
                    if (p <= 0 || p > 65535 || p == 9090 || seen.Contains(p)) continue;
                    seen.Add(p);
                    list.Add(p);
                }
            }
            catch { }
            return list;
        }

        private static List<UpstreamCandidate> ProbePorts(List<int> ports, int timeoutMs)
        {
            List<UpstreamCandidate> found = new List<UpstreamCandidate>();
            for (int i = 0; i < ports.Count; i++)
            {
                int port = ports[i];
                ProbeOne(found, "socks5", port, timeoutMs);
                ProbeOne(found, "http", port, timeoutMs);
            }
            return found;
        }

        private static void ProbeOne(List<UpstreamCandidate> found, string type, int port, int timeoutMs)
        {
            try
            {
                ProbeResult r = ProxyProbe.Probe(type, "127.0.0.1", port, "cp.cloudflare.com", 80,
                                                 "/generate_204", timeoutMs);
                if (!r.Ok) return;
                UpstreamCandidate c = new UpstreamCandidate();
                c.Type = type;
                c.Host = "127.0.0.1";
                c.Port = port;
                c.Ms = r.Ms;
                c.ExitIp = ProxyProbe.GetExitIp(type, c.Host, c.Port, timeoutMs);
                found.Add(c);
            }
            catch { }
        }
    }
}
