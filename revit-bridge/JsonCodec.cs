using System;
using System.Collections;
using System.Collections.Generic;
#if NET8_0_OR_GREATER
using System.Text.Encodings.Web;
using System.Text.Json;
#else
using System.Web.Script.Serialization;
#endif

namespace Bimplot.RevitBridge
{
    /// <summary>
    /// Zero-dependency JSON codec supporting both .NET Framework 4.8 (Revit 2024)
    /// and .NET 8 (Revit 2025/2026) without external NuGet runtime assemblies.
    /// </summary>
    internal static class JsonCodec
    {
#if NET8_0_OR_GREATER
        private static readonly JsonSerializerOptions CompactOptions = new JsonSerializerOptions
        {
            WriteIndented = false,
            Encoder = JavaScriptEncoder.UnsafeRelaxedJsonEscaping
        };

        public static string Serialize(object value) => JsonSerializer.Serialize(value, CompactOptions);

        public static Dictionary<string, object> DeserializeObject(string json)
        {
            if (string.IsNullOrWhiteSpace(json))
                return new Dictionary<string, object>(StringComparer.Ordinal);
            using (var doc = JsonDocument.Parse(json))
            {
                if (doc.RootElement.ValueKind != JsonValueKind.Object)
                    throw new FormatException("JSON root must be an object.");
                return (Dictionary<string, object>)ConvertElement(doc.RootElement);
            }
        }

        private static object ConvertElement(JsonElement el)
        {
            switch (el.ValueKind)
            {
                case JsonValueKind.Object:
                    var dict = new Dictionary<string, object>(StringComparer.Ordinal);
                    foreach (var prop in el.EnumerateObject())
                        dict[prop.Name] = ConvertElement(prop.Value);
                    return dict;
                case JsonValueKind.Array:
                    var list = new List<object>();
                    foreach (var item in el.EnumerateArray())
                        list.Add(ConvertElement(item));
                    return list;
                case JsonValueKind.String: return el.GetString();
                case JsonValueKind.Number:
                    if (el.TryGetInt64(out var l)) return l;
                    return el.GetDouble();
                case JsonValueKind.True: return true;
                case JsonValueKind.False: return false;
                default: return null;
            }
        }
#else
        private static JavaScriptSerializer CreateSerializer() =>
            new JavaScriptSerializer { MaxJsonLength = int.MaxValue, RecursionLimit = 128 };

        public static string Serialize(object value) => CreateSerializer().Serialize(value);

        public static Dictionary<string, object> DeserializeObject(string json)
        {
            if (string.IsNullOrWhiteSpace(json))
                return new Dictionary<string, object>(StringComparer.Ordinal);
            var raw = CreateSerializer().DeserializeObject(json);
            if (!(raw is IDictionary dict))
                throw new FormatException("JSON root must be an object.");
            return NormalizeDictionary(dict);
        }

        private static Dictionary<string, object> NormalizeDictionary(IDictionary raw)
        {
            var result = new Dictionary<string, object>(StringComparer.Ordinal);
            foreach (DictionaryEntry entry in raw)
                result[Convert.ToString(entry.Key) ?? string.Empty] = NormalizeValue(entry.Value);
            return result;
        }

        private static object NormalizeValue(object value)
        {
            if (value == null) return null;
            if (value is IDictionary dict) return NormalizeDictionary(dict);
            if (value is IList list)
            {
                var outList = new List<object>(list.Count);
                foreach (var item in list) outList.Add(NormalizeValue(item));
                return outList;
            }
            return value;
        }
#endif

        public static string GetString(Dictionary<string, object> obj, string key, string fallback = null)
        {
            if (obj == null || !obj.TryGetValue(key, out var val) || val == null) return fallback;
            return Convert.ToString(val) ?? fallback;
        }

        public static bool GetBool(Dictionary<string, object> obj, string key, bool fallback = false)
        {
            if (obj == null || !obj.TryGetValue(key, out var val) || val == null) return fallback;
            if (val is bool b) return b;
            if (bool.TryParse(Convert.ToString(val), out var parsed)) return parsed;
            return fallback;
        }

        public static int GetInt(Dictionary<string, object> obj, string key, int fallback = 0)
        {
            if (obj == null || !obj.TryGetValue(key, out var val) || val == null) return fallback;
            try { return Convert.ToInt32(val); } catch { return fallback; }
        }

        public static Dictionary<string, object> GetObject(Dictionary<string, object> obj, string key)
        {
            if (obj == null || !obj.TryGetValue(key, out var val)) return null;
            return val as Dictionary<string, object>;
        }

        public static List<object> GetList(Dictionary<string, object> obj, string key)
        {
            if (obj == null || !obj.TryGetValue(key, out var val)) return null;
            if (val is List<object> list) return list;
            if (val is IList anyList)
            {
                var copy = new List<object>(anyList.Count);
                foreach (var item in anyList) copy.Add(item);
                return copy;
            }
            return null;
        }
    }
}
