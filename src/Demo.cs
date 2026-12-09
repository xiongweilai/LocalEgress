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
            MessageBox.Show(f, "这里应弹出确认框，并写明影响范围，然后通过 CLI 暂停/恢复。", "demo");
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
                m.Headline = "已接管 · 全机流量经 LocalEgress";
                m.Detail = "TUN 正常 · 上游 socks5 127.0.0.1:11808 · 健康 ok";
                break;
            case 1:
                m.Level = StatusLevel.Degraded;
                m.Headline = "部分异常 · 正在恢复";
                m.Detail = "上游在线，TUN 未就绪，系统代理已临时开启";
                break;
            case 2:
                m.Level = StatusLevel.Off;
                m.Paused = true;
                m.Headline = "已暂停 · 当前直连";
                m.Detail = "点“恢复接管”重新启用";
                break;
            default:
                m.Level = StatusLevel.Conflict;
                m.Headline = "检测到冲突";
                m.Detail = "发现其它 TUN/VPN 网卡，LocalEgress 不会抢路由";
                break;
        }
        m.AddDetail("服务", "RUNNING");
        m.AddDetail("上游", "socks5 127.0.0.1:11808 (通)");
        m.AddDetail("TUN", step == 0 ? "Up" : "Down");
        m.AddDetail("系统代理", "关");
        m.AddDetail("冲突", step == 3 ? "其它 TUN: WireGuard" : "无");
        return m;
    }
}
#endif
