using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.IO.Compression;
using System.Management;
using System.Net;
using System.Net.NetworkInformation;
using System.Security.Principal;
using System.Text;
using System.Threading;
using System.Web.Script.Serialization;

namespace LocalEgress
{
    public static class Cli
    {
        private const string ServiceName = "LocalEgress";

        public static int Main(string[] args)
        {
            Console.OutputEncoding = Encoding.UTF8;
            if (args.Length == 0) { Usage(); return 2; }
            try
            {
                switch (args[0].ToLowerInvariant())
                {
                    case "install": return Install();
                    case "uninstall": return Uninstall();
                    case "start": return Sc("start");
                    case "stop": return Sc("stop");
                    case "status": return Status();
                    case "doctor": return Doctor();
                    case "diag": return Diag(args);
                    case "verify": return Verify();
                    case "rules": return Rules(args);
                    case "apply": return Apply();
                    case "reload": return Reload(args);
                    case "version": return Version();
                    case "update-check": return UpdateCheck();
                    case "help": Usage(); return 0;
                    default: Usage(); return 2;
                }
            }
            catch (Exception ex)
            {
                Console.WriteLine("ERROR: " + ex.Message);
                return 1;
            }
        }

        private static void Usage()
        {
            Console.WriteLine("LocalEgress CLI");
            Console.WriteLine("  install     install service + governor tasks");
            Console.WriteLine("  uninstall   remove service/tasks, restore proxy");
            Console.WriteLine("  start/stop  control the service");
            Console.WriteLine("  status      show current state");
            Console.WriteLine("  rules test <domain|process|ip> <value>   evaluate a rule");
            Console.WriteLine("  apply       validate config, render, restart service");
            Console.WriteLine("  reload      render + validate, then hot-reload mihomo via the local controller (no restart)");
            Console.WriteLine("              reload --dry-run  : render + validate only, prints a diff, sends nothing");
            Console.WriteLine("  version     print version");
            Console.WriteLine("  update-check  check update.json");
            Console.WriteLine("  doctor      build a diagnostic zip under data\\");
            Console.WriteLine("  diag        redacted diagnostic bundle: diag [--out <dir>] [--logs <n>] [--dry-run]");
            Console.WriteLine("              masks controller secret, bearer tokens, public/LAN IPs and user paths;");
            Console.WriteLine("              default target is the desktop, --dry-run only prints the manifest");
            Console.WriteLine("  verify      run scripts\\verify.ps1");
        }

        private static bool IsAdmin()
        {
            WindowsIdentity id = WindowsIdentity.GetCurrent();
            WindowsPrincipal p = new WindowsPrincipal(id);
            return p.IsInRole(WindowsBuiltInRole.Administrator);
        }

        private static string ExeDir()
        {
            return Path.GetDirectoryName(System.Reflection.Assembly.GetExecutingAssembly().Location);
        }

        private static int Run(string exe, string args)
        {
            ProcessStartInfo psi = new ProcessStartInfo(exe, args);
            psi.UseShellExecute = false;
            psi.CreateNoWindow = true;
            psi.RedirectStandardOutput = true;
            psi.RedirectStandardError = true;
            using (Process p = Process.Start(psi))
            {
                string o = p.StandardOutput.ReadToEnd();
                string e = p.StandardError.ReadToEnd();
                p.WaitForExit(30000);
                if (!string.IsNullOrEmpty(o)) Console.WriteLine(o.Trim());
                if (!string.IsNullOrEmpty(e)) Console.WriteLine(e.Trim());
                return p.HasExited ? p.ExitCode : -1;
            }
        }

        private static int Sc(string verb)
        {
            return Run("sc.exe", verb + " " + ServiceName);
        }

        private static int Install()
        {
            if (!IsAdmin()) { Console.WriteLine("install requires an elevated prompt"); return 1; }
            Config cfg = Config.Load();
            string svc = Path.Combine(ExeDir(), "LocalEgress.Service.exe");
            if (!File.Exists(svc)) { Console.WriteLine("missing " + svc); return 1; }
            if (!File.Exists(AppPaths.MihomoExe)) { Console.WriteLine("missing core: " + AppPaths.MihomoExe); return 1; }

            Run("sc.exe", "stop " + ServiceName);
            Run("sc.exe", "delete " + ServiceName);
            int rc = Run("sc.exe", "create " + ServiceName + " binPath= \"" + svc + "\" start= auto DisplayName= \"LocalEgress Supervisor\"");
            if (rc != 0) return rc;
            Run("sc.exe", "description " + ServiceName + " \"Local egress governance layer\"");
            Run("sc.exe", "failure " + ServiceName + " reset= 86400 actions= restart/60000/restart/60000/restart/60000");
            Run("sc.exe", "start " + ServiceName);

            string tasksScript = Path.Combine(AppPaths.ScriptsDir, "install.ps1");
            if (File.Exists(tasksScript))
            {
                Run("powershell.exe", "-NoProfile -ExecutionPolicy Bypass -File \"" + tasksScript + "\" -TasksOnly");
            }
            Console.WriteLine("installed. service state:");
            return Sc("query");
        }

        private static int Uninstall()
        {
            if (!IsAdmin()) { Console.WriteLine("uninstall requires an elevated prompt"); return 1; }
            Run("sc.exe", "stop " + ServiceName);
            if (!WaitForServiceStopped(20000))
            {
                Console.WriteLine("service did not stop; keeping service/tasks and recovery journal intact");
                return 1;
            }
            if (State.Exists)
            {
                Console.WriteLine("system lease journal remains; restoration is incomplete, keeping the service available for recovery");
                return 1;
            }
            foreach (string t in new string[] { "LocalEgress-TUN-Auto", "LocalEgress-ProxyGuard", "LocalEgress-ProxyGuard-KeepAlive", "LocalEgress-Tray" })
            {
                Run("schtasks.exe", "/end /tn \"" + t + "\"");
                Run("schtasks.exe", "/delete /tn \"" + t + "\" /f");
            }
            KillGuardProcesses();
            if (!RestoreProxy())
            {
                Console.WriteLine("user proxy lease could not be restored; service registration was kept for retry");
                return 1;
            }
            Run("sc.exe", "delete " + ServiceName);
            Console.WriteLine("uninstalled");
            return 0;
        }

        private static bool WaitForServiceStopped(int timeoutMs)
        {
            int waited = 0;
            while (waited < timeoutMs)
            {
                string state = ServiceState();
                if (state == "STOPPED" || state == "NOT_INSTALLED") return true;
                Thread.Sleep(250);
                waited += 250;
            }
            return ServiceState() == "STOPPED" || ServiceState() == "NOT_INSTALLED";
        }

        private static void KillGuardProcesses()
        {
            try
            {
                int currentSession = Process.GetCurrentProcess().SessionId;
                ManagementObjectSearcher s = new ManagementObjectSearcher("SELECT ProcessId,CommandLine FROM Win32_Process WHERE Name='powershell.exe'");
                foreach (ManagementObject o in s.Get())
                {
                    string cmd = Convert.ToString(o["CommandLine"]);
                    if (cmd != null && cmd.IndexOf("proxy-guard.ps1", StringComparison.OrdinalIgnoreCase) >= 0)
                    {
                        try
                        {
                            Process p = Process.GetProcessById(Convert.ToInt32(o["ProcessId"]));
                            if (p.SessionId == currentSession) p.Kill();
                            p.Dispose();
                        }
                        catch { }
                    }
                }
            }
            catch { }
        }

        private static bool RestoreProxy()
        {
            try
            {
                string script = Path.Combine(AppPaths.ScriptsDir, "proxy-guard.ps1");
                if (!File.Exists(script)) { Console.WriteLine("missing proxy lease manager: " + script); return false; }
                int code = Run("powershell.exe", "-NoProfile -ExecutionPolicy Bypass -File \"" + script + "\" -RestoreOnly");
                return code == 0;
            }
            catch (Exception ex) { Console.WriteLine("proxy restore failed: " + ex.Message); return false; }
        }

        private static int Status()
        {
            Config cfg = Config.Load();
            Console.WriteLine("=== LocalEgress status ===");
            Console.WriteLine("root        : " + AppPaths.Root);
            Console.WriteLine("service     : " + ServiceState());
            Console.WriteLine("upstream    : " + cfg.upstream.type + " " + cfg.upstream.host + ":" + cfg.upstream.port);
            Console.WriteLine("preset      : " + cfg.rules.preset);
            Console.WriteLine("upstream TCP: " + (Probes.Upstream(cfg) ? "alive" : "dead"));
            NetworkInterface ni = Probes.TunAdapter(cfg);
            Console.WriteLine("adapter     : " + (ni != null ? "Up" : "absent"));
            Console.WriteLine("health      : " + (Probes.Health(cfg) ? "ok" : "fail"));
            StatusSnapshot s = LoadStatus();
            if (s != null) Console.WriteLine("last status : " + s.time + " state=" + s.service + " pid=" + s.mihomoPid);
            Console.WriteLine("active      : " + Probes.ActiveUpstream(cfg));
            string[] conflicts = Conflicts.Detect(cfg);
            if (conflicts.Length == 0) Console.WriteLine("conflicts   : none");
            else { Console.WriteLine("conflicts   :"); foreach (string c in conflicts) Console.WriteLine("  - " + c); }
            return 0;
        }

        private static int Rules(string[] args)
        {
            if (args.Length < 2 || args[1] != "test" || args.Length < 4)
            {
                Console.WriteLine("usage: rules test <domain|process|ip> <value>");
                return 2;
            }
            Config cfg = Config.Load();
            RulesEngine.Decision d = RulesEngine.Evaluate(cfg, args[2].ToLowerInvariant(), args[3]);
            Console.WriteLine("input  : " + args[2] + " " + args[3]);
            Console.WriteLine("action : " + d.action);
            Console.WriteLine("matched: " + d.matched);
            Console.WriteLine("note   : " + d.note);
            return 0;
        }

        private static int Apply()
        {
            if (!IsAdmin()) { Console.WriteLine("apply requires an elevated prompt"); return 1; }
            Config cfg = Config.Load();
            Renderer.Render(cfg);
            int test = Probes.Run(AppPaths.MihomoExe, "-t -d \"" + AppPaths.MihomoDir + "\" -f \"" + AppPaths.GeneratedConfig + "\"");
            if (test != 0) { Console.WriteLine("mihomo -t failed: " + test); return 1; }
            Run("sc.exe", "stop " + ServiceName);
            for (int i = 0; i < 40; i++)
            {
                string st = Probes.Capture("sc.exe", "query " + ServiceName);
                if (st.IndexOf("STOPPED", StringComparison.OrdinalIgnoreCase) >= 0) break;
                System.Threading.Thread.Sleep(500);
            }
            int rc = 1;
            for (int i = 0; i < 5; i++)
            {
                rc = Run("sc.exe", "start " + ServiceName);
                if (rc == 0) break;
                System.Threading.Thread.Sleep(1500);
            }
            Console.WriteLine("applied");
            return rc;
        }

        /// <summary>
        /// Hot reload: render -> mihomo -t -> PUT http://127.0.0.1:&lt;port&gt;/configs?force=true.
        /// TUN and mihomo are never restarted, so the machine keeps its default route and the outage that
        /// "apply" costs (sc stop + sc start) does not happen. On any failure this returns non-zero and
        /// deliberately does NOT fall back to apply — the config file and the previous generated yaml are
        /// both kept so the operator decides.
        /// </summary>
        private static int Reload(string[] args)
        {
            bool dryRun = false;
            for (int i = 1; i < args.Length; i++)
            {
                if (string.Equals(args[i], "--dry-run", StringComparison.OrdinalIgnoreCase)) { dryRun = true; continue; }
                Console.WriteLine("unknown option: " + args[i]);
                Console.WriteLine("usage: reload [--dry-run]");
                return 2;
            }
            if (!dryRun && !IsAdmin())
            {
                Console.WriteLine("reload requires an elevated prompt (it rewrites config.generated.yaml and calls the controller)");
                return 1;
            }

            Config cfg;
            try { cfg = Config.Load(); }
            catch (Exception ex) { return ReloadFailed(dryRun, "invalid config: " + ex.Message); }

            string previous = null;
            try { if (File.Exists(AppPaths.GeneratedConfig)) previous = File.ReadAllText(AppPaths.GeneratedConfig, Encoding.UTF8); }
            catch { }

            string rendered;
            try { rendered = Renderer.Render(cfg); }
            catch (Exception ex) { return ReloadFailed(dryRun, "render failed: " + ex.Message); }
            string text = File.ReadAllText(rendered, Encoding.UTF8);
            Console.WriteLine("rendered    : " + rendered);
            PrintDiff(previous, text);
            PrintSummary(text);

            int testCode;
            string testOut = RunWithOutput(AppPaths.MihomoExe,
                "-t -d \"" + AppPaths.MihomoDir + "\" -f \"" + AppPaths.GeneratedConfig + "\"", 60000, out testCode);
            Console.WriteLine("mihomo -t   : exit " + testCode);
            if (!string.IsNullOrWhiteSpace(testOut)) Console.WriteLine(FirstLines(testOut, 20));
            if (testCode != 0)
            {
                // Leave nothing broken behind for the next StartTun (-f points at this file).
                if (previous != null)
                {
                    try { Renderer.AtomicWriteText(AppPaths.GeneratedConfig, previous); Console.WriteLine("restored    : config.generated.yaml rolled back to the previous copy"); }
                    catch (Exception ex) { Console.WriteLine("restore failed: " + ex.Message); }
                }
                return ReloadFailed(dryRun, "mihomo -t validation failed (exit " + testCode + ")"
                    + (string.IsNullOrWhiteSpace(testOut) ? "" : "：" + FirstLines(testOut, 3)));
            }

            if (dryRun)
            {
                Console.WriteLine("dry-run     : no HTTP request sent, the running mihomo / service was not touched");
                return ReloadDone(true, "dry-run ok");
            }

            if (cfg.controller == null || !cfg.controller.enabled)
                return ReloadFailed(false, "the config does not enable external-controller (controller.enabled=false); reload needs it, so set it to true and run apply once (the network drops briefly)");
            ControllerInfo ci = ControllerStore.Load();
            if (ci == null || string.IsNullOrEmpty(ci.secret))
                return ReloadFailed(false, "data\\controller.json is missing or invalid; run apply once to generate it");

            string body = new JavaScriptSerializer().Serialize(
                new Dictionary<string, object> { { "path", AppPaths.GeneratedConfig } });
            int status;
            string responseText;
            string error = PutJson(ci.url + "/configs?force=true", ci.secret, body, 20000, out status, out responseText);
            if (error != null) return ReloadFailed(false, error);
            if (status < 200 || status > 299)
                return ReloadFailed(false, "mihomo returned HTTP " + status
                    + (string.IsNullOrWhiteSpace(responseText) ? "" : "：" + FirstLines(responseText, 3))
                    + (status == 401 ? " (secret mismatch: the running mihomo still holds the old secret, one apply fixes it)" : ""));
            Console.WriteLine("controller  : PUT /configs -> HTTP " + status);
            Console.WriteLine("reload      : hot-reloaded, TUN / mihomo were not restarted");
            return ReloadDone(false, "reload ok");
        }

        private static int ReloadDone(bool dryRun, string message)
        {
            WriteReloadResult(dryRun, true, message);
            return 0;
        }

        private static int ReloadFailed(bool dryRun, string message)
        {
            Console.WriteLine("ERROR: " + message);
            Console.WriteLine("note        : reload never falls back to sc stop + sc start; both config files are kept, whether to apply is your call");
            WriteReloadResult(dryRun, false, message);
            return 1;
        }

        /// <summary>Last reload outcome for the GUI (it runs the CLI hidden, so stdout is not visible there).</summary>
        private static void WriteReloadResult(bool dryRun, bool ok, string message)
        {
            try
            {
                Dictionary<string, object> r = new Dictionary<string, object>();
                r["time"] = DateTime.Now.ToString("yyyy-MM-dd HH:mm:ss");
                r["ok"] = ok;
                r["dry_run"] = dryRun;
                r["message"] = message ?? "";
                Directory.CreateDirectory(AppPaths.DataDir);
                Renderer.AtomicWriteText(Path.Combine(AppPaths.DataDir, "reload.json"),
                    new JavaScriptSerializer().Serialize(r));
            }
            catch { }
        }

        /// <summary>PUT JSON to the loopback controller. Never through the system proxy; Bearer auth.</summary>
        private static string PutJson(string url, string secret, string body, int timeoutMs, out int status, out string responseText)
        {
            status = 0;
            responseText = "";
            try
            {
                HttpWebRequest req = (HttpWebRequest)WebRequest.Create(url);
                req.Method = "PUT";
                req.Proxy = null;                 // loopback: never via the system proxy
                req.Timeout = timeoutMs;
                req.ReadWriteTimeout = timeoutMs;
                req.KeepAlive = false;
                req.ContentType = "application/json";
                // Send the body with the headers: 100-continue adds a round trip (and a 350ms stall when
                // the peer answers before asking for the body).
                req.ServicePoint.Expect100Continue = false;
                if (!string.IsNullOrEmpty(secret)) req.Headers["Authorization"] = "Bearer " + secret;
                byte[] payload = Encoding.UTF8.GetBytes(body);
                req.ContentLength = payload.Length;
                using (Stream s = req.GetRequestStream()) s.Write(payload, 0, payload.Length);
                using (HttpWebResponse resp = (HttpWebResponse)req.GetResponse())
                using (StreamReader sr = new StreamReader(resp.GetResponseStream(), Encoding.UTF8))
                {
                    status = (int)resp.StatusCode;
                    responseText = sr.ReadToEnd();
                }
                return null;
            }
            catch (WebException ex)
            {
                HttpWebResponse resp = ex.Response as HttpWebResponse;
                if (resp != null)
                {
                    status = (int)resp.StatusCode;
                    try { using (StreamReader sr = new StreamReader(resp.GetResponseStream(), Encoding.UTF8)) responseText = sr.ReadToEnd(); }
                    catch { }
                    return null;   // the caller judges by status
                }
                return "cannot reach the mihomo controller " + url + ": " + ex.Message
                    + " (controller disabled / port not listening / mihomo not running)";
            }
            catch (Exception ex) { return "controller request failed: " + ex.Message; }
        }

        private static string RunWithOutput(string exe, string args, int timeoutMs, out int exitCode)
        {
            exitCode = -1;
            try
            {
                ProcessStartInfo psi = new ProcessStartInfo(exe, args);
                psi.UseShellExecute = false;
                psi.CreateNoWindow = true;
                psi.RedirectStandardOutput = true;
                psi.RedirectStandardError = true;
                using (Process p = Process.Start(psi))
                {
                    string o = p.StandardOutput.ReadToEnd();
                    string e = p.StandardError.ReadToEnd();
                    if (!p.WaitForExit(timeoutMs))
                    {
                        try { p.Kill(); } catch { }
                        return "timeout after " + timeoutMs + "ms";
                    }
                    exitCode = p.ExitCode;
                    return (o ?? "") + (string.IsNullOrWhiteSpace(e) ? "" : "\n" + e);
                }
            }
            catch (Exception ex) { return ex.GetType().Name + ": " + ex.Message; }
        }

        private static string FirstLines(string text, int count)
        {
            if (string.IsNullOrEmpty(text)) return "";
            string[] lines = text.Replace("\r\n", "\n").Split('\n');
            StringBuilder sb = new StringBuilder();
            int used = 0;
            foreach (string line in lines)
            {
                if (line.Trim().Length == 0) continue;
                if (used >= count) break;
                if (used > 0) sb.Append(" | ");
                sb.Append(line.Trim());
                used++;
            }
            return sb.ToString();
        }

        /// <summary>Line-level diff of config.generated.yaml; the secret line is masked, never printed.</summary>
        private static void PrintDiff(string oldText, string newText)
        {
            if (oldText == null) { Console.WriteLine("diff        : no previous config.generated.yaml, skipped"); return; }
            HashSet<string> before = new HashSet<string>(oldText.Replace("\r\n", "\n").Split('\n'));
            HashSet<string> after = new HashSet<string>(newText.Replace("\r\n", "\n").Split('\n'));
            List<string> added = new List<string>();
            List<string> removed = new List<string>();
            bool secretChanged = false;
            foreach (string line in after)
            {
                if (line.Trim().Length == 0) continue;
                if (line.TrimStart().StartsWith("secret:")) { if (!before.Contains(line)) secretChanged = true; continue; }
                if (!before.Contains(line)) added.Add(line);
            }
            foreach (string line in before)
            {
                if (line.Trim().Length == 0) continue;
                if (line.TrimStart().StartsWith("secret:")) continue;
                if (!after.Contains(line)) removed.Add(line);
            }
            Console.WriteLine("diff        : +" + added.Count + " / -" + removed.Count + (secretChanged ? " (secret line changed, hidden)" : ""));
            int shown = 0;
            foreach (string line in removed)
            {
                if (shown++ >= 20) { Console.WriteLine("  ... (-" + (removed.Count - 20) + " more)"); break; }
                Console.WriteLine("  - " + line.Trim());
            }
            shown = 0;
            foreach (string line in added)
            {
                if (shown++ >= 20) { Console.WriteLine("  ... (+" + (added.Count - 20) + " more)"); break; }
                Console.WriteLine("  + " + line.Trim());
            }
        }

        /// <summary>
        /// Prints the three facts a reload must preserve: loopback-only controller, strict find-process,
        /// and the L1 direct-bypass -> L2 QUIC reject -> L3 split rules -> MATCH order.
        /// </summary>
        private static void PrintSummary(string yaml)
        {
            string[] lines = yaml.Replace("\r\n", "\n").Split('\n');
            Console.WriteLine("--- summary ---");
            foreach (string line in lines)
            {
                string t = line.Trim();
                if (t.StartsWith("external-controller:")) Console.WriteLine("controller  : " + t);
                else if (t.StartsWith("find-process-mode:")) Console.WriteLine("find-process: " + t);
                else if (t.StartsWith("secret:")) Console.WriteLine("secret      : <hidden, " + t.Length + " chars incl. quotes>");
            }
            int idx = Array.IndexOf(lines, "rules:");
            if (idx < 0) { Console.WriteLine("rules       : MISSING"); return; }
            List<string> rules = new List<string>();
            for (int i = idx + 1; i < lines.Length; i++)
            {
                string t = lines[i].Trim();
                if (t.Length == 0) break;
                if (t.StartsWith("- ")) rules.Add(t.Substring(2));
            }
            int quic = rules.FindIndex(delegate(string r) { return r.StartsWith("AND,((NETWORK,UDP),(DST-PORT,443))", StringComparison.Ordinal); });
            int match = rules.FindIndex(delegate(string r) { return r.StartsWith("MATCH,", StringComparison.Ordinal); });
            Console.WriteLine("rules       : total=" + rules.Count);
            if (quic > 0) Console.WriteLine("  L1 direct   : #1-#" + quic + " (" + quic + " rules: PROCESS-NAME / node and LAN IP-CIDR)");
            else Console.WriteLine("  L1 direct   : MISSING");
            Console.WriteLine("  L2 QUIC block: " + (quic >= 0 ? "#" + (quic + 1) + " " + rules[quic] : "MISSING"));
            if (match > quic && quic >= 0)
                Console.WriteLine("  L3 split     : #" + (quic + 2) + "-#" + match + " (" + (match - quic - 1) + " rules: pinned/custom/GEOSITE/process)");
            Console.WriteLine("  MATCH       : " + (match >= 0 ? "#" + (match + 1) + " " + rules[match] : "MISSING"));
            Console.WriteLine("order       : " + (quic > 0 && match > quic ? "OK (L1 -> L2 -> L3 -> MATCH)" : "BROKEN"));
        }

        private static string ReadVersion()
        {
            try
            {
                string p = Path.Combine(AppPaths.Root, "VERSION");
                if (File.Exists(p)) return File.ReadAllText(p, Encoding.UTF8).Trim();
            }
            catch { }
            return "0.0.0";
        }

        private static int Version()
        {
            Console.WriteLine("LocalEgress " + ReadVersion());
            return 0;
        }

        private static int UpdateCheck()
        {
            string current = ReadVersion();
            string p = Path.Combine(AppPaths.Root, "update.json");
            Console.WriteLine("current: " + current);
            if (!File.Exists(p)) { Console.WriteLine("update.json not found; nothing to check"); return 0; }
            try
            {
                Dictionary<string, object> u = new JavaScriptSerializer().Deserialize<Dictionary<string, object>>(File.ReadAllText(p, Encoding.UTF8));
                string latest = Convert.ToString(u["version"]);
                Console.WriteLine("latest : " + latest);
                if (string.CompareOrdinal(latest, current) > 0) Console.WriteLine("update available: " + Convert.ToString(u["url"]));
                else Console.WriteLine("up to date");
            }
            catch (Exception ex) { Console.WriteLine("update.json invalid: " + ex.Message); return 1; }
            return 0;
        }

        private static string ServiceState()
        {
            string o = Probes.Capture("sc.exe", "query " + ServiceName);
            if (o.IndexOf("RUNNING", StringComparison.OrdinalIgnoreCase) >= 0) return "RUNNING";
            if (o.IndexOf("STOPPED", StringComparison.OrdinalIgnoreCase) >= 0) return "STOPPED";
            if (o.IndexOf("1060", StringComparison.OrdinalIgnoreCase) >= 0) return "NOT_INSTALLED";
            return "UNKNOWN";
        }

        private static StatusSnapshot LoadStatus()
        {
            try
            {
                if (!File.Exists(AppPaths.StatusFile)) return null;
                return new JavaScriptSerializer().Deserialize<StatusSnapshot>(File.ReadAllText(AppPaths.StatusFile, Encoding.UTF8));
            }
            catch { return null; }
        }

        private static int Verify()
        {
            string ps = Path.Combine(AppPaths.ScriptsDir, "verify.ps1");
            if (!File.Exists(ps)) { Console.WriteLine("missing " + ps); return 1; }
            return Run("powershell.exe", "-NoProfile -ExecutionPolicy Bypass -File \"" + ps + "\"");
        }

        private static int Doctor()
        {
            Config cfg = Config.Load();
            string stamp = DateTime.Now.ToString("yyyyMMdd-HHmmss");
            string staging = Path.Combine(AppPaths.DataDir, "doctor-" + stamp);
            Directory.CreateDirectory(staging);
            CopyDir(AppPaths.LogsDir, Path.Combine(staging, "logs"));
            CopyFile(AppPaths.ConfigFile, Path.Combine(staging, "localegress.json"));
            CopyFile(AppPaths.StatusFile, Path.Combine(staging, "status.json"));
            CopyFile(AppPaths.StateFile, Path.Combine(staging, "state.json"));
            File.WriteAllText(Path.Combine(staging, "sc.txt"), Probes.Capture("sc.exe", "query " + ServiceName), Encoding.UTF8);
            File.WriteAllText(Path.Combine(staging, "route.txt"), Probes.Capture("route.exe", "print -4") + "\r\n" + Probes.Capture("route.exe", "print -6"), Encoding.UTF8);
            File.WriteAllText(Path.Combine(staging, "ipconfig.txt"), Probes.Capture("ipconfig.exe", "/all"), Encoding.UTF8);
            File.WriteAllText(Path.Combine(staging, "winhttp.txt"), Probes.Capture("netsh.exe", "winhttp show proxy"), Encoding.UTF8);
            string zip = Path.Combine(AppPaths.DataDir, "doctor-" + stamp + ".zip");
            if (File.Exists(zip)) File.Delete(zip);
            ZipFile.CreateFromDirectory(staging, zip);
            Directory.Delete(staging, true);
            Console.WriteLine("doctor bundle: " + zip);
            return 0;
        }

        // ------------------------------------------------------------------
        // diag: argument handling only. The bundle itself lives in Core (DiagnosticBundle) so the GUI
        // The Checks page can export the exact same redacted zip without a second implementation.
        // ------------------------------------------------------------------
        private static int Diag(string[] args)
        {
            string outDir = null;
            int logLines = 200;
            bool dryRun = false;
            for (int i = 1; i < args.Length; i++)
            {
                string a = args[i];
                if (a == "--dry-run" || a == "-n") { dryRun = true; continue; }
                if ((a == "--out" || a == "-o") && i + 1 < args.Length) { outDir = args[++i]; continue; }
                if (a == "--logs" && i + 1 < args.Length) { int n; if (int.TryParse(args[++i], out n)) logLines = n; continue; }
                Console.WriteLine("unknown diag option: " + a);
                return 2;
            }
            try
            {
                DiagnosticBundle.Build(outDir, logLines, dryRun, new Action<string>(Console.WriteLine));
                return 0;
            }
            catch (Exception ex)
            {
                Console.WriteLine("diag failed: " + ex.Message);
                return 1;
            }
        }

        private static void CopyFile(string src, string dst)
        {
            try { if (File.Exists(src)) File.Copy(src, dst, true); } catch { }
        }
        private static void CopyDir(string src, string dst)
        {
            try
            {
                if (!Directory.Exists(src)) return;
                Directory.CreateDirectory(dst);
                foreach (string f in Directory.GetFiles(src)) File.Copy(f, Path.Combine(dst, Path.GetFileName(f)), true);
            }
            catch { }
        }
    }
}
