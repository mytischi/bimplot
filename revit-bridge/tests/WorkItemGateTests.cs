using System.Threading;
using System.Threading.Tasks;
using Xunit;

namespace Bimplot.RevitBridge.Tests
{
    public sealed class WorkItemGateTests
    {
        [Fact]
        public async Task NeverStartedItem_TimesOutAndBlocksLaterExecution()
        {
            var gate = new WorkItemGate<ExecutionOutcome>();

            var outcome = await gate.WaitAsync(30, ExecutionOutcome.StartTimeout);

            Assert.False(outcome.Ok);
            Assert.Equal("REVIT_UI_TIMEOUT", outcome.ErrorCode);
            Assert.True(outcome.Retryable);
            Assert.Contains("busy", outcome.ErrorMessage.ToLowerInvariant());
            Assert.Contains("nothing was exported", outcome.ErrorMessage.ToLowerInvariant());
            Assert.Equal(WorkItemStatus.Cancelled, gate.Status);

            // Worker arriving after cancellation must NOT start the item.
            Assert.False(gate.TryBegin());
            Assert.Equal(WorkItemStatus.Cancelled, gate.Status);
        }

        [Fact]
        public async Task StartedItem_OutlivesStartTimeout_AndReturnsRealResult()
        {
            var gate = new WorkItemGate<ExecutionOutcome>();

            var waitTask = gate.WaitAsync(startTimeoutMs: 40, ExecutionOutcome.StartTimeout);

            // Start immediately (well within the 40ms start timeout), then take 200ms (5x longer than timeout).
            Assert.True(gate.TryBegin());
            Assert.Equal(WorkItemStatus.Started, gate.Status);
            Assert.False(gate.TryCancel());

            await Task.Delay(200);
            Assert.False(waitTask.IsCompleted);

            gate.TryComplete(new ExecutionOutcome
            {
                Ok = true,
                Result = new System.Collections.Generic.Dictionary<string, object> { ["exported_count"] = 42 }
            });

            var outcome = await waitTask;
            Assert.True(outcome.Ok);
            Assert.Equal(42, outcome.Result["exported_count"]);
        }

        [Fact]
        public void StartVersusCancel_IsMutuallyExclusive_Sequential()
        {
            var g1 = new WorkItemGate<int>();
            Assert.True(g1.TryBegin());
            Assert.False(g1.TryCancel());
            Assert.False(g1.TryBegin());
            Assert.Equal(WorkItemStatus.Started, g1.Status);

            var g2 = new WorkItemGate<int>();
            Assert.True(g2.TryCancel());
            Assert.False(g2.TryBegin());
            Assert.False(g2.TryCancel());
            Assert.Equal(WorkItemStatus.Cancelled, g2.Status);
        }

        [Fact]
        public async Task StartVersusCancel_IsAtomicUnderConcurrentRace()
        {
            const int iterations = 1000;
            int startedWins = 0;
            int cancelledWins = 0;

            for (int i = 0; i < iterations; i++)
            {
                var gate = new WorkItemGate<string>();
                bool beginWon = false;
                bool cancelWon = false;
                using (var barrier = new Barrier(2))
                {
                    var t1 = Task.Run(() =>
                    {
                        barrier.SignalAndWait();
                        beginWon = gate.TryBegin();
                    });
                    var t2 = Task.Run(() =>
                    {
                        barrier.SignalAndWait();
                        cancelWon = gate.TryCancel();
                    });
                    await Task.WhenAll(t1, t2);
                }

                // Strictly one of TryBegin or TryCancel must succeed — never both, never neither.
                Assert.True(beginWon ^ cancelWon, $"Iteration {i}: beginWon={beginWon}, cancelWon={cancelWon}");
                if (beginWon)
                {
                    Assert.Equal(WorkItemStatus.Started, gate.Status);
                    startedWins++;
                }
                else
                {
                    Assert.Equal(WorkItemStatus.Cancelled, gate.Status);
                    cancelledWins++;
                }
            }

            Assert.Equal(iterations, startedWins + cancelledWins);
        }

        [Fact]
        public async Task WaitAsync_VersusTryBegin_RaceNeverDropsStartedWorkOrRunsCancelledWork()
        {
            const int iterations = 200;

            for (int i = 0; i < iterations; i++)
            {
                var gate = new WorkItemGate<ExecutionOutcome>();
                int workerExecuted = 0;

                var waitTask = gate.WaitAsync(startTimeoutMs: 1, ExecutionOutcome.StartTimeout);
                var workerTask = Task.Run(async () =>
                {
                    if (i % 3 == 0) await Task.Delay(1);
                    if (gate.TryBegin())
                    {
                        Interlocked.Increment(ref workerExecuted);
                        await Task.Delay(2);
                        gate.TryComplete(new ExecutionOutcome { Ok = true });
                    }
                });

                var outcome = await waitTask;
                await workerTask;

                if (outcome.Ok)
                {
                    Assert.Equal(1, workerExecuted);
                    Assert.Equal(WorkItemStatus.Started, gate.Status);
                }
                else
                {
                    Assert.Equal("REVIT_UI_TIMEOUT", outcome.ErrorCode);
                    Assert.Equal(0, workerExecuted);
                    Assert.Equal(WorkItemStatus.Cancelled, gate.Status);
                }
            }
        }
    }
}
