// Demo2.cs — preview every new page without the service:  csc /define:DEMO2 ...  (see INTEGRATION-2.md)
// Quality monitor points at a local proxy port you choose on the command line:  demo2.exe socks5 127.0.0.1 11808
#if DEMO2
using System;
using System.IO;
using System.Windows.Forms;
using LocalEgress.Ui;

internal static class Demo2Program
{
    [STAThread]
    private static void Main(string[] args)
    {
        Tls.Enable();
        Application.EnableVisualStyles();
        Application.SetCompatibleTextRenderingDefault(false);

        string type = args.Length > 0 ? args[0] : "socks5";
        string host = args.Length > 1 ? args[1] : "127.0.0.1";
        int port = args.Length > 2 ? int.Parse(args[2]) : 11808;
        string dir = Path.Combine(Path.GetTempPath(), "LocalEgressDemo");

        Form f = new Form();
        f.Text = "LocalEgress UI demo 2";
        f.ClientSize = new System.Drawing.Size(900, 640);
        f.StartPosition = FormStartPosition.CenterScreen;
        f.Font = System.Drawing.SystemFonts.MessageBoxFont;

        TabControl tabs = new TabControl();
        tabs.Dock = DockStyle.Fill;

        OverviewPanel ov = new OverviewPanel();
        ov.Dock = DockStyle.Fill;
        ov.Tag = "keep";

        UpstreamPage up = new UpstreamPage();
        up.Dock = DockStyle.Fill;
        UpstreamModel um = new UpstreamModel();
        um.Type = type; um.Host = host; um.Port = port;
        up.Load(um);

        UpstreamMonitor mon = new UpstreamMonitor(dir);
        mon.Type = type; mon.Host = host; mon.Port = port; mon.IntervalSec = 5;
        QualityPanel q = new QualityPanel(mon);
        q.Dock = DockStyle.Fill;

        CheckPanel chk = new CheckPanel();
        chk.Dock = DockStyle.Fill;

        TalkersPanel tk = new TalkersPanel();
        tk.Dock = DockStyle.Fill;
        tk.Client = ControllerClient.FromFile(Path.Combine(dir, "controller.json"));   // null → shows the "not enabled" hint

        SettingsPage sp = new SettingsPage();
        sp.Dock = DockStyle.Fill;
        sp.Load(new SettingsModel());

        AddTab(tabs, "Overview", ov);
        AddTab(tabs, "Upstream", up);
        AddTab(tabs, "Quality", q);
        AddTab(tabs, "Checks", chk);
        AddTab(tabs, "Connections", tk);
        AddTab(tabs, "Settings", sp);

        FlowLayoutPanel bar = new FlowLayoutPanel();
        bar.Dock = DockStyle.Bottom;
        bar.Height = 44;
        Button bFloat = new Button(); bFloat.Text = "Float meter"; bFloat.Width = 100; bFloat.Height = 30;
        Button bConfirm = new Button(); bConfirm.Text = "Rollback prompt (10 s)"; bConfirm.Width = 140; bConfirm.Height = 30;
        Label lbl = new Label(); lbl.AutoSize = true; lbl.Margin = new Padding(12, 8, 0, 0);
        bar.Controls.Add(bFloat); bar.Controls.Add(bConfirm); bar.Controls.Add(lbl);

        FloatingMeter fm = null;
        bFloat.Click += delegate
        {
            if (fm == null || fm.IsDisposed) fm = new FloatingMeter(ov.Meter, Path.Combine(dir, "floating.pos"));
            fm.Toggle();
        };
        bConfirm.Click += delegate
        {
            bool keep = ConfirmDialog.Ask(f, "Confirm settings", "Settings applied. Is the network working?", 10);
            lbl.Text = keep ? "Result: kept" : "Result: reverted (button, close, or timeout)";
        };

        sp.SaveClicked += delegate { sp.MarkSaved(); };
        up.SaveClicked += delegate { up.MarkSaved(); };

        f.Controls.Add(tabs);
        f.Controls.Add(bar);

        f.Shown += delegate
        {
            ov.Start();
            mon.Start();
            q.Start();
            tk.Start();
            ov.SetStatus(Demo.Make());
        };
        f.FormClosed += delegate { ov.Stop(); q.Stop(); tk.Stop(); mon.Dispose(); };
        Application.Run(f);
    }

    private static void AddTab(TabControl tabs, string title, Control c)
    {
        TabPage p = new TabPage(title);
        p.Controls.Add(c);
        tabs.TabPages.Add(p);
    }
}

internal static class Demo
{
    public static StatusModel Make()
    {
        StatusModel m = new StatusModel();
        m.Level = StatusLevel.Protected;
        m.Headline = "Carrying traffic - all machine traffic via LocalEgress";
        m.Detail = "TUN healthy - health ok";
        m.ActiveUpstream = "demo";
        m.AddDetail("Service", "RUNNING");
        m.AddDetail("TUN", "Up");
        return m;
    }
}
#endif
