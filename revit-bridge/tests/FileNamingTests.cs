using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text.Json;
using Xunit;

namespace Bimplot.RevitBridge.Tests
{
    public sealed class FileNamingTests
    {
        private sealed class FixtureCase
        {
            public string Name { get; set; }
            public string Template { get; set; }
            public bool Transliterate { get; set; }
            public List<FixtureItem> Items { get; set; }
            public List<string> Expected { get; set; }
        }

        private sealed class FixtureItem
        {
            public long Id { get; set; }
            public string Kind { get; set; }
            public string Number { get; set; }
            public string Name { get; set; }
            public string Section { get; set; }
            public string Rev { get; set; }
            public string Link { get; set; }
        }

        private static string LocateFixturePath()
        {
            var dir = new DirectoryInfo(AppContext.BaseDirectory);
            while (dir != null)
            {
                string candidate = Path.Combine(dir.FullName, "tests", "fixtures", "filenames.json");
                if (File.Exists(candidate))
                    return candidate;
                dir = dir.Parent;
            }
            throw new FileNotFoundException("Could not locate tests/fixtures/filenames.json from " + AppContext.BaseDirectory);
        }

        public static IEnumerable<object[]> FilenameFixtureCases()
        {
            string json = File.ReadAllText(LocateFixturePath());
            var opts = new JsonSerializerOptions { PropertyNameCaseInsensitive = true };
            var cases = JsonSerializer.Deserialize<List<FixtureCase>>(json, opts);
            Assert.NotNull(cases);
            Assert.NotEmpty(cases);
            foreach (var c in cases)
                yield return new object[] { c.Name, c.Template, c.Transliterate, c.Items, c.Expected };
        }

        [Theory]
        [MemberData(nameof(FilenameFixtureCases))]
        public void SharedFixture_MatchesAgreedFilenames(
            string caseName,
            string template,
            bool transliterate,
            object rawItems,
            object rawExpected)
        {
            var items = ((List<FixtureItem>)rawItems).Select(i => new NamingDescriptor
            {
                Id = i.Id,
                Kind = i.Kind ?? "sheet",
                Number = i.Number ?? string.Empty,
                Name = i.Name ?? string.Empty,
                Section = i.Section ?? string.Empty,
                Rev = i.Rev ?? string.Empty,
                LinkName = i.Link ?? string.Empty
            }).ToList();

            var expected = ((List<string>)rawExpected).ToArray();
            var actual = FileNaming.AssignUniqueStems(items, template, transliterate);

            Assert.True(
                expected.SequenceEqual(actual),
                $"Fixture '{caseName}' failed. Expected [{string.Join(", ", expected)}], got [{string.Join(", ", actual)}].");
        }

        [Fact]
        public void DeterministicSort_OrdersNaturalThenHostBeforeLinkThenLinkNameThenId()
        {
            var items = new List<NamingDescriptor>
            {
                new NamingDescriptor { Id = 1, Kind = "sheet", Number = "A-1", Name = "Linked10", LinkName = "Link10" },
                new NamingDescriptor { Id = 50, Kind = "sheet", Number = "A-1", Name = "Host50", LinkName = "" },
                new NamingDescriptor { Id = 2, Kind = "sheet", Number = "A-1", Name = "Linked2", LinkName = "Link2" },
                new NamingDescriptor { Id = 10, Kind = "sheet", Number = "A-1", Name = "Host10", LinkName = "" },
                new NamingDescriptor { Id = 3, Kind = "sheet", Number = "A-10", Name = "Sheet10", LinkName = "" },
                new NamingDescriptor { Id = 4, Kind = "sheet", Number = "A-2", Name = "Sheet2", LinkName = "" },
                new NamingDescriptor { Id = 1, Kind = "sheet", Number = "A-1", Name = "Linked2_Id1", LinkName = "Link2" }
            };

            var sorted = FileNaming.SortDeterministic(items, x => x.SortPrimaryKey, x => x.LinkName, x => x.Id);

            Assert.Equal(
                new[] { "Host10", "Host50", "Linked2_Id1", "Linked2", "Linked10", "Sheet2", "Sheet10" },
                sorted.Select(x => x.Name).ToArray());

            // Reversed input order must yield identical deterministic result
            items.Reverse();
            var sortedRev = FileNaming.SortDeterministic(items, x => x.SortPrimaryKey, x => x.LinkName, x => x.Id);
            Assert.Equal(sorted.Select(x => x.Name), sortedRev.Select(x => x.Name));
        }

        [Fact]
        public void PathReserver_AllowsSameStemAcrossDifferentFormats_AndDisambiguatesSameFormat()
        {
            var reserver = new PathReserver();
            string outDir = Path.Combine(Path.GetTempPath(), "bimplot_test_out");

            // Different extensions do not collide with each other
            string pdf = reserver.ReserveUnique(outDir, "Level_1", ".pdf", out bool pdfRenamed);
            string dwg = reserver.ReserveUnique(outDir, "Level_1", ".dwg", out bool dwgRenamed);
            string png = reserver.ReserveUnique(outDir, "Level_1", ".png", out bool pngRenamed);
            string ifc = reserver.ReserveUnique(outDir, "Level_1", ".ifc", out bool ifcRenamed);

            Assert.False(pdfRenamed);
            Assert.False(dwgRenamed);
            Assert.False(pngRenamed);
            Assert.False(ifcRenamed);
            Assert.Equal(Path.Combine(outDir, "Level_1.pdf"), pdf);
            Assert.Equal(Path.Combine(outDir, "Level_1.dwg"), dwg);
            Assert.Equal(Path.Combine(outDir, "Level_1.png"), png);
            Assert.Equal(Path.Combine(outDir, "Level_1.ifc"), ifc);

            // Combined PDF or second view PDF with same stem & case-insensitive path collides
            string combinedPdf = reserver.ReserveUnique(outDir, "LEVEL_1", ".PDF", out bool combinedRenamed);
            Assert.True(combinedRenamed);
            Assert.Equal(Path.Combine(outDir, "LEVEL_1_2.PDF"), combinedPdf);

            // Second DWG with same stem collides independently of PDF
            string dwg2 = reserver.ReserveUnique(outDir, "Level_1", ".dwg", out bool dwg2Renamed);
            Assert.True(dwg2Renamed);
            Assert.Equal(Path.Combine(outDir, "Level_1_2.dwg"), dwg2);

            // Different subfolder does not collide
            string subPdf = reserver.ReserveUnique(Path.Combine(outDir, "Sub"), "Level_1", ".pdf", out bool subRenamed);
            Assert.False(subRenamed);
            Assert.Equal(Path.Combine(outDir, "Sub", "Level_1.pdf"), subPdf);
        }

        [Fact]
        public void PathReserver_SkipsAlreadyTakenSuffixes()
        {
            var reserver = new PathReserver();
            string outDir = Path.Combine(Path.GetTempPath(), "bimplot_test_suffix");

            string p1 = reserver.ReserveUnique(outDir, "A", ".pdf", out bool r1);
            string p2 = reserver.ReserveUnique(outDir, "A_2", ".pdf", out bool r2);
            string p3 = reserver.ReserveUnique(outDir, "A", ".pdf", out bool r3);

            Assert.False(r1);
            Assert.False(r2);
            Assert.True(r3);
            Assert.Equal(Path.Combine(outDir, "A.pdf"), p1);
            Assert.Equal(Path.Combine(outDir, "A_2.pdf"), p2);
            Assert.Equal(Path.Combine(outDir, "A_3.pdf"), p3);
        }

        [Fact]
        public void PathReserver_DwgXrefProtection_DoesNotOverwriteMainOrEarlierXref()
        {
            var reserver = new PathReserver();
            string outDir = Path.Combine(Path.GetTempPath(), "bimplot_test_xref");

            // Main DWG reserved upfront
            string main1 = reserver.ReserveUnique(outDir, "Sheet_1", ".dwg", out _);
            string main2 = reserver.ReserveUnique(outDir, "out-Level_1", ".dwg", out _);

            // Xref colliding with a planned main DWG is rejected (case-insensitive)
            Assert.False(reserver.TryReserveExact(Path.Combine(outDir, "OUT-LEVEL_1.DWG")));
            Assert.False(reserver.TryReserveExact(main1));

            // First xref with a new name is accepted; duplicate xref from another sheet is rejected
            string xref = Path.Combine(outDir, "out-FloorPlan_L1.dwg");
            Assert.True(reserver.TryReserveExact(xref));
            Assert.False(reserver.TryReserveExact(Path.Combine(outDir, "OUT-FLOORPLAN_L1.dwg")));
            Assert.True(reserver.IsReserved(main2));
        }

        [Fact]
        public void PathReserver_IgnoresPreExistingFilesOnDiskFromPreviousRun()
        {
            string tempDir = Path.Combine(Path.GetTempPath(), "bimplot_stale_test_" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(tempDir);
            try
            {
                string existingFile = Path.Combine(tempDir, "Sheet_1.pdf");
                File.WriteAllText(existingFile, "old export");

                var reserver = new PathReserver();
                string reserved = reserver.ReserveUnique(tempDir, "Sheet_1", ".pdf", out bool renamed);
                Assert.False(renamed);
                Assert.Equal(existingFile, reserved);
            }
            finally
            {
                try { Directory.Delete(tempDir, true); } catch { }
            }
        }
    }
}
