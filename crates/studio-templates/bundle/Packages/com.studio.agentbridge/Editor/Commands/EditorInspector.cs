// Read only. Called by EditorObjects on the Editor thread. Never construct a
// UnityEditor.Editor: a custom inspector can modify the selection on creation.
using System;
using System.Globalization;
using System.IO;
using System.Security.Cryptography;
using System.Text;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;

namespace Studio.AgentBridge
{
    internal static class EditorInspector
    {
        const int ComponentPage = 8, PropertyPage = 12;
        const int MaxRows = 768, MaxDepth = 4, MaxText = 256, MaxOptions = 64;
        const string Changed = "The component changed or was removed. Refresh the Inspector.";

        static string Identity(UnityEngine.Object value)
        {
#if UNITY_6000_5_OR_NEWER
            return value.GetEntityId().ToString();
#else
            return value.GetInstanceID().ToString(CultureInfo.InvariantCulture);
#endif
        }

        // The existing selection ID identifies the saved or transient GameObject.
        // Bind each component to this Editor session, never to a type or slot.
        internal static string Key(Component component)
        {
            if (!component) throw new CliException(Changed);
            return Bridge.Epoch + "." + Identity(component);
        }

        static Component[] Components(GameObject go)
        {
            if (!go || !go.scene.isLoaded || EditorUtility.IsPersistent(go))
                throw new CliException("Select an object in a loaded scene.");
            return go.GetComponents<Component>();
        }

        static Component Find(Component[] components, string key)
        {
            Component match = null;
            foreach (var c in components)
            {
                if (!c || Key(c) != key) continue;
                if (match) throw new CliException("Ambiguous component identity.");
                match = c;
            }
            if (!match) throw new CliException(Changed);
            return match;
        }

        internal static Component Resolve(GameObject go, string key) => Find(Components(go), key);

        static bool Hidden(Component c) => (c.hideFlags & HideFlags.HideInInspector) != 0;

        // The signature covers order (including missing slots), enabled states
        // and the entire requested component. Hash the native serialized fields,
        // not rounded display values or only the twelve properties on screen.
        static string Fingerprint(GameObject go, Component[] components, string key, SerializedObject selected)
        {
            using (var stream = new MemoryStream())
            using (var writer = new BinaryWriter(stream, Encoding.UTF8, true))
            using (var sha = SHA256.Create())
            {
                writer.Write(Bridge.Epoch);
                writer.Write(Identity(go));
                writer.Write((int)go.hideFlags);
                writer.Write(components.Length);
                foreach (var c in components)
                {
                    writer.Write(c ? Key(c) : "");
                    if (!c) continue;
                    writer.Write(c.GetType().AssemblyQualifiedName ?? c.GetType().Name);
                    writer.Write((int)c.hideFlags);
                    writer.Write(EditorUtility.GetObjectEnabled(c));
                }
                writer.Write(key ?? "");
                if (selected != null)
                {
                    // Next(false) advances over whole native subtrees. No
                    // array element, managed graph or large string is copied
                    // into a JSON document to compute this precondition.
                    using (var p = selected.GetIterator())
                    {
                        bool enter = true;
                        while (p.Next(enter))
                        {
                            enter = false;
                            writer.Write(p.propertyPath);
                            writer.Write((int)p.propertyType);
                            writer.Write(p.contentHash.ToString());
                            writer.Write(p.prefabOverride);
                        }
                    }
                }
                writer.Flush();
                stream.Position = 0;
                return BitConverter.ToString(sha.ComputeHash(stream)).Replace("-", "").ToLowerInvariant();
            }
        }

        internal static string Signature(GameObject go, string key)
        {
            var components = Components(go);
            using (var selected = string.IsNullOrEmpty(key) ? null : new SerializedObject(Find(components, key)))
                return Fingerprint(go, components, key, selected);
        }

        static bool Overridden(Component c, SerializedObject selected)
        {
            if (!PrefabUtility.IsPartOfPrefabInstance(c)) return false;
            if (PrefabUtility.IsAddedComponentOverride(c) || PrefabUtility.IsAddedGameObjectOverride(c.gameObject))
                return true;
            if (selected != null && selected.targetObject == c) return HasOverrides(selected);
            using (var so = new SerializedObject(c)) return HasOverrides(so);
        }

        static bool HasOverrides(SerializedObject so)
        {
            using (var p = so.GetIterator())
            {
                bool enter = true;
                while (p.Next(enter))
                {
                    enter = false;
                    if (p.prefabOverride && !p.isDefaultOverride) return true;
                }
            }
            return false;
        }

        static JObject Row(Component c, int slot, SerializedObject selected)
        {
            if (!c)
                return new JObject {
                    ["key"]="missing." + slot, ["name"]="Missing script", ["type"]="",
                    ["missing"]=true, ["hidden"]=false, ["enabled"]=JValue.CreateNull(),
                    ["override"]=false, ["removable"]=false, ["toggleable"]=false,
                    ["reason"]="Restore the missing script or remove its slot in Unity."
                };
            var type = c.GetType();
            bool hidden = Hidden(c);
            int enabled = EditorUtility.GetObjectEnabled(c);
            string remove = EditorInspectorEdit.RemoveIssue(c);
            string toggle = enabled < 0 ? "" : EditorInspectorEdit.ToggleIssue(c);
            string reason = hidden ? "Hidden in the Unity Inspector." :
                !string.IsNullOrEmpty(remove) ? remove : toggle;
            return new JObject {
                ["key"]=Key(c), ["name"]=ObjectNames.NicifyVariableName(type.Name),
                ["type"]=type.FullName ?? type.Name, ["missing"]=false, ["hidden"]=hidden,
                ["enabled"]=enabled < 0 ? JValue.CreateNull() : new JValue(enabled == 1),
                ["override"]=Overridden(c, selected),
                ["removable"]=!hidden && string.IsNullOrEmpty(remove),
                ["toggleable"]=!hidden && enabled >= 0 && string.IsNullOrEmpty(toggle),
                ["reason"]=reason ?? ""
            };
        }

        static string Shorten(string s, int max)
        {
            if (string.IsNullOrEmpty(s) || s.Length <= max) return s ?? "";
            int end = char.IsHighSurrogate(s[max - 1]) ? max - 1 : max;
            return s.Substring(0, end) + "…";
        }

        static string Restriction(SerializedProperty p)
        {
            var owner = p.serializedObject.targetObject;
            if (!owner || p.serializedObject.isEditingMultipleObjects || p.hasMultipleDifferentValues)
                return "Choose a single component.";
            if (EditorApplication.isPlayingOrWillChangePlaymode)
                return "Inspect only during Play Mode.";
            if (owner is Transform) return "Use the Transform controls.";
            if ((owner.hideFlags & (HideFlags.NotEditable | HideFlags.HideInInspector)) != 0
                || owner is Component c && (c.gameObject.hideFlags & HideFlags.NotEditable) != 0)
                return "Unity protects this component.";
            switch (p.propertyPath)
            {
                case "m_Enabled": return "Use the component toggle.";
                case "m_Script": case "m_Name": case "m_EditorClassIdentifier":
                case "m_ObjectHideFlags": case "m_GameObject": case "m_CorrespondingSourceObject":
                case "m_PrefabInstance": case "m_PrefabAsset":
                    return "Unity manages this field.";
            }
            if (!p.editable || p.isFixedBuffer) return "Read only in Unity.";
            if (p.propertyPath.Length > 512 || p.depth > MaxDepth)
                return "Open this nested field in Unity.";
            return "";
        }

        static JToken Numbers(params float[] values)
        {
            foreach (var n in values)
                if (float.IsNaN(n) || float.IsInfinity(n)) return null;
            return values.Length == 1 ? (JToken)new JValue(values[0]) : new JArray(values);
        }

        internal static JObject Property(SerializedProperty p)
        {
            string reason = Restriction(p);
            string kind = "summary";
            JToken value = null;
            JArray options = null;
            if (p.isArray && p.propertyType != SerializedPropertyType.String)
            {
                kind = "array";
                value = p.arraySize + " items";
                reason = "Inspect collection elements in Unity.";
            }
            else switch (p.propertyType)
            {
                case SerializedPropertyType.Boolean:
                    kind = "bool"; value = p.boolValue; break;
                case SerializedPropertyType.Integer:
                    if (p.numericType == SerializedPropertyNumericType.Int32)
                    {
                        kind = "int"; value = p.intValue;
                    }
                    else
                    {
                        value = p.numericType == SerializedPropertyNumericType.UInt64
                            ? p.ulongValue.ToString(CultureInfo.InvariantCulture)
                            : p.longValue.ToString(CultureInfo.InvariantCulture);
                        reason = "Edit " + p.numericType + " in Unity.";
                    }
                    break;
                case SerializedPropertyType.Float:
                    if (p.numericType == SerializedPropertyNumericType.Float)
                    {
                        kind = "float"; value = Numbers(p.floatValue);
                    }
                    else
                    {
                        value = p.doubleValue.ToString("R", CultureInfo.InvariantCulture);
                        reason = "Edit double precision values in Unity.";
                    }
                    break;
                case SerializedPropertyType.Enum:
                    int index = p.enumValueIndex;
                    var names = p.enumDisplayNames;
                    if (index < 0 || index >= names.Length || names.Length > MaxOptions)
                    {
                        value = index >= 0 && index < names.Length ? Shorten(names[index], 96) : "Custom flags";
                        reason = "Use Unity for this enum or flag set.";
                    }
                    else
                    {
                        kind = "enum"; value = index;
                        options = new JArray();
                        foreach (var name in names) options.Add(Shorten(name, 96));
                    }
                    break;
                case SerializedPropertyType.String:
                    string text = p.stringValue ?? "";
                    value = Shorten(text, MaxText);
                    if (text.Length > MaxText || text.IndexOf('\0') >= 0)
                        reason = "Edit the complete text in Unity.";
                    else kind = "string";
                    break;
                case SerializedPropertyType.Vector2:
                    var xy = p.vector2Value;
                    kind = "vector2"; value = Numbers(xy.x, xy.y); break;
                case SerializedPropertyType.Vector3:
                    var xyz = p.vector3Value;
                    kind = "vector3"; value = Numbers(xyz.x, xyz.y, xyz.z); break;
                case SerializedPropertyType.Vector4:
                    var xyzw = p.vector4Value;
                    kind = "vector4"; value = Numbers(xyzw.x, xyzw.y, xyzw.z, xyzw.w); break;
                case SerializedPropertyType.Color:
                    var color = p.colorValue;
                    kind = "color"; value = Numbers(color.r, color.g, color.b, color.a); break;
                case SerializedPropertyType.ObjectReference:
                    kind = "reference";
                    var reference = p.objectReferenceValue;
                    value = reference ? Shorten(reference.name, 96) + " (" + reference.GetType().Name + ")" :
#if UNITY_6000_5_OR_NEWER
                        !p.objectReferenceEntityIdValue.Equals(EntityId.None) ? "Missing reference" : "None";
#else
                        p.objectReferenceInstanceIDValue != 0 ? "Missing reference" : "None";
#endif
                    reason = "Change object references in Unity.";
                    break;
                case SerializedPropertyType.Generic:
                    value = Shorten(p.type, 96);
                    reason = Descend(p) ? "Inspect the fields below." : "Inspect this group in Unity.";
                    break;
                default:
                    value = Shorten(p.propertyType.ToString(), 96);
                    reason = "Use the Unity Inspector for this field.";
                    break;
            }
            if (value == null)
            {
                kind = "summary";
                value = "Non-finite value";
                reason = "Repair this value in Unity.";
            }
            var field = new JObject {
                ["path"]=p.propertyPath, ["label"]=Shorten(p.displayName, 128),
                ["depth"]=p.depth, ["kind"]=kind, ["value"]=value,
                ["editable"]=string.IsNullOrEmpty(reason), ["override"]=p.prefabOverride,
                ["reason"]=reason
            };
            if (options != null) field["options"] = options;
            return field;
        }

        static bool Descend(SerializedProperty p) => p.propertyType == SerializedPropertyType.Generic
            && !p.isArray && !p.isFixedBuffer && p.depth < MaxDepth && p.hasVisibleChildren;

        // Walk the same set for fields and write authorization. Materialize
        // only the requested page. Never follow managed-reference cycles.
        static int Walk(SerializedObject so, Func<SerializedProperty, int, bool> visit)
        {
            int count = 0;
            using (var p = so.GetIterator())
            {
                bool enter = true;
                while (p.NextVisible(enter))
                {
                    if (count >= MaxRows) return MaxRows + 1;
                    if (!visit(p, count++)) break;
                    enter = Descend(p);
                }
            }
            return count;
        }

        internal static bool Visible(SerializedObject so, string path)
        {
            if (so == null || string.IsNullOrEmpty(path) || path.Length > 512 ||
                so.targetObject is Component c && Hidden(c)) return false;
            bool found = false;
            Walk(so, (p, i) => {
                found = p.propertyPath == path;
                return !found;
            });
            return found;
        }

        static int Page(JObject args, string field)
        {
            var value = args?[field];
            if (value == null || value.Type == JTokenType.Null) return 0;
            if (value.Type != JTokenType.Integer || !int.TryParse(value.ToString(), out var page) || page < 0)
                throw new CliException("Expected a nonnegative Inspector page.");
            return page;
        }

        static int Pages(int count, int size) => count <= 0 ? 1 : 1 + (count - 1) / size;

        static JObject Detail(SerializedObject so, string key, int page)
        {
            var fields = new JArray();
            if (page >= Pages(MaxRows, PropertyPage))
                throw new CliException("Property page is out of range.");
            int start = page * PropertyPage;
            int count = Walk(so, (p, index) => {
                if (index >= start && index < start + PropertyPage) fields.Add(Property(p));
                return true;
            });
            int pages = Pages(Math.Min(count, MaxRows), PropertyPage);
            if (page >= pages) throw new CliException("Property page changed. Refresh the Inspector.");
            return new JObject {
                ["key"]=key, ["page"]=page, ["pages"]=pages, ["properties"]=fields,
                ["truncated"]=count > MaxRows,
                ["reason"]=count > MaxRows ? "More fields are available in Unity." : ""
            };
        }

        internal static JObject Read(GameObject go, JObject args)
        {
            var components = Components(go);
            int page = Page(args, "page"), pages = Pages(components.Length, ComponentPage);
            if (page >= pages) throw new CliException("Component page changed. Refresh the Inspector.");
            string key = CliArgs.Str(args, "key", "");
            var target = string.IsNullOrEmpty(key) ? null : Find(components, key);
            if (target && Hidden(target)) throw new CliException("Hidden component. Open it in Unity.");
            using (var selected = target ? new SerializedObject(target) : null)
            {
                var rows = new JArray();
                var end = Math.Min(components.Length, (page + 1) * ComponentPage);
                for (int i = page * ComponentPage; i < end; i++) rows.Add(Row(components[i], i, selected));
                var result = new JObject {
                    ["page"]=page, ["pages"]=pages, ["count"]=components.Length,
                    ["signature"]=Fingerprint(go, components, key, selected), ["components"]=rows
                };
                if (selected != null) result["detail"] = Detail(selected, key, Page(args, "propertyPage"));
                return result;
            }
        }
    }
}
