using System;
using System.Collections.Generic;
using Newtonsoft.Json;
using Newtonsoft.Json.Linq;

namespace Studio.AgentBridge
{
    /// <summary>Typed accessors for command arguments with clear error messages.</summary>
    public static class CliArgs
    {
        static bool Missing(JToken t) => t == null || t.Type == JTokenType.Null || t.Type == JTokenType.Undefined;

        public static string Str(JObject args, string key, string fallback = null)
        {
            JToken t = args?[key];
            if (Missing(t)) return fallback;
            return t.Type == JTokenType.String ? (string)t : t.ToString(Formatting.None);
        }

        public static string RequireStr(JObject args, string key)
        {
            string s = Str(args, key);
            if (string.IsNullOrEmpty(s)) throw new CliException("missing required argument '" + key + "'");
            return s;
        }

        public static int Int(JObject args, string key, int fallback)
        {
            JToken t = args?[key];
            if (Missing(t)) return fallback;
            try
            {
                return t.ToObject<int>();
            }
            catch (Exception)
            {
                throw new CliException("argument '" + key + "' must be an integer");
            }
        }

        public static float Float(JObject args, string key, float fallback)
        {
            JToken t = args?[key];
            if (Missing(t)) return fallback;
            try
            {
                return t.ToObject<float>();
            }
            catch (Exception)
            {
                throw new CliException("argument '" + key + "' must be a number");
            }
        }

        public static bool Bool(JObject args, string key, bool fallback)
        {
            JToken t = args?[key];
            if (Missing(t)) return fallback;
            try
            {
                return t.ToObject<bool>();
            }
            catch (Exception)
            {
                throw new CliException("argument '" + key + "' must be a boolean");
            }
        }

        /// <summary>Accepts a JSON array of strings or a single string; returns null when absent.</summary>
        public static string[] StrArray(JObject args, string key)
        {
            JToken t = args?[key];
            if (Missing(t)) return null;
            if (t.Type == JTokenType.String) return new[] { (string)t };
            if (t is JArray arr)
            {
                var list = new List<string>();
                foreach (JToken item in arr)
                {
                    if (Missing(item)) continue;
                    list.Add(item.Type == JTokenType.String ? (string)item : item.ToString(Formatting.None));
                }
                return list.ToArray();
            }
            throw new CliException("argument '" + key + "' must be a string or an array of strings");
        }
    }

    /// <summary>Lenient JToken conversions used for persisted job state.</summary>
    internal static class JUtil
    {
        public static bool Bool(JToken t, bool fallback)
        {
            if (t == null || t.Type == JTokenType.Null) return fallback;
            try { return t.ToObject<bool>(); }
            catch (Exception) { return fallback; }
        }

        public static long Long(JToken t, long fallback)
        {
            if (t == null || t.Type == JTokenType.Null) return fallback;
            try { return t.ToObject<long>(); }
            catch (Exception) { return fallback; }
        }

        public static double Double(JToken t, double fallback)
        {
            if (t == null || t.Type == JTokenType.Null) return fallback;
            try { return t.ToObject<double>(); }
            catch (Exception) { return fallback; }
        }

        public static int Int(JToken t, int fallback)
        {
            if (t == null || t.Type == JTokenType.Null) return fallback;
            try { return t.ToObject<int>(); }
            catch (Exception) { return fallback; }
        }

        public static bool IsNull(JToken t) => t == null || t.Type == JTokenType.Null || t.Type == JTokenType.Undefined;
    }
}
