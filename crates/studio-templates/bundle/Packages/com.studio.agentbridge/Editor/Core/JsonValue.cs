using System;
using System.Collections;
using System.Reflection;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;

namespace Studio.AgentBridge
{
    /// <summary>
    /// Converts arbitrary command results (including Unity structs and objects) into JSON
    /// without risking unbounded recursion. Newtonsoft's reflection serializer is never
    /// used on Unity types because properties like <c>Vector3.normalized</c> recurse.
    /// </summary>
    public static class JsonValue
    {
        const int MaxDepth = 4;
        const int MaxItems = 200;
        const int MaxMembers = 50;

        public static JToken From(object value) => From(value, 0);

        static JToken From(object v, int depth)
        {
            switch (v)
            {
                case null:
                    return JValue.CreateNull();
                case JToken token:
                    return token;
                case string s:
                    return new JValue(s);
                case bool b:
                    return new JValue(b);
                case char c:
                    return new JValue(c.ToString());
                case Enum e:
                    return new JValue(e.ToString());
                case float f:
                    return float.IsNaN(f) || float.IsInfinity(f) ? new JValue(f.ToString()) : new JValue(f);
                case double d:
                    return double.IsNaN(d) || double.IsInfinity(d) ? new JValue(d.ToString()) : new JValue(d);
                case decimal m:
                    return new JValue(m);
                case int i:
                    return new JValue(i);
                case long l:
                    return new JValue(l);
                case short sh:
                    return new JValue(sh);
                case byte by:
                    return new JValue(by);
                case sbyte sb:
                    return new JValue(sb);
                case uint ui:
                    return new JValue(ui);
                case ulong ul:
                    return new JValue(ul);
                case ushort us:
                    return new JValue(us);
                case Vector2 v2:
                    return Arr(v2.x, v2.y);
                case Vector3 v3:
                    return Arr(v3.x, v3.y, v3.z);
                case Vector4 v4:
                    return Arr(v4.x, v4.y, v4.z, v4.w);
                case Quaternion q:
                    return Arr(q.x, q.y, q.z, q.w);
                case Color col:
                    return Arr(col.r, col.g, col.b, col.a);
                case Color32 c32:
                    return Arr(c32.r, c32.g, c32.b, c32.a);
                case Vector2Int v2i:
                    return Arr(v2i.x, v2i.y);
                case Vector3Int v3i:
                    return Arr(v3i.x, v3i.y, v3i.z);
                case Rect r:
                    return Arr(r.x, r.y, r.width, r.height);
                case Bounds bounds:
                    return new JObject { ["center"] = Arr(bounds.center.x, bounds.center.y, bounds.center.z), ["size"] = Arr(bounds.size.x, bounds.size.y, bounds.size.z) };
                case UnityEngine.Object uo:
                    return UnityObject(uo);
                case DateTime dt:
                    return new JValue(dt.ToString("o"));
                case Type type:
                    return new JValue(type.FullName);
            }

            Type t = v.GetType();
            if (depth >= MaxDepth) return new JValue(v.ToString());

            if (v is IDictionary dict)
            {
                var o = new JObject();
                int n = 0;
                foreach (DictionaryEntry kv in dict)
                {
                    if (n++ >= MaxItems)
                    {
                        o["..."] = "truncated";
                        break;
                    }
                    o[kv.Key?.ToString() ?? "null"] = From(kv.Value, depth + 1);
                }
                return o;
            }

            if (v is IEnumerable enumerable)
            {
                var arr = new JArray();
                int n = 0;
                foreach (object item in enumerable)
                {
                    if (n++ >= MaxItems)
                    {
                        arr.Add("... truncated");
                        break;
                    }
                    arr.Add(From(item, depth + 1));
                }
                return arr;
            }

            // Unity structs/classes we do not know: ToString is the only safe option.
            string ns = t.Namespace ?? "";
            if (ns.StartsWith("Unity", StringComparison.Ordinal) || t.IsPrimitive || t.IsPointer)
                return new JValue(v.ToString());

            return Reflect(v, t, depth);
        }

        static JToken Reflect(object v, Type t, int depth)
        {
            var o = new JObject();
            int n = 0;
            foreach (FieldInfo f in t.GetFields(BindingFlags.Public | BindingFlags.Instance))
            {
                if (n++ >= MaxMembers) break;
                try { o[f.Name] = From(f.GetValue(v), depth + 1); }
                catch (Exception e) { o[f.Name] = "<" + e.GetType().Name + ">"; }
            }
            foreach (PropertyInfo p in t.GetProperties(BindingFlags.Public | BindingFlags.Instance))
            {
                if (!p.CanRead || p.GetIndexParameters().Length > 0) continue;
                if (n++ >= MaxMembers) break;
                try { o[p.Name] = From(p.GetValue(v, null), depth + 1); }
                catch (Exception e) { o[p.Name] = "<" + (e.InnerException ?? e).GetType().Name + ">"; }
            }
            if (o.Count == 0) return new JValue(v.ToString());
            return o;
        }

        static JArray Arr(params float[] values)
        {
            var a = new JArray();
            foreach (float f in values) a.Add(Round(f));
            return a;
        }

        static JArray Arr(params int[] values)
        {
            var a = new JArray();
            foreach (int i in values) a.Add(i);
            return a;
        }

        static JArray Arr(byte r, byte g, byte b, byte alpha)
        {
            return new JArray { (int)r, (int)g, (int)b, (int)alpha };
        }

        /// <summary>Rounds to 6 significant decimals to keep JSON compact and diff-friendly.</summary>
        public static double Round(float f)
        {
            if (float.IsNaN(f) || float.IsInfinity(f)) return 0;
            return Math.Round((double)f, 6);
        }

        public static JArray Vec(Vector3 v) => Arr(v.x, v.y, v.z);

        /// <summary>Compact description of a Unity object reference.</summary>
        public static JToken UnityObject(UnityEngine.Object o)
        {
            if (o == null) return JValue.CreateNull();
            var j = new JObject
            {
                ["name"] = o.name,
                ["type"] = o.GetType().Name,
                // No instance id: GetInstanceID() is an obsolete error from Unity 6000.7
                // (EntityId); assetPath/guid/objectPath identify the object instead.
            };
            if (EditorUtility.IsPersistent(o))
            {
                string path = AssetDatabase.GetAssetPath(o);
                j["assetPath"] = path;
                if (!string.IsNullOrEmpty(path)) j["guid"] = AssetDatabase.AssetPathToGUID(path);
            }
            else
            {
                Transform tr = o is GameObject go ? go.transform : (o is Component c ? c.transform : null);
                if (tr != null) j["objectPath"] = HierarchyPath(tr);
            }
            return j;
        }

        public static string HierarchyPath(Transform t)
        {
            string path = t.name;
            while (t.parent != null)
            {
                t = t.parent;
                path = t.name + "/" + path;
            }
            return path;
        }
    }
}
