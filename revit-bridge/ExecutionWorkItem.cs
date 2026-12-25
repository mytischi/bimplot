using System;
using System.Collections.Generic;
using System.Threading;
using System.Threading.Tasks;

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

        public static ExecutionOutcome StartTimeout(int startTimeoutMs) =>
            new ExecutionOutcome
            {
                Ok = false,
                ErrorCode = "REVIT_UI_TIMEOUT",
                ErrorMessage = $"Revit is busy and did not start the operation within {startTimeoutMs} ms; nothing was exported.",
                Retryable = true
            };

        public static ExecutionOutcome Cancelled() =>
            new ExecutionOutcome
            {
                Ok = false,
                ErrorCode = "CANCELLED",
                ErrorMessage = "Export was cancelled before it started.",
                Retryable = false
            };
    }

    internal sealed class BridgeErrorException : Exception
    {
        public string Code { get; }
        public bool Retryable { get; }

        public BridgeErrorException(string code, string message, bool retryable = false)
            : base(message)
        {
            Code = code ?? "REVIT_API_ERROR";
            Retryable = retryable;
        }
    }

    internal enum WorkItemStatus
    {
        Pending = 0,
        Started = 1,
        Cancelled = 2
    }

    /// <summary>
    /// Revit-free atomic start-versus-cancel state machine for queued UI-thread work items.
    /// Guarantees an item is either started or cancelled, never both.
    /// Once started, WaitAsync always waits for the real completion result regardless of startTimeoutMs.
    /// </summary>
    internal sealed class WorkItemGate<TResult>
    {
        private const int StatePending = 0;
        private const int StateStarted = 1;
        private const int StateCancelled = 2;

        private int _state = StatePending;
        private readonly TaskCompletionSource<bool> _startedSignal =
            new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
        private readonly TaskCompletionSource<TResult> _completion =
            new TaskCompletionSource<TResult>(TaskCreationOptions.RunContinuationsAsynchronously);

        public WorkItemStatus Status => (WorkItemStatus)Volatile.Read(ref _state);

        public Task<TResult> CompletionTask => _completion.Task;

        public bool TryBegin()
        {
            if (Interlocked.CompareExchange(ref _state, StateStarted, StatePending) == StatePending)
            {
                _startedSignal.TrySetResult(true);
                return true;
            }
            return false;
        }

        public bool TryCancel()
        {
            return Interlocked.CompareExchange(ref _state, StateCancelled, StatePending) == StatePending;
        }

        public bool TryCancel(TResult cancelledResult)
        {
            if (Interlocked.CompareExchange(ref _state, StateCancelled, StatePending) == StatePending)
            {
                _completion.TrySetResult(cancelledResult);
                return true;
            }
            return false;
        }

        public bool TryComplete(TResult result) => _completion.TrySetResult(result);

        public async Task<TResult> WaitAsync(int startTimeoutMs, Func<int, TResult> onStartTimeout)
        {
            if (onStartTimeout == null)
                throw new ArgumentNullException(nameof(onStartTimeout));

            int waitMs = startTimeoutMs < 0 ? 0 : startTimeoutMs;

            using (var delayCts = new CancellationTokenSource())
            {
                var delayTask = Task.Delay(waitMs, delayCts.Token);
                var winner = await Task.WhenAny(_startedSignal.Task, _completion.Task, delayTask).ConfigureAwait(false);
                delayCts.Cancel();

                if (winner == _completion.Task || winner == _startedSignal.Task)
                    return await _completion.Task.ConfigureAwait(false);

                if (TryCancel())
                    return onStartTimeout(waitMs);

                // Either worker started or an external cancel already completed the gate; wait for that result.
                return await _completion.Task.ConfigureAwait(false);
            }
        }
    }
}
