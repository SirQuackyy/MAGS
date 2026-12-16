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
        // Reserve the original field budget for ordinary properties. An early,
        // huge collection must not crowd out a later editable sibling.
        const int PreviewRows = 192, RowsPerGroup = 24, PreviewDepth = 6;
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

        static bool Collection(SerializedProperty p) =>
            p.isArray && p.propertyType != SerializedPropertyType.String;

        static bool CollectionChild(string path) =>
            path.IndexOf(".Array.data[", StringComparison.Ordinal) >= 0 ||
            path.EndsWith(".Array.size", StringComparison.Ordinal);

        static string Restriction(SerializedProperty p)
        {
            var owner = p.serializedObject.targetObject;
            if (!owner || p.serializedObject.isEditingMultipleObjects || p.hasMultipleDifferentValues)
                return "Choose a single component.";
            if (EditorApplication.isPlayingOrWillChangePlaymode)
                return "Inspect only during Play Mode.";
            if (owner is Transform) return "Use the Transform controls.";
            if (CollectionChild(p.propertyPath)) return "Edit collection elements in Unity.";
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
            if (Collection(p))
            {
                kind = "array";
                value = p.arraySize + " items";
                reason = "Edit collections in Unity.";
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
                    if (reference)
                    {
                        value = Shorten(reference.name, 96) + " (" + reference.GetType().Name + ")";
                    }
                    else
                    {
#if UNITY_6000_5_OR_NEWER
                        value = !p.objectReferenceEntityIdValue.Equals(EntityId.None) ? "Missing reference" : "None";
#else
                        value = p.objectReferenceInstanceIDValue != 0 ? "Missing reference" : "None";
#endif
                    }
                    reason = "Change object references in Unity.";
                    break;
                case SerializedPropertyType.ManagedReference:
                    // Report the dynamic type without dereferencing an arbitrary
                    // user object or following a cyclic reference graph.
                    string managedType = p.managedReferenceFullTypename;
                    value = string.IsNullOrEmpty(managedType) ? "No resolved type" : Shorten(managedType, 128);
                    reason = "Inspect managed references in Unity.";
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

        static bool Group(SerializedProperty p) => p.propertyType == SerializedPropertyType.Generic
            && !p.isArray && !p.isFixedBuffer && p.hasVisibleChildren;

        static bool Descend(SerializedProperty p) => p.depth < MaxDepth && Group(p);

        // Only this walk is used for write authorization. The extra read-only
        // rows below never participate, even when they hold supported scalars.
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
            if (so == null || string.IsNullOrEmpty(path) || path.Length > 512 || CollectionChild(path) ||
                so.targetObject is Component c && Hidden(c)) return false;
            bool found = false;
            Walk(so, (p, i) => {
                found = p.propertyPath == path && !Collection(p);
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
            if (page < 0 || page >= Pages(MaxRows + PreviewRows, PropertyPage))
                throw new CliException("Property page is out of range.");
            var fields = new JArray();
            int start = page * PropertyPage, count = 0, extra = 0;
            bool omitted = false;

            // Only materialize values for this page, even in a large component.
            JObject Include(SerializedProperty p, string label = null)
            {
                int index = count++;
                if (index < start || index >= start + PropertyPage) return null;
                var row = Property(p);
                if (label != null)
                {
                    row["label"] = Shorten(label, 128);
                    row["editable"] = false;
                    if (string.IsNullOrEmpty((string)row["reason"]))
                        row["reason"] = "Edit this nested field in Unity.";
                }
                fields.Add(row);
                return row;
            }

            // Use independent iterators for previews. Never walk through all
            // elements just to find the next sibling, or follow managed graphs.
            void Preview(SerializedProperty p, JObject header, string context, int limit)
            {
                if (Collection(p))
                {
                    int size = p.arraySize, shown = 0;
                    if (p.propertyType == SerializedPropertyType.Generic && !p.isFixedBuffer &&
                        p.depth < PreviewDepth)
                    {
                        for (; shown < size && extra < limit; ++shown)
                        {
                            using var element = p.GetArrayElementAtIndex(shown);
                            if (element == null) break;
                            ++extra;
                            string tag = context + "[" + shown + "]";
                            var row = Include(element, p.displayName + " " + tag);
                            Preview(element, row, tag, limit);
                        }
                    }
                    omitted |= shown < size;
                    if (header == null) return;
                    header["elementCount"] = size;
                    header["shown"] = shown;
                    header["remaining"] = size - shown;
                    if (shown < size)
                    {
                        header["value"] = shown + " of " + size + " items shown";
                        header["reason"] = "Open Unity for the remaining " + (size - shown) + " items.";
                    }
                    return;
                }
                if (!Group(p)) return;
                bool limited = p.depth >= PreviewDepth;
                if (!limited)
                {
                    using var child = p.Copy();
                    bool enter = true;
                    while (child.NextVisible(enter) && child.depth > p.depth)
                    {
                        enter = false;
                        if (extra >= limit) { limited = true; break; }
                        ++extra;
                        string name = context.Length > 0 ? context + " " + child.displayName : child.displayName;
                        Preview(child, Include(child, name), context, limit);
                    }
                }
                omitted |= limited;
                if (header != null) header["reason"] = limited
                    ? "Open Unity for the rest of this group." : "Inspect the fields below.";
            }

            int canonical = Walk(so, (p, index) => {
                var row = Include(p);
                if (Collection(p) || (p.depth >= MaxDepth && Group(p)))
                    Preview(p, row, "", Math.Min(PreviewRows, extra + RowsPerGroup));
                return true;
            });
            int pages = Pages(count, PropertyPage);
            if (page >= pages) throw new CliException("Property page changed. Refresh the Inspector.");
            bool truncated = canonical > MaxRows || omitted;
            return new JObject {
                ["key"]=key, ["page"]=page, ["pages"]=pages, ["properties"]=fields,
                ["nextPage"]=page + 1 < pages ? new JValue(page + 1) : JValue.CreateNull(),
                ["truncated"]=truncated,
                ["reason"]=truncated ? "Some fields are omitted. Open the full component in Unity." : ""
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
