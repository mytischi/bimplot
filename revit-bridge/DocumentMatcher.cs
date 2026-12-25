using System;
using System.Collections.Generic;

namespace Bimplot.RevitBridge
{
    /// <summary>
    /// Compares an expected Revit document ({title, path}) against the active document.
    /// Compares paths case-insensitively when both are non-empty, otherwise compares titles.
    /// </summary>
    internal static class DocumentMatcher
    {
        public static bool Matches(
            string expectedTitle,
            string expectedPath,
            string actualTitle,
            string actualPath)
        {
            string expTitle = (expectedTitle ?? string.Empty).Trim();
            string expPath = (expectedPath ?? string.Empty).Trim();
            string actTitle = (actualTitle ?? string.Empty).Trim();
            string actPath = (actualPath ?? string.Empty).Trim();

            if (expTitle.Length == 0 && expPath.Length == 0)
                return true;

            if (expPath.Length > 0 && actPath.Length > 0)
                return string.Equals(NormalizePath(expPath), NormalizePath(actPath), StringComparison.OrdinalIgnoreCase);

            if (expTitle.Length > 0 || actTitle.Length > 0)
                return string.Equals(expTitle, actTitle, StringComparison.OrdinalIgnoreCase);

            return false;
        }

        public static void EnsureMatches(
            Dictionary<string, object> expectedDocObj,
            string actualTitle,
            string actualPath,
            bool hasActiveDocument = true)
        {
            if (expectedDocObj == null)
                return;

            string expTitle = (JsonCodec.GetString(expectedDocObj, "title", string.Empty) ?? string.Empty).Trim();
            string expPath = (JsonCodec.GetString(expectedDocObj, "path", string.Empty) ?? string.Empty).Trim();
            if (expTitle.Length == 0 && expPath.Length == 0)
                return;

            if (!hasActiveDocument)
            {
                string expLabel = FormatDocLabel(expTitle, expPath);
                throw new BridgeErrorException(
                    "DOCUMENT_CHANGED",
                    $"Active Revit document changed: expected '{expLabel}', but no document is currently active. Nothing was exported.",
                    retryable: false);
            }

            if (!Matches(expTitle, expPath, actualTitle, actualPath))
            {
                string expLabel = FormatDocLabel(expTitle, expPath);
                string actLabel = FormatDocLabel((actualTitle ?? string.Empty).Trim(), (actualPath ?? string.Empty).Trim());
                throw new BridgeErrorException(
                    "DOCUMENT_CHANGED",
                    $"Active Revit document changed: expected '{expLabel}', but active document is '{actLabel}'. Nothing was exported.",
                    retryable: false);
            }
        }

        public static string FormatDocLabel(string title, string path)
        {
            bool hasTitle = !string.IsNullOrWhiteSpace(title);
            bool hasPath = !string.IsNullOrWhiteSpace(path);
            if (hasTitle && hasPath) return $"{title} ({path})";
            if (hasTitle) return title;
            if (hasPath) return path;
            return "(unnamed document)";
        }

        private static string NormalizePath(string path)
        {
            if (path.IndexOf("://", StringComparison.Ordinal) >= 0)
                return path;
            return path.Replace('/', '\\');
        }
    }
}
