using System;
using System.Collections.Generic;
using System.Reflection;
using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using RevitApp = Autodesk.Revit.ApplicationServices.Application;
using Autodesk.Revit.DB;
using Autodesk.Revit.DB.Events;
using Autodesk.Revit.UI;
using Autodesk.Revit.UI.Events;

namespace Bimplot.RevitBridge
{
    /// <summary>
    /// Standalone Read-Only Revit ExternalApplication for bimplot ({arch++}).
    /// Registers a single crisp button on the `{arch++}` ribbon tab and runs a lightweight Named Pipe export bridge.
    /// </summary>
    public sealed class App : IExternalApplication
    {
        private InstanceRegistry _registry;
        private RevitExecutor _executor;
        private PipeServer _pipeServer;
        private ExternalEvent _externalEvent;

        public Result OnStartup(UIControlledApplication application)
        {
            _registry = new InstanceRegistry();
            try
            {
                var ctrl = application.ControlledApplication;
                _registry.SetRevitInfo(ctrl.VersionNumber, ctrl.VersionBuild, ctrl.VersionName);

                RegisterRibbon(application);

                _executor = new RevitExecutor(_registry);
                _externalEvent = ExternalEvent.Create(_executor);
                _executor.AttachExternalEvent(_externalEvent);

                ctrl.ApplicationInitialized += OnApplicationInitialized;
                ctrl.DocumentOpened += OnDocumentChanged;
                ctrl.DocumentCreated += OnDocumentChanged;
                ctrl.DocumentClosed += OnDocumentClosed;
                ctrl.DocumentSaved += OnDocumentChanged;
                ctrl.DocumentSavedAs += OnDocumentChanged;
                application.ViewActivated += OnViewActivated;
                application.DialogBoxShowing += _executor.OnDialogBoxShowing;

                _pipeServer = new PipeServer(_registry, _executor);
                _pipeServer.Start();

                _registry.Log($"OnStartup complete (Revit {ctrl.VersionNumber})");
                return Result.Succeeded;
            }
            catch (Exception ex)
            {
                _registry.Log("FATAL OnStartup: " + ex);
                return Result.Failed;
            }
        }

        public Result OnShutdown(UIControlledApplication application)
        {
            try
            {
                var ctrl = application.ControlledApplication;
                ctrl.ApplicationInitialized -= OnApplicationInitialized;
                ctrl.DocumentOpened -= OnDocumentChanged;
                ctrl.DocumentCreated -= OnDocumentChanged;
                ctrl.DocumentClosed -= OnDocumentClosed;
                ctrl.DocumentSaved -= OnDocumentChanged;
                ctrl.DocumentSavedAs -= OnDocumentChanged;
                application.ViewActivated -= OnViewActivated;
                if (_executor != null) application.DialogBoxShowing -= _executor.OnDialogBoxShowing;
                _pipeServer?.Dispose();
                _externalEvent?.Dispose();
                _registry?.Cleanup();
            }
            catch { }
            return Result.Succeeded;
        }

        private static void RegisterRibbon(UIControlledApplication application)
        {
            const string tabName = "{arch++}";
            try { application.CreateRibbonTab(tabName); }
            catch { /* tab may already exist from another {arch++} tool */ }

            RibbonPanel panel = null;
            foreach (var p in application.GetRibbonPanels(tabName))
            {
                if (string.Equals(p.Name, "Export", StringComparison.OrdinalIgnoreCase))
                {
                    panel = p;
                    break;
                }
            }
            if (panel == null)
                panel = application.CreateRibbonPanel(tabName, "Export");

            const string btnName = "ArchPP_Bimplot_Launch";
            foreach (var existing in panel.GetItems())
            {
                if (string.Equals(existing.Name, btnName, StringComparison.OrdinalIgnoreCase))
                    return;
            }

            string asmPath = Assembly.GetExecutingAssembly().Location;
            var btnData = new PushButtonData(
                btnName,
                "bimplot",
                asmPath,
                typeof(LaunchCommand).FullName)
            {
                ToolTip = "Batch export sheets, views, IFC, and schedules with bimplot ({arch++}).",
                LargeImage = CreateIcon(32),
                Image = CreateIcon(16)
            };
            panel.AddItem(btnData);
        }

        private static ImageSource CreateIcon(int size)
        {
            var dv = new DrawingVisual();
            using (var dc = dv.RenderOpen())
            {
                dc.PushTransform(new ScaleTransform(size / 128.0, size / 128.0));

                var bg = new SolidColorBrush(System.Windows.Media.Color.FromRgb(11, 11, 14));
                var borderPen = new Pen(new SolidColorBrush(System.Windows.Media.Color.FromRgb(39, 39, 47)), 2.0);
                var fg = new SolidColorBrush(System.Windows.Media.Color.FromRgb(244, 244, 246));
                var sheetFill = new SolidColorBrush(System.Windows.Media.Color.FromRgb(24, 24, 31));
                var muted = new SolidColorBrush(System.Windows.Media.Color.FromRgb(133, 133, 146));

                dc.DrawRoundedRectangle(bg, borderPen, new Rect(4, 4, 120, 120), 22, 22);

                var bracePen = new Pen(fg, 5.5)
                {
                    StartLineCap = PenLineCap.Square,
                    EndLineCap = PenLineCap.Square,
                    LineJoin = PenLineJoin.Round
                };
                dc.DrawGeometry(null, bracePen, Geometry.Parse("M36 28C29 28 27 32 27 38V54C27 59 24 63 19 64C24 65 27 69 27 74V90C27 96 29 100 36 100"));
                dc.DrawGeometry(null, bracePen, Geometry.Parse("M92 28C99 28 101 32 101 38V54C101 59 104 63 109 64C104 65 101 69 101 74V90C101 96 99 100 92 100"));

                var sheetPen = new Pen(fg, 3.5) { LineJoin = PenLineJoin.Miter };
                dc.DrawGeometry(sheetFill, sheetPen, Geometry.Parse("M45 34H72L83 45V94H45V34Z"));
                dc.DrawGeometry(null, new Pen(fg, 3.2), Geometry.Parse("M71 34V46H83"));

                var linePen = new Pen(muted, 3.0)
                {
                    StartLineCap = PenLineCap.Square,
                    EndLineCap = PenLineCap.Square
                };
                dc.DrawGeometry(null, linePen, Geometry.Parse("M53 56H74M53 66H68"));
                dc.DrawRectangle(fg, null, new Rect(53, 76, 22, 9));

                dc.Pop();
            }
            var rtb = new RenderTargetBitmap(size, size, 96, 96, PixelFormats.Pbgra32);
            rtb.Render(dv);
            rtb.Freeze();
            return rtb;
        }

        private void OnApplicationInitialized(object sender, ApplicationInitializedEventArgs e)
        {
            _registry.SetInitialized(true);
            if (sender is RevitApp app) RefreshDocs(app, null);
        }

        private void OnDocumentChanged(object sender, RevitAPIPostDocEventArgs e)
        {
            if (e?.Document?.Application != null) RefreshDocs(e.Document.Application, e.Document.Title);
        }

        private void OnDocumentClosed(object sender, DocumentClosedEventArgs e)
        {
            if (sender is RevitApp app) RefreshDocs(app, null);
        }

        private void OnViewActivated(object sender, ViewActivatedEventArgs e)
        {
            if (e?.CurrentActiveView?.Document?.Application != null)
                RefreshDocs(e.CurrentActiveView.Document.Application, e.CurrentActiveView.Document.Title);
        }

        private void RefreshDocs(RevitApp app, string activeOverride)
        {
            var names = new List<string>();
            foreach (Document d in app.Documents)
                if (d != null && !string.IsNullOrEmpty(d.Title)) names.Add(d.Title);
            string active = activeOverride ?? (names.Count > 0 ? names[0] : null);
            _registry.UpdateDocuments(active, names);
        }
    }
}
