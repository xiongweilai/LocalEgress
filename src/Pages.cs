// Pages.cs - rebuilt "Upstream" and "Settings" pages. They only exchange simple models with the host form, so the existing
// config load/save code stays where it is:   page.Load(model)  →  user edits  →  SaveClicked  →  page.Collect().
// Fixes the upstream-type bug seen in the screenshot (socks5 config displayed as "http"): the type combo is filled with
// stable values and selected by value; an unknown value is shown as "(unknown: x)" and written back unchanged.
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

    /// <summary>One row of the read-only listener view. Role is a label, never an action.</summary>
    public sealed class ListenerRow
    {
        public string Address = "";
        public int Port;
        public int Pid;
        public string Process = "";
        public string Role = "";

        /// <summary>
        /// Display order only: the three ports LocalEgress actually drives come first in the order the user
        /// reasons about them (upstream exit, controller, hotspot proxy), then anything else by port. It
        /// never changes what is recognised and never turns a listener into an action target.
        /// </summary>
        public static void SortForDisplay(List<ListenerRow> rows)
        {
            if (rows == null || rows.Count < 2) return;
            rows.Sort(delegate(ListenerRow a, ListenerRow b)
            {
                int ra = Rank(a);
                int rb = Rank(b);
                if (ra != rb) return ra.CompareTo(rb);
                if (a.Port != b.Port) return a.Port.CompareTo(b.Port);
                return string.CompareOrdinal(a.Address ?? "", b.Address ?? "");
            });
        }

        private static int Rank(ListenerRow r)
        {
            string role = r == null ? "" : (r.Role ?? "");
            if (role.StartsWith("Upstream", StringComparison.Ordinal)) return 0;
            if (role.StartsWith("controller", StringComparison.OrdinalIgnoreCase)) return 1;
            if (role.StartsWith("Hotspot", StringComparison.Ordinal)) return 2;
            if (role.StartsWith("8899", StringComparison.Ordinal)) return 3;
            if (role.StartsWith("Other", StringComparison.Ordinal)) return 9;
            return 5;
        }
    }

    internal static class CandidatePicker
    {
        public static UpstreamCandidate Pick(IWin32Window owner, List<UpstreamCandidate> list)
        {
            return Pick(owner, list, "upstream");
        }

        public static UpstreamCandidate Pick(IWin32Window owner, List<UpstreamCandidate> list, string purpose)
        {
            if (list == null || list.Count == 0) return null;
            if (list.Count == 1)
            {
                string text = "Local proxy detected:\r\n\r\n  " + list[0].Display
                    + "\r\n\r\nUse this one for the " + purpose + "?";
                DialogResult r;
                if (owner != null)
                    r = MessageBox.Show(owner, text, "LocalEgress - confirm the " + purpose, MessageBoxButtons.YesNo, MessageBoxIcon.Question);
                else
                    r = MessageBox.Show(text, "LocalEgress - confirm the " + purpose, MessageBoxButtons.YesNo, MessageBoxIcon.Question);
                return r == DialogResult.Yes ? list[0] : null;
            }

            using (Form f = new Form())
            {
                f.Text = "LocalEgress - choose the " + purpose;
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
                ok.Text = "Use it";
                ok.DialogResult = DialogResult.OK;
                ok.Width = 90;
                Button cancel = new Button();
                cancel.Text = "Cancel";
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
        private readonly ListView _ports = new ListView();
        private readonly Button _portsRefresh = new Button();
        private readonly Label _portsNote = new Label();
        private string _loadedKey = "";

        /// <summary>User asked for a fresh listener snapshot. The host owns the probe; the page stays dumb.</summary>
        public event EventHandler RefreshPortsClicked;

        public UpstreamPage()
        {
            FormBuilder fb = new FormBuilder();

            Choice.Fill(_type, Names.UpstreamTypes());
            _type.Width = 200;
            fb.AddRow("Type", _type, "The protocol the local proxy listens on; if unsure, press Test primary upstream.");

            _host.Width = 260;
            fb.AddRow("Host", _host, null);

            _port.Minimum = 1;
            _port.Maximum = 65535;
            _port.Width = 120;
            fb.AddRow("Port", _port, null);

            _fallbacks.Multiline = true;
            _fallbacks.ScrollBars = ScrollBars.Vertical;
            _fallbacks.AcceptsReturn = true;
            _fallbacks.Width = 360;
            _fallbacks.Height = 90;
            fb.AddRow("Fallback upstreams", _fallbacks, "One host:port per line, same type as the primary; they are tried in order when the primary is down.");

            FlowLayoutPanel buttons = new FlowLayoutPanel();
            buttons.AutoSize = true;
            buttons.WrapContents = false;
            _detect.Text = "Detect local proxy";
            _detect.Width = 120;
            _detect.Height = 30;
            _test.Text = "Test primary upstream";
            _test.Width = 110;
            _test.Height = 30;
            _save.Text = "Save and apply";
            _save.Width = 110;
            _save.Height = 30;
            buttons.Controls.Add(_detect);
            buttons.Controls.Add(_test);
            buttons.Controls.Add(_save);
            fb.AddFull(buttons);

            _auto.Text = "When the upstream drops, detect a local HTTP/SOCKS5 proxy and switch to it";
            _auto.AutoSize = true;
            fb.AddFull(_auto);

            // Read-only listener inventory: "what is listening on this machine, and whose is it?".
            // Nothing here is ever fed back into routing or the recovery whitelist.
            _ports.View = View.Details;
            _ports.FullRowSelect = true;
            _ports.GridLines = true;
            _ports.HeaderStyle = ColumnHeaderStyle.Nonclickable;
            _ports.MultiSelect = false;
            _ports.HideSelection = false;
            _ports.Width = 640;
            _ports.Height = 150;
            _ports.Columns.Add("Listen address", 130);
            _ports.Columns.Add("Port", 60);
            _ports.Columns.Add("Process (PID)", 190);
            _ports.Columns.Add("Guess", 260);
            fb.AddRow("Local listeners", _ports,
                "Read-only: the current TCP listen address, port and owning process. The guess only annotates a purpose; an unknown port never joins the failover allowlist, and nothing is taken over or closed automatically.");

            FlowLayoutPanel portBar = new FlowLayoutPanel();
            portBar.AutoSize = true;
            portBar.WrapContents = false;
            _portsRefresh.Text = "Refresh ports";
            _portsRefresh.Width = 100;
            _portsRefresh.Height = 28;
            _portsNote.AutoSize = true;
            _portsNote.ForeColor = Theme.Muted;
            _portsNote.Margin = new Padding(8, 6, 0, 0);
            _portsNote.Text = "not read yet";
            portBar.Controls.Add(_portsRefresh);
            portBar.Controls.Add(_portsNote);
            fb.AddFull(portBar);
            _portsRefresh.Click += delegate(object s, EventArgs e)
            {
                EventHandler h = RefreshPortsClicked;
                if (h != null) h(this, EventArgs.Empty);
            };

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
            else ShowResult("the upstream type \"" + m.Type + "\" in the config is not recognised; pick a type before saving.", false);
        }

        /// <summary>Call after the host has applied the settings successfully.</summary>
        public void MarkSaved()
        {
            _loadedKey = Key();
            UpdateDirty();
        }

        /// <summary>Paints the read-only listener snapshot. An error string is shown as a note, never a dialog.</summary>
        public void LoadListeners(IList<ListenerRow> rows, string note)
        {
            _ports.BeginUpdate();
            try
            {
                _ports.Items.Clear();
                if (rows != null)
                {
                    foreach (ListenerRow r in rows)
                    {
                        string owner = r.Pid > 0
                            ? (string.IsNullOrEmpty(r.Process) ? "?" : r.Process) + " (" + r.Pid + ")"
                            : "unknown";
                        ListViewItem it = new ListViewItem(r.Address);
                        it.SubItems.Add(r.Port.ToString());
                        it.SubItems.Add(owner);
                        it.SubItems.Add(r.Role);
                        _ports.Items.Add(it);
                    }
                }
            }
            finally { _ports.EndUpdate(); }

            int n = rows == null ? 0 : rows.Count;
            _portsNote.Text = string.IsNullOrEmpty(note)
                ? (n + " TCP listeners - " + DateTime.Now.ToString("HH:mm:ss"))
                : (n + " TCP listeners - " + note);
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
            if (m.Host.Length == 0) return "The host must not be empty.";
            foreach (string f in m.Fallbacks)
            {
                int idx = f.LastIndexOf(':');
                int port;
                if (idx <= 0 || !int.TryParse(f.Substring(idx + 1), out port) || port < 1 || port > 65535)
                    return "A fallback upstream must look like host:port: " + f;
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
            _dirty.Text = Key() != _loadedKey ? "unapplied changes" : "";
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
            ShowResult("Scanning the loopback listeners and testing HTTP/SOCKS5...", true);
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
                        ShowResult("No upstream selected. Check that the VPN/client is running and exposing a local port.", false);
                        return;
                    }
                    Choice.Select(_type, best.Type);
                    _host.Text = best.Host;
                    _port.Value = best.Port;
                    UpdateDirty();
                    ShowResult("Selected " + best.Display + "; press Save and apply.", true);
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
            ShowResult("Testing...", true);
            ProxyProbe.ProbeAsync(m.Type, m.Host, m.Port, delegate(ProbeResult r)
            {
                Post(delegate
                {
                    _test.Enabled = true;
                    if (r.Ok)
                        ShowResult("Reachable: the upstream reached the internet in " + r.Ms.ToString(CultureInfo.InvariantCulture) + " ms.", true);
                    else
                        ShowResult("Unreachable: " + QualityStats.StageText(r.Stage) + ". " + (r.Error ?? ""), false);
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
            _presetHint = fb.AddRow("Rules preset", _preset, " ");

            Choice.Fill(_mode, Names.ProxyModes());
            _mode.Width = 260;
            _modeHint = fb.AddRow("System proxy", _mode, " ");

            _allow6.Text = "Let mihomo handle IPv6";
            _allow6.AutoSize = true;
            fb.AddRow("IPv6", _allow6, "When off, IPv6 traffic can bypass the proxy; the Checks page confirms it.");

            _disable6.Text = "Disable IPv6 on the TUN adapter (recommended)";
            _disable6.AutoSize = true;
            fb.AddRow("", _disable6, null);

            _save.Text = "Save and apply";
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
            _dirty.Text = Key() != _loadedKey ? "unapplied changes" : "";
        }
    }
}
