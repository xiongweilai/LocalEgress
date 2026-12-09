// Theme.cs — shared UI helpers: one font everywhere, friendly names for raw config values,
// and a FormBuilder for tidy label/control rows (replaces hand-placed controls).
// C# 5 / .NET Framework 4.8 / WinForms.

using System;
using System.Collections.Generic;
using System.Drawing;
using System.Windows.Forms;

namespace LocalEgress.Ui
{
    public static class Theme
    {
        public static readonly Color Good = Color.FromArgb(16, 137, 62);
        public static readonly Color Warn = Color.FromArgb(202, 118, 0);
        public static readonly Color Bad = Color.FromArgb(196, 43, 28);
        public static readonly Color Muted = Color.FromArgb(110, 110, 110);
        public static readonly Color Border = Color.FromArgb(225, 225, 225);

        /// <summary>Applies the system UI font to root and everything below it.
        /// Skips controls whose Tag is "keep" (own fonts, e.g. OverviewPanel) or "mono" (log view).
        /// Do NOT call it on OverviewPanel — it sets its own sizes.</summary>
        public static void ApplyFont(Control root)
        {
            ApplyRec(root, SystemFonts.MessageBoxFont);
        }

        private static void ApplyRec(Control c, Font f)
        {
            string tag = c.Tag as string;
            if (tag == "keep" || tag == "mono") return;
            c.Font = f;
            foreach (Control ch in c.Controls) ApplyRec(ch, f);
        }

        public static ListView MakeList(params string[] columns)
        {
            ListView lv = new ListView();
            lv.View = View.Details;
            lv.FullRowSelect = true;
            lv.GridLines = false;
            lv.HideSelection = false;
            lv.MultiSelect = false;
            lv.Dock = DockStyle.Fill;
            foreach (string c in columns) lv.Columns.Add(c, 100);
            // reduce flicker: ListView.DoubleBuffered is protected
            try
            {
                typeof(ListView).GetProperty("DoubleBuffered",
                    System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance)
                    .SetValue(lv, true, null);
            }
            catch (Exception) { }
            return lv;
        }
    }

    /// <summary>ComboBox item with a stable config value and a friendly text.</summary>
    public sealed class Choice
    {
        public readonly string Value;
        public readonly string Text;

        public Choice(string value, string text)
        {
            Value = value;
            Text = text;
        }

        public override string ToString() { return Text; }

        public static void Fill(ComboBox cb, params Choice[] items)
        {
            cb.DropDownStyle = ComboBoxStyle.DropDownList;
            cb.Items.Clear();
            foreach (Choice c in items) cb.Items.Add(c);
        }

        /// <summary>Selects by value, case-insensitively. An unknown value is shown as "（未知：x）" and
        /// kept as-is (so saving never silently rewrites it); returns false in that case.</summary>
        public static bool Select(ComboBox cb, string value)
        {
            for (int i = 0; i < cb.Items.Count; i++)
            {
                Choice c = cb.Items[i] as Choice;
                if (c != null && string.Equals(c.Value, value, StringComparison.OrdinalIgnoreCase))
                {
                    cb.SelectedIndex = i;
                    return true;
                }
            }
            string v = value ?? "";
            cb.Items.Add(new Choice(v, "（未知：" + v + "）"));
            cb.SelectedIndex = cb.Items.Count - 1;
            return false;
        }

        public static string GetValue(ComboBox cb)
        {
            Choice c = cb.SelectedItem as Choice;
            return c == null ? null : c.Value;
        }
    }

    public static class Names
    {
        public static Choice[] Presets()
        {
            return new Choice[]
            {
                new Choice("cn-direct", "国内直连（推荐）"),
                new Choice("global", "全局代理"),
                new Choice("direct", "全部直连（暂停接管）"),
                new Choice("browser-only", "仅浏览器走代理")
            };
        }

        public static string PresetHint(string value)
        {
            switch ((value ?? "").ToLowerInvariant())
            {
                case "cn-direct": return "国内站点直连，其余走上游。";
                case "global": return "除本机与局域网外，所有流量走上游。";
                case "direct": return "所有流量直连，相当于暂停。";
                case "browser-only": return "只有 rules.proxy_processes 列出的浏览器走上游。";
                default: return "";
            }
        }

        public static Choice[] ProxyModes()
        {
            return new Choice[]
            {
                new Choice("managed", "自动管理（推荐）"),
                new Choice("respect-user", "尊重用户设置")
            };
        }

        public static string ProxyModeHint(string value)
        {
            switch ((value ?? "").ToLowerInvariant())
            {
                case "managed": return "按 TUN 与上游状态自动开关系统代理，退出时还原。";
                case "respect-user": return "不修改系统代理。";
                default: return "";
            }
        }

        public static Choice[] UpstreamTypes()
        {
            return new Choice[]
            {
                new Choice("socks5", "SOCKS5"),
                new Choice("http", "HTTP")
            };
        }
    }

    /// <summary>Two-column form: right-aligned-ish labels, controls that fill, optional grey hint under a control.</summary>
    public sealed class FormBuilder
    {
        public readonly TableLayoutPanel Table;
        private int _row;

        public FormBuilder()
        {
            Table = new TableLayoutPanel();
            Table.Dock = DockStyle.Fill;
            Table.ColumnCount = 2;
            Table.ColumnStyles.Add(new ColumnStyle(SizeType.Absolute, 150f));
            Table.ColumnStyles.Add(new ColumnStyle(SizeType.Percent, 100f));
            Table.Padding = new Padding(16);
            Table.AutoScroll = true;
        }

        /// <summary>Adds "label | control" and returns the hint label (null when no hint) so callers can update its text.</summary>
        public Label AddRow(string label, Control control, string hint)
        {
            Label l = new Label();
            l.Text = label;
            l.AutoSize = true;
            l.Margin = new Padding(0, 9, 8, 4);
            Table.RowStyles.Add(new RowStyle(SizeType.AutoSize));
            Table.RowCount = _row + 1;
            Table.Controls.Add(l, 0, _row);

            Label hintLabel = null;
            if (string.IsNullOrEmpty(hint))
            {
                control.Margin = new Padding(0, 4, 0, 4);
                Table.Controls.Add(control, 1, _row);
            }
            else
            {
                FlowLayoutPanel fp = new FlowLayoutPanel();
                fp.FlowDirection = FlowDirection.TopDown;
                fp.WrapContents = false;
                fp.AutoSize = true;
                fp.Margin = new Padding(0);
                control.Margin = new Padding(0, 4, 0, 0);
                hintLabel = new Label();
                hintLabel.Text = hint;
                hintLabel.AutoSize = true;
                hintLabel.ForeColor = Theme.Muted;
                hintLabel.Margin = new Padding(0, 2, 0, 6);
                fp.Controls.Add(control);
                fp.Controls.Add(hintLabel);
                Table.Controls.Add(fp, 1, _row);
            }
            _row++;
            return hintLabel;
        }

        /// <summary>Adds a control spanning both columns (buttons, status lines).</summary>
        public void AddFull(Control control)
        {
            control.Margin = new Padding(0, 8, 0, 4);
            Table.RowStyles.Add(new RowStyle(SizeType.AutoSize));
            Table.RowCount = _row + 1;
            Table.Controls.Add(control, 0, _row);
            Table.SetColumnSpan(control, 2);
            _row++;
        }
    }
}
