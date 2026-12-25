using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.IO.Pipes;
using System.Text;
using System.Threading;
using System.Threading.Tasks;

namespace Bimplot.RevitBridge
{
    /// <summary>
    /// Strictly Read-Only JSON-RPC Named Pipe server (\\.\pipe\bimplot-revit-<pid>).
    /// Protocol-compatible with bimmux's `export_catalog` & `batch_export`, plus `export_schedules_data`.
    /// </summary>
    internal sealed class PipeServer : IDisposable
    {
        private readonly InstanceRegistry _registry;
        private readonly RevitExecutor _executor;
        private readonly ExportCancellationRegistry _cancellations = new ExportCancellationRegistry();
        private readonly CancellationTokenSource _cts = new CancellationTokenSource();
        private Task _acceptTask;

        public PipeServer(InstanceRegistry registry, RevitExecutor executor)
        {
            _registry = registry;
            _executor = executor;
        }

        public void Start()
        {
            _acceptTask = Task.Run(() => AcceptLoopAsync(_cts.Token));
            _registry.Log("PipeServer started on \\\\.\\pipe\\" + _registry.PipeName);
        }

        private async Task AcceptLoopAsync(CancellationToken ct)
        {
            while (!ct.IsCancellationRequested)
            {
                NamedPipeServerStream server = null;
                try
                {
                    server = new NamedPipeServerStream(
                        _registry.PipeName,
                        PipeDirection.InOut,
                        NamedPipeServerStream.MaxAllowedServerInstances,
                        PipeTransmissionMode.Byte,
                        PipeOptions.Asynchronous);

                    await server.WaitForConnectionAsync(ct).ConfigureAwait(false);
                    var connected = server;
                    server = null;
                    _ = Task.Run(() => HandleClientAsync(connected, ct), ct);
                }
                catch (OperationCanceledException)
                {
                    server?.Dispose();
                    break;
                }
                catch (Exception ex)
                {
                    server?.Dispose();
                    _registry.Log("WARN accept error: " + ex.Message);
                    try { await Task.Delay(250, ct).ConfigureAwait(false); }
                    catch (OperationCanceledException) { break; }
                }
            }
        }

        private async Task HandleClientAsync(NamedPipeServerStream pipe, CancellationToken ct)
        {
            using (pipe)
            using (var reader = new StreamReader(pipe, new UTF8Encoding(false), false, 65536, leaveOpen: true))
            using (var writer = new StreamWriter(pipe, new UTF8Encoding(false), 65536, leaveOpen: true) { AutoFlush = true, NewLine = "\n" })
            {
                while (!ct.IsCancellationRequested && pipe.IsConnected)
                {
                    string line;
                    try { line = await reader.ReadLineAsync().ConfigureAwait(false); }
                    catch { break; }
                    if (line == null) break;
                    if (string.IsNullOrWhiteSpace(line)) continue;

                    var response = await ProcessLineAsync(line).ConfigureAwait(false);
                    try { await writer.WriteLineAsync(JsonCodec.Serialize(response)).ConfigureAwait(false); }
                    catch { break; }
                }
            }
        }

        private async Task<Dictionary<string, object>> ProcessLineAsync(string line)
        {
            var sw = Stopwatch.StartNew();
            string reqId = "0";
            try
            {
                var req = JsonCodec.DeserializeObject(line);
                reqId = JsonCodec.GetString(req, "id", "0");
                var method = (JsonCodec.GetString(req, "method", string.Empty) ?? string.Empty).Trim().ToLowerInvariant();
                var p = JsonCodec.GetObject(req, "params") ?? new Dictionary<string, object>(StringComparer.Ordinal);

                switch (method)
                {
                    case "ping":
                        return Ok(reqId, _registry.BuildSnapshot(includeUptime: true), null, sw);

                    case "export_catalog":
                    {
                        int timeoutMs = JsonCodec.GetInt(p, "timeout_ms", 45000);
                        if (timeoutMs <= 0) timeoutMs = 45000;
                        var outcome = await _executor.ExecuteAsync((uiapp, warnings) =>
                        {
                            var doc = uiapp.ActiveUIDocument?.Document;
                            return PlotExporter.BuildCatalog(doc, p);
                        }, startTimeoutMs: timeoutMs, suppressDialogs: false).ConfigureAwait(false);
                        return outcome.Ok ? Ok(reqId, outcome.Result, outcome.Warnings, sw) : Err(reqId, outcome, sw);
                    }

                    case "cancel_export":
                    {
                        string exportId = (JsonCodec.GetString(p, "export_id", string.Empty) ?? string.Empty).Trim();
                        bool cancelled = _cancellations.Cancel(exportId);
                        return Ok(reqId, new Dictionary<string, object>(StringComparer.Ordinal)
                        {
                            ["cancelled"] = cancelled
                        }, null, sw);
                    }

                    case "batch_export":
                    {
                        int startTimeoutMs = JsonCodec.GetInt(p, "start_timeout_ms", 60000);
                        if (startTimeoutMs <= 0) startTimeoutMs = 60000;
                        string exportId = (JsonCodec.GetString(p, "export_id", string.Empty) ?? string.Empty).Trim();
                        if (!_cancellations.TryRegister(exportId, out var cancelHandle))
                        {
                            return Err(reqId, "DUPLICATE_EXPORT_ID",
                                $"An export with export_id '{exportId}' is already queued or running.",
                                null, sw, retryable: false);
                        }
                        using (cancelHandle)
                        {
                            var outcome = await _executor.ExecuteAsync((uiapp, warnings) =>
                            {
                                var doc = uiapp.ActiveUIDocument?.Document;
                                return PlotExporter.Execute(doc, p, warnings, () => cancelHandle.IsCancelled);
                            }, startTimeoutMs: startTimeoutMs, suppressDialogs: true, cancellation: cancelHandle).ConfigureAwait(false);
                            return outcome.Ok ? Ok(reqId, outcome.Result, outcome.Warnings, sw) : Err(reqId, outcome, sw);
                        }
                    }

                    case "export_schedules_data":
                    {
                        int startTimeoutMs = JsonCodec.GetInt(p, "start_timeout_ms", 60000);
                        if (startTimeoutMs <= 0) startTimeoutMs = 60000;
                        string exportId = (JsonCodec.GetString(p, "export_id", string.Empty) ?? string.Empty).Trim();
                        if (!_cancellations.TryRegister(exportId, out var cancelHandle))
                        {
                            return Err(reqId, "DUPLICATE_EXPORT_ID",
                                $"An export with export_id '{exportId}' is already queued or running.",
                                null, sw, retryable: false);
                        }
                        using (cancelHandle)
                        {
                            var outcome = await _executor.ExecuteAsync((uiapp, warnings) =>
                            {
                                var doc = uiapp.ActiveUIDocument?.Document;
                                return PlotExporter.ExtractSchedulesData(doc, p, () => cancelHandle.IsCancelled);
                            }, startTimeoutMs: startTimeoutMs, suppressDialogs: false, cancellation: cancelHandle).ConfigureAwait(false);
                            return outcome.Ok ? Ok(reqId, outcome.Result, outcome.Warnings, sw) : Err(reqId, outcome, sw);
                        }
                    }

                    default:
                        return Err(reqId, "METHOD_NOT_FOUND", $"Unknown method '{method}'. Supported: ping, export_catalog, batch_export, export_schedules_data, cancel_export.", null, sw);
                }
            }
            catch (Exception ex)
            {
                return Err(reqId, "INVALID_REQUEST", ex.Message, null, sw);
            }
        }

        private static Dictionary<string, object> Ok(string id, Dictionary<string, object> res, List<Dictionary<string, object>> warnings, Stopwatch sw) =>
            new Dictionary<string, object>(StringComparer.Ordinal)
            {
                ["id"] = id,
                ["ok"] = true,
                ["result"] = res,
                ["warnings"] = warnings ?? new List<Dictionary<string, object>>(),
                ["latency_ms"] = Math.Round(sw.Elapsed.TotalMilliseconds, 2)
            };

        private static Dictionary<string, object> Err(string id, ExecutionOutcome o, Stopwatch sw) =>
            Err(id, o.ErrorCode, o.ErrorMessage, o.Warnings, sw, o.Retryable);

        private static Dictionary<string, object> Err(string id, string code, string message, List<Dictionary<string, object>> warnings, Stopwatch sw, bool retryable = false) =>
            new Dictionary<string, object>(StringComparer.Ordinal)
            {
                ["id"] = id,
                ["ok"] = false,
                ["error"] = new Dictionary<string, object>(StringComparer.Ordinal)
                {
                    ["code"] = code ?? "REVIT_API_ERROR",
                    ["message"] = message ?? string.Empty,
                    ["retryable"] = retryable
                },
                ["warnings"] = warnings ?? new List<Dictionary<string, object>>(),
                ["latency_ms"] = Math.Round(sw.Elapsed.TotalMilliseconds, 2)
            };

        public void Dispose()
        {
            try { _cts.Cancel(); } catch { }
            try { _acceptTask?.Wait(500); } catch { }
            _cts.Dispose();
        }
    }
}
