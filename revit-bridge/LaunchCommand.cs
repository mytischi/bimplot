using System;
using System.Diagnostics;
using System.IO;
using Autodesk.Revit.Attributes;
using Autodesk.Revit.DB;
using Autodesk.Revit.UI;

namespace Bimplot.RevitBridge
{
    /// <summary>
    /// Ribbon button command on the `{arch++}` tab that launches the standalone `bimplot` Tauri 2 window
    /// bound to the current Revit process PID.
    /// </summary>
    [Transaction(TransactionMode.ReadOnly)]
    public sealed class LaunchCommand : IExternalCommand
    {
        public Result Execute(ExternalCommandData commandData, ref string message, ElementSet elements)
        {
            try
            {
                string exe = FindBimplotExe();
                if (string.IsNullOrEmpty(exe) || !File.Exists(exe))
                {
                    TaskDialog.Show(
                        "bimplot",
                        "bimplot.exe not found.\n\nInstall bimplot from https://archplusplus.com/bimplot/ or place bimplot.exe in %LOCALAPPDATA%\\bimplot\\.");
                    return Result.Succeeded;
                }

                int pid = Process.GetCurrentProcess().Id;
                var psi = new ProcessStartInfo
                {
                    FileName = exe,
                    Arguments = $"--target pid:{pid}",
                    UseShellExecute = true
                };
                Process.Start(psi);
                return Result.Succeeded;
            }
            catch (Exception ex)
            {
                message = ex.Message;
                return Result.Failed;
            }
        }

        private static string FindBimplotExe()
        {
            string envExe = Environment.GetEnvironmentVariable("BIMPLOT_EXE");
            if (!string.IsNullOrWhiteSpace(envExe) && File.Exists(envExe))
                return envExe;

            string local = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
            string[] candidates =
            {
                Path.Combine(local, "bimplot", "bimplot.exe"),
                Path.Combine(local, "bimplot", "bin", "bimplot.exe"),
                Path.Combine(local, "Programs", "bimplot", "bimplot.exe"),
                Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles), "bimplot", "bimplot.exe")
            };
            foreach (var c in candidates)
                if (File.Exists(c)) return c;

            // Fallback: look along PATH
            string pathEnv = Environment.GetEnvironmentVariable("PATH") ?? string.Empty;
            foreach (var dir in pathEnv.Split(';'))
            {
                if (string.IsNullOrWhiteSpace(dir)) continue;
                try
                {
                    string candidate = Path.Combine(dir.Trim(), "bimplot.exe");
                    if (File.Exists(candidate)) return candidate;
                }
                catch { }
            }
            return null;
        }
    }
}
