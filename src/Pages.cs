// Pages.cs — rebuilt "上游" and "设置" pages. They only exchange simple models with the host form, so the existing
// config load/save code stays where it is:   page.Load(model)  →  user edits  →  SaveClicked  →  page.Collect().
// Fixes the upstream-type bug seen in the screenshot (socks5 config displayed as "http"): the type combo is filled with
// stable values and selected by value; an unknown value is shown as "（未知：x）" and written back unchanged.
// C# 5 / .NET Framework 4.8.

using System;
using System.Collections.Generic;
using System.Drawing;
using System.Globalization;
using System.Threading;
using System.Windows.Forms;

namespace LocalEgress.Ui
{
    // ------------------------------------------------------------------ upstream

    public sealed class UpstreamModel
    {
        public string Type = "socks5";
        public string Host = "127.0.0.1";
        public int Port = 11808;
        public bool AutoDetect;
        public List<string> Fallbacks = new List<string>();   // "host:port" per entry
    }

    internal static class CandidatePicker
    {
        public static UpstreamCandidate Pick(IWin32Window owner, List<UpstreamCandidate> list)
        {
            if (list == null || list.Count == 0) return null;
            if (list.Count == 1)
            {
                string text = "检测到本机代理：\r\n\r\n  " + list[0].Display
                    + "\r\n\r\n使用这个上游？";
                DialogResult r;
                if (owner != null)
                    r = MessageBox.Show(owner, text, "LocalEgress 确认上游", MessageBoxButtons.YesNo, MessageBoxIcon.Question);
                else
                    r = MessageBox.Show(text, "LocalEgress 确认上游", MessageBoxButtons.YesNo, MessageBoxIcon.Question);
                return r == DialogResult.Yes ? list[0] : null;
            }

            using (Form f = new Form())
            {
                f.Text = "LocalEgress 选择上游";
                f.StartPosition = FormStartPosition.CenterParent;
                f.Width = 430;
                f.Height = 300;
                f.MinimizeBox = false;
                f.MaximizeBox = false;
                f.FormBorderStyle = FormBorderStyle.FixedDialog;

                ListBox lb = new ListBox();
                lb.Dock = DockStyle.Fill;
                lb.IntegralHeight = false;
                foreach (UpstreamCandidate c in list) lb.Items.Add(c.Display);
                if (lb.Items.Count > 0) lb.SelectedIndex = 0;

                FlowLayoutPanel bar = new FlowLayoutPanel();
                bar.Dock = DockStyle.Bottom;
                bar.FlowDirection = FlowDirection.RightToLeft;
                bar.Height = 40;
                Button ok = new Button();
                ok.Text = "使用";
                ok.DialogResult = DialogResult.OK;
                ok.Width = 90;
                Button cancel = new Button();
                cancel.Text = "取消";
                cancel.DialogResult = DialogResult.Cancel;
                cancel.Width = 90;
                bar.Controls.Add(ok);
                bar.Controls.Add(cancel);

                f.Controls.Add(lb);
                f.Controls.Add(bar);
                f.AcceptButton = ok;
                f.CancelButton = cancel;
                if (f.ShowDialog(owner) == DialogResult.OK && lb.SelectedIndex >= 0)
                    return list[lb.SelectedIndex];
                return null;
            }
        }
    }

    public sealed class UpstreamPage : UserControl
    {        public event EventHandler SaveClicked;

        private readonly ComboBox _type = new ComboBox();
        private readonly TextBox _host = new TextBox();
        private readonly NumericUpDown _port = new NumericUpDown();
        private readonly TextBox _fallbacks = new TextBox();
        private readonly Button _detect = new Button();
        private readonly Button _test = new Button();
        private readonly Button _save = new Button();
        private readonly CheckBox _auto = new CheckBox();
        private readonly Label _result = new Label();
        private readonly Label _dirty = new Label();
        private string _loadedKey = "";

        public UpstreamPage()
        {
            FormBuilder fb = new FormBuilder();

            Choice.Fill(_type, Names.UpstreamTypes());
            _type.Width = 200;
            fb.AddRow("类型", _type, "本地代理程序监听的协议；不确定时点“测试主上游”。");

            _host.Width = 260;
            fb.AddRow("地址", _host, null);

            _port.Minimum = 1;
            _port.Maximum = 65535;
            _port.Width = 120;
            fb.AddRow("端口", _port, null);

            _fallbacks.Multiline = true;
            _fallbacks.ScrollBars = ScrollBars.Vertical;
            _fallbacks.AcceptsReturn = true;
            _fallbacks.Width = 360;
            _fallbacks.Height = 90;
            fb.AddRow("备用上游", _fallbacks, "每行一个 host:port，类型与主上游相同；主上游不通时按顺序切换。");

            FlowLayoutPanel buttons = new FlowLayoutPanel();
            buttons.AutoSize = true;
            buttons.WrapContents = false;
            _detect.Text = "检测本机代理";
            _detect.Width = 120;
            _detect.Height = 30;
            _test.Text = "测试主上游";
            _test.Width = 110;
            _test.Height = 30;
            _save.Text = "保存并应用";
            _save.Width = 110;
            _save.Height = 30;
            buttons.Controls.Add(_detect);
            buttons.Controls.Add(_test);
            buttons.Controls.Add(_save);
            fb.AddFull(buttons);

            _auto.Text = "上游断开时自动检测并切换（本机 HTTP/SOCKS5）";
            _auto.AutoSize = true;
            fb.AddFull(_auto);

            _result.AutoSize = true;
            _result.MaximumSize = new Size(560, 0);
            fb.AddFull(_result);

            _dirty.AutoSize = true;
            _dirty.ForeColor = Theme.Warn;
            _dirty.Text = "";
            fb.AddFull(_dirty);

            Controls.Add(fb.Table);

            _type.SelectedIndexChanged += delegate(object s, EventArgs e) { UpdateDirty(); };
            _host.TextChanged += delegate(object s, EventArgs e) { UpdateDirty(); };
            _port.ValueChanged += delegate(object s, EventArgs e) { UpdateDirty(); };
            _fallbacks.TextChanged += delegate(object s, EventArgs e) { UpdateDirty(); };
            _auto.CheckedChanged += delegate(object s, EventArgs e) { UpdateDirty(); };
            _detect.Click += delegate(object s, EventArgs e) { RunDetect(); };
            _test.Click += delegate(object s, EventArgs e) { RunTest(); };
            _save.Click += delegate(object s, EventArgs e) { OnSave(); };
        }

        public new void Load(UpstreamModel m)
        {
            bool known = Choice.Select(_type, m.Type);
            _host.Text = m.Host ?? "";
            int p = m.Port;
            if (p < 1) p = 1;
            if (p > 65535) p = 65535;
            _port.Value = p;
            _fallbacks.Text = string.Join("\r\n", m.Fallbacks.ToArray());
            _auto.Checked = m.AutoDetect;
            _loadedKey = Key();
            UpdateDirty();
            if (known) ShowResult("", true);
            else ShowResult("配置里的上游类型“" + m.Type + "”无法识别，保存前请重新选择类型。", false);
        }

        /// <summary>Call after the host has applied the settings successfully.</summary>
        public void MarkSaved()
        {
            _loadedKey = Key();
            UpdateDirty();
        }

        public UpstreamModel Collect()
        {
            UpstreamModel m = new UpstreamModel();
            m.Type = Choice.GetValue(_type) ?? "socks5";
            m.Host = _host.Text.Trim();
            m.Port = (int)_port.Value;
            m.AutoDetect = _auto.Checked;
            foreach (string line in _fallbacks.Text.Split('\n'))
            {
                string t = line.Trim();
                if (t.Length > 0) m.Fallbacks.Add(t);
            }
            return m;
        }

        /// <summary>Returns an error message, or null when the form is valid.</summary>
        public new string Validate()
        {
            UpstreamModel m = Collect();
            if (m.Host.Length == 0) return "地址不能为空。";
            foreach (string f in m.Fallbacks)
            {
                int idx = f.LastIndexOf(':');
                int port;
                if (idx <= 0 || !int.TryParse(f.Substring(idx + 1), out port) || port < 1 || port > 65535)
                    return "备用上游格式应为 host:port：" + f;
            }
            return null;
        }

        private string Key()
        {
            UpstreamModel m = Collect();
            return (m.Type ?? "") + "|" + m.Host + "|" + m.Port.ToString(CultureInfo.InvariantCulture) + "|"
                   + (m.AutoDetect ? "auto" : "manual") + "|"
                   + string.Join(";", m.Fallbacks.ToArray());
        }

        private void UpdateDirty()
        {
            _dirty.Text = Key() != _loadedKey ? "有未应用的更改" : "";
        }

        private void ShowResult(string text, bool ok)
        {
            _result.Text = text;
            _result.ForeColor = ok ? Theme.Good : Theme.Bad;
        }

        private void OnSave()
        {
            string err = Validate();
            if (err != null)
            {
                ShowResult(err, false);
                return;
            }
            EventHandler h = SaveClicked;
            if (h != null) h(this, EventArgs.Empty);
        }

        private void RunDetect()
        {
            _detect.Enabled = false;
            _test.Enabled = false;
            ShowResult("正在扫描回环监听端口并实测 HTTP/SOCKS5…", true);
            ThreadPool.QueueUserWorkItem(delegate(object state)
            {
                List<UpstreamCandidate> found = new List<UpstreamCandidate>();
                try { found = UpstreamDiscovery.Scan(700); }
                catch { }
                Post(delegate
                {
                    _detect.Enabled = true;
                    _test.Enabled = true;
                    UpstreamCandidate best = CandidatePicker.Pick(FindForm(), found);
                    if (best == null)
                    {
                        ShowResult("未选择上游。请确认 VPN/机场已启动，并开放本地端口。", false);
                        return;
                    }
                    Choice.Select(_type, best.Type);
                    _host.Text = best.Host;
                    _port.Value = best.Port;
                    UpdateDirty();
                    ShowResult("已选择 " + best.Display + "；点“保存并应用”。", true);
                });
            });
        }

        private void RunTest()
        {
            string err = Validate();
            if (err != null)
            {
                ShowResult(err, false);
                return;
            }
            UpstreamModel m = Collect();
            _test.Enabled = false;
            ShowResult("正在测试…", true);
            ProxyProbe.ProbeAsync(m.Type, m.Host, m.Port, delegate(ProbeResult r)
            {
                Post(delegate
                {
                    _test.Enabled = true;
                    if (r.Ok)
                        ShowResult("通：经上游访问外网用时 " + r.Ms.ToString(CultureInfo.InvariantCulture) + " ms。", true);
                    else
                        ShowResult("不通：" + QualityStats.StageText(r.Stage) + "。" + (r.Error ?? ""), false);
                });
            });
        }

        private void Post(Action a)
        {
            if (IsDisposed || !IsHandleCreated) return;
            try { BeginInvoke(a); }
            catch (InvalidOperationException) { }
        }
    }

    // ------------------------------------------------------------------ settings

    public sealed class SettingsModel
    {
        public string Preset = "cn-direct";
        public string ProxyMode = "managed";
        public bool AllowIpv6;
        public bool DisableTunIpv6 = true;
    }

    public sealed class SettingsPage : UserControl
    {
        public event EventHandler SaveClicked;

        private readonly ComboBox _preset = new ComboBox();
        private readonly ComboBox _mode = new ComboBox();
        private readonly CheckBox _allow6 = new CheckBox();
        private readonly CheckBox _disable6 = new CheckBox();
        private readonly Button _save = new Button();
        private readonly Label _dirty = new Label();
        private Label _presetHint;
        private Label _modeHint;
        private string _loadedKey = "";

        public SettingsPage()
        {
            FormBuilder fb = new FormBuilder();

            Choice.Fill(_preset, Names.Presets());
            _preset.Width = 260;
            _presetHint = fb.AddRow("规则预设", _preset, " ");

            Choice.Fill(_mode, Names.ProxyModes());
            _mode.Width = 260;
            _modeHint = fb.AddRow("系统代理", _mode, " ");

            _allow6.Text = "允许 mihomo 处理 IPv6";
            _allow6.AutoSize = true;
            fb.AddRow("IPv6", _allow6, "关闭时 IPv6 流量可能绕过代理，可在“检查”页确认。");

            _disable6.Text = "禁用 TUN 网卡的 IPv6（推荐）";
            _disable6.AutoSize = true;
            fb.AddRow("", _disable6, null);

            _save.Text = "保存并应用";
            _save.Width = 110;
            _save.Height = 30;
            fb.AddFull(_save);

            _dirty.AutoSize = true;
            _dirty.ForeColor = Theme.Warn;
            fb.AddFull(_dirty);

            Controls.Add(fb.Table);

            _preset.SelectedIndexChanged += delegate(object s, EventArgs e) { UpdateHints(); UpdateDirty(); };
            _mode.SelectedIndexChanged += delegate(object s, EventArgs e) { UpdateHints(); UpdateDirty(); };
            _allow6.CheckedChanged += delegate(object s, EventArgs e) { UpdateDirty(); };
            _disable6.CheckedChanged += delegate(object s, EventArgs e) { UpdateDirty(); };
            _save.Click += delegate(object s, EventArgs e)
            {
                EventHandler h = SaveClicked;
                if (h != null) h(this, EventArgs.Empty);
            };
        }

        public new void Load(SettingsModel m)
        {
            Choice.Select(_preset, m.Preset);
            Choice.Select(_mode, m.ProxyMode);
            _allow6.Checked = m.AllowIpv6;
            _disable6.Checked = m.DisableTunIpv6;
            UpdateHints();
            _loadedKey = Key();
            UpdateDirty();
        }

        public void MarkSaved()
        {
            _loadedKey = Key();
            UpdateDirty();
        }

        public SettingsModel Collect()
        {
            SettingsModel m = new SettingsModel();
            m.Preset = Choice.GetValue(_preset) ?? "cn-direct";
            m.ProxyMode = Choice.GetValue(_mode) ?? "managed";
            m.AllowIpv6 = _allow6.Checked;
            m.DisableTunIpv6 = _disable6.Checked;
            return m;
        }

        private string Key()
        {
            SettingsModel m = Collect();
            return m.Preset + "|" + m.ProxyMode + "|" + (m.AllowIpv6 ? "1" : "0") + (m.DisableTunIpv6 ? "1" : "0");
        }

        private void UpdateHints()
        {
            if (_presetHint != null) _presetHint.Text = Names.PresetHint(Choice.GetValue(_preset));
            if (_modeHint != null) _modeHint.Text = Names.ProxyModeHint(Choice.GetValue(_mode));
        }

        private void UpdateDirty()
        {
            _dirty.Text = Key() != _loadedKey ? "有未应用的更改" : "";
        }
    }
}
