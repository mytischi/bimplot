using System;
using System.Collections.Generic;

namespace Bimplot.RevitBridge
{
    /// <summary>
    /// Thread-safe, Revit-free cancellation handle for one queued or running export.
    /// Disposing always removes the export_id from its registry.
    /// </summary>
    internal sealed class ExportCancellationHandle : IDisposable
    {
        public static readonly ExportCancellationHandle None = new ExportCancellationHandle();

        private readonly ExportCancellationRegistry _registry;
        private readonly object _sync = new object();
        private bool _cancelled;
        private bool _disposed;
        private Action _cancelQueued;

        public string ExportId { get; }

        public bool IsTracked => _registry != null;

        public bool IsCancelled
        {
            get
            {
                if (_registry == null)
                    return false;
                lock (_sync)
                    return _cancelled;
            }
        }

        private ExportCancellationHandle()
        {
            _registry = null;
            ExportId = string.Empty;
        }

        internal ExportCancellationHandle(ExportCancellationRegistry registry, string exportId)
        {
            _registry = registry ?? throw new ArgumentNullException(nameof(registry));
            ExportId = exportId;
        }

        /// <summary>
        /// Links a queued WorkItemGate so cancelling while queued transitions the gate to Cancelled
        /// and prevents it from starting later. If already cancelled, invokes immediately.
        /// </summary>
        public void AttachGate<TResult>(WorkItemGate<TResult> gate, Func<TResult> cancelledResultFactory)
        {
            if (_registry == null || gate == null)
                return;
            if (cancelledResultFactory == null)
                throw new ArgumentNullException(nameof(cancelledResultFactory));

            Action cancelAction = () => gate.TryCancel(cancelledResultFactory());
            bool invokeNow;
            lock (_sync)
            {
                if (_disposed)
                    return;
                if (_cancelled)
                {
                    invokeNow = true;
                }
                else
                {
                    _cancelQueued = cancelAction;
                    invokeNow = false;
                }
            }

            if (invokeNow)
                cancelAction();
        }

        internal bool RequestCancel()
        {
            if (_registry == null)
                return false;

            Action toInvoke;
            lock (_sync)
            {
                if (_disposed)
                    return false;
                _cancelled = true;
                toInvoke = _cancelQueued;
                _cancelQueued = null;
            }

            toInvoke?.Invoke();
            return true;
        }

        public void Dispose()
        {
            if (_registry == null)
                return;

            lock (_sync)
            {
                if (_disposed)
                    return;
                _disposed = true;
                _cancelQueued = null;
            }

            _registry.Unregister(ExportId, this);
        }
    }

    /// <summary>
    /// Thread-safe, Revit-free registry of active exports keyed by export_id.
    /// </summary>
    internal sealed class ExportCancellationRegistry
    {
        private readonly object _sync = new object();
        private readonly Dictionary<string, ExportCancellationHandle> _active =
            new Dictionary<string, ExportCancellationHandle>(StringComparer.Ordinal);

        public int ActiveCount
        {
            get
            {
                lock (_sync)
                    return _active.Count;
            }
        }

        public bool TryRegister(string exportId, out ExportCancellationHandle handle)
        {
            string trimmed = (exportId ?? string.Empty).Trim();
            if (trimmed.Length == 0)
            {
                handle = ExportCancellationHandle.None;
                return true;
            }

            lock (_sync)
            {
                if (_active.ContainsKey(trimmed))
                {
                    handle = null;
                    return false;
                }

                handle = new ExportCancellationHandle(this, trimmed);
                _active[trimmed] = handle;
                return true;
            }
        }

        public bool Cancel(string exportId)
        {
            string trimmed = (exportId ?? string.Empty).Trim();
            if (trimmed.Length == 0)
                return false;

            ExportCancellationHandle handle;
            lock (_sync)
            {
                if (!_active.TryGetValue(trimmed, out handle))
                    return false;
            }

            return handle.RequestCancel();
        }

        internal void Unregister(string exportId, ExportCancellationHandle expected)
        {
            lock (_sync)
            {
                if (_active.TryGetValue(exportId, out var current) && ReferenceEquals(current, expected))
                    _active.Remove(exportId);
            }
        }
    }
}
