// UpstreamDiscovery.cs - scans the ports this machine listens on and checks which of them can serve as an unauthenticated HTTP/SOCKS5 upstream.
// Used only by the GUI detect-local-proxy action and by offline upstream failover; it never edits the config, the caller decides.
// C# 5 / .NET Framework 4.8.

using System;
using System.Collections.Generic;
using System.Net;
using System.Net.NetworkInformation;
using System.Threading.Tasks;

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
        // Common local proxy ports; probe these first so a full sweep of every listener stays the exception.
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

        /// <summary>Every candidate that answered: the common ports first, then the rest of the loopback listeners.</summary>
        public static List<UpstreamCandidate> Scan(int timeoutMs)
        {
            List<int> listening = ListeningPorts();
            List<int> ordered = new List<int>();
            HashSet<int> added = new HashSet<int>();
            for (int i = 0; i < listening.Count; i++)
            {
                if (IsCommon(listening[i]) && added.Add(listening[i])) ordered.Add(listening[i]);
            }
            for (int i = 0; i < listening.Count; i++)
                if (added.Add(listening[i])) ordered.Add(listening[i]);
            List<UpstreamCandidate> found = ProbePorts(ordered, timeoutMs);

            found.Sort(delegate(UpstreamCandidate a, UpstreamCandidate b)
            {
                int c = a.Ms.CompareTo(b.Ms);
                if (c != 0) return c;
                return string.Compare(a.Type, b.Type, StringComparison.OrdinalIgnoreCase);
            });
            return found;
        }

        /// <summary>Auto recovery probes only previously user-confirmed loopback endpoints.</summary>
        public static List<UpstreamCandidate> ScanConfirmed(int timeoutMs, string[] confirmed)
        {
            List<UpstreamCandidate> found = new List<UpstreamCandidate>();
            if (confirmed == null || confirmed.Length == 0) return found;
            List<UpstreamCandidate> endpoints = new List<UpstreamCandidate>();
            foreach (string entry in confirmed)
            {
                if (string.IsNullOrWhiteSpace(entry)) continue;
                string[] parts = entry.Split('|');
                if (parts.Length != 2 || (parts[0] != "socks5" && parts[0] != "http")) continue;
                int colon = parts[1].LastIndexOf(':');
                if (colon <= 0 || colon == parts[1].Length - 1) continue;
                IPAddress address;
                int port;
                string host = parts[1].Substring(0, colon);
                if (!IPAddress.TryParse(host, out address) || !IPAddress.IsLoopback(address)
                    || !int.TryParse(parts[1].Substring(colon + 1), out port) || port < 1 || port > 65535 || port == 9090) continue;
                UpstreamCandidate c = new UpstreamCandidate();
                c.Type = parts[0]; c.Host = address.ToString(); c.Port = port;
                endpoints.Add(c);
            }
            System.Threading.Tasks.Parallel.ForEach(endpoints,
                new System.Threading.Tasks.ParallelOptions { MaxDegreeOfParallelism = 8 },
                delegate(UpstreamCandidate c) { ProbeOne(found, c.Type, c.Host, c.Port, timeoutMs); });
            found.Sort(delegate(UpstreamCandidate a, UpstreamCandidate b) { return a.Ms.CompareTo(b.Ms); });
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
            Parallel.ForEach(ports, new ParallelOptions { MaxDegreeOfParallelism = 8 }, delegate(int port)
            {
                ProbeOne(found, "socks5", "127.0.0.1", port, timeoutMs);
                ProbeOne(found, "http", "127.0.0.1", port, timeoutMs);
            });
            return found;
        }

        private static void ProbeOne(List<UpstreamCandidate> found, string type, string host, int port, int timeoutMs)
        {
            try
            {
                ProbeResult r = ProxyProbe.Probe(type, host, port, "cp.cloudflare.com", 80,
                                                 "/generate_204", timeoutMs);
                if (!r.Ok) return;
                UpstreamCandidate c = new UpstreamCandidate();
                c.Type = type;
                c.Host = host;
                c.Port = port;
                c.Ms = r.Ms;
                c.ExitIp = ProxyProbe.GetExitIp(type, c.Host, c.Port, timeoutMs);
                lock (found) found.Add(c);
            }
            catch { }
        }
    }
}
