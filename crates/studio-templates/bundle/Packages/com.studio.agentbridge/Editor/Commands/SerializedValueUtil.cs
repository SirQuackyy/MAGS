using System;
using System.Collections.Generic;
using Newtonsoft.Json;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;

namespace Studio.AgentBridge
{
    /// <summary>
    /// Reads and writes serialized fields through <see cref="SerializedProperty"/> — the only
    /// sanctioned way for agents to change scenes, prefabs and assets (never YAML text).
    /// </summary>
    internal static class SerializedValueUtil
    {
        const int MaxValueDepth = 4;
        const int MaxArrayItems = 32;

        /// <summary>Resolves a JSON object reference ({path}|{guid}|{objectPath}|"Assets/...") for a field of the given type.</summary>
        public delegate UnityEngine.Object ReferenceResolver(JToken reference, Type fieldType);

        // ---------------------------------------------------------------- read

        public static JObject ReadAll(SerializedObject so)
        {
            var o = new JObject();
            SerializedProperty it = so.GetIterator();
            bool enterChildren = true;
            while (it.NextVisible(enterChildren))
            {
                enterChildren = false;
                if (it.propertyPath == "m_Script") continue;
                o[it.propertyPath] = Read(it, 0);
            }
            return o;
        }

        public static List<string> TopLevelPaths(SerializedObject so)
        {
            var list = new List<string>();
            SerializedProperty it = so.GetIterator();
            bool enterChildren = true;
            while (it.NextVisible(enterChildren))
            {
                enterChildren = false;
                if (it.propertyPath != "m_Script") list.Add(it.propertyPath);
            }
            return list;
        }

        public static JToken Read(SerializedProperty p, int depth)
        {
            switch (p.propertyType)
            {
                case SerializedPropertyType.Integer:
                    return p.longValue;
                case SerializedPropertyType.Boolean:
                    return p.boolValue;
                case SerializedPropertyType.Float:
                    return p.doubleValue;
                case SerializedPropertyType.String:
                    return p.stringValue;
                case SerializedPropertyType.Character:
                    return ((char)p.intValue).ToString();
                case SerializedPropertyType.LayerMask:
                case SerializedPropertyType.ArraySize:
                    return p.intValue;
                case SerializedPropertyType.Enum:
                {
                    int i = p.enumValueIndex;
                    string[] names = p.enumNames;
                    return i >= 0 && i < names.Length ? (JToken)names[i] : (JToken)p.intValue;
                }
                case SerializedPropertyType.Color:
                {
                    Color c = p.colorValue;
                    return Floats(c.r, c.g, c.b, c.a);
                }
                case SerializedPropertyType.ObjectReference:
                    return JsonValue.UnityObject(p.objectReferenceValue);
                case SerializedPropertyType.ExposedReference:
                    return JsonValue.UnityObject(p.exposedReferenceValue);
                case SerializedPropertyType.Vector2:
                    return Floats(p.vector2Value.x, p.vector2Value.y);
                case SerializedPropertyType.Vector3:
                    return Floats(p.vector3Value.x, p.vector3Value.y, p.vector3Value.z);
                case SerializedPropertyType.Vector4:
                    return Floats(p.vector4Value.x, p.vector4Value.y, p.vector4Value.z, p.vector4Value.w);
                case SerializedPropertyType.Quaternion:
                {
                    Quaternion q = p.quaternionValue;
                    return Floats(q.x, q.y, q.z, q.w);
                }
                case SerializedPropertyType.Rect:
                {
                    Rect r = p.rectValue;
                    return Floats(r.x, r.y, r.width, r.height);
                }
                case SerializedPropertyType.Bounds:
                {
                    Bounds b = p.boundsValue;
                    return new JObject { ["center"] = JsonValue.Vec(b.center), ["size"] = JsonValue.Vec(b.size) };
                }
                case SerializedPropertyType.Vector2Int:
                    return new JArray { p.vector2IntValue.x, p.vector2IntValue.y };
                case SerializedPropertyType.Vector3Int:
                    return new JArray { p.vector3IntValue.x, p.vector3IntValue.y, p.vector3IntValue.z };
                case SerializedPropertyType.RectInt:
                {
                    RectInt r = p.rectIntValue;
                    return new JArray { r.x, r.y, r.width, r.height };
                }
                case SerializedPropertyType.BoundsInt:
                {
                    BoundsInt b = p.boundsIntValue;
                    return new JObject
                    {
                        ["position"] = new JArray { b.position.x, b.position.y, b.position.z },
                        ["size"] = new JArray { b.size.x, b.size.y, b.size.z },
                    };
                }
                case SerializedPropertyType.AnimationCurve:
                {
                    AnimationCurve curve = p.animationCurveValue;
                    return new JObject { ["keys"] = curve != null ? curve.length : 0 };
                }
                case SerializedPropertyType.Gradient:
                    return "<Gradient>";
                case SerializedPropertyType.Hash128:
                    return p.hash128Value.ToString();
                case SerializedPropertyType.FixedBufferSize:
                    return p.fixedBufferSize;
            }

            if (depth >= MaxValueDepth) return "<...>";

            if (p.isArray)
            {
                var arr = new JArray();
                int n = p.arraySize;
                for (int i = 0; i < n && i < MaxArrayItems; i++) arr.Add(Read(p.GetArrayElementAtIndex(i), depth + 1));
                if (n > MaxArrayItems) arr.Add($"<{n - MaxArrayItems} more>");
                return arr;
            }

            var obj = new JObject();
            if (p.propertyType == SerializedPropertyType.ManagedReference)
                obj["$type"] = p.managedReferenceFullTypename;
            SerializedProperty child = p.Copy();
            SerializedProperty end = p.GetEndProperty();
            bool enter = true;
            while (child.NextVisible(enter) && !SerializedProperty.EqualContents(child, end))
            {
                enter = false;
                obj[child.name] = Read(child, depth + 1);
            }
            return obj;
        }

        static JArray Floats(params float[] values)
        {
            var a = new JArray();
            foreach (float f in values) a.Add(JsonValue.Round(f));
            return a;
        }

        // ---------------------------------------------------------------- write

        public static void Assign(SerializedProperty p, JToken v, ReferenceResolver resolver)
        {
            switch (p.propertyType)
            {
                case SerializedPropertyType.Integer:
                    p.longValue = Convert<long>(v, p);
                    return;
                case SerializedPropertyType.Boolean:
                    p.boolValue = Convert<bool>(v, p);
                    return;
                case SerializedPropertyType.Float:
                    p.doubleValue = Convert<double>(v, p);
                    return;
                case SerializedPropertyType.String:
                    p.stringValue = JUtil.IsNull(v) ? "" : (v.Type == JTokenType.String ? (string)v : v.ToString(Formatting.None));
                    return;
                case SerializedPropertyType.Character:
                {
                    string s = (string)v;
                    if (string.IsNullOrEmpty(s)) throw Bad(p, "a one-character string");
                    p.intValue = s[0];
                    return;
                }
                case SerializedPropertyType.ArraySize:
                    p.intValue = Convert<int>(v, p);
                    return;
                case SerializedPropertyType.LayerMask:
                    p.intValue = LayerMaskValue(v, p);
                    return;
                case SerializedPropertyType.Enum:
                    p.enumValueIndex = EnumIndex(v, p);
                    return;
                case SerializedPropertyType.Color:
                    p.colorValue = ColorValue(v, p);
                    return;
                case SerializedPropertyType.Vector2:
                {
                    float[] f = FloatArray(v, p, 2, "x", "y");
                    p.vector2Value = new Vector2(f[0], f[1]);
                    return;
                }
                case SerializedPropertyType.Vector3:
                {
                    float[] f = FloatArray(v, p, 3, "x", "y", "z");
                    p.vector3Value = new Vector3(f[0], f[1], f[2]);
                    return;
                }
                case SerializedPropertyType.Vector4:
                {
                    float[] f = FloatArray(v, p, 4, "x", "y", "z", "w");
                    p.vector4Value = new Vector4(f[0], f[1], f[2], f[3]);
                    return;
                }
                case SerializedPropertyType.Quaternion:
                {
                    if (v is JArray a && a.Count == 3)
                    {
                        p.quaternionValue = Quaternion.Euler(a[0].ToObject<float>(), a[1].ToObject<float>(), a[2].ToObject<float>());
                        return;
                    }
                    float[] f = FloatArray(v, p, 4, "x", "y", "z", "w");
                    p.quaternionValue = new Quaternion(f[0], f[1], f[2], f[3]);
                    return;
                }
                case SerializedPropertyType.Rect:
                {
                    float[] f = FloatArray(v, p, 4, "x", "y", "width", "height");
                    p.rectValue = new Rect(f[0], f[1], f[2], f[3]);
                    return;
                }
                case SerializedPropertyType.Vector2Int:
                {
                    float[] f = FloatArray(v, p, 2, "x", "y");
                    p.vector2IntValue = new Vector2Int(Mathf.RoundToInt(f[0]), Mathf.RoundToInt(f[1]));
                    return;
                }
                case SerializedPropertyType.Vector3Int:
                {
                    float[] f = FloatArray(v, p, 3, "x", "y", "z");
                    p.vector3IntValue = new Vector3Int(Mathf.RoundToInt(f[0]), Mathf.RoundToInt(f[1]), Mathf.RoundToInt(f[2]));
                    return;
                }
                case SerializedPropertyType.RectInt:
                {
                    float[] f = FloatArray(v, p, 4, "x", "y", "width", "height");
                    p.rectIntValue = new RectInt(Mathf.RoundToInt(f[0]), Mathf.RoundToInt(f[1]), Mathf.RoundToInt(f[2]), Mathf.RoundToInt(f[3]));
                    return;
                }
                case SerializedPropertyType.Bounds:
                {
                    if (!(v is JObject b)) throw Bad(p, "{center:[x,y,z], size:[x,y,z]}");
                    float[] c = FloatArray(b["center"], p, 3, "x", "y", "z");
                    float[] s = FloatArray(b["size"], p, 3, "x", "y", "z");
                    p.boundsValue = new Bounds(new Vector3(c[0], c[1], c[2]), new Vector3(s[0], s[1], s[2]));
                    return;
                }
                case SerializedPropertyType.ObjectReference:
                    p.objectReferenceValue = resolver(v, FieldType(p));
                    return;
                case SerializedPropertyType.ExposedReference:
                    p.exposedReferenceValue = resolver(v, typeof(UnityEngine.Object));
                    return;
                case SerializedPropertyType.Generic:
                case SerializedPropertyType.ManagedReference:
                    break;
                default:
                    throw new CliException($"field '{p.propertyPath}' has type {p.propertyType}, which set_field cannot write; use eval instead");
            }

            if (p.isArray)
            {
                if (!(v is JArray arr)) throw Bad(p, "a JSON array");
                p.arraySize = arr.Count;
                for (int i = 0; i < arr.Count; i++) Assign(p.GetArrayElementAtIndex(i), arr[i], resolver);
                return;
            }

            if (p.propertyType == SerializedPropertyType.ManagedReference && string.IsNullOrEmpty(p.managedReferenceFullTypename))
                throw new CliException($"managed reference '{p.propertyPath}' is null; create the instance with eval first");

            if (!(v is JObject obj)) throw Bad(p, "a JSON object of child fields");
            foreach (KeyValuePair<string, JToken> kv in obj)
            {
                SerializedProperty child = p.FindPropertyRelative(kv.Key);
                if (child == null) throw new CliException($"'{p.propertyPath}' has no child field '{kv.Key}'");
                Assign(child, kv.Value, resolver);
            }
        }

        /// <summary>Element type of an object reference field, parsed from <c>SerializedProperty.type</c> ("PPtr&lt;$Sprite&gt;").</summary>
        public static Type FieldType(SerializedProperty p)
        {
            string t = p.type ?? "";
            if (t.StartsWith("PPtr<", StringComparison.Ordinal) && t.EndsWith(">", StringComparison.Ordinal))
            {
                string name = t.Substring(5, t.Length - 6).TrimStart('$');
                Type resolved = TypeResolver.ObjectType(name);
                if (resolved != null) return resolved;
            }
            return typeof(UnityEngine.Object);
        }

        static T Convert<T>(JToken v, SerializedProperty p)
        {
            try
            {
                if (JUtil.IsNull(v)) throw new FormatException();
                return v.ToObject<T>();
            }
            catch (Exception)
            {
                throw Bad(p, typeof(T).Name.ToLowerInvariant());
            }
        }

        static CliException Bad(SerializedProperty p, string expected)
        {
            return new CliException($"field '{p.propertyPath}' ({p.propertyType}) expects {expected}");
        }

        static float[] FloatArray(JToken v, SerializedProperty p, int n, params string[] keys)
        {
            var result = new float[n];
            try
            {
                if (v is JArray a && a.Count >= n)
                {
                    for (int i = 0; i < n; i++) result[i] = a[i].ToObject<float>();
                    return result;
                }
                if (v is JObject o)
                {
                    for (int i = 0; i < n; i++)
                    {
                        JToken t = o[keys[i]];
                        if (t == null) throw new FormatException();
                        result[i] = t.ToObject<float>();
                    }
                    return result;
                }
            }
            catch (Exception)
            {
                // fall through
            }
            throw Bad(p, $"an array of {n} numbers or an object with {string.Join(", ", keys)}");
        }

        static Color ColorValue(JToken v, SerializedProperty p)
        {
            if (v.Type == JTokenType.String)
            {
                if (ColorUtility.TryParseHtmlString((string)v, out Color c)) return c;
                throw Bad(p, "an HTML color string like #RRGGBB or #RRGGBBAA");
            }
            if (v is JArray a && a.Count == 3)
                return new Color(a[0].ToObject<float>(), a[1].ToObject<float>(), a[2].ToObject<float>(), 1f);
            float[] f = FloatArray(v, p, 4, "r", "g", "b", "a");
            return new Color(f[0], f[1], f[2], f[3]);
        }

        static int EnumIndex(JToken v, SerializedProperty p)
        {
            string[] names = p.enumNames;
            if (v.Type == JTokenType.String)
            {
                string s = (string)v;
                int idx = Array.FindIndex(names, n => string.Equals(n, s, StringComparison.OrdinalIgnoreCase));
                if (idx < 0)
                {
                    string[] display = p.enumDisplayNames;
                    idx = Array.FindIndex(display, n => string.Equals(n, s, StringComparison.OrdinalIgnoreCase));
                }
                if (idx < 0) throw new CliException($"'{s}' is not a value of '{p.propertyPath}'. Values: {string.Join(", ", names)}");
                return idx;
            }
            int index = Convert<int>(v, p);
            if (index < 0 || index >= names.Length)
                throw new CliException($"enum index {index} out of range for '{p.propertyPath}' (0..{names.Length - 1})");
            return index;
        }

        static int LayerMaskValue(JToken v, SerializedProperty p)
        {
            if (v.Type == JTokenType.String) return LayerMask.GetMask(((string)v).Split(','));
            if (v is JArray a && a.Count > 0 && a[0].Type == JTokenType.String)
            {
                var names = new List<string>();
                foreach (JToken t in a) names.Add((string)t);
                return LayerMask.GetMask(names.ToArray());
            }
            return Convert<int>(v, p);
        }
    }
}
