using System;
using System.Collections;
using System.Collections.Generic;
using System.Linq;
using System.Reflection;
using Newtonsoft.Json.Linq;
using UnityEngine;

namespace Studio.AgentBridge
{
    /// <summary>
    /// Reads the serialized shape of the game's save type (default: the class named <c>SaveData</c>)
    /// by reflection, following JsonUtility's rules: public or [SerializeField] instance fields that
    /// are not static/const/readonly/[NonSerialized]; primitives, strings, enums (stored as numbers),
    /// Unity structs, [Serializable] classes/structs, arrays and List&lt;T&gt; (no nested lists,
    /// dictionaries, nullables). The JSON layout matches the studio's <c>Tests/Saves/schema_v&lt;N&gt;.json</c>.
    /// </summary>
    internal static class SaveSchemaCommand
    {
        const int MaxDepth = 10;

        [CliCommand("save_schema", AllowWhilePlaying = true, Description = "Serialized field tree + version of the save type (default SaveData) for the studio's save snapshots and migrations.")]
        public static object Run(JObject args)
        {
            string name = CliArgs.Str(args, "type", "SaveData");
            Type type = Find(name);
            var stack = new List<Type> { type };
            JArray fields = Fields(type, 1, stack);
            return new JObject
            {
                ["schema"] = new JObject
                {
                    ["format"] = 1,
                    ["type"] = type.FullName,
                    ["assembly"] = type.Assembly.GetName().Name,
                    ["version"] = Version(type),
                    ["source"] = "bridge",
                    ["fields"] = fields,
                },
            };
        }

        static Type Find(string name)
        {
            var matches = new List<Type>();
            foreach (Assembly asm in AppDomain.CurrentDomain.GetAssemblies())
            {
                if (asm.IsDynamic) continue;
                string an = asm.GetName().Name ?? "";
                if (an.StartsWith("Unity", StringComparison.Ordinal) || an.StartsWith("System", StringComparison.Ordinal) || an == "mscorlib" || an == "netstandard")
                    continue;
                Type[] types;
                try
                {
                    types = asm.GetTypes();
                }
                catch (ReflectionTypeLoadException e)
                {
                    types = e.Types.Where(t => t != null).ToArray();
                }
                foreach (Type t in types)
                {
                    if ((t.IsClass || (t.IsValueType && !t.IsEnum && !t.IsPrimitive)) && !t.IsGenericTypeDefinition && (t.FullName == name || t.Name == name))
                        matches.Add(t);
                }
            }
            Type exact = matches.FirstOrDefault(t => t.FullName == name);
            if (exact != null) return exact;
            if (matches.Count == 1) return matches[0];
            if (matches.Count == 0) throw new CliException($"no class or struct named '{name}' is compiled (run compile first?)");
            throw new CliException($"'{name}' is ambiguous: " + string.Join(", ", matches.Select(t => t.FullName)));
        }

        static int Version(Type type)
        {
            FieldInfo konst = type.GetField("CurrentVersion", BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Static);
            if (konst != null && konst.IsLiteral && konst.FieldType == typeof(int)) return (int)konst.GetRawConstantValue();
            FieldInfo v = type.GetField("version", BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Instance);
            if (v != null && v.FieldType == typeof(int) && (type.IsValueType || type.GetConstructor(Type.EmptyTypes) != null))
            {
                try
                {
                    object instance = Activator.CreateInstance(type);
                    return (int)v.GetValue(instance);
                }
                catch (Exception)
                {
                    // constructor threw: fall through
                }
            }
            return 1;
        }

        static bool Serialized(FieldInfo f)
        {
            if (f.IsStatic || f.IsLiteral || f.IsInitOnly || f.IsNotSerialized) return false;
            if (f.IsDefined(typeof(NonSerializedAttribute), false) || f.IsDefined(typeof(SerializeReference), false)) return false;
            if (f.Name.Contains("k__BackingField") && !f.IsDefined(typeof(SerializeField), false)) return false;
            return f.IsPublic || f.IsDefined(typeof(SerializeField), false);
        }

        /// <summary>Instance fields in Unity's order: base classes first.</summary>
        static IEnumerable<FieldInfo> AllFields(Type type)
        {
            var chain = new List<Type>();
            for (Type t = type; t != null && t != typeof(object) && t != typeof(ValueType); t = t.BaseType) chain.Insert(0, t);
            foreach (Type t in chain)
            {
                foreach (FieldInfo f in t.GetFields(BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly))
                    yield return f;
            }
        }

        static JArray Fields(Type type, int depth, List<Type> stack)
        {
            var arr = new JArray();
            foreach (FieldInfo f in AllFields(type))
            {
                if (!Serialized(f)) continue;
                JObject t = Map(f.FieldType, depth, stack);
                var field = new JObject { ["name"] = f.Name };
                foreach (KeyValuePair<string, JToken> kv in t) field[kv.Key] = kv.Value;
                arr.Add(field);
            }
            return arr;
        }

        static JObject Simple(string kind) => new JObject { ["type"] = kind };

        static JObject Named(string kind, Type t) => new JObject { ["type"] = kind, ["typeName"] = Name(t) };

        static string Name(Type t) => (t.FullName ?? t.Name).Replace('+', '.');

        static JObject Map(Type t, int depth, List<Type> stack)
        {
            if (t == typeof(int) || t == typeof(uint) || t == typeof(short) || t == typeof(ushort) || t == typeof(byte) || t == typeof(sbyte) || t == typeof(char))
                return Simple("int");
            if (t == typeof(long) || t == typeof(ulong)) return Simple("long");
            if (t == typeof(float)) return Simple("float");
            if (t == typeof(double)) return Simple("double");
            if (t == typeof(bool)) return Simple("bool");
            if (t == typeof(string)) return Simple("string");
            if (t == typeof(Vector2)) return Simple("vector2");
            if (t == typeof(Vector3)) return Simple("vector3");
            if (t == typeof(Vector4)) return Simple("vector4");
            if (t == typeof(Vector2Int)) return Simple("vector2Int");
            if (t == typeof(Vector3Int)) return Simple("vector3Int");
            if (t == typeof(Quaternion)) return Simple("quaternion");
            if (t == typeof(Color)) return Simple("color");
            if (t == typeof(Color32)) return Simple("color32");
            if (t == typeof(Rect)) return Simple("rect");
            if (t == typeof(Bounds)) return Simple("bounds");
            if (t.IsEnum)
            {
                var values = new JArray();
                foreach (object v in Enum.GetValues(t))
                    values.Add(Enum.GetName(t, v) + "=" + Convert.ToInt64(v, System.Globalization.CultureInfo.InvariantCulture).ToString(System.Globalization.CultureInfo.InvariantCulture));
                var e = Named("enum", t);
                e["values"] = values;
                return e;
            }
            if (typeof(UnityEngine.Object).IsAssignableFrom(t)) return new JObject { ["type"] = "objectRef", ["typeName"] = t.Name };
            Type element = t.IsArray && t.GetArrayRank() == 1 ? t.GetElementType()
                : t.IsGenericType && t.GetGenericTypeDefinition() == typeof(List<>) ? t.GetGenericArguments()[0]
                : null;
            if (element != null)
            {
                JObject e = Map(element, depth, stack);
                if ((string)e["type"] == "list") return new JObject { ["type"] = "unknown", ["typeName"] = Name(t) };
                return new JObject { ["type"] = "list", ["element"] = e };
            }
            // System types (DateTime, Guid, decimal…) carry [Serializable] but Unity does not serialize them
            bool system = (t.Namespace ?? "").StartsWith("System", StringComparison.Ordinal);
            bool userType = !system && (t.IsClass || (t.IsValueType && !t.IsPrimitive)) && !t.IsGenericType && !typeof(IEnumerable).IsAssignableFrom(t);
            if (userType && t.IsSerializable && depth < MaxDepth && !stack.Contains(t))
            {
                stack.Add(t);
                JArray fields = Fields(t, depth + 1, stack);
                stack.RemoveAt(stack.Count - 1);
                var o = Named("object", t);
                o["fields"] = fields;
                return o;
            }
            return new JObject { ["type"] = "unknown", ["typeName"] = t.IsGenericType ? t.Name : Name(t) };
        }
    }
}
