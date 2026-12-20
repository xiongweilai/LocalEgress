using System;
using System.Collections.Generic;
using System.Drawing;
using System.Net;
using System.Net.Sockets;
using System.Threading;
using System.Windows.Forms;
using LocalEgress;

namespace LocalEgress.Ui
{
    public sealed class RoutingModel
    {
        public List<TrafficRule> Rules = new List<TrafficRule>();
        public List<ProxyProfile> Profiles = new List<ProxyProfile>();
        public List<string> BypassProcesses = new List<string>();
    }

    public sealed class RoutingPage : UserControl
    {
        public event EventHandler SaveClicked;

        private readonly TabControl _subTabs = new TabControl();
        private readonly DataGridView _rulesGrid = new DataGridView();
        private readonly DataGridView _profilesGrid = new DataGridView();
        private readonly TextBox _bypassProcesses = new TextBox();
        private readonly Label _rulesDirty = new Label();
        private readonly Label _profilesDirty = new Label();
        private readonly Label _bypassDirty = new Label();
        private readonly Button _saveRules = new Button();
        private readonly Button _saveProfiles = new Button();
        private readonly Button _saveBypass = new Button();
        private readonly List<TrafficRule> _rules = new List<TrafficRule>();
        private readonly List<ProxyProfile> _profiles = new List<ProxyProfile>();
        private string _loadedKey = "";

        public RoutingPage()
        {
            _subTabs.Dock = DockStyle.Fill;
            TabPage rulesTab = new TabPage("Split rules");
            TabPage profilesTab = new TabPage("Proxy exits");
            TabPage bypassTab = new TabPage("Loopback guard");
            _subTabs.TabPages.Add(rulesTab);
            _subTabs.TabPages.Add(profilesTab);
            _subTabs.TabPages.Add(bypassTab);
            Controls.Add(_subTabs);
            BuildRulesTab(rulesTab);
            BuildProfilesTab(profilesTab);
            BuildBypassTab(bypassTab);
        }

        private void BuildRulesTab(TabPage page)
        {
            Panel root = new Panel();
            root.Dock = DockStyle.Fill;
            root.Padding = new Padding(12);

            Label help = new Label();
            help.Dock = DockStyle.Top;
            help.Height = 44;
            help.Text = "Rules match top to bottom and every filled condition must hold; when nothing matches, the default mode applies. Full direct suspends this page's rules.";
            help.TextAlign = ContentAlignment.MiddleLeft;

            _rulesGrid.Dock = DockStyle.Fill;
            _rulesGrid.AllowUserToAddRows = false;
            _rulesGrid.AllowUserToDeleteRows = false;
            _rulesGrid.AllowUserToResizeRows = false;
            _rulesGrid.ReadOnly = true;
            _rulesGrid.MultiSelect = false;
            _rulesGrid.SelectionMode = DataGridViewSelectionMode.FullRowSelect;
            _rulesGrid.RowHeadersVisible = false;
            _rulesGrid.AutoSizeColumnsMode = DataGridViewAutoSizeColumnsMode.Fill;
            AddTextColumn(_rulesGrid, "name", "Rule", 1.0f);
            AddTextColumn(_rulesGrid, "process", "App process", 1.0f);
            AddTextColumn(_rulesGrid, "source", "Source CIDR", 0.9f);
            AddTextColumn(_rulesGrid, "target", "Target", 1.2f);
            AddTextColumn(_rulesGrid, "ports", "Target ports", 0.7f);
            AddTextColumn(_rulesGrid, "action", "Action", 0.8f);
            AddTextColumn(_rulesGrid, "enabled", "State", 0.5f);

            FlowLayoutPanel bar = new FlowLayoutPanel();
            bar.Dock = DockStyle.Bottom;
            bar.Height = 72;
            bar.Padding = new Padding(0, 8, 0, 0);
            bar.WrapContents = true;

            Button add = MakeButton("New rule", 92);
            Button edit = MakeButton("Edit", 72);
            Button remove = MakeButton("Delete", 72);
            Button up = MakeButton("Move up", 72);
            Button down = MakeButton("Move down", 72);
            _saveRules.Text = "Save and apply";
            _saveRules.Width = 110;
            _saveRules.Height = 30;
            _rulesDirty.AutoSize = true;
            _rulesDirty.ForeColor = Theme.Warn;
            _rulesDirty.Margin = new Padding(8, 8, 0, 0);

            add.Click += delegate { EditRule(null); };
            edit.Click += delegate { EditRule(SelectedRule()); };
            remove.Click += delegate { RemoveRule(); };
            up.Click += delegate { MoveRule(-1); };
            down.Click += delegate { MoveRule(1); };
            _saveRules.Click += delegate { RequestSave(); };

            bar.Controls.Add(add);
            bar.Controls.Add(edit);
            bar.Controls.Add(remove);
            bar.Controls.Add(up);
            bar.Controls.Add(down);
            bar.Controls.Add(_saveRules);
            bar.Controls.Add(_rulesDirty);

            root.Controls.Add(_rulesGrid);
            root.Controls.Add(bar);
            root.Controls.Add(help);
            page.Controls.Add(root);
            RefreshRulesGrid();
        }

        private void BuildProfilesTab(TabPage page)
        {
            Panel root = new Panel();
            root.Dock = DockStyle.Fill;
            root.Padding = new Padding(12);

            Label help = new Label();
            help.Dock = DockStyle.Top;
            help.Height = 44;
            help.Text = "Registers a local, unauthenticated HTTP/SOCKS5 exit. An exit is a rule target; fallback upstreams still only serve failover. Auto-discovery only probes loopback listeners.";
            help.TextAlign = ContentAlignment.MiddleLeft;

            _profilesGrid.Dock = DockStyle.Fill;
            _profilesGrid.AllowUserToAddRows = false;
            _profilesGrid.AllowUserToDeleteRows = false;
            _profilesGrid.AllowUserToResizeRows = false;
            _profilesGrid.ReadOnly = true;
            _profilesGrid.MultiSelect = false;
            _profilesGrid.SelectionMode = DataGridViewSelectionMode.FullRowSelect;
            _profilesGrid.RowHeadersVisible = false;
            _profilesGrid.AutoSizeColumnsMode = DataGridViewAutoSizeColumnsMode.Fill;
            AddTextColumn(_profilesGrid, "name", "Name", 1.0f);
            AddTextColumn(_profilesGrid, "type", "Protocol", 0.8f);
            AddTextColumn(_profilesGrid, "address", "Local address", 1.2f);

            FlowLayoutPanel bar = new FlowLayoutPanel();
            bar.Dock = DockStyle.Bottom;
            bar.Height = 72;
            bar.Padding = new Padding(0, 8, 0, 0);
            bar.WrapContents = true;
            Button add = MakeButton("New exit", 92);
            Button edit = MakeButton("Edit", 72);
            Button remove = MakeButton("Delete", 72);
            _saveProfiles.Text = "Save and apply";
            _saveProfiles.Width = 110;
            _saveProfiles.Height = 30;
            _profilesDirty.AutoSize = true;
            _profilesDirty.ForeColor = Theme.Warn;
            _profilesDirty.Margin = new Padding(8, 8, 0, 0);

            add.Click += delegate { EditProfile(null); };
            edit.Click += delegate { EditProfile(SelectedProfile()); };
            remove.Click += delegate { RemoveProfile(); };
            _saveProfiles.Click += delegate { RequestSave(); };
            bar.Controls.Add(add);
            bar.Controls.Add(edit);
            bar.Controls.Add(remove);
            bar.Controls.Add(_saveProfiles);
            bar.Controls.Add(_profilesDirty);

            root.Controls.Add(_profilesGrid);
            root.Controls.Add(bar);
            root.Controls.Add(help);
            page.Controls.Add(root);
            RefreshProfilesGrid();
        }

        private void BuildBypassTab(TabPage page)
        {
            Panel root = new Panel();
            root.Dock = DockStyle.Fill;
            root.Padding = new Padding(12);

            Label help = new Label();
            help.Dock = DockStyle.Top;
            help.Height = 66;
            help.Text = "One proxy program's exe name per line. These programs stay outside the TUN, so LocalEgress never sends the proxy client's own upstream connection back into itself. Do not list ordinary applications that should be proxied.";
            help.TextAlign = ContentAlignment.MiddleLeft;

            _bypassProcesses.Multiline = true;
            _bypassProcesses.AcceptsReturn = true;
            _bypassProcesses.AcceptsTab = false;
            _bypassProcesses.ScrollBars = ScrollBars.Vertical;
            _bypassProcesses.Dock = DockStyle.Fill;
            _bypassProcesses.Font = new Font(FontFamily.GenericMonospace, 10f);
            _bypassProcesses.TextChanged += delegate { UpdateDirty(); };

            FlowLayoutPanel bar = new FlowLayoutPanel();
            bar.Dock = DockStyle.Bottom;
            bar.Height = 48;
            bar.Padding = new Padding(0, 8, 0, 0);
            _saveBypass.Text = "Save and apply";
            _saveBypass.Width = 110;
            _saveBypass.Height = 30;
            _bypassDirty.AutoSize = true;
            _bypassDirty.ForeColor = Theme.Warn;
            _bypassDirty.Margin = new Padding(8, 8, 0, 0);
            _saveBypass.Click += delegate { RequestSave(); };
            bar.Controls.Add(_saveBypass);
            bar.Controls.Add(_bypassDirty);

            root.Controls.Add(_bypassProcesses);
            root.Controls.Add(bar);
            root.Controls.Add(help);
            page.Controls.Add(root);
        }

        private static void AddTextColumn(DataGridView grid, string name, string header, float weight)
        {
            DataGridViewTextBoxColumn column = new DataGridViewTextBoxColumn();
            column.Name = name;
            column.HeaderText = header;
            column.FillWeight = weight * 100f;
            grid.Columns.Add(column);
        }

        private static Button MakeButton(string text, int width)
        {
            Button b = new Button();
            b.Text = text;
            b.Width = width;
            b.Height = 30;
            return b;
        }

        public new void Load(RoutingModel model)
        {
            _rules.Clear();
            _profiles.Clear();
            _bypassProcesses.Clear();
            if (model != null)
            {
                if (model.Rules != null)
                    foreach (TrafficRule r in model.Rules) _rules.Add(Clone(r));
                if (model.Profiles != null)
                    foreach (ProxyProfile p in model.Profiles) _profiles.Add(Clone(p));
                if (model.BypassProcesses != null)
                    foreach (string p in model.BypassProcesses)
                        if (!string.IsNullOrWhiteSpace(p)) _bypassProcesses.AppendText(p.Trim() + Environment.NewLine);
            }
            RefreshRulesGrid();
            RefreshProfilesGrid();
            _loadedKey = Key();
            UpdateDirty();
        }

        public RoutingModel Collect()
        {
            RoutingModel model = new RoutingModel();
            foreach (TrafficRule r in _rules) model.Rules.Add(Clone(r));
            foreach (ProxyProfile p in _profiles) model.Profiles.Add(Clone(p));
            HashSet<string> seen = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            string[] bypass = _bypassProcesses.Text.Split(new char[] { '\r', '\n' }, StringSplitOptions.RemoveEmptyEntries);
            foreach (string raw in bypass)
            {
                string p = raw.Trim();
                if (p.Length > 0 && seen.Add(p)) model.BypassProcesses.Add(p);
            }
            return model;
        }

        public void MarkSaved()
        {
            _loadedKey = Key();
            UpdateDirty();
        }

        public new string Validate()
        {
            HashSet<string> profileIds = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            foreach (ProxyProfile p in _profiles)
            {
                if (string.IsNullOrWhiteSpace(p.name)) return "A proxy exit needs a name.";
                if (!IsSafeProxyHost(p.host) || p.port < 1 || p.port > 65535) return "invalid address or port on the proxy exit: " + p.name;
                if (string.IsNullOrWhiteSpace(p.id)) return "the proxy exit carries no id: " + p.name;
                if (!profileIds.Add(p.id)) return "duplicate proxy exit id: " + p.name;
            }
            foreach (string p in _bypassProcesses.Text.Split(new char[] { '\r', '\n' }, StringSplitOptions.RemoveEmptyEntries))
                if (!IsSafeProcessName(p.Trim())) return "invalid loopback guard process name: " + p.Trim();
            foreach (TrafficRule r in _rules)
            {
                if (string.IsNullOrWhiteSpace(r.name)) return "a split rule needs a name.";
                if (!IsSafeProcessName(r.process)) return "invalid process name on rule " + r.name;
                if (r.action != "proxy" && r.action != "direct" && r.action != "block" && r.action != "profile")
                    return "invalid action on rule " + r.name;
                if (r.action == "profile" && !profileIds.Contains(r.profile_id ?? ""))
                    return "the rule points at a proxy exit that does not exist: " + r.name;
                if (!r.enabled) continue;
                if (string.IsNullOrWhiteSpace(r.process) && string.IsNullOrWhiteSpace(r.source_cidr)
                    && string.IsNullOrWhiteSpace(r.target_type) && string.IsNullOrWhiteSpace(r.ports))
                    return "the rule needs at least one match condition: " + r.name;
            }
            return null;
        }

        private void EditRule(TrafficRule existing)
        {
            TrafficRule initial = existing == null ? new TrafficRule() : Clone(existing);
            if (string.IsNullOrWhiteSpace(initial.id)) initial.id = Guid.NewGuid().ToString("N").Substring(0, 8);
            if (string.IsNullOrWhiteSpace(initial.name)) initial.name = "New rule";
            if (string.IsNullOrWhiteSpace(initial.action)) initial.action = "proxy";
            using (TrafficRuleDialog dialog = new TrafficRuleDialog(initial, _profiles))
            {
                if (dialog.ShowDialog(FindForm()) != DialogResult.OK) return;
                TrafficRule rule = dialog.Collect();
                if (existing == null) _rules.Add(rule);
                else
                {
                    int index = _rules.IndexOf(existing);
                    if (index >= 0) _rules[index] = rule;
                }
                RefreshRulesGrid();
                SelectRule(rule);
                UpdateDirty();
            }
        }

        private void RemoveRule()
        {
            TrafficRule rule = SelectedRule();
            if (rule == null) return;
            _rules.Remove(rule);
            RefreshRulesGrid();
            UpdateDirty();
        }

        private void MoveRule(int delta)
        {
            TrafficRule rule = SelectedRule();
            if (rule == null) return;
            int i = _rules.IndexOf(rule);
            int j = i + delta;
            if (j < 0 || j >= _rules.Count) return;
            _rules[i] = _rules[j];
            _rules[j] = rule;
            RefreshRulesGrid();
            SelectRule(rule);
            UpdateDirty();
        }

        private void EditProfile(ProxyProfile existing)
        {
            ProxyProfile initial = existing == null ? new ProxyProfile() : Clone(existing);
            if (string.IsNullOrWhiteSpace(initial.id)) initial.id = Guid.NewGuid().ToString("N").Substring(0, 8);
            if (string.IsNullOrWhiteSpace(initial.type)) initial.type = "socks5";
            if (initial.port < 1) initial.port = 1080;
            using (ProxyProfileDialog dialog = new ProxyProfileDialog(initial))
            {
                if (dialog.ShowDialog(FindForm()) != DialogResult.OK) return;
                ProxyProfile profile = dialog.Collect();
                if (existing == null) _profiles.Add(profile);
                else
                {
                    int index = _profiles.IndexOf(existing);
                    if (index >= 0) _profiles[index] = profile;
                }
                RefreshProfilesGrid();
                SelectProfile(profile);
                RefreshRulesGrid();
                UpdateDirty();
            }
        }

        private void RemoveProfile()
        {
            ProxyProfile profile = SelectedProfile();
            if (profile == null) return;
            foreach (TrafficRule r in _rules)
                if (r.action == "profile" && string.Equals(r.profile_id, profile.id, StringComparison.OrdinalIgnoreCase))
                {
                    MessageBox.Show(FindForm(), "Split rules still use this exit. Edit those rules first, then delete the exit.", "Cannot delete", MessageBoxButtons.OK, MessageBoxIcon.Information);
                    return;
                }
            _profiles.Remove(profile);
            RefreshProfilesGrid();
            UpdateDirty();
        }

        private TrafficRule SelectedRule()
        {
            return _rulesGrid.SelectedRows.Count == 0 ? null : _rulesGrid.SelectedRows[0].Tag as TrafficRule;
        }

        private ProxyProfile SelectedProfile()
        {
            return _profilesGrid.SelectedRows.Count == 0 ? null : _profilesGrid.SelectedRows[0].Tag as ProxyProfile;
        }

        private void SelectRule(TrafficRule rule)
        {
            foreach (DataGridViewRow row in _rulesGrid.Rows)
                if (object.ReferenceEquals(row.Tag, rule)) { row.Selected = true; break; }
        }

        private void SelectProfile(ProxyProfile profile)
        {
            foreach (DataGridViewRow row in _profilesGrid.Rows)
                if (object.ReferenceEquals(row.Tag, profile)) { row.Selected = true; break; }
        }

        private void RefreshRulesGrid()
        {
            if (_rulesGrid.Columns.Count == 0) return;
            _rulesGrid.Rows.Clear();
            foreach (TrafficRule r in _rules)
            {
                string target = "";
                if (!string.IsNullOrWhiteSpace(r.target_type))
                    target = TargetTypeName(r.target_type) + " " + r.target;
                int i = _rulesGrid.Rows.Add(r.name, r.process, r.source_cidr, target, r.ports, ActionName(r), r.enabled ? "on" : "off");
                _rulesGrid.Rows[i].Tag = r;
                if (!r.enabled) _rulesGrid.Rows[i].DefaultCellStyle.ForeColor = Theme.Muted;
            }
        }

        private void RefreshProfilesGrid()
        {
            if (_profilesGrid.Columns.Count == 0) return;
            _profilesGrid.Rows.Clear();
            foreach (ProxyProfile p in _profiles)
            {
                int i = _profilesGrid.Rows.Add(p.name, p.type == "http" ? "HTTP" : "SOCKS5", p.host + ":" + p.port);
                _profilesGrid.Rows[i].Tag = p;
            }
        }

        private string ActionName(TrafficRule rule)
        {
            if (rule.action == "direct") return "Direct";
            if (rule.action == "block") return "Block";
            if (rule.action == "profile")
            {
                foreach (ProxyProfile p in _profiles) if (p.id == rule.profile_id) return "Proxy: " + p.name;
                return "Proxy: exit missing";
            }
            return "Proxy: current upstream";
        }

        private static string TargetTypeName(string type)
        {
            if (type == "domain") return "Domain";
            if (type == "domain-suffix") return "Domain suffix";
            if (type == "ip-cidr") return "IP CIDR";
            return "";
        }

        private void RequestSave()
        {
            string error = Validate();
            if (error != null)
            {
                MessageBox.Show(FindForm(), error, "Split routing", MessageBoxButtons.OK, MessageBoxIcon.Warning);
                return;
            }
            EventHandler h = SaveClicked;
            if (h != null) h(this, EventArgs.Empty);
        }

        private string Key()
        {
            System.Text.StringBuilder b = new System.Text.StringBuilder();
            foreach (ProxyProfile p in _profiles)
                b.Append(p.id).Append('|').Append(p.name).Append('|').Append(p.type).Append('|').Append(p.host).Append('|').Append(p.port).Append(';');
            b.Append('#');
            b.Append(string.Join(";", Collect().BypassProcesses.ToArray()));
            b.Append('#');
            foreach (TrafficRule r in _rules)
                b.Append(r.id).Append('|').Append(r.name).Append('|').Append(r.enabled).Append('|').Append(r.process).Append('|')
                 .Append(r.source_cidr).Append('|').Append(r.target_type).Append('|').Append(r.target).Append('|').Append(r.ports)
                 .Append('|').Append(r.action).Append('|').Append(r.profile_id).Append(';');
            return b.ToString();
        }

        private void UpdateDirty()
        {
            string dirty = Key() == _loadedKey ? "" : "unapplied changes";
            _rulesDirty.Text = dirty;
            _profilesDirty.Text = dirty;
            _bypassDirty.Text = dirty;
        }

        private static bool IsSafeProcessName(string process)
        {
            if (string.IsNullOrWhiteSpace(process)) return true;
            for (int i = 0; i < process.Length; i++)
            {
                char c = process[i];
                if (c == ',' || c == '(' || c == ')' || c == '"' || c == '\'' || c == '\r' || c == '\n' || c == '\t' || c == '/' || c == '\\') return false;
            }
            return true;
        }

        private static bool IsSafeProxyHost(string value)
        {
            if (string.IsNullOrWhiteSpace(value)) return false;
            string host = value.Trim();
            IPAddress address;
            if (IPAddress.TryParse(host, out address)) return true;
            if (host.Length > 253 || host.IndexOfAny(new char[] { '"', '\'', ',', '/', '\\', ':', ' ', '\t', '\r', '\n' }) >= 0) return false;
            string[] labels = host.Split('.');
            foreach (string label in labels)
            {
                if (label.Length < 1 || label.Length > 63 || label[0] == '-' || label[label.Length - 1] == '-') return false;
                for (int i = 0; i < label.Length; i++)
                {
                    char c = label[i];
                    if (!(char.IsLetterOrDigit(c) || c == '-')) return false;
                }
            }
            return true;
        }

        private static TrafficRule Clone(TrafficRule r)
        {
            if (r == null) return new TrafficRule();
            return new TrafficRule
            {
                id = r.id, name = r.name, enabled = r.enabled, process = r.process, source_cidr = r.source_cidr,
                target_type = r.target_type, target = r.target, ports = r.ports, action = r.action, profile_id = r.profile_id
            };
        }

        private static ProxyProfile Clone(ProxyProfile p)
        {
            if (p == null) return new ProxyProfile();
            return new ProxyProfile { id = p.id, name = p.name, type = p.type, host = p.host, port = p.port, udp = p.udp };
        }
    }

    internal sealed class TrafficRuleDialog : Form
    {
        private readonly TextBox _name = new TextBox();
        private readonly TextBox _process = new TextBox();
        private readonly TextBox _source = new TextBox();
        private readonly ComboBox _targetType = new ComboBox();
        private readonly TextBox _target = new TextBox();
        private readonly TextBox _ports = new TextBox();
        private readonly ComboBox _action = new ComboBox();
        private readonly CheckBox _enabled = new CheckBox();
        private readonly Label _error = new Label();
        private readonly TrafficRule _initial;
        private readonly List<ProxyProfile> _profiles;

        public TrafficRuleDialog(TrafficRule initial, List<ProxyProfile> profiles)
        {
            _initial = initial;
            _profiles = profiles;
            Text = "Split rules";
            Width = 570;
            Height = 510;
            StartPosition = FormStartPosition.CenterParent;
            FormBorderStyle = FormBorderStyle.FixedDialog;
            MinimizeBox = false;
            MaximizeBox = false;
            AutoScaleMode = AutoScaleMode.Dpi;

            FormBuilder fb = new FormBuilder();
            _name.Width = 300;
            _process.Width = 300;
            _source.Width = 300;
            _targetType.Width = 170;
            _target.Width = 300;
            _ports.Width = 300;
            _action.Width = 220;
            _enabled.Text = "Enable this rule";
            _enabled.AutoSize = true;

            fb.AddRow("Rule name", _name, null);
            fb.AddRow("App process", _process, "An exe name such as emulator.exe; leave empty for any app.");
            fb.AddRow("Source CIDR", _source, "Optional, for example 192.168.137.0/24; empty means any source.");
            Choice.Fill(_targetType,
                new Choice("", "Any target"),
                new Choice("domain", "Exact domain"),
                new Choice("domain-suffix", "Domain and subdomains"),
                new Choice("ip-cidr", "Target IP CIDR"));
            fb.AddRow("Target type", _targetType, null);
            fb.AddRow("Target", _target, "Fill this once a target type is set; empty means any target.");
            fb.AddRow("Target ports", _ports, "For example 443;8000-8100; empty means any port.");

            List<Choice> actions = new List<Choice>();
            actions.Add(new Choice("proxy", "Use the current upstream"));
            actions.Add(new Choice("direct", "Direct"));
            actions.Add(new Choice("block", "Block"));
            foreach (ProxyProfile p in profiles) actions.Add(new Choice("profile:" + p.id, "Use exit: " + p.name));
            Choice.Fill(_action, actions.ToArray());
            fb.AddRow("Action", _action, null);
            fb.AddFull(_enabled);
            _error.AutoSize = true;
            _error.ForeColor = Theme.Bad;
            fb.AddFull(_error);

            FlowLayoutPanel buttons = new FlowLayoutPanel();
            buttons.FlowDirection = FlowDirection.RightToLeft;
            buttons.Dock = DockStyle.Bottom;
            buttons.Height = 42;
            Button ok = MakeDialogButton("OK", DialogResult.None);
            Button cancel = MakeDialogButton("Cancel", DialogResult.Cancel);
            ok.Click += delegate
            {
                string error = ValidateInput();
                if (error != null) { _error.Text = error; return; }
                DialogResult = DialogResult.OK;
                Close();
            };
            buttons.Controls.Add(ok);
            buttons.Controls.Add(cancel);

            Controls.Add(fb.Table);
            Controls.Add(buttons);
            AcceptButton = ok;
            CancelButton = cancel;
            LoadInitial();
            _targetType.SelectedIndexChanged += delegate { _target.Enabled = Choice.GetValue(_targetType) != ""; };
        }

        private void LoadInitial()
        {
            _name.Text = _initial.name ?? "";
            _process.Text = _initial.process ?? "";
            _source.Text = _initial.source_cidr ?? "";
            _target.Text = _initial.target ?? "";
            _ports.Text = _initial.ports ?? "";
            _enabled.Checked = _initial.enabled;
            Choice.Select(_targetType, string.IsNullOrEmpty(_initial.target_type) ? "" : _initial.target_type);
            string actionValue = _initial.action == "profile" ? "profile:" + _initial.profile_id : (_initial.action ?? "proxy");
            Choice.Select(_action, actionValue);
            _target.Enabled = Choice.GetValue(_targetType) != "";
        }

        private string ValidateInput()
        {
            if (string.IsNullOrWhiteSpace(_name.Text)) return "Enter a rule name.";
            string process = _process.Text.Trim();
            if (process.IndexOfAny(new char[] { ',', '(', ')', '\r', '\n' }) >= 0) return "The process name must not contain commas or brackets.";
            string source = _source.Text.Trim();
            if (source.Length > 0 && !IsCidr(source)) return "The source CIDR is malformed.";
            string targetType = Choice.GetValue(_targetType) ?? "";
            string target = _target.Text.Trim();
            if (targetType.Length > 0 && target.Length == 0) return "Enter a target.";
            if (targetType == "ip-cidr" && !IsCidr(target)) return "The target IP CIDR is malformed.";
            if ((targetType == "domain" || targetType == "domain-suffix")
                && (target.IndexOfAny(new char[] { ',', '(', ')', ' ', '\r', '\n', '*', '?' }) >= 0)) return "A domain must not contain spaces, wildcards or rule separators.";
            if (_ports.Text.Trim().Length > 0 && !IsPortList(_ports.Text)) return "Ports must look like 443;8000-8100.";
            if (_enabled.Checked && process.Length == 0 && source.Length == 0 && targetType.Length == 0 && _ports.Text.Trim().Length == 0)
                return "An enabled rule needs at least one match condition.";
            if (string.IsNullOrEmpty(Choice.GetValue(_action))) return "Choose an action.";
            return null;
        }

        public TrafficRule Collect()
        {
            string action = Choice.GetValue(_action) ?? "proxy";
            TrafficRule rule = new TrafficRule();
            rule.id = _initial.id;
            rule.name = _name.Text.Trim();
            rule.enabled = _enabled.Checked;
            rule.process = _process.Text.Trim();
            rule.source_cidr = _source.Text.Trim();
            rule.target_type = Choice.GetValue(_targetType) ?? "";
            rule.target = _target.Text.Trim();
            rule.ports = _ports.Text.Trim();
            if (action.StartsWith("profile:"))
            {
                rule.action = "profile";
                rule.profile_id = action.Substring("profile:".Length);
            }
            else rule.action = action;
            return rule;
        }

        private static bool IsCidr(string value)
        {
            string[] p = value.Split('/');
            IPAddress a;
            int bits;
            if (p.Length != 2 || !IPAddress.TryParse(p[0], out a) || !int.TryParse(p[1], out bits)) return false;
            int max = a.AddressFamily == AddressFamily.InterNetwork ? 32 : 128;
            return bits >= 0 && bits <= max;
        }

        private static bool IsPortList(string value)
        {
            string[] items = value.Split(new char[] { ',', ';' }, StringSplitOptions.RemoveEmptyEntries);
            if (items.Length == 0) return false;
            foreach (string item in items)
            {
                string[] r = item.Trim().Split('-');
                int first, last;
                if (r.Length < 1 || r.Length > 2 || !int.TryParse(r[0].Trim(), out first)) return false;
                last = first;
                if (r.Length == 2 && !int.TryParse(r[1].Trim(), out last)) return false;
                if (first < 1 || last > 65535 || first > last) return false;
            }
            return true;
        }

        private static Button MakeDialogButton(string text, DialogResult result)
        {
            Button b = new Button();
            b.Text = text;
            b.Width = 90;
            b.Height = 28;
            b.DialogResult = result;
            return b;
        }
    }

    internal sealed class ProxyProfileDialog : Form
    {
        private readonly TextBox _name = new TextBox();
        private readonly ComboBox _type = new ComboBox();
        private readonly TextBox _host = new TextBox();
        private readonly NumericUpDown _port = new NumericUpDown();
        private readonly Button _detect = new Button();
        private readonly Button _test = new Button();
        private readonly Label _detectStatus = new Label();
        private readonly ProxyProfile _initial;
        private readonly Label _error = new Label();

        public ProxyProfileDialog(ProxyProfile initial)
        {
            _initial = initial;
            Text = "Proxy exits";
            Width = 500;
            Height = 400;
            StartPosition = FormStartPosition.CenterParent;
            FormBorderStyle = FormBorderStyle.FixedDialog;
            MinimizeBox = false;
            MaximizeBox = false;
            AutoScaleMode = AutoScaleMode.Dpi;

            FormBuilder fb = new FormBuilder();
            _name.Width = 280;
            _host.Width = 280;
            _port.Minimum = 1;
            _port.Maximum = 65535;
            _port.Width = 120;
            _detect.Text = "Scan local proxies";
            _detect.Width = 125;
            _detect.Height = 30;
            _test.Text = "Test this address";
            _test.Width = 115;
            _test.Height = 30;
            _detectStatus.AutoSize = true;
            _detectStatus.ForeColor = Theme.Muted;
            fb.AddRow("Name", _name, "The label rules show when picking this exit.");
            Choice.Fill(_type, Names.UpstreamTypes());
            _type.Width = 180;
            fb.AddRow("Protocol", _type, null);
            fb.AddRow("Host", _host, "For a local proxy use 127.0.0.1.");
            fb.AddRow("Port", _port, null);
            FlowLayoutPanel testBar = new FlowLayoutPanel();
            testBar.AutoSize = true;
            testBar.WrapContents = false;
            testBar.Controls.Add(_detect);
            testBar.Controls.Add(_test);
            fb.AddRow("Detect", testBar, "The scan only probes loopback listeners; a typed address can be tested on its own.");
            fb.AddFull(_detectStatus);
            _error.AutoSize = true;
            _error.ForeColor = Theme.Bad;
            fb.AddFull(_error);

            FlowLayoutPanel buttons = new FlowLayoutPanel();
            buttons.FlowDirection = FlowDirection.RightToLeft;
            buttons.Dock = DockStyle.Bottom;
            buttons.Height = 42;
            Button ok = new Button(); ok.Text = "OK"; ok.Width = 90; ok.Height = 28;
            Button cancel = new Button(); cancel.Text = "Cancel"; cancel.Width = 90; cancel.Height = 28; cancel.DialogResult = DialogResult.Cancel;
            ok.Click += delegate
            {
                string error = ValidateInput();
                if (error != null) { _error.Text = error; return; }
                DialogResult = DialogResult.OK;
                Close();
            };
            _detect.Click += delegate
            {
                _detect.Enabled = false;
                _test.Enabled = false;
                _detectStatus.Text = "Detecting HTTP/SOCKS5 proxies among the loopback listeners...";
                ThreadPool.QueueUserWorkItem(delegate
                {
                    List<UpstreamCandidate> found = new List<UpstreamCandidate>();
                    try { found = UpstreamDiscovery.Scan(600); }
                    catch { }
                    try
                    {
                        BeginInvoke(new Action(delegate
                        {
                            _detect.Enabled = true;
                            _test.Enabled = true;
                            UpstreamCandidate candidate = CandidatePicker.Pick(this, found, "proxy exit");
                            if (candidate == null)
                            {
                                _detectStatus.Text = "No unauthenticated HTTP/SOCKS5 loopback proxy answered.";
                                return;
                            }
                            _type.SelectedIndex = -1;
                            for (int i = 0; i < _type.Items.Count; i++)
                            {
                                Choice choice = _type.Items[i] as Choice;
                                if (choice != null && string.Equals(choice.Value, candidate.Type, StringComparison.OrdinalIgnoreCase))
                                {
                                    _type.SelectedIndex = i;
                                    break;
                                }
                            }
                            _host.Text = candidate.Host;
                            _port.Value = candidate.Port;
                            if (string.IsNullOrWhiteSpace(_name.Text)) _name.Text = candidate.Type.ToUpperInvariant() + " " + candidate.Port;
                            _detectStatus.Text = "Selected " + candidate.Display;
                        }));
                    }
                    catch (InvalidOperationException) { }
                });
            };
            _test.Click += delegate { TestCurrentEndpoint(); };
            buttons.Controls.Add(ok);
            buttons.Controls.Add(cancel);
            Controls.Add(fb.Table);
            Controls.Add(buttons);
            AcceptButton = ok;
            CancelButton = cancel;

            _name.Text = initial.name ?? "";
            _host.Text = string.IsNullOrWhiteSpace(initial.host) ? "127.0.0.1" : initial.host;
            _port.Value = initial.port < 1 ? 1080 : Math.Min(65535, initial.port);
            Choice.Select(_type, string.IsNullOrWhiteSpace(initial.type) ? "socks5" : initial.type);
        }

        private void TestCurrentEndpoint()
        {
            string type = Choice.GetValue(_type) ?? "";
            string host = _host.Text.Trim();
            int port = (int)_port.Value;
            if ((type != "http" && type != "socks5") || !IsSafeHost(host))
            {
                _detectStatus.Text = "Enter a valid HTTP/SOCKS5 address first.";
                return;
            }
            _detect.Enabled = false;
            _test.Enabled = false;
            _detectStatus.Text = "Testing the proxy and its exit IP...";
            ThreadPool.QueueUserWorkItem(delegate
            {
                ProbeResult result = null;
                string exitIp = "?";
                try
                {
                    result = ProxyProbe.Probe(type, host, port, "cp.cloudflare.com", 80, "/generate_204", 1200);
                    if (result.Ok) exitIp = ProxyProbe.GetExitIp(type, host, port, 1500);
                }
                catch { }
                try
                {
                    BeginInvoke(new Action(delegate
                    {
                        _detect.Enabled = true;
                        _test.Enabled = true;
                        if (result != null && result.Ok)
                            _detectStatus.Text = "Reachable - exit " + exitIp + " - " + result.Ms + " ms";
                        else _detectStatus.Text = "Test failed: the address did not pass the HTTP/SOCKS5 exit check.";
                    }));
                }
                catch (InvalidOperationException) { }
            });
        }

        private string ValidateInput()
        {
            if (string.IsNullOrWhiteSpace(_name.Text)) return "Enter an exit name.";
            if (!IsSafeHost(_host.Text)) return "The proxy address is malformed; enter an IP address or a host name.";
            return null;
        }

        private static bool IsSafeHost(string value)
        {
            if (string.IsNullOrWhiteSpace(value)) return false;
            string host = value.Trim();
            IPAddress address;
            if (IPAddress.TryParse(host, out address)) return true;
            if (host.Length > 253 || host.IndexOfAny(new char[] { '"', '\'', ',', '/', '\\', ':', ' ', '\t', '\r', '\n' }) >= 0) return false;
            string[] labels = host.Split('.');
            foreach (string label in labels)
            {
                if (label.Length < 1 || label.Length > 63 || label[0] == '-' || label[label.Length - 1] == '-') return false;
                for (int i = 0; i < label.Length; i++)
                {
                    char c = label[i];
                    if (!(char.IsLetterOrDigit(c) || c == '-')) return false;
                }
            }
            return true;
        }

        public ProxyProfile Collect()
        {
            ProxyProfile p = new ProxyProfile();
            p.id = _initial.id;
            p.name = _name.Text.Trim();
            p.type = Choice.GetValue(_type) ?? "socks5";
            p.host = _host.Text.Trim();
            p.port = (int)_port.Value;
            p.udp = true;
            return p;
        }
    }
}
