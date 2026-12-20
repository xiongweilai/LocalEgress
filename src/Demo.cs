// Demo.cs — stand-alone harness to look at OverviewPanel without the service.
// Build with:  csc /define:DEMO ... (see INTEGRATION.md). Not part of the release build.
#if DEMO
using System;
using System.Windows.Forms;
using LocalEgress.Ui;

internal static class DemoProgram
{
    [STAThread]
    private static void Main(string[] args)
    {
        Tls.Enable();
        Application.EnableVisualStyles();
        Application.SetCompatibleTextRenderingDefault(false);

        Form f = new Form();
        f.Text = "LocalEgress UI demo";
        f.ClientSize = new System.Drawing.Size(820, 560);
        f.StartPosition = FormStartPosition.CenterScreen;

        OverviewPanel ov = new OverviewPanel();
        ov.Dock = DockStyle.Fill;
        f.Controls.Add(ov);

        int step = 0;
        System.Windows.Forms.Timer t = new System.Windows.Forms.Timer();
        t.Interval = 4000;
        t.Tick += delegate
        {
            step = (step + 1) % 4;
            ov.SetStatus(Make(step));
        };
        ov.PauseResumeClicked += delegate
        {
            MessageBox.Show(f, "A confirmation box should appear here, stating the blast radius, then pause or resume through the CLI.", "demo");
        };

        f.Shown += delegate
        {
            ov.Start();
            ov.SetStatus(Make(0));
            t.Start();
        };
        f.FormClosed += delegate { ov.Stop(); };
        Application.Run(f);
    }

    private static StatusModel Make(int step)
    {
        StatusModel m = new StatusModel();
        m.ActiveUpstream = "socks5 127.0.0.1:11808";
        switch (step)
        {
            case 0:
                m.Level = StatusLevel.Protected;
                m.Headline = "Carrying traffic - all machine traffic via LocalEgress";
                m.Detail = "TUN healthy - upstream socks5 127.0.0.1:11808 - health ok";
                break;
            case 1:
                m.Level = StatusLevel.Degraded;
                m.Headline = "Partly degraded - recovering";
                m.Detail = "Upstream up, TUN not ready, system proxy switched on as a stopgap";
                break;
            case 2:
                m.Level = StatusLevel.Off;
                m.Paused = true;
                m.Headline = "Paused - direct for now";
                m.Detail = "Press Resume takeover to switch back";
                break;
            default:
                m.Level = StatusLevel.Conflict;
                m.Headline = "Conflict detected";
                m.Detail = "Another TUN/VPN adapter is present; LocalEgress will not fight it for the route";
                break;
        }
        m.AddDetail("Service", "RUNNING");
        m.AddDetail("Upstream", "socks5 127.0.0.1:11808 (reachable)");
        m.AddDetail("TUN", step == 0 ? "Up" : "Down");
        m.AddDetail("System proxy", "off");
        m.AddDetail("Conflict", step == 3 ? "other TUN: WireGuard" : "none");
        return m;
    }
}
#endif
