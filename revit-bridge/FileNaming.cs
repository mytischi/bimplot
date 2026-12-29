using System;
using System.Collections.Generic;
using System.IO;
using System.IO.Compression;
using System.Linq;
using System.Text;
using System.Text.RegularExpressions;

namespace Bimplot.RevitBridge
{
    internal sealed class NamingDescriptor
    {
        public long Id { get; set; }
        public string Kind { get; set; } = "sheet";
        public string Number { get; set; } = string.Empty;
        public string Name { get; set; } = string.Empty;
        public string Section { get; set; } = string.Empty;
        public string Rev { get; set; } = string.Empty;
        public string LinkName { get; set; } = string.Empty;

        public bool IsSheet => string.Equals(Kind, "sheet", StringComparison.OrdinalIgnoreCase);
        public string SortPrimaryKey => IsSheet ? (Number ?? string.Empty) : (Name ?? string.Empty);
    }

    internal enum PathRenameReason
    {
        None = 0,
        InRunCollision = 1,
        ExistingFile = 2
    }

    /// <summary>
    /// Case-insensitive reservation set for destination paths within a single export run.
    /// Optionally treats existing files on disk as taken when an existence predicate is supplied.
    /// </summary>
    internal sealed class PathReserver
    {
        private readonly object _sync = new object();
        private readonly HashSet<string> _reserved = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        private readonly Func<string, bool> _existsOnDisk;

        public PathReserver(Func<string, bool> existsOnDisk = null)
        {
            _existsOnDisk = existsOnDisk;
        }

        private static string NormalizeKey(string path)
        {
            if (string.IsNullOrWhiteSpace(path))
                return string.Empty;
            if (Path.IsPathRooted(path))
            {
                try { return Path.GetFullPath(path); }
                catch { /* fall through */ }
            }
            return path.Replace('/', Path.DirectorySeparatorChar);
        }

        public bool IsReserved(string fullPath)
        {
            string key = NormalizeKey(fullPath);
            lock (_sync)
                return _reserved.Contains(key);
        }

        public bool TryReserveExact(string fullPath) => TryReserveExact(fullPath, out _);

        public bool TryReserveExact(string fullPath, out PathRenameReason conflict)
        {
            lock (_sync)
            {
                if (TryReserveCore(fullPath, out bool wasReserved, out bool existedOnDisk))
                {
                    conflict = PathRenameReason.None;
                    return true;
                }
                conflict = wasReserved
                    ? PathRenameReason.InRunCollision
                    : (existedOnDisk ? PathRenameReason.ExistingFile : PathRenameReason.None);
                return false;
            }
        }

        public string ReserveUnique(string directory, string stem, string extension, out bool renamed)
        {
            string path = ReserveUniqueWithReason(directory, stem, extension, out PathRenameReason reason);
            renamed = reason != PathRenameReason.None;
            return path;
        }

        public string ReserveUniqueWithReason(string directory, string stem, string extension, out PathRenameReason reason)
        {
            string safeStem = string.IsNullOrEmpty(stem) ? "export" : stem;
            string ext = string.IsNullOrEmpty(extension)
                ? string.Empty
                : (extension.StartsWith(".", StringComparison.Ordinal) ? extension : "." + extension);

            string candidate = string.IsNullOrEmpty(directory)
                ? safeStem + ext
                : Path.Combine(directory, safeStem + ext);

            lock (_sync)
            {
                if (TryReserveCore(candidate, out bool wasReserved, out _))
                {
                    reason = PathRenameReason.None;
                    return candidate;
                }

                bool hitReserved = wasReserved;
                int suffix = 2;
                while (true)
                {
                    string nextStem = $"{safeStem}_{suffix}";
                    candidate = string.IsNullOrEmpty(directory)
                        ? nextStem + ext
                        : Path.Combine(directory, nextStem + ext);

                    if (TryReserveCore(candidate, out wasReserved, out _))
                    {
                        reason = hitReserved ? PathRenameReason.InRunCollision : PathRenameReason.ExistingFile;
                        return candidate;
                    }

                    if (wasReserved)
                        hitReserved = true;
                    suffix++;
                }
            }
        }

        private bool TryReserveCore(string fullPath, out bool wasReserved, out bool existedOnDisk)
        {
            string key = NormalizeKey(fullPath);
            if (_reserved.Contains(key))
            {
                wasReserved = true;
                existedOnDisk = false;
                return false;
            }

            wasReserved = false;
            if (_existsOnDisk != null && _existsOnDisk(key))
            {
                existedOnDisk = true;
                return false;
            }

            existedOnDisk = false;
            _reserved.Add(key);
            return true;
        }
    }

    /// <summary>
    /// Pure, Revit-free naming, transliteration, natural sorting, and unique path reservation utilities.
    /// </summary>
    internal static class FileNaming
    {
        public static readonly Regex TokenRx = new Regex(@"\{([^{}]+)\}", RegexOptions.Compiled);
        private static readonly Regex NatChunkRx = new Regex(@"([0-9]+|[^0-9]+)", RegexOptions.Compiled);

        private static readonly char[] InvalidFileNameChars = BuildInvalidFileNameChars();

        private static readonly Dictionary<char, string> TranslitMap = new Dictionary<char, string>
        {
            ['А'] = "A", ['Б'] = "B", ['В'] = "V", ['Г'] = "G", ['Д'] = "D", ['Е'] = "E", ['Ё'] = "Yo",
            ['Ж'] = "Zh", ['З'] = "Z", ['И'] = "I", ['Й'] = "Y", ['К'] = "K", ['Л'] = "L", ['М'] = "M",
            ['Н'] = "N", ['О'] = "O", ['П'] = "P", ['Р'] = "R", ['С'] = "S", ['Т'] = "T", ['У'] = "U",
            ['Ф'] = "F", ['Х'] = "Kh", ['Ц'] = "Ts", ['Ч'] = "Ch", ['Ш'] = "Sh", ['Щ'] = "Shch",
            ['Ъ'] = "", ['Ы'] = "Y", ['Ь'] = "", ['Э'] = "E", ['Ю'] = "Yu", ['Я'] = "Ya",
            ['а'] = "a", ['б'] = "b", ['в'] = "v", ['г'] = "g", ['д'] = "d", ['е'] = "e", ['ё'] = "yo",
            ['ж'] = "zh", ['з'] = "z", ['и'] = "i", ['й'] = "y", ['к'] = "k", ['л'] = "l", ['м'] = "m",
            ['н'] = "n", ['о'] = "o", ['п'] = "p", ['р'] = "r", ['с'] = "s", ['т'] = "t", ['у'] = "u",
            ['ф'] = "f", ['х'] = "kh", ['ц'] = "ts", ['ч'] = "ch", ['ш'] = "sh", ['щ'] = "shch",
            ['ъ'] = "", ['ы'] = "y", ['ь'] = "", ['э'] = "e", ['ю'] = "yu", ['я'] = "ya"
        };

        private static char[] BuildInvalidFileNameChars()
        {
            var set = new HashSet<char>(Path.GetInvalidFileNameChars());
            foreach (char c in new[] { '\\', '/', ':', '*', '?', '"', '<', '>', '|' })
                set.Add(c);
            var arr = new char[set.Count];
            set.CopyTo(arr);
            return arr;
        }

        public static string Transliterate(string raw)
        {
            if (string.IsNullOrEmpty(raw))
                return string.Empty;
            var sb = new StringBuilder(raw.Length);
            foreach (char c in raw)
                sb.Append(TranslitMap.TryGetValue(c, out string r) ? r : c.ToString());
            return sb.ToString();
        }

        public static string SanitizeFileName(string raw, bool translit, string repl = "_")
        {
            string s = (raw ?? string.Empty).Trim();
            if (repl == null) repl = "_";
            if (translit)
                s = Transliterate(s);
            foreach (char inv in InvalidFileNameChars)
                s = s.Replace(inv.ToString(), repl);
            s = Regex.Replace(s, @"\s+", "_");
            s = Regex.Replace(s, @"_{2,}", "_").Trim('_', '.', ' ');
            return string.IsNullOrEmpty(s) ? "export" : s;
        }

        public static string ExpandTemplate(string template, Func<string, string> tokenResolver, bool translit, string sanitize = "_")
        {
            string expanded = TokenRx.Replace(template ?? "{Number}_{Name}", m =>
            {
                string key = m.Groups[1].Value.Trim();
                return tokenResolver(key) ?? string.Empty;
            });
            return SanitizeFileName(expanded, translit, sanitize);
        }

        public static int NaturalCompare(string a, string b)
        {
            var ca = NatChunkRx.Matches(a ?? string.Empty);
            var cb = NatChunkRx.Matches(b ?? string.Empty);
            int len = Math.Min(ca.Count, cb.Count);
            for (int i = 0; i < len; i++)
            {
                string sa = ca[i].Value;
                string sb = cb[i].Value;
                if (IsAsciiDigit(sa[0]) && IsAsciiDigit(sb[0]))
                {
                    int c = CompareDigitChunks(sa, sb);
                    if (c != 0) return c;
                }
                else
                {
                    int c = StringComparer.OrdinalIgnoreCase.Compare(sa, sb);
                    if (c != 0) return c;
                }
            }
            return ca.Count.CompareTo(cb.Count);
        }

        private static bool IsAsciiDigit(char c) => c >= '0' && c <= '9';

        private static int CompareDigitChunks(string a, string b)
        {
            string ta = a.TrimStart('0');
            string tb = b.TrimStart('0');
            int lenCmp = ta.Length.CompareTo(tb.Length);
            if (lenCmp != 0) return lenCmp;
            return string.CompareOrdinal(ta, tb);
        }

        /// <summary>
        /// Deterministic order: natural compare of primary key (sheet number or view name),
        /// then host document before linked documents, then link name, then element id.
        /// </summary>
        public static int CompareItemOrder(
            string primaryA, string linkA, long idA,
            string primaryB, string linkB, long idB)
        {
            int c = NaturalCompare(primaryA, primaryB);
            if (c != 0) return c;

            bool aIsLink = !string.IsNullOrEmpty(linkA);
            bool bIsLink = !string.IsNullOrEmpty(linkB);
            c = aIsLink.CompareTo(bIsLink);
            if (c != 0) return c;

            if (aIsLink)
            {
                c = NaturalCompare(linkA, linkB);
                if (c != 0) return c;
                c = StringComparer.Ordinal.Compare(linkA, linkB);
                if (c != 0) return c;
            }

            return idA.CompareTo(idB);
        }

        public static List<T> SortDeterministic<T>(
            IEnumerable<T> items,
            Func<T, string> primaryKeySelector,
            Func<T, string> linkNameSelector,
            Func<T, long> elementIdSelector)
        {
            var indexed = new List<(T Item, int OriginalIndex)>();
            int idx = 0;
            foreach (var item in items)
                indexed.Add((item, idx++));

            indexed.Sort((a, b) =>
            {
                int c = CompareItemOrder(
                    primaryKeySelector(a.Item), linkNameSelector(a.Item), elementIdSelector(a.Item),
                    primaryKeySelector(b.Item), linkNameSelector(b.Item), elementIdSelector(b.Item));
                return c != 0 ? c : a.OriginalIndex.CompareTo(b.OriginalIndex);
            });

            var result = new List<T>(indexed.Count);
            foreach (var pair in indexed)
                result.Add(pair.Item);
            return result;
        }

        public static string ResolveStandardToken(NamingDescriptor item, string key)
        {
            if (item == null || string.IsNullOrWhiteSpace(key))
                return string.Empty;

            switch (key.Trim().ToLowerInvariant())
            {
                case "number":
                case "sheet number":
                case "sheet_number":
                    return item.IsSheet ? (item.Number ?? string.Empty) : (item.Name ?? string.Empty);
                case "name":
                case "sheet name":
                case "sheet_name":
                case "view name":
                    return item.Name ?? string.Empty;
                case "section":
                    return item.IsSheet ? (item.Section ?? string.Empty) : string.Empty;
                case "rev":
                case "revision":
                case "current revision":
                    return item.IsSheet ? (item.Rev ?? string.Empty) : string.Empty;
                default:
                    return string.Empty;
            }
        }

        /// <summary>
        /// Assigns unique file stems in the deterministic sort order, returning results in original input order.
        /// </summary>
        public static string[] AssignUniqueStems(
            IReadOnlyList<NamingDescriptor> items,
            string template,
            bool transliterate,
            string sanitizeReplacement = "_")
        {
            var results = new string[items.Count];
            var pairs = new List<(NamingDescriptor Item, int Index)>(items.Count);
            for (int i = 0; i < items.Count; i++)
                pairs.Add((items[i], i));

            var sorted = SortDeterministic(
                pairs,
                p => p.Item.SortPrimaryKey,
                p => p.Item.LinkName,
                p => p.Item.Id);

            var reserver = new PathReserver();
            foreach (var pair in sorted)
            {
                string stem = ExpandTemplate(
                    template,
                    key => ResolveStandardToken(pair.Item, key),
                    transliterate,
                    sanitizeReplacement);
                results[pair.Index] = reserver.ReserveUnique(string.Empty, stem, string.Empty, out _);
            }

            return results;
        }

        /// <summary>
        /// The sheet or view itself among the files of one DWG export. Its xrefs are named
        /// "&lt;stem&gt;-...", and an xref is often larger than the sheet, so size says nothing.
        /// </summary>
        public static string PickMainDwg(IReadOnlyList<string> files, string stem)
        {
            string shortest = null;
            foreach (string file in files)
            {
                string name = Path.GetFileNameWithoutExtension(file);
                if (string.Equals(name, stem, StringComparison.OrdinalIgnoreCase))
                    return file;
                if (shortest == null || name.Length < Path.GetFileNameWithoutExtension(shortest).Length)
                    shortest = file;
            }
            return shortest;
        }

        /// <summary>Everything Revit writes beside a DWG except drawings and plot settings.</summary>
        public static bool IsDwgLinkedImage(string file)
        {
            string ext = Path.GetExtension(file);
            return !string.Equals(ext, ".dwg", StringComparison.OrdinalIgnoreCase)
                && !string.Equals(ext, ".pcp", StringComparison.OrdinalIgnoreCase);
        }

        public static bool SameContent(string a, string b)
        {
            var fa = new FileInfo(a);
            var fb = new FileInfo(b);
            return fa.Exists && fb.Exists && fa.Length == fb.Length
                && File.ReadAllBytes(a).SequenceEqual(File.ReadAllBytes(b));
        }

        public static string ResolveZipPath(
            string outDir,
            bool renameOnConflict,
            Func<string, bool> existsOnDisk,
            out bool renamed)
        {
            string trimmed = (outDir ?? string.Empty).TrimEnd('\\', '/');
            string dir = trimmed;
            if (dir.Length == 2 && dir[1] == ':')
                dir += Path.DirectorySeparatorChar;
            else if (string.IsNullOrEmpty(dir))
                dir = outDir ?? string.Empty;

            string stem = Path.GetFileName(trimmed);
            if (string.IsNullOrEmpty(stem))
                stem = "export";

            if (!renameOnConflict)
            {
                renamed = false;
                return string.IsNullOrEmpty(dir) ? stem + ".zip" : Path.Combine(dir, stem + ".zip");
            }

            var reserver = new PathReserver(existsOnDisk);
            return reserver.ReserveUnique(dir, stem, ".zip", out renamed);
        }

        public static string RelativeZipEntryName(string rootDir, string filePath)
        {
            string normRoot = (rootDir ?? string.Empty).Replace('/', '\\').TrimEnd('\\');
            string normFile = (filePath ?? string.Empty).Replace('/', '\\');
            if (!string.IsNullOrEmpty(normRoot)
                && normFile.Length > normRoot.Length
                && normFile.StartsWith(normRoot, StringComparison.OrdinalIgnoreCase)
                && normFile[normRoot.Length] == '\\')
            {
                string rel = normFile.Substring(normRoot.Length + 1).TrimStart('\\').Replace('\\', '/');
                if (!string.IsNullOrEmpty(rel))
                    return rel;
            }
            string name = Path.GetFileName(normFile);
            return string.IsNullOrEmpty(name) ? "file" : name;
        }

        public static void CreateZipFromFiles(string rootDir, IEnumerable<string> filePaths, string destZip)
        {
            string destDir = Path.GetDirectoryName(destZip);
            if (!string.IsNullOrEmpty(destDir))
                Directory.CreateDirectory(destDir);

            string destFull = Path.GetFullPath(destZip);
            string tempZip = Path.Combine(
                string.IsNullOrEmpty(destDir) ? "." : destDir,
                $".{Path.GetFileName(destZip)}.{Guid.NewGuid():N}.tmp");

            try
            {
                var seenEntries = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
                using (var archive = ZipFile.Open(tempZip, ZipArchiveMode.Create))
                {
                    foreach (string fp in filePaths)
                    {
                        if (string.IsNullOrWhiteSpace(fp) || !File.Exists(fp))
                            continue;
                        if (string.Equals(Path.GetFullPath(fp), destFull, StringComparison.OrdinalIgnoreCase))
                            continue;
                        string entryName = RelativeZipEntryName(rootDir, fp);
                        if (!seenEntries.Add(entryName))
                            continue;
                        archive.CreateEntryFromFile(fp, entryName, CompressionLevel.Optimal);
                    }
                }

                if (File.Exists(destZip))
                    File.Delete(destZip);
                File.Move(tempZip, destZip);
            }
            catch
            {
                try { if (File.Exists(tempZip)) File.Delete(tempZip); } catch { }
                throw;
            }
        }
    }
}
