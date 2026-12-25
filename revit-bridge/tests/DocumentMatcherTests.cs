using System.Collections.Generic;
using Xunit;

namespace Bimplot.RevitBridge.Tests
{
    public sealed class DocumentMatcherTests
    {
        [Fact]
        public void Matches_ComparesPathsCaseInsensitively_WhenBothNonEmpty()
        {
            Assert.True(DocumentMatcher.Matches(
                "Tower_v1", @"C:\Projects\Tower\Model.rvt",
                "Tower_v1", @"c:\projects\tower\model.rvt"));

            Assert.True(DocumentMatcher.Matches(
                "OldTitle", "C:/Projects/Tower/Model.rvt",
                "NewTitle", @"C:\Projects\Tower\Model.rvt"));
        }

        [Fact]
        public void Matches_FailsWhenPathsDiffer_EvenIfTitlesMatch()
        {
            Assert.False(DocumentMatcher.Matches(
                "Model", @"C:\Projects\A\Model.rvt",
                "Model", @"C:\Projects\B\Model.rvt"));
        }

        [Fact]
        public void Matches_FallsBackToTitles_WhenEitherPathIsEmpty()
        {
            Assert.True(DocumentMatcher.Matches("UnsavedModel", "", "UnsavedModel", ""));
            Assert.True(DocumentMatcher.Matches("UnsavedModel", "", "unsavedmodel", @"C:\Saved\UnsavedModel.rvt"));
            Assert.True(DocumentMatcher.Matches("ModelA", @"C:\ModelA.rvt", "ModelA", ""));

            Assert.False(DocumentMatcher.Matches("ModelA", "", "ModelB", ""));
            Assert.False(DocumentMatcher.Matches("ModelA", "", "ModelB", @"C:\ModelB.rvt"));
            Assert.False(DocumentMatcher.Matches("ModelA", @"C:\ModelA.rvt", "ModelB", ""));
        }

        [Fact]
        public void Matches_HandlesCloudAndRevitServerPathsCaseInsensitively()
        {
            Assert.True(DocumentMatcher.Matches(
                "Model", "RSN://revit-server/Folder/Model.rvt",
                "Model", "rsn://REVIT-SERVER/folder/model.rvt"));

            Assert.False(DocumentMatcher.Matches(
                "Model", "BIM 360://Hub/ProjectA/Model.rvt",
                "Model", "BIM 360://Hub/ProjectB/Model.rvt"));
        }

        [Fact]
        public void EnsureMatches_ThrowsNonRetryableDocumentChangedNamingBothDocuments()
        {
            var expected = new Dictionary<string, object>
            {
                ["title"] = "Building_A",
                ["path"] = @"C:\Work\Building_A.rvt"
            };

            var ex = Assert.Throws<BridgeErrorException>(() =>
                DocumentMatcher.EnsureMatches(expected, "Building_B", @"C:\Work\Building_B.rvt"));

            Assert.Equal("DOCUMENT_CHANGED", ex.Code);
            Assert.False(ex.Retryable);
            Assert.Contains("Building_A", ex.Message);
            Assert.Contains("Building_B", ex.Message);
        }

        [Fact]
        public void EnsureMatches_ThrowsDocumentChanged_WhenNoActiveDocument()
        {
            var expected = new Dictionary<string, object>
            {
                ["title"] = "Building_A",
                ["path"] = ""
            };

            var ex = Assert.Throws<BridgeErrorException>(() =>
                DocumentMatcher.EnsureMatches(expected, null, null, hasActiveDocument: false));

            Assert.Equal("DOCUMENT_CHANGED", ex.Code);
            Assert.False(ex.Retryable);
            Assert.Contains("Building_A", ex.Message);
        }

        [Fact]
        public void EnsureMatches_AllowsNullOrEmptyExpectation()
        {
            DocumentMatcher.EnsureMatches(null, "AnyDoc", @"C:\Any.rvt");
            DocumentMatcher.EnsureMatches(new Dictionary<string, object>(), "AnyDoc", @"C:\Any.rvt");
            DocumentMatcher.EnsureMatches(
                new Dictionary<string, object> { ["title"] = "", ["path"] = "" },
                "AnyDoc", @"C:\Any.rvt");
        }
    }
}
