using System;
using System.ServiceProcess;
using System.Threading;

namespace LocalEgress
{
    public class SupervisorService : ServiceBase
    {
        private Supervisor sup;

        public SupervisorService()
        {
            ServiceName = "LocalEgress";
            CanStop = true;
            CanShutdown = true;
            CanPauseAndContinue = false;
            AutoLog = true;
        }

        protected override void OnStart(string[] args)
        {
            Config cfg = Config.Load();
            sup = new Supervisor(cfg);
            sup.Start();
        }

        protected override void OnStop()
        {
            if (sup != null) sup.Stop();
        }

        protected override void OnShutdown()
        {
            if (sup != null) sup.Stop();
            base.OnShutdown();
        }

        public static void Main(string[] args)
        {
            if (args.Length > 0 && args[0] == "--console")
            {
                int seconds = 0;
                bool keep = false;
                for (int i = 1; i < args.Length; i++)
                {
                    if (args[i] == "--keep") keep = true;
                    else int.TryParse(args[i], out seconds);
                }
                Config cfg = Config.Load();
                Supervisor s = new Supervisor(cfg);
                s.Start();
                Console.WriteLine("console mode started; " + (seconds > 0 ? "running for " + seconds + "s" : "press Enter to stop") + (keep ? " (keep)" : ""));
                if (seconds > 0) Thread.Sleep(seconds * 1000);
                else Console.ReadLine();
                if (!keep) s.Stop();
                else Console.WriteLine("keep mode: leaving TUN running");
                return;
            }
            ServiceBase.Run(new SupervisorService());
        }
    }
}
