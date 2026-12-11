using System;
using System.Collections.Generic;
using System.Globalization;
using System.Text;

namespace Game.Starter
{
    /// <summary>
    /// A small, bounded JSON reader/writer used by <see cref="SaveService"/> to migrate old saves
    /// before JsonUtility sees them. Objects are <see cref="Obj"/>, arrays <c>List&lt;object&gt;</c>,
    /// numbers <c>long</c> (integers) or <c>double</c>, plus <c>string</c>, <c>bool</c> and <c>null</c>.
    /// Malformed input, nesting deeper than <see cref="MaxDepth"/> or more than
    /// <see cref="MaxElements"/> values throw <see cref="FormatException"/> — never a stack overflow.
    /// </summary>
    public static class SaveJson
    {
        public const int MaxDepth = 64;
        public const int MaxElements = 2000000;

        /// <summary>A JSON object with helpers for writing migrations.</summary>
        public sealed class Obj : Dictionary<string, object>
        {
            public Obj() : base(StringComparer.Ordinal)
            {
            }

            /// <summary>Moves a value to a new key (no-op when <paramref name="from"/> is absent).</summary>
            public bool Rename(string from, string to)
            {
                if (!TryGetValue(from, out object v)) return false;
                Remove(from);
                this[to] = v;
                return true;
            }

            /// <summary>Sets a value only when the key is absent.</summary>
            public void SetIfMissing(string key, object value)
            {
                if (!ContainsKey(key)) this[key] = value;
            }

            /// <summary>Replaces a value with <c>convert(old)</c> when the key exists.</summary>
            public void Map(string key, Func<object, object> convert)
            {
                if (TryGetValue(key, out object v)) this[key] = convert(v);
            }

            public Obj GetObj(string key) => TryGetValue(key, out object v) ? v as Obj : null;

            public List<object> GetList(string key) => TryGetValue(key, out object v) ? v as List<object> : null;

            /// <summary>The objects of an array field (non-objects are skipped).</summary>
            public IEnumerable<Obj> GetObjList(string key)
            {
                List<object> list = GetList(key);
                if (list == null) yield break;
                foreach (object o in list)
                {
                    if (o is Obj obj) yield return obj;
                }
            }

            public double GetDouble(string key, double fallback = 0)
            {
                if (!TryGetValue(key, out object v)) return fallback;
                return ToDouble(v, fallback);
            }

            public long GetLong(string key, long fallback = 0)
            {
                if (!TryGetValue(key, out object v)) return fallback;
                if (v is long l) return l;
                if (v is double d && !double.IsNaN(d) && !double.IsInfinity(d) && d >= long.MinValue && d <= long.MaxValue) return (long)d;
                return fallback;
            }

            public string GetString(string key, string fallback = null) => TryGetValue(key, out object v) && v is string s ? s : fallback;

            public bool GetBool(string key, bool fallback = false) => TryGetValue(key, out object v) && v is bool b ? b : fallback;
        }

        public static double ToDouble(object v, double fallback = 0)
        {
            if (v is long l) return l;
            if (v is double d) return d;
            if (v is bool b) return b ? 1 : 0;
            return fallback;
        }

        // ------------------------------------------------------------------ read

        public static object Parse(string json)
        {
            if (json == null) throw new FormatException("no JSON text");
            var r = new Reader(json);
            r.SkipWhitespace();
            object v = r.ReadValue(0);
            r.SkipWhitespace();
            if (r.Pos != json.Length) throw new FormatException($"unexpected text after the JSON value at {r.Pos}");
            return v;
        }

        /// <summary>Parses text whose root must be an object.</summary>
        public static Obj ParseObject(string json)
        {
            if (Parse(json) is Obj o) return o;
            throw new FormatException("the JSON root is not an object");
        }

        sealed class Reader
        {
            readonly string _s;
            int _elements;
            public int Pos;

            public Reader(string s)
            {
                _s = s;
            }

            public void SkipWhitespace()
            {
                while (Pos < _s.Length && (_s[Pos] == ' ' || _s[Pos] == '\t' || _s[Pos] == '\n' || _s[Pos] == '\r')) Pos++;
            }

            FormatException Error(string what) => new FormatException($"{what} at {Pos}");

            void Count()
            {
                if (++_elements > MaxElements) throw Error("too many JSON values");
            }

            public object ReadValue(int depth)
            {
                if (depth > MaxDepth) throw Error("JSON nests too deep");
                if (Pos >= _s.Length) throw Error("unexpected end of JSON");
                Count();
                char c = _s[Pos];
                switch (c)
                {
                    case '{':
                        return ReadObject(depth);
                    case '[':
                        return ReadArray(depth);
                    case '"':
                        return ReadString();
                    case 't':
                        Expect("true");
                        return true;
                    case 'f':
                        Expect("false");
                        return false;
                    case 'n':
                        Expect("null");
                        return null;
                    case 'N':
                        Expect("NaN");
                        return double.NaN;
                    case 'I':
                        Expect("Infinity");
                        return double.PositiveInfinity;
                    default:
                        if (c == '-' || (c >= '0' && c <= '9')) return ReadNumber();
                        throw Error($"unexpected character '{c}'");
                }
            }

            void Expect(string word)
            {
                if (string.CompareOrdinal(_s, Pos, word, 0, word.Length) != 0) throw Error("invalid literal");
                Pos += word.Length;
            }

            Obj ReadObject(int depth)
            {
                var o = new Obj();
                Pos++; // {
                SkipWhitespace();
                if (Pos < _s.Length && _s[Pos] == '}')
                {
                    Pos++;
                    return o;
                }
                while (true)
                {
                    SkipWhitespace();
                    if (Pos >= _s.Length || _s[Pos] != '"') throw Error("expected a property name");
                    string key = ReadString();
                    SkipWhitespace();
                    if (Pos >= _s.Length || _s[Pos] != ':') throw Error("expected ':'");
                    Pos++;
                    SkipWhitespace();
                    o[key] = ReadValue(depth + 1);
                    SkipWhitespace();
                    if (Pos >= _s.Length) throw Error("unterminated object");
                    if (_s[Pos] == ',')
                    {
                        Pos++;
                        continue;
                    }
                    if (_s[Pos] == '}')
                    {
                        Pos++;
                        return o;
                    }
                    throw Error("expected ',' or '}'");
                }
            }

            List<object> ReadArray(int depth)
            {
                var list = new List<object>();
                Pos++; // [
                SkipWhitespace();
                if (Pos < _s.Length && _s[Pos] == ']')
                {
                    Pos++;
                    return list;
                }
                while (true)
                {
                    SkipWhitespace();
                    list.Add(ReadValue(depth + 1));
                    SkipWhitespace();
                    if (Pos >= _s.Length) throw Error("unterminated array");
                    if (_s[Pos] == ',')
                    {
                        Pos++;
                        continue;
                    }
                    if (_s[Pos] == ']')
                    {
                        Pos++;
                        return list;
                    }
                    throw Error("expected ',' or ']'");
                }
            }

            string ReadString()
            {
                Pos++; // "
                var sb = new StringBuilder();
                while (true)
                {
                    if (Pos >= _s.Length) throw Error("unterminated string");
                    char c = _s[Pos++];
                    if (c == '"') return sb.ToString();
                    if (c != '\\')
                    {
                        sb.Append(c);
                        continue;
                    }
                    if (Pos >= _s.Length) throw Error("unterminated escape");
                    char e = _s[Pos++];
                    switch (e)
                    {
                        case '"': sb.Append('"'); break;
                        case '\\': sb.Append('\\'); break;
                        case '/': sb.Append('/'); break;
                        case 'b': sb.Append('\b'); break;
                        case 'f': sb.Append('\f'); break;
                        case 'n': sb.Append('\n'); break;
                        case 'r': sb.Append('\r'); break;
                        case 't': sb.Append('\t'); break;
                        case 'u':
                            if (Pos + 4 > _s.Length) throw Error("bad \\u escape");
                            if (!int.TryParse(_s.Substring(Pos, 4), NumberStyles.HexNumber, CultureInfo.InvariantCulture, out int code))
                                throw Error("bad \\u escape");
                            sb.Append((char)code);
                            Pos += 4;
                            break;
                        default:
                            throw Error("bad escape");
                    }
                }
            }

            object ReadNumber()
            {
                int start = Pos;
                if (_s[Pos] == '-')
                {
                    Pos++;
                    if (Pos < _s.Length && _s[Pos] == 'I')
                    {
                        Expect("Infinity");
                        return double.NegativeInfinity;
                    }
                }
                bool integer = true;
                while (Pos < _s.Length)
                {
                    char c = _s[Pos];
                    if (c >= '0' && c <= '9')
                    {
                        Pos++;
                    }
                    else if (c == '.' || c == 'e' || c == 'E' || c == '+' || c == '-')
                    {
                        integer = false;
                        Pos++;
                    }
                    else
                    {
                        break;
                    }
                }
                string text = _s.Substring(start, Pos - start);
                if (integer && long.TryParse(text, NumberStyles.AllowLeadingSign, CultureInfo.InvariantCulture, out long l)) return l;
                if (double.TryParse(text, NumberStyles.Float, CultureInfo.InvariantCulture, out double d)) return d;
                throw new FormatException($"bad number '{text}' at {start}");
            }
        }

        // ------------------------------------------------------------------ write

        public static string Write(object value)
        {
            var sb = new StringBuilder();
            WriteValue(sb, value, 0);
            return sb.ToString();
        }

        static void WriteValue(StringBuilder sb, object v, int depth)
        {
            if (depth > MaxDepth) throw new FormatException("JSON nests too deep");
            switch (v)
            {
                case null:
                    sb.Append("null");
                    return;
                case string s:
                    WriteString(sb, s);
                    return;
                case bool b:
                    sb.Append(b ? "true" : "false");
                    return;
                case long l:
                    sb.Append(l.ToString(CultureInfo.InvariantCulture));
                    return;
                case int i:
                    sb.Append(i.ToString(CultureInfo.InvariantCulture));
                    return;
                case double d:
                    WriteDouble(sb, d);
                    return;
                case float f:
                    WriteDouble(sb, f);
                    return;
                case IDictionary<string, object> o:
                {
                    sb.Append('{');
                    bool first = true;
                    foreach (KeyValuePair<string, object> kv in o)
                    {
                        if (!first) sb.Append(',');
                        first = false;
                        WriteString(sb, kv.Key);
                        sb.Append(':');
                        WriteValue(sb, kv.Value, depth + 1);
                    }
                    sb.Append('}');
                    return;
                }
                case System.Collections.IEnumerable list:
                {
                    sb.Append('[');
                    bool first = true;
                    foreach (object item in list)
                    {
                        if (!first) sb.Append(',');
                        first = false;
                        WriteValue(sb, item, depth + 1);
                    }
                    sb.Append(']');
                    return;
                }
                default:
                    if (v is IConvertible c)
                    {
                        WriteDouble(sb, c.ToDouble(CultureInfo.InvariantCulture));
                        return;
                    }
                    throw new FormatException("cannot write a " + v.GetType().Name + " as JSON");
            }
        }

        static void WriteDouble(StringBuilder sb, double d)
        {
            if (double.IsNaN(d)) sb.Append("NaN");
            else if (double.IsPositiveInfinity(d)) sb.Append("Infinity");
            else if (double.IsNegativeInfinity(d)) sb.Append("-Infinity");
            else sb.Append(d.ToString("R", CultureInfo.InvariantCulture));
        }

        static void WriteString(StringBuilder sb, string s)
        {
            sb.Append('"');
            foreach (char c in s)
            {
                switch (c)
                {
                    case '"': sb.Append("\\\""); break;
                    case '\\': sb.Append("\\\\"); break;
                    case '\n': sb.Append("\\n"); break;
                    case '\r': sb.Append("\\r"); break;
                    case '\t': sb.Append("\\t"); break;
                    case '\b': sb.Append("\\b"); break;
                    case '\f': sb.Append("\\f"); break;
                    default:
                        if (c < ' ') sb.Append("\\u").Append(((int)c).ToString("x4", CultureInfo.InvariantCulture));
                        else sb.Append(c);
                        break;
                }
            }
            sb.Append('"');
        }
    }
}
