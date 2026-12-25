using System;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.Threading.Tasks;
using Autodesk.Revit.UI;
using Autodesk.Revit.UI.Events;

namespace Bimplot.RevitBridge
{
    internal sealed class RevitExecutor : IExternalEventHandler
    {
        private sealed class WorkItem
        {
            public Func<UIApplication, List<Dictionary<string, object>>, Dictionary<string, object>> Action;
            public WorkItemGate<ExecutionOutcome> Gate = new WorkItemGate<ExecutionOutcome>();
            public bool SuppressDialogs;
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
            int startTimeoutMs = 60000,
            bool suppressDialogs = true,
            ExportCancellationHandle cancellation = null)
        {
            if (cancellation != null && cancellation.IsCancelled)
                return ExecutionOutcome.Cancelled();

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
                SuppressDialogs = suppressDialogs
            };
            cancellation?.AttachGate(item.Gate, ExecutionOutcome.Cancelled);
            if (item.Gate.Status == WorkItemStatus.Cancelled)
                return await item.Gate.CompletionTask.ConfigureAwait(false);

            _queue.Enqueue(item);
            var status = _externalEvent.Raise();
            if (status != ExternalEventRequest.Accepted && status != ExternalEventRequest.Pending)
            {
                if (item.Gate.TryCancel())
                {
                    return new ExecutionOutcome
                    {
                        Ok = false,
                        ErrorCode = "REVIT_BUSY",
                        ErrorMessage = "ExternalEvent.Raise() returned " + status,
                        Retryable = true
                    };
                }
                return await item.Gate.CompletionTask.ConfigureAwait(false);
            }

            return await item.Gate.WaitAsync(startTimeoutMs, ExecutionOutcome.StartTimeout).ConfigureAwait(false);
        }

        public void Execute(UIApplication app)
        {
            while (_queue.TryDequeue(out var item))
            {
                if (!item.Gate.TryBegin()) continue;
                var warnings = new List<Dictionary<string, object>>();
                lock (_dialogLock)
                {
                    _suppressDialogsActive = item.SuppressDialogs;
                    _activeWarnings = warnings;
                }
                try
                {
                    var result = item.Action(app, warnings);
                    item.Gate.TryComplete(new ExecutionOutcome
                    {
                        Ok = true,
                        Result = result,
                        Warnings = warnings
                    });
                }
                catch (BridgeErrorException bex)
                {
                    item.Gate.TryComplete(new ExecutionOutcome
                    {
                        Ok = false,
                        ErrorCode = bex.Code,
                        ErrorMessage = bex.Message,
                        Retryable = bex.Retryable,
                        Warnings = warnings
                    });
                }
                catch (Exception ex)
                {
                    _registry.Log("ERR Execute: " + ex);
                    item.Gate.TryComplete(new ExecutionOutcome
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
