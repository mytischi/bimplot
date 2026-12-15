using System;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.Threading.Tasks;
using Autodesk.Revit.UI;
using Autodesk.Revit.UI.Events;

namespace Bimplot.RevitBridge
{
    internal sealed class ExecutionOutcome
    {
        public bool Ok { get; set; }
        public Dictionary<string, object> Result { get; set; }
        public string ErrorCode { get; set; }
        public string ErrorMessage { get; set; }
        public string ErrorHint { get; set; }
        public bool Retryable { get; set; }
        public List<Dictionary<string, object>> Warnings { get; set; } = new List<Dictionary<string, object>>();
    }

    internal sealed class RevitExecutor : IExternalEventHandler
    {
        private sealed class WorkItem
        {
            public Func<UIApplication, List<Dictionary<string, object>>, Dictionary<string, object>> Action;
            public TaskCompletionSource<ExecutionOutcome> Completion;
            public bool SuppressDialogs;
            public volatile bool Cancelled;
        }

        private readonly InstanceRegistry _registry;
        private readonly ConcurrentQueue<WorkItem> _queue = new ConcurrentQueue<WorkItem>();
        private ExternalEvent _externalEvent;
        private readonly object _dialogLock = new object();
        private bool _suppressDialogsActive;
        private List<Dictionary<string, object>> _activeWarnings;

        public RevitExecutor(InstanceRegistry registry) => _registry = registry;
        public void AttachExternalEvent(ExternalEvent externalEvent) => _externalEvent = externalEvent;

        public async Task<ExecutionOutcome> ExecuteAsync(
            Func<UIApplication, List<Dictionary<string, object>>, Dictionary<string, object>> action,
            int timeoutMs = 15000,
            bool suppressDialogs = true)
        {
            if (_externalEvent == null)
            {
                return new ExecutionOutcome
                {
                    Ok = false,
                    ErrorCode = "BRIDGE_NOT_READY",
                    ErrorMessage = "ExternalEvent has not been initialized yet.",
                    Retryable = true
                };
            }

            var item = new WorkItem
            {
                Action = action,
                Completion = new TaskCompletionSource<ExecutionOutcome>(TaskCreationOptions.RunContinuationsAsynchronously),
                SuppressDialogs = suppressDialogs
            };
            _queue.Enqueue(item);
            var status = _externalEvent.Raise();
            if (status != ExternalEventRequest.Accepted && status != ExternalEventRequest.Pending)
            {
                item.Cancelled = true;
                return new ExecutionOutcome
                {
                    Ok = false,
                    ErrorCode = "REVIT_BUSY",
                    ErrorMessage = "ExternalEvent.Raise() returned " + status,
                    Retryable = true
                };
            }

            var done = await Task.WhenAny(item.Completion.Task, Task.Delay(timeoutMs)).ConfigureAwait(false);
            if (done != item.Completion.Task)
            {
                item.Cancelled = true;
                return new ExecutionOutcome
                {
                    Ok = false,
                    ErrorCode = "REVIT_UI_TIMEOUT",
                    ErrorMessage = $"Revit UI thread did not respond within {timeoutMs} ms.",
                    Retryable = true
                };
            }

            return await item.Completion.Task.ConfigureAwait(false);
        }

        public void Execute(UIApplication app)
        {
            while (_queue.TryDequeue(out var item))
            {
                if (item.Cancelled) continue;
                var warnings = new List<Dictionary<string, object>>();
                lock (_dialogLock)
                {
                    _suppressDialogsActive = item.SuppressDialogs;
                    _activeWarnings = warnings;
                }
                try
                {
                    var result = item.Action(app, warnings);
                    item.Completion.TrySetResult(new ExecutionOutcome
                    {
                        Ok = true,
                        Result = result,
                        Warnings = warnings
                    });
                }
                catch (Exception ex)
                {
                    _registry.Log("ERR Execute: " + ex);
                    item.Completion.TrySetResult(new ExecutionOutcome
                    {
                        Ok = false,
                        ErrorCode = "REVIT_API_ERROR",
                        ErrorMessage = ex.Message,
                        Warnings = warnings
                    });
                }
                finally
                {
                    lock (_dialogLock)
                    {
                        _suppressDialogsActive = false;
                        _activeWarnings = null;
                    }
                }
            }
        }

        public void OnDialogBoxShowing(object sender, DialogBoxShowingEventArgs e)
        {
            lock (_dialogLock)
            {
                if (!_suppressDialogsActive) return;
                try
                {
                    if (e is TaskDialogShowingEventArgs td)
                    {
                        _activeWarnings?.Add(new Dictionary<string, object>(StringComparer.Ordinal)
                        {
                            ["source"] = "revit_dialog",
                            ["id"] = td.DialogId ?? string.Empty,
                            ["message"] = td.Message ?? string.Empty
                        });
                        td.OverrideResult((int)TaskDialogResult.Ok);
                    }
                    else
                    {
                        e.OverrideResult(1);
                    }
                }
                catch { }
            }
        }

        public string GetName() => "Bimplot.RevitBridge.RevitExecutor";
    }
}
