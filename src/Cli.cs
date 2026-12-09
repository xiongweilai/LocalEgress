using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.IO.Compression;
using System.Management;
using System.Net.NetworkInformation;
using System.Security.Principal;
using System.Text;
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
                    case "verify": return Verify();
                    case "rules": return Rules(args);
                    case "apply": return Apply();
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
            Console.WriteLine("  version     print version");
            Console.WriteLine("  update-check  check update.json");
            Console.WriteLine("  doctor      build a diagnostic zip under data\\");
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
            Run("sc.exe", "delete " + ServiceName);
            foreach (string t in new string[] { "LocalEgress-TUN-Auto", "LocalEgress-ProxyGuard", "LocalEgress-ProxyGuard-KeepAlive", "LocalEgress-Tray" })
            {
                Run("schtasks.exe", "/end /tn \"" + t + "\"");
                Run("schtasks.exe", "/delete /tn \"" + t + "\" /f");
            }
            KillGuardProcesses();
            foreach (Process p in Process.GetProcessesByName("mihomo")) { try { p.Kill(); } catch { } }
            State st = State.Load();
            if (st != null && !string.IsNullOrEmpty(st.gateway))
            {
                Probes.Run("route.exe", "delete " + st.gateway + " mask 255.255.255.255");
            }
            Probes.FlushDns();
            RestoreProxy();
            Console.WriteLine("uninstalled");
            return 0;
        }

        private static void KillGuardProcesses()
        {
            try
            {
                ManagementObjectSearcher s = new ManagementObjectSearcher("SELECT ProcessId,CommandLine FROM Win32_Process WHERE Name='powershell.exe'");
                foreach (ManagementObject o in s.Get())
                {
                    string cmd = Convert.ToString(o["CommandLine"]);
                    if (cmd != null && cmd.IndexOf("proxy-guard.ps1", StringComparison.OrdinalIgnoreCase) >= 0)
                    {
                        try { Process.GetProcessById(Convert.ToInt32(o["ProcessId"])).Kill(); } catch { }
                    }
                }
            }
            catch { }
        }

        private static void RestoreProxy()
        {
            try
            {
                if (!File.Exists(AppPaths.ProxyBackupFile)) return;
                string json = File.ReadAllText(AppPaths.ProxyBackupFile, Encoding.UTF8);
                Dictionary<string, object> b = new JavaScriptSerializer().Deserialize<Dictionary<string, object>>(json);
                Microsoft.Win32.RegistryKey k = Microsoft.Win32.Registry.CurrentUser.OpenSubKey(@"SOFTWARE\Microsoft\Windows\CurrentVersion\Internet Settings", true);
                if (k == null) return;
                if (b.ContainsKey("Enable")) k.SetValue("ProxyEnable", Convert.ToInt32(b["Enable"]), Microsoft.Win32.RegistryValueKind.DWord);
                if (b.ContainsKey("Server") && b["Server"] != null) k.SetValue("ProxyServer", Convert.ToString(b["Server"]), Microsoft.Win32.RegistryValueKind.String);
                if (b.ContainsKey("Override") && b["Override"] != null) k.SetValue("ProxyOverride", Convert.ToString(b["Override"]), Microsoft.Win32.RegistryValueKind.String);
                k.Close();
            }
            catch { }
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
