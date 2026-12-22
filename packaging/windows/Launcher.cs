// LZ Vision Mixer for Windows: runs the engine without a console window, shows a tray icon
// (open web UI, quit) and starts LZ Vision Mixer Graphics when it is installed. Counterpart of
// packaging/Launcher.swift. Built with the csc.exe of .NET Framework 4.x, part of Windows 10/11.
using System;
using System.Diagnostics;
using System.Drawing;
using System.IO;
using System.Net.Sockets;
using System.Runtime.InteropServices;
using System.Threading;
using System.Windows.Forms;

static class Launcher
{
    const string Url = "http://127.0.0.1:4195/";
    static Process service;
    static NotifyIcon tray;
    static bool stopping;

    [DllImport("kernel32.dll")] static extern bool AttachConsole(uint pid);
    [DllImport("kernel32.dll")] static extern bool FreeConsole();
    [DllImport("kernel32.dll")] static extern bool SetConsoleCtrlHandler(IntPtr handler, bool add);
    [DllImport("kernel32.dll")] static extern bool GenerateConsoleCtrlEvent(uint ev, uint group);

    [STAThread]
    static void Main()
    {
        bool first;
        using (var mutex = new Mutex(true, "LZVisionMixerLauncher", out first))
        {
            // Already running: only open the web UI.
            if (!first || PortBusy()) { OpenUi(); return; }
            Application.EnableVisualStyles();
            string dir = AppDomain.CurrentDomain.BaseDirectory;
            string args = "--open";
            string graphics = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
                "Programs", "LZ Vision Mixer Graphics", "LZ Vision Mixer Graphics.exe");
            if (File.Exists(graphics)) args += " --renderer \"" + graphics + "\"";
            var info = new ProcessStartInfo(Path.Combine(dir, "bin", "lz-vision-mixer.exe"), args)
            {
                UseShellExecute = false,
                CreateNoWindow = true,
                WorkingDirectory = Path.Combine(dir, "bin"),
                RedirectStandardError = true,
            };
            try { service = Process.Start(info); }
            catch (Exception e) { Fail("The engine could not start: " + e.Message); return; }
            var errors = new System.Text.StringBuilder();
            service.ErrorDataReceived += (s, e) => { if (e.Data != null) lock (errors) { if (errors.Length < 4000) errors.AppendLine(e.Data); } };
            service.BeginErrorReadLine();
            service.EnableRaisingEvents = true;
            service.Exited += (s, e) =>
            {
                if (stopping) return;
                string text; lock (errors) text = errors.ToString();
                if (service.ExitCode == 0) { tray.Visible = false; Application.Exit(); return; }
                string reason = text.Contains("cannot listen") || text.Contains("10048")
                    ? "Port 4195 is in use by another program."
                    : "The engine stopped (code " + service.ExitCode + ").";
                tray.Visible = false;
                Fail(reason);
                Application.Exit();
            };

            var menu = new ContextMenuStrip();
            menu.Items.Add("Open web UI", null, (s, e) => OpenUi());
            menu.Items.Add("Quit LZ Vision Mixer", null, (s, e) => Quit());
            tray = new NotifyIcon
            {
                Icon = Icon.ExtractAssociatedIcon(Application.ExecutablePath),
                Text = "LZ Vision Mixer",
                ContextMenuStrip = menu,
                Visible = true,
            };
            tray.DoubleClick += (s, e) => OpenUi();
            Application.Run();
        }
    }

    static bool PortBusy()
    {
        try { using (var c = new TcpClient()) { return c.ConnectAsync("127.0.0.1", 4195).Wait(300) && c.Connected; } }
        catch { return false; }
    }

    static void OpenUi()
    {
        try { Process.Start(new ProcessStartInfo(Url) { UseShellExecute = true }); } catch { }
    }

    static void Fail(string reason)
    {
        MessageBox.Show(reason, "LZ Vision Mixer could not start", MessageBoxButtons.OK, MessageBoxIcon.Warning);
    }

    // Ctrl+C to the hidden console of the engine: it stops outputs and recordings cleanly.
    static void Quit()
    {
        stopping = true;
        tray.Visible = false;
        if (service != null && !service.HasExited)
        {
            if (AttachConsole((uint)service.Id))
            {
                SetConsoleCtrlHandler(IntPtr.Zero, true);
                GenerateConsoleCtrlEvent(0, 0);
                FreeConsole();
            }
            if (!service.WaitForExit(8000))
            {
                try { Process.Start(new ProcessStartInfo("taskkill", "/T /F /PID " + service.Id) { CreateNoWindow = true, UseShellExecute = false }).WaitForExit(); }
                catch { }
            }
        }
        Application.Exit();
    }
}
