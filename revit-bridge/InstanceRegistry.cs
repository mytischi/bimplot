using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Reflection;
using System.Text;

namespace Bimplot.RevitBridge
{
    internal sealed class InstanceRegistry
    {
        public const string SchemaVersion = "0.1";
        public static readonly string BridgeVersion = ResolveVersion();
        public static readonly string[] Capabilities = { "on_conflict", "cancel_export" };

#if NET8_0_OR_GREATER
        public const string TargetFramework = "net8.0-windows";
#else
        public const string TargetFramework = "net48";
#endif

        private readonly object _lock = new object();
        private readonly string _rootDir;
        private readonly string _instancesDir;
        private readonly string _instanceFile;
        private readonly string _logFile;
        private readonly Stopwatch _uptime = Stopwatch.StartNew();

        public int Pid { get; }
        public string PipeName { get; }
        public string StartedAtIso { get; }

        private string _revitVersion = string.Empty;
        private string _revitBuild = string.Empty;
        private string _revitName = string.Empty;
        private bool _initialized;
        private string _activeDocument;
        private List<string> _openDocuments = new List<string>();

        public InstanceRegistry()
        {
            Pid = Process.GetCurrentProcess().Id;
            PipeName = $"bimplot-revit-{Pid}";
            StartedAtIso = DateTime.UtcNow.ToString("O");

            var localAppData = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
            _rootDir = Path.Combine(localAppData, "bimplot");
            _instancesDir = Path.Combine(_rootDir, "instances");
            _instanceFile = Path.Combine(_instancesDir, $"{Pid}.json");
            _logFile = Path.Combine(_rootDir, "bridge.log");
            Directory.CreateDirectory(_instancesDir);
        }

        private static string ResolveVersion()
        {
            var attr = (AssemblyInformationalVersionAttribute)
                Attribute.GetCustomAttribute(typeof(InstanceRegistry).Assembly, typeof(AssemblyInformationalVersionAttribute));
            if (attr != null && !string.IsNullOrWhiteSpace(attr.InformationalVersion))
            {
                var clean = attr.InformationalVersion.Split('+')[0].Trim();
                if (!string.IsNullOrEmpty(clean)) return clean;
            }
            var v = typeof(InstanceRegistry).Assembly.GetName().Version;
            return v != null ? $"{v.Major}.{v.Minor}.{v.Build}" : "0.1.0";
        }

        public void SetRevitInfo(string versionNumber, string versionBuild, string versionName)
        {
            lock (_lock)
            {
                _revitVersion = versionNumber ?? string.Empty;
                _revitBuild = versionBuild ?? string.Empty;
                _revitName = versionName ?? string.Empty;
                PersistUnsafe();
            }
        }

        public void SetInitialized(bool initialized)
        {
            lock (_lock)
            {
                _initialized = initialized;
                PersistUnsafe();
            }
        }

        public void UpdateDocuments(string activeTitle, List<string> openTitles)
        {
            lock (_lock)
            {
                _activeDocument = activeTitle;
                _openDocuments = openTitles ?? new List<string>();
                PersistUnsafe();
            }
        }

        public Dictionary<string, object> BuildSnapshot(bool includeUptime)
        {
            lock (_lock)
            {
                var data = new Dictionary<string, object>(StringComparer.Ordinal)
                {
                    ["schema_version"] = SchemaVersion,
                    ["pid"] = Pid,
                    ["pipe_name"] = PipeName,
                    ["bridge"] = "bimplot",
                    ["daemon_version"] = BridgeVersion,
                    ["target_framework"] = TargetFramework,
                    ["capabilities"] = new List<string>(Capabilities),
                    ["revit_version"] = _revitVersion,
                    ["revit_build"] = _revitBuild,
                    ["revit_name"] = _revitName,
                    ["started_at"] = StartedAtIso,
                    ["initialized"] = _initialized,
                    ["active_document"] = _activeDocument,
                    ["open_documents"] = new List<string>(_openDocuments),
                    ["open_documents_count"] = _openDocuments.Count
                };
                if (includeUptime)
                    data["uptime_ms"] = _uptime.ElapsedMilliseconds;
                return data;
            }
        }

        public void Log(string message)
        {
            try
            {
                lock (_lock)
                {
                    var line = $"[{DateTime.UtcNow:O}] [pid:{Pid}] {message}{Environment.NewLine}";
                    File.AppendAllText(_logFile, line, new UTF8Encoding(false));
                }
            }
            catch { }
        }

        public void Cleanup()
        {
            try
            {
                lock (_lock)
                {
                    if (File.Exists(_instanceFile))
                        File.Delete(_instanceFile);
                    var tmp = _instanceFile + ".tmp";
                    if (File.Exists(tmp))
                        File.Delete(tmp);
                }
            }
            catch { }
        }

        private void PersistUnsafe()
        {
            try
            {
                var json = JsonCodec.Serialize(BuildSnapshot(includeUptime: false));
                var tmp = _instanceFile + ".tmp";
                File.WriteAllText(tmp, json, new UTF8Encoding(false));
                if (File.Exists(_instanceFile))
                    File.Replace(tmp, _instanceFile, null);
                else
                    File.Move(tmp, _instanceFile);
            }
            catch { }
        }
    }
}
