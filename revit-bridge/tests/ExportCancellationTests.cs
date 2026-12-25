using System;
using System.Collections.Generic;
using System.Threading;
using System.Threading.Tasks;
using Xunit;

namespace Bimplot.RevitBridge.Tests
{
    public sealed class ExportCancellationTests
    {
        [Fact]
        public async Task CancelWhileQueued_CancelsGateImmediatelyAndPreventsLaterStart()
        {
            var registry = new ExportCancellationRegistry();
            Assert.True(registry.TryRegister("exp-queued", out var handle));
            Assert.Equal(1, registry.ActiveCount);

            var gate = new WorkItemGate<ExecutionOutcome>();
            handle.AttachGate(gate, ExecutionOutcome.Cancelled);

            var waitTask = gate.WaitAsync(startTimeoutMs: 5000, ExecutionOutcome.StartTimeout);

            Assert.True(registry.Cancel("exp-queued"));
            Assert.True(handle.IsCancelled);

            var outcome = await waitTask;
            Assert.False(outcome.Ok);
            Assert.Equal("CANCELLED", outcome.ErrorCode);
            Assert.False(outcome.Retryable);
            Assert.Equal(WorkItemStatus.Cancelled, gate.Status);

            // Revit UI thread arriving later must skip the cancelled item.
            Assert.False(gate.TryBegin());

            handle.Dispose();
            Assert.Equal(0, registry.ActiveCount);
        }

        [Fact]
        public async Task CancelBeforeGateAttached_CancelsGateImmediatelyOnAttach()
        {
            var registry = new ExportCancellationRegistry();
            Assert.True(registry.TryRegister("exp-early", out var handle));

            Assert.True(registry.Cancel("exp-early"));
            Assert.True(handle.IsCancelled);

            var gate = new WorkItemGate<ExecutionOutcome>();
            handle.AttachGate(gate, ExecutionOutcome.Cancelled);

            Assert.Equal(WorkItemStatus.Cancelled, gate.Status);
            Assert.False(gate.TryBegin());

            var outcome = await gate.WaitAsync(startTimeoutMs: 5000, ExecutionOutcome.StartTimeout);
            Assert.False(outcome.Ok);
            Assert.Equal("CANCELLED", outcome.ErrorCode);

            handle.Dispose();
        }

        [Fact]
        public async Task CancelWhileRunning_SetsFlagWithoutCancellingStartedGate()
        {
            var registry = new ExportCancellationRegistry();
            Assert.True(registry.TryRegister("exp-running", out var handle));

            var gate = new WorkItemGate<ExecutionOutcome>();
            handle.AttachGate(gate, ExecutionOutcome.Cancelled);
            var waitTask = gate.WaitAsync(startTimeoutMs: 5000, ExecutionOutcome.StartTimeout);

            // Worker begins execution before cancel arrives.
            Assert.True(gate.TryBegin());
            Assert.Equal(WorkItemStatus.Started, gate.Status);

            Assert.True(registry.Cancel("exp-running"));
            Assert.True(handle.IsCancelled);
            Assert.Equal(WorkItemStatus.Started, gate.Status);
            Assert.False(waitTask.IsCompleted);

            // Worker finishes current item, sees IsCancelled, and completes with partial result.
            gate.TryComplete(new ExecutionOutcome
            {
                Ok = true,
                Result = new Dictionary<string, object>
                {
                    ["cancelled"] = true,
                    ["planned_count"] = 5,
                    ["exported_count"] = 2
                }
            });

            var outcome = await waitTask;
            Assert.True(outcome.Ok);
            Assert.Equal(true, outcome.Result["cancelled"]);
            Assert.Equal(2, outcome.Result["exported_count"]);

            handle.Dispose();
            Assert.Equal(0, registry.ActiveCount);
        }

        [Fact]
        public void CancelAfterFinish_AndUnknownOrEmptyId_ReturnsFalse()
        {
            var registry = new ExportCancellationRegistry();

            Assert.False(registry.Cancel("does-not-exist"));
            Assert.False(registry.Cancel(string.Empty));
            Assert.False(registry.Cancel("   "));
            Assert.False(registry.Cancel(null));

            Assert.True(registry.TryRegister("exp-done", out var handle));
            handle.Dispose();

            Assert.Equal(0, registry.ActiveCount);
            Assert.False(registry.Cancel("exp-done"));

            // Double dispose is safe and idempotent.
            handle.Dispose();
            Assert.Equal(0, registry.ActiveCount);
        }

        [Fact]
        public void DuplicateExportId_RefusesSecondWithoutDisturbingFirst()
        {
            var registry = new ExportCancellationRegistry();

            Assert.True(registry.TryRegister("exp-dup", out var first));
            Assert.False(registry.TryRegister("exp-dup", out var second));
            Assert.Null(second);
            Assert.Equal(1, registry.ActiveCount);
            Assert.False(first.IsCancelled);

            // First export can still be cancelled normally.
            Assert.True(registry.Cancel("exp-dup"));
            Assert.True(first.IsCancelled);

            // After first finishes, the id is released.
            first.Dispose();
            Assert.Equal(0, registry.ActiveCount);
            Assert.True(registry.TryRegister("exp-dup", out var reused));
            Assert.False(reused.IsCancelled);
            reused.Dispose();
        }

        [Fact]
        public void MissingOrEmptyExportId_ReturnsUntrackedNoOpHandle()
        {
            var registry = new ExportCancellationRegistry();

            Assert.True(registry.TryRegister(null, out var h1));
            Assert.True(registry.TryRegister(string.Empty, out var h2));
            Assert.True(registry.TryRegister("   ", out var h3));

            Assert.False(h1.IsTracked);
            Assert.False(h2.IsTracked);
            Assert.False(h3.IsTracked);
            Assert.False(h1.IsCancelled);
            Assert.Equal(0, registry.ActiveCount);

            h1.Dispose();
            h2.Dispose();
            h3.Dispose();
            Assert.Equal(0, registry.ActiveCount);
        }

        [Fact]
        public void CleanupAfterException_UnregistersExportId()
        {
            var registry = new ExportCancellationRegistry();

            void RunFailingExport()
            {
                Assert.True(registry.TryRegister("exp-throw", out var handle));
                using (handle)
                {
                    Assert.Equal(1, registry.ActiveCount);
                    throw new InvalidOperationException("simulated export failure");
                }
            }

            Assert.Throws<InvalidOperationException>(RunFailingExport);
            Assert.Equal(0, registry.ActiveCount);
            Assert.False(registry.Cancel("exp-throw"));
        }

        [Fact]
        public async Task ConcurrentCancelVersusStart_NeverRunsCancelledOrDropsStartedWork()
        {
            const int iterations = 250;
            var registry = new ExportCancellationRegistry();

            for (int i = 0; i < iterations; i++)
            {
                string id = "race-" + i;
                Assert.True(registry.TryRegister(id, out var handle));
                using (handle)
                {
                    var gate = new WorkItemGate<ExecutionOutcome>();
                    handle.AttachGate(gate, ExecutionOutcome.Cancelled);
                    var waitTask = gate.WaitAsync(startTimeoutMs: 5000, ExecutionOutcome.StartTimeout);

                    int started = 0;
                    using (var barrier = new Barrier(2))
                    {
                        var cancelTask = Task.Run(() =>
                        {
                            barrier.SignalAndWait();
                            return registry.Cancel(id);
                        });
                        var workerTask = Task.Run(() =>
                        {
                            barrier.SignalAndWait();
                            if (gate.TryBegin())
                            {
                                Interlocked.Increment(ref started);
                                gate.TryComplete(new ExecutionOutcome
                                {
                                    Ok = true,
                                    Result = new Dictionary<string, object> { ["cancelled"] = handle.IsCancelled }
                                });
                            }
                        });

                        bool cancelReturned = await cancelTask;
                        await workerTask;
                        Assert.True(cancelReturned);
                    }

                    var outcome = await waitTask;
                    if (outcome.Ok)
                    {
                        Assert.Equal(1, started);
                        Assert.Equal(WorkItemStatus.Started, gate.Status);
                    }
                    else
                    {
                        Assert.Equal(0, started);
                        Assert.Equal("CANCELLED", outcome.ErrorCode);
                        Assert.Equal(WorkItemStatus.Cancelled, gate.Status);
                    }
                }
            }

            Assert.Equal(0, registry.ActiveCount);
        }
    }
}
