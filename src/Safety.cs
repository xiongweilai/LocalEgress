// Safety.cs — two "don't lock myself out" helpers.
//   FileSnapshot + ConfirmDialog : apply a change, then ask "is the network OK?"; no answer in N seconds → revert.
//   PauseScheduler               : "direct for 5/15/30 minutes", survives a GUI restart, resumes automatically.
// C# 5 / .NET Framework 4.8. No process spawning in here: the host passes its own apply / resume actions.

using System;
using System.Drawing;
using System.Globalization;
using System.IO;
using System.Windows.Forms;

namespace LocalEgress.Ui
{
    /// <summary>Byte-exact copy of a file taken before a change (keeps BOM and line endings).</summary>
    public sealed class FileSnapshot
    {
        private readonly string _path;
        private readonly byte[] _bytes;

        private FileSnapshot(string path, byte[] bytes)
        {
            _path = path;
            _bytes = bytes;
        }

        public static FileSnapshot Take(string path)
        {
            return new FileSnapshot(path, File.ReadAllBytes(path));
        }

        /// <summary>Writes the saved bytes back (temp file + copy, so a crash never leaves half a file).</summary>
        public void Restore()
        {
            string tmp = _path + ".restore.tmp";
            File.WriteAllBytes(tmp, _bytes);
            File.Copy(tmp, _path, true);
            File.Delete(tmp);
        }
    }

    /// <summary>Modal "keep these settings?" box with a countdown. Closing it, pressing Restore now, or letting the
    /// countdown reach zero all mean "revert". Only pressing Keep keeps the change.</summary>
    public sealed class ConfirmDialog : Form
    {
        private int _left;
        private readonly string _base;
        private readonly Label _msg = new Label();
        private readonly System.Windows.Forms.Timer _t = new System.Windows.Forms.Timer();

        private ConfirmDialog(string title, string message, int seconds)
        {
            Text = title;
            Font = SystemFonts.MessageBoxFont;
            FormBorderStyle = FormBorderStyle.FixedDialog;
            MaximizeBox = false;
            MinimizeBox = false;
            StartPosition = FormStartPosition.CenterScreen;
            TopMost = true;
            ShowInTaskbar = true;
            ClientSize = new Size(460, 160);

            _left = seconds;
            _base = message;
            _msg.AutoSize = false;
            _msg.SetBounds(20, 18, 420, 84);

            Button keep = new Button();
            keep.Text = "Keep";
            keep.SetBounds(220, 112, 100, 32);
            keep.DialogResult = DialogResult.Yes;

            Button revert = new Button();
            revert.Text = "Restore now";
            revert.SetBounds(330, 112, 110, 32);
            revert.DialogResult = DialogResult.No;

            Controls.Add(_msg);
            Controls.Add(keep);
            Controls.Add(revert);
            AcceptButton = keep;
            CancelButton = revert;

            UpdateText();
            _t.Interval = 1000;
            _t.Tick += delegate(object s, EventArgs e)
            {
                _left--;
                UpdateText();
                if (_left <= 0) DialogResult = DialogResult.No;
            };
        }

        private void UpdateText()
        {
            _msg.Text = _base + "\r\n\r\n" + _left.ToString(CultureInfo.InvariantCulture) + " s until the previous settings are restored automatically.";
        }

        protected override void OnShown(EventArgs e)
        {
            base.OnShown(e);
            try { System.Media.SystemSounds.Exclamation.Play(); }
            catch (Exception) { }
            Activate();
        }

        protected override void OnFormClosed(FormClosedEventArgs e)
        {
            _t.Stop();
            base.OnFormClosed(e);
        }

        protected override void Dispose(bool disposing)
        {
            if (disposing) _t.Dispose();
            base.Dispose(disposing);
        }

        /// <returns>true = the user pressed Keep; false = revert (button, X, Esc, or timeout).</returns>
        public static bool Ask(IWin32Window owner, string title, string message, int seconds)
        {
            using (ConfirmDialog d = new ConfirmDialog(title, message, seconds))
            {
                d._t.Start();
                DialogResult r = owner == null ? d.ShowDialog() : d.ShowDialog(owner);
                return r == DialogResult.Yes;
            }
        }
    }

    /// <summary>Timed pause. The host performs the actual pause/resume; this class only keeps the clock,
    /// persists the deadline (UTC ticks in a small file) and raises Elapsed on the UI thread.</summary>
    public sealed class PauseScheduler : IDisposable
    {
        public event EventHandler Elapsed;

        private readonly string _file;
        private readonly System.Windows.Forms.Timer _t = new System.Windows.Forms.Timer();
        private DateTime _until = DateTime.MinValue;   // UTC

        public PauseScheduler(string stateFile)
        {
            _file = stateFile;
            _t.Interval = 1000;
            _t.Tick += OnTick;
            Load();
        }

        public bool Pending { get { return _until != DateTime.MinValue; } }

        public TimeSpan Remaining
        {
            get
            {
                if (!Pending) return TimeSpan.Zero;
                TimeSpan r = _until - DateTime.UtcNow;
                return r < TimeSpan.Zero ? TimeSpan.Zero : r;
            }
        }

        public string RemainingText()
        {
            TimeSpan r = Remaining;
            return ((int)r.TotalMinutes).ToString(CultureInfo.InvariantCulture) + ":"
                 + r.Seconds.ToString("00", CultureInfo.InvariantCulture);
        }

        /// <summary>Start ticking. Call once at GUI startup: a pause left over from before a restart either keeps
        /// counting down or, if already expired, fires Elapsed on the first tick.</summary>
        public void Start() { _t.Start(); }

        public void Begin(int minutes)
        {
            _until = DateTime.UtcNow.AddMinutes(minutes);
            Save();
        }

        public void Cancel()
        {
            _until = DateTime.MinValue;
            Save();
        }

        private void OnTick(object sender, EventArgs e)
        {
            if (!Pending || DateTime.UtcNow < _until) return;
            _until = DateTime.MinValue;
            Save();
            EventHandler h = Elapsed;
            if (h != null) h(this, EventArgs.Empty);
        }

        private void Load()
        {
            try
            {
                if (!File.Exists(_file)) return;
                long ticks;
                if (long.TryParse(File.ReadAllText(_file).Trim(), out ticks) && ticks > 0)
                    _until = new DateTime(ticks, DateTimeKind.Utc);
            }
            catch (Exception) { }
        }

        private void Save()
        {
            try
            {
                if (!Pending)
                {
                    if (File.Exists(_file)) File.Delete(_file);
                }
                else
                {
                    string dir = Path.GetDirectoryName(_file);
                    if (!string.IsNullOrEmpty(dir)) Directory.CreateDirectory(dir);
                    File.WriteAllText(_file, _until.Ticks.ToString(CultureInfo.InvariantCulture));
                }
            }
            catch (Exception) { }
        }

        public void Dispose()
        {
            _t.Stop();
            _t.Dispose();
        }
    }
}
