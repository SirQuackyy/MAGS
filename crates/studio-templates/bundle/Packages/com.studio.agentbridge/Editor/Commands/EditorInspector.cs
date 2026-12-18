// Read only. Called by EditorObjects on the Editor thread. Never construct a
// UnityEditor.Editor: a custom inspector can modify the selection on creation.
using System;
using System.Globalization;
using System.IO;
using System.Security.Cryptography;
using System.Text;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;

namespace Studio.AgentBridge
{
    internal static partial class EditorInspector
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

        // Piggyback counts on the membership hash. Regular status polls do
        // not perform a second walk or build a full list of display names.
        sealed class SlotIndex
        {
            readonly JArray items;
            readonly string filter, query;
            readonly int page;
            int missing, disabled, scripts, count;

            internal SlotIndex(JToken request)
            {
                if (request == null) return;
                if (!(request is JObject options) || options["filter"]?.Type != JTokenType.String ||
                    options["query"]?.Type != JTokenType.String)
                    throw new CliException("Invalid attached component search.");
                filter = (string)options["filter"];
                query = ((string)options["query"]).Trim();
                page = Page(options, "page");
                if ((filter != "all" && filter != "missing" && filter != "disabled" && filter != "scripts") ||
                    query.Length > 96 || query.IndexOfAny(new[] { '\r', '\n', '\0' }) >= 0)
                    throw new CliException("Search attached components with up to 96 characters.");
                items = new JArray();
            }

            internal void Visit(int slot, Component component, string key, HideFlags flags, int enabled)
            {
                // Classify the live instance. Null script slots stay exclusively
                // under Missing. Never resolve a class or load a script by name.
                bool script = component && component is MonoBehaviour;
                if (!component) missing++;
                if (script) scripts++;
                if (enabled == 0) disabled++;
                if (items == null || (filter == "missing" && component) ||
                    (filter == "disabled" && enabled != 0) || (filter == "scripts" && !script)) return;
                var type = component ? component.GetType() : null;
                string name = type == null ? "Missing script" : ObjectNames.NicifyVariableName(type.Name);
                string full = type?.FullName ?? type?.Name ?? "";
                string assembly = script ? type.Assembly.GetName().Name : "";
                string identity = script ? full + ", " + assembly : full;
                if (query.Length != 0 && name.IndexOf(query, StringComparison.OrdinalIgnoreCase) < 0 &&
                    identity.IndexOf(query, StringComparison.OrdinalIgnoreCase) < 0 &&
                    query != "#" + slot.ToString(CultureInfo.InvariantCulture)) return;
                if (count++ / ComponentPage != page) return;
                bool hidden = (flags & HideFlags.HideInInspector) != 0;
                var item = new JObject {
                    ["slot"]=slot, ["name"]=name, ["type"]=full, ["missing"]=!component,
                    ["hidden"]=hidden, ["key"]=hidden ? "" : key,
                    ["enabled"]=enabled < 0 ? JValue.CreateNull() : new JValue(enabled == 1)
                };
                if (script) item["scriptAssembly"] = assembly;
                items.Add(item);
            }

            internal void Write(JObject panel)
            {
                panel["slotSummary"] = new JObject { ["missing"]=missing, ["disabled"]=disabled, ["scripts"]=scripts };
                if (items == null) return;
                var pages = Pages(count, ComponentPage);
                if (page >= pages) throw new CliException("Search results changed. Refresh the Inspector.");
                panel["browse"] = new JObject {
                    ["filter"]=filter, ["query"]=query, ["page"]=page, ["pages"]=pages,
                    ["count"]=count, ["items"]=items
                };
            }
        }

        // The signature covers order (including missing slots), enabled states
        // and the entire requested component. Hash the native serialized fields,
        // not rounded display values or only the twelve properties on screen.
        static string Fingerprint(GameObject go, Component[] components, string key, SerializedObject selected,
            SlotIndex slots = null)
        {
            using (var stream = new MemoryStream())
            using (var writer = new BinaryWriter(stream, Encoding.UTF8, true))
            using (var sha = SHA256.Create())
            {
                writer.Write(Bridge.Epoch);
                writer.Write(Identity(go));
                writer.Write((int)go.hideFlags);
                writer.Write(components.Length);
                for (int i = 0; i < components.Length; i++)
                {
                    var c = components[i];
                    string id = c ? Key(c) : "";
                    var flags = c ? c.hideFlags : HideFlags.None;
                    int enabled = c ? EditorUtility.GetObjectEnabled(c) : -1;
                    slots?.Visit(i + 1, c, id, flags, enabled);
                    writer.Write(id);
                    if (!c) continue;
                    writer.Write(c.GetType().AssemblyQualifiedName ?? c.GetType().Name);
                    writer.Write((int)flags);
                    writer.Write(enabled);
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

        // Deleting the owner also removes serialized state outside the
        // components, such as activeSelf, layer, tag and static flags.
        internal static string ObjectSignature(GameObject go)
        {
            var components = Components(go);
            using (var selected = new SerializedObject(go))
                return Fingerprint(go, components, "", selected);
        }

        internal static string Signature(GameObject go, string key)
        {
            var components = Components(go);
            using (var selected = string.IsNullOrEmpty(key) ? null : new SerializedObject(Find(components, key)))
                return Fingerprint(go, components, key, selected);
        }

        // An instance-added component can have no source of its own. Resolve
        // additions before treating a missing correspondence as an error.
        static string PrefabOrigin(Component c)
        {
            if (!c || EditorUtility.IsPersistent(c)) return "";
            var owner = c.gameObject;
            bool instance = PrefabUtility.IsPartOfPrefabInstance(owner);
            if (instance && PrefabUtility.GetPrefabInstanceStatus(owner) == PrefabInstanceStatus.MissingAsset)
                return "unresolved";
            if (PrefabUtility.IsAddedGameObjectOverride(owner) && !PrefabUtility.GetCorrespondingObjectFromSource(c))
                return "addedObject";
            if (!instance && !PrefabUtility.IsPartOfPrefabInstance(c)) return "";
            if (PrefabUtility.IsAddedComponentOverride(c)) return "addedComponent";
            return PrefabUtility.GetCorrespondingObjectFromSource(c) ? "source" : "unresolved";
        }

        static void DescribePrefabFields(SerializedObject so, JArray rows)
        {
            // Unity owns the override flag. Only inspect a matching source
            // field for a visible, directly editable instance override.
            string origin = PrefabOrigin(so.targetObject as Component);
            if (origin.Length == 0) return;
            foreach (JObject row in rows)
            {
                string kind = (string)row["kind"];
                row["prefabOrigin"] = origin == "unresolved" ? origin :
                    origin != "source" ? "instance" :
                    (bool?)row["defaultOverride"] == true ? "default" :
                    (bool?)row["override"] == true ? "override" :
                    // A group can mix inherited and overridden children.
                    (kind == "summary" && EditKind(row) == null) || kind == "array" ? "group" : "inherited";
                if ((string)row["prefabOrigin"] != "override" || EditKind(row) == null ||
                    (int?)row["depth"] != 0) continue;
                try
                {
                    using var p = so.FindProperty((string)row["path"]);
                    var preview = RevertPreview(p);
                    if (preview != null) row["revert"] = preview;
                }
                catch (Exception) { /* A failed comparison must never hide the component. */ }
            }
        }

        // Compare only an ordinary prefab's direct fields. Do not unwrap
        // nested instances, chase references or instantiate an Editor.
        internal static JObject RevertPreview(SerializedProperty p)
        {
            if (p == null || p.depth != 0 || !p.prefabOverride || p.isDefaultOverride ||
                AnimationMode.InAnimationMode() || !(p.serializedObject.targetObject is Component c) ||
                PrefabOrigin(c) != "source" || PrefabUtility.GetNearestPrefabInstanceRoot(c) !=
                    PrefabUtility.GetOutermostPrefabInstanceRoot(c)) return null;
            var current = Property(p);
            JArray layers = null;
            switch (EditKind(current))
            {
                case "LayerMask":
                    // Only independent, explicitly granted project masks. A
                    // paired physics override needs its own sibling review.
                    layers = current["layerTable"] as JArray;
                    if ((int?)current["layerMaskEdit"] != 1 || current["physicsOverride"] != null ||
                        p.propertyType != SerializedPropertyType.LayerMask || layers == null || layers.Count != 32)
                        return null;
                    break;
                case "bool": case "int": case "float": case "enum": case "string": case "hash128":
                case "vector2": case "vector3": case "vector4": case "color":
                case "Vector2Int": case "Vector3Int": case "Rect": case "RectInt":
                case "Bounds": case "BoundsInt": case "Quaternion":
                case "Int8": case "UInt8": case "Int16": case "UInt16":
                case "UInt32": case "Int64": case "UInt64": case "Double": break;
                default: return null;
            }
            var source = PrefabUtility.GetCorrespondingObjectFromSource(c);
            if (!source || source.GetType() != c.GetType() || !EditorUtility.IsPersistent(source) ||
                EditorUtility.IsDirty(source) || PrefabUtility.GetPrefabAssetType(source) != PrefabAssetType.Regular ||
                !AssetDatabase.TryGetGUIDAndLocalFileIdentifier(source, out string guid, out long localId) ||
                string.IsNullOrEmpty(guid) || localId == 0) return null;
            string asset = AssetDatabase.GetAssetPath(source);
            if (string.IsNullOrEmpty(asset) || !asset.StartsWith("Assets/", StringComparison.Ordinal) ||
                !asset.EndsWith(".prefab", StringComparison.Ordinal) || AssetDatabase.GUIDToAssetPath(guid) != asset)
                return null;
            using var saved = new SerializedObject(source);
            using var field = saved.FindProperty(p.propertyPath);
            if (field == null || field.depth != 0 || field.propertyType != p.propertyType ||
                field.propertyPath != p.propertyPath || field.type != p.type) return null;
            var original = Property(field);
            if (p.propertyType == SerializedPropertyType.Quaternion && !UnitRotation(field.quaternionValue))
                return null;
            if (!JToken.DeepEquals(current["kind"], original["kind"]) || EditValue(original) == null ||
                (current["numberEdit"] != null && (field.numericType != p.numericType ||
                    (field.propertyType == SerializedPropertyType.Float && !double.IsFinite(field.doubleValue)))) ||
                (current["coordinateEdit"] != null && (!(original["displayValues"] is JArray) ||
                    !JToken.DeepEquals(current["value"], original["value"]))) ||
                !JToken.DeepEquals(current["options"], original["options"])) return null;
            // Even equal displayed numbers do not authorize a replacement
            // asset, reimport, reparent or a different same-named component.
            using var stream = new MemoryStream();
            using var writer = new BinaryWriter(stream, Encoding.UTF8, true);
            writer.Write(Key(c));
            writer.Write(p.propertyPath);
            writer.Write(p.contentHash.ToString());
            writer.Write(guid);
            writer.Write(localId);
            writer.Write(Identity(source));
            writer.Write(asset);
            writer.Write(AssetDatabase.GetAssetDependencyHash(asset).ToString());
            writer.Write(field.contentHash.ToString());
            if (p.propertyType == SerializedPropertyType.Hash128)
            {
                writer.Write(p.hash128Value.ToString());
                writer.Write(field.hash128Value.ToString());
            }
            // A layer rename does not alter either serialized property.
            // Seal every slot, even unnamed or currently unselected ones.
            if (layers != null)
            {
                writer.Write("LayerMask/1");
                writer.Write(p.intValue);
                writer.Write(field.intValue);
                foreach (var name in layers) writer.Write((string)name);
            }
            writer.Flush();
            stream.Position = 0;
            using var sha = SHA256.Create();
            var preview = new JObject {
                ["proof"] = BitConverter.ToString(sha.ComputeHash(stream)).Replace("-", "").ToLowerInvariant(),
                ["source"] = Shorten(Path.GetFileName(asset), 128), ["value"] = EditValue(original)
            };
            if (layers != null)
                preview["layerReview"] = new JObject { ["version"]=1, ["previousMask"]=p.intValue,
                    ["sourceMask"]=field.intValue, ["layerTable"]=layers.DeepClone() };
            return preview;
        }

        static bool Overridden(Component c, SerializedObject selected, string origin)
        {
            if (origin == "addedComponent" || origin == "addedObject") return true;
            if (origin != "source") return false;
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
            string origin = PrefabOrigin(c);
            string remove = EditorInspectorEdit.RemoveIssue(c);
            string toggle = enabled < 0 ? "" : EditorInspectorEdit.ToggleIssue(c);
            string reason = hidden ? "Hidden in the Unity Inspector." :
                !string.IsNullOrEmpty(remove) ? remove : toggle;
            var item = new JObject {
                ["key"]=Key(c), ["name"]=ObjectNames.NicifyVariableName(type.Name),
                ["type"]=type.FullName ?? type.Name, ["missing"]=false, ["hidden"]=hidden,
                ["enabled"]=enabled < 0 ? JValue.CreateNull() : new JValue(enabled == 1),
                ["prefabOrigin"]=origin, ["override"]=Overridden(c, selected, origin),
                ["removeReason"]=remove, ["toggleReason"]=toggle,
                ["removable"]=!hidden && string.IsNullOrEmpty(remove),
                ["toggleable"]=!hidden && enabled >= 0 && string.IsNullOrEmpty(toggle),
                ["reason"]=reason ?? ""
            };
            if (c is MonoBehaviour) item["scriptAssembly"] = type.Assembly.GetName().Name;
            return item;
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
            // Match the writer's component and owner protections. A readable
            // value on a transient or immutable object is not an editable one.
            if (owner is Component component)
            {
                string issue = EditorInspectorEdit.ComponentIssue(component);
                if (!string.IsNullOrEmpty(issue)) return issue;
            }
            else if ((owner.hideFlags & (HideFlags.NotEditable | HideFlags.HideInInspector)) != 0)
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

        // Only trust rows freshly derived from the SerializedProperty. The
        // source prefab and post-apply readbacks are intentionally read-only,
        // but still need to compare their actual numbers, not a type label.
        internal static string EditKind(JObject row) =>
            (bool?)row["editable"] == true ? (string)row["kind"] :
                (int?)row["renderingMaskEdit"] == 1 ? "RenderingLayerMask" :
                row["flagEdit"] != null ? "ScriptFlags" :
                ((int?)row["layerMaskEdit"] == 1 ||
                    ((int?)row["layerMaskEdit"] == 2 && row["physicsOverride"] is JObject)) ? "LayerMask" :
                (string)row["coordinateEdit"] ?? (string)row["numberEdit"];
        internal static JToken EditValue(JObject row) =>
            row["renderingMaskPreview"]?["mask"] ?? row["flagEdit"]?["bits"] ?? row["displayValues"] ?? row["value"];

        // Match the desktop in double precision after narrowing each component
        // to Unity's native float. Do not repair or normalize serialized data.
        internal static bool UnitRotation(Quaternion q) =>
            Math.Abs((double)q.x*q.x + (double)q.y*q.y + (double)q.z*q.z + (double)q.w*q.w - 1.0) <= 1e-6;

        // Keep protocol-1 summaries intact. Older peers can show the same
        // values without acquiring write access from display metadata alone.
        static void DescribeCoordinates(SerializedProperty p, JObject row, bool writable)
        {
            if (p.hasMultipleDifferentValues || p.serializedObject.isEditingMultipleObjects) return;
            JToken data;
            switch (p.propertyType)
            {
                case SerializedPropertyType.Vector2Int:
                    var xy = p.vector2IntValue;
                    data = new JArray(xy.x, xy.y);
                    break;
                case SerializedPropertyType.Vector3Int:
                    var xyz = p.vector3IntValue;
                    data = new JArray(xyz.x, xyz.y, xyz.z);
                    break;
                case SerializedPropertyType.Quaternion:
                    var q = p.quaternionValue;
                    data = Numbers(q.x, q.y, q.z, q.w);
                    if (writable && !UnitRotation(q))
                        row["reason"] = "Repair this non-unit rotation in Unity.";
                    break;
                case SerializedPropertyType.Rect:
                    var r = p.rectValue;
                    data = Numbers(r.x, r.y, r.width, r.height);
                    break;
                case SerializedPropertyType.RectInt:
                    var ri = p.rectIntValue;
                    data = new JArray(ri.x, ri.y, ri.width, ri.height);
                    break;
                case SerializedPropertyType.Bounds:
                    var b = p.boundsValue;
                    data = Numbers(b.center.x, b.center.y, b.center.z, b.size.x, b.size.y, b.size.z);
                    break;
                case SerializedPropertyType.BoundsInt:
                    var bi = p.boundsIntValue;
                    data = new JArray(bi.position.x, bi.position.y, bi.position.z, bi.size.x, bi.size.y, bi.size.z);
                    break;
                case SerializedPropertyType.LayerMask:
                    int mask = p.intValue;
                    data = new JArray(mask);
                    // Names are supplied by the selected project. Keep bit
                    // numbers for unnamed slots, including the signed high bit.
                    if (mask != 0 && mask != -1)
                    {
                        var names = new JArray();
                        for (int bit = 0; bit < 32; bit++)
                            if ((mask & (1 << bit)) != 0)
                                names.Add(Shorten(LayerMask.LayerToName(bit), 48));
                        row["layerNames"] = names;
                    }
                    break;
                default: return;
            }
            if (data == null) return;
            row["displayValues"] = data;
            if (!writable || p.depth != 0) return;
            if (p.propertyType == SerializedPropertyType.LayerMask) EditorInspectorLayers.Offer(p, row);
            switch (p.propertyType)
            {
                case SerializedPropertyType.Quaternion:
                    if (EditorInspectorEdit.ScriptRotation(p)) row["coordinateEdit"] = "Quaternion";
                    break;
                case SerializedPropertyType.Vector2Int: case SerializedPropertyType.Vector3Int:
                case SerializedPropertyType.Rect: case SerializedPropertyType.RectInt:
                case SerializedPropertyType.Bounds: case SerializedPropertyType.BoundsInt:
                    row["coordinateEdit"] = p.propertyType.ToString();
                    break;
            }
        }

        // A reference preview never opens an asset, invokes a custom Editor
        // or changes Selection. Send only a verified scene ID for navigation.
        static JObject Reference(Component owner, UnityEngine.Object value, bool missing)
        {
            string label = value ? Shorten(value.name, 96) + " (" + Shorten(value.GetType().Name, 80) + ")" : "";
            JObject Note(string status, string prefix, string reason) => new JObject {
                ["status"]=status, ["value"]=label.Length == 0 ? prefix :
                    prefix.Length == 0 ? label : prefix + " · " + label, ["reason"]=reason
            };
            if (!value) return missing
                ? Note("missing", "Missing reference", "Restore or replace the missing object in Unity.")
                : Note("empty", "None", "Assign a reference in Unity.");
            if (EditorUtility.IsPersistent(value))
                return Note("asset", "Asset", "Inspect this asset in the Unity Project window.");
            var component = value as Component;
            var target = component ? component.gameObject : value as GameObject;
            if (!target || !owner || !target.scene.isLoaded)
                return Note("unavailable", "Unavailable", "Select a loaded scene component in Unity.");
            if (target.scene != owner.gameObject.scene)
                return Note("external", "Other scene", "Open the referenced scene in Unity.");
            if (target == owner.gameObject)
                return Note("self", "This object", "The referenced object is already selected.");
            if (EditorApplication.isPlayingOrWillChangePlaymode)
                return Note("play", "Play Mode", "Return to Edit Mode to find this object.");
            if (string.IsNullOrEmpty(target.scene.path) || EditorSceneManager.IsPreviewScene(target.scene))
                return Note("unsaved", "Unsaved or preview scene", "Find requires a saved scene on the main stage.");
            if (PrefabStageUtility.GetCurrentPrefabStage() != null)
                return Note("stage", "Prefab stage", "Return to the main stage to find this object.");
            if ((value.hideFlags & (HideFlags.HideInInspector | HideFlags.DontSaveInEditor)) != 0)
                return Note("hidden", "Hidden reference", "Inspect this protected reference in Unity.");
            int depth = 0;
            for (var ancestor = target.transform; ancestor; ancestor = ancestor.parent)
            {
                if (++depth > 65 || (ancestor.gameObject.hideFlags &
                    (HideFlags.HideInHierarchy | HideFlags.DontSaveInEditor)) != 0)
                    return Note("hidden", "Outside Hierarchy", "Inspect this object in Unity.");
            }
            var sceneId = GlobalObjectId.GetGlobalObjectIdSlow(target);
            var saved = component ? GlobalObjectId.GetGlobalObjectIdSlow(component) : sceneId;
            if (sceneId.identifierType == 0 || sceneId.targetObjectId == 0 || saved.targetObjectId == 0 ||
                GlobalObjectId.GlobalObjectIdentifierToObjectSlow(sceneId) != target ||
                (component && GlobalObjectId.GlobalObjectIdentifierToObjectSlow(saved) != component) ||
                EditorObjects.Id(target) != sceneId.ToString())
                return Note("unsaved", "Unsaved target", "Save the referenced object in Unity to enable Find.");
            try { EditorObjects.Inspectable(target); }
            catch (CliException ex) { return Note("protected", "Open in Unity", ex.Message); }
            var result = Note("scene", "", "Find the owning GameObject in the Hierarchy. Edit references in Unity.");
            result["id"] = sceneId.ToString();
            return result;
        }

        // The row number is only a position on the freshly verified page.
        // Never resolve an object by name, file path or caller-provided property path.
        static bool MatchesReference(JObject panel, JObject from, string id)
        {
            var detail = panel["detail"] as JObject;
            if (detail == null || !(detail["properties"] is JArray rows) ||
                from["index"]?.Type != JTokenType.Integer || !int.TryParse(from["index"].ToString(), out int index) ||
                index < 0 || index >= rows.Count || index >= PropertyPage ||
                !JToken.DeepEquals(from["signature"], panel["signature"]) ||
                !JToken.DeepEquals(from["key"], detail["key"]) ||
                !JToken.DeepEquals(from["propertyPage"], detail["page"])) return false;
            var row = rows[index];
            return (string)row["kind"] == "reference" && (string)row["referenceStatus"] == "scene" &&
                id == (string)row["targetId"];
        }

        internal static void CheckReference(GameObject target, JObject args, long treeRevision)
        {
            const string stale = "Reference changed or unavailable. Refresh the Inspector and Hierarchy.";
            var source = Selection.activeGameObject;
            if (!(args["fromInspector"] is JObject from) || !source || Selection.objects.Length != 1 ||
                EditorApplication.isPlayingOrWillChangePlaymode || PrefabStageUtility.GetCurrentPrefabStage() != null ||
                source.scene != target.scene || source == target || from["source"]?.Type != JTokenType.String ||
                EditorObjects.Id(source) != (string)from["source"] || from["key"]?.Type != JTokenType.String ||
                string.IsNullOrEmpty((string)from["key"]) || from["signature"]?.Type != JTokenType.String ||
                args["treeRevision"]?.Type != JTokenType.Integer || (long)args["treeRevision"] != treeRevision)
                throw new CliException(stale);
            var panel = Read(source, new JObject { ["key"]=from["key"], ["propertyPage"]=from["propertyPage"] });
            if (!MatchesReference(panel, from, EditorObjects.Id(target))) throw new CliException(stale);
        }

        // A flags enum can have a valid enumValueIndex for a single bit or
        // a named combination. A single-choice picker would erase other bits.
        // Resolve declared field metadata only, without running script getters.
        static string ScriptFlags(SerializedProperty p, out bool classified)
        {
            var owner = p.serializedObject.targetObject;
            classified = !(owner is MonoBehaviour) && !(owner is ScriptableObject);
            if (classified || p.depth > MaxDepth || p.propertyPath.Length > 512 || CollectionChild(p.propertyPath))
                return null;
            var type = EditorInspectorEdit.ScriptField(p)?.FieldType;
            if (type == null || !type.IsEnum) return null;
            classified = true;
            if (!type.IsDefined(typeof(FlagsAttribute), false)) return null;
            var bits = Enum.ToObject(type, p.intValue);
            return Shorten(Enum.Format(type, bits, "F"), 96) + " · 0x" + Enum.Format(type, bits, "X");
        }

        static bool ClearChoices(string[] names)
        {
            if (names.Length > MaxOptions) return false;
            var seen = new System.Collections.Generic.HashSet<string>(StringComparer.Ordinal);
            foreach (string name in names)
            {
                if (string.IsNullOrWhiteSpace(name) || name.Length > 96 || name.Trim() != name || !seen.Add(name))
                    return false;
                foreach (char c in name) if (char.IsControl(c)) return false;
            }
            return true;
        }

        internal static JObject Property(SerializedProperty p)
        {
            string reason = Restriction(p);
            // Writer and prefab revert validation both derive eligibility
            // from this same fresh row. Do not export an alternate typed edit
            // for a primitive field controlled by a project or package drawer.
            bool drawer = string.IsNullOrEmpty(reason) && EditorInspectorDrawers.Owns(p);
            bool writable = !drawer && string.IsNullOrEmpty(reason);
            string kind = "summary";
            JToken value = null;
            JArray options = null;
            bool enumChecked = false;
            JObject reference = null;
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
                            : p.numericType == SerializedPropertyNumericType.UInt32
                            ? p.uintValue.ToString(CultureInfo.InvariantCulture)
                            : p.longValue.ToString(CultureInfo.InvariantCulture);
                        if (writable) reason = "Edit " + p.numericType + " in Unity.";
                    }
                    break;
                case SerializedPropertyType.Float:
                    if (p.numericType == SerializedPropertyNumericType.Float)
                    {
                        kind = "float"; value = Numbers(p.floatValue);
                    }
                    else
                    {
                        value = BitConverter.DoubleToInt64Bits(p.doubleValue) == long.MinValue ?
                            "-0" : p.doubleValue.ToString("R", CultureInfo.InvariantCulture);
                        if (writable) reason = "Edit double precision values in Unity.";
                    }
                    break;
                case SerializedPropertyType.Enum:
                    string flags = ScriptFlags(p, out enumChecked);
                    if (!enumChecked && writable) reason = "Check this enum in Unity.";
                    if (flags != null)
                    {
                        value = flags;
                        if (writable) reason = "Change individual flags in Unity.";
                        break;
                    }
                    int index = p.enumValueIndex;
                    var names = p.enumDisplayNames;
                    if (index < 0 || index >= names.Length || !ClearChoices(names))
                    {
                        value = index >= 0 && index < names.Length ? Shorten(names[index], 96) :
                            "Unlisted value · " + p.intValue.ToString(CultureInfo.InvariantCulture);
                        if (writable) reason = "Use Unity for this enum or flag set.";
                    }
                    else
                    {
                        kind = "enum"; value = index;
                        options = new JArray();
                        foreach (var name in names) options.Add(name);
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
                    var obj = p.objectReferenceValue;
#if UNITY_6000_5_OR_NEWER
                    bool missing = !obj && !p.objectReferenceEntityIdValue.Equals(EntityId.None);
#else
                    bool missing = !obj && p.objectReferenceInstanceIDValue != 0;
#endif
                    reference = Reference(p.serializedObject.targetObject as Component, obj, missing);
                    value = reference["value"];
                    reason = (string)reference["reason"];
                    break;
                case SerializedPropertyType.Hash128:
                    value = p.hash128Value.ToString();
                    if (EditorInspectorEdit.ScriptHash(p)) kind = "hash128";
                    else if (writable) reason = "Edit this hash in Unity.";
                    break;
                case SerializedPropertyType.ManagedReference:
                    // Report the dynamic type without dereferencing an arbitrary
                    // user object or following a cyclic reference graph.
                    string managedType = p.managedReferenceFullTypename;
                    value = string.IsNullOrEmpty(managedType) ? "No resolved type" : Shorten(managedType, 128);
                    reason = CanBrowse(p) ? "Browse the saved reference fields." : "Inspect managed references in Unity.";
                    break;
                case SerializedPropertyType.Generic:
                    value = Shorten(p.type, 96);
                    reason = Descend(p) ? "Inspect the fields below." : "Inspect this group in Unity.";
                    break;
                default:
                    value = Shorten(p.propertyType.ToString(), 96);
                    if (writable) reason = "Use the Unity Inspector for this field.";
                    break;
            }
            if (value == null)
            {
                kind = "summary";
                value = "Non-finite value";
                reason = "Repair this value in Unity.";
            }
            if (drawer) reason = "Edit with the custom drawer in Unity.";
            var field = new JObject {
                ["path"]=p.propertyPath, ["label"]=Shorten(p.displayName, 128),
                ["depth"]=p.depth, ["kind"]=kind, ["value"]=value,
                ["editable"]=string.IsNullOrEmpty(reason), ["override"]=p.prefabOverride,
                ["reason"]=reason
            };
            if (drawer) field["unityDrawer"] = true;
            if (p.prefabOverride && p.isDefaultOverride) field["defaultOverride"] = true;
            if (options != null)
            {
                field["options"] = options;
                // Older protocol-1 rows looked identical for a named flags
                // value. Advertise the script-flags-aware choice check per row.
                if (enumChecked) field["enumChoice"] = 1;
            }
            if (kind == "summary")
            {
                DescribeCoordinates(p, field, writable);
                if (writable && p.propertyType == SerializedPropertyType.Enum && enumChecked)
                {
                    var offer = EditorInspectorEdit.ScriptFlagTable(p);
                    if (offer != null) field["flagEdit"] = offer;
                }
                if (p.propertyType == SerializedPropertyType.AnimationCurve) DescribeCurve(p, field);
#if UNITY_6000_5_OR_NEWER
                if (p.propertyType == SerializedPropertyType.Gradient) DescribeGradient(p, field);
#endif
                if (writable && (p.propertyType == SerializedPropertyType.Integer ||
                    p.propertyType == SerializedPropertyType.Float))
                {
                    string number = EditorInspectorEdit.ScriptNumberKind(p);
                    if (number != null) field["numberEdit"] = number;
                }
#if UNITY_6000_0_OR_NEWER
                EditorInspectorLayers.DescribeRendering(p, field, writable);
#endif
            }
            if (reference != null)
            {
                field["referenceStatus"] = reference["status"];
                if (reference["id"] != null) field["targetId"] = reference["id"];
            }
            return field;
        }

        static bool Group(SerializedProperty p) => p.propertyType == SerializedPropertyType.Generic
            && !p.isArray && !p.isFixedBuffer && p.hasVisibleChildren;

        static bool Descend(SerializedProperty p) => p.depth < MaxDepth && Group(p);

        // Ordinary writes use this walk. Inline preview rows are read-only.
        // Collection item edits require a separate, freshly verified page.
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

        // Protocol-1 callers predating paging omit the page coordinates. A
        // supplied coordinate must always describe this component or field.
        // The removal action uses its page for post-delete navigation only.
        internal static void CheckEditPage(Component component, JObject args, string path)
        {
            if (args["nested"] != null || args["browse"] != null ||
                args["focusSlot"] != null || args["expectedSlots"] != null)
                throw new CliException("Return to the component before editing.");
            if (args["page"] != null)
            {
                int slot = Array.IndexOf(Components(component.gameObject), component);
                if (args["page"].Type != JTokenType.Integer || slot < 0 ||
                    slot / ComponentPage != Page(args, "page"))
                    throw new CliException("Component page changed. Refresh the Inspector.");
            }
            if (args["propertyPage"] == null) return;
            if (args["propertyPage"].Type != JTokenType.Integer)
                throw new CliException("Expected a nonnegative Inspector page.");
            using var selected = new SerializedObject(component);
            PropertyRows(selected, Key(component), Page(args, "propertyPage"), path);
        }

        static JObject Detail(SerializedObject so, string key, int page) =>
            PropertyRows(so, key, page, null);

        // Search only displayed labels and serialized paths from the canonical
        // page walk, including its bounded inline previews. No requested path
        // is ever resolved, and the scan never materializes a field value.
        sealed class FieldFind
        {
            readonly string query;
            readonly int hit;
            int count, ordinal = -1;
            string path;

            internal FieldFind(JObject request, string signature)
            {
                if (request == null || request.Count != 3 || request["signature"]?.Type != JTokenType.String ||
                    (string)request["signature"] != signature || request["query"]?.Type != JTokenType.String ||
                    request["hit"]?.Type != JTokenType.Integer)
                    throw new CliException(Changed);
                query = (string)request["query"];
                hit = Page(request, "hit");
                if (query.Length == 0 || query.Length > 96 || query.Trim() != query ||
                    hit >= MaxRows + PreviewRows)
                    throw new CliException("Search visible fields with up to 96 characters.");
                foreach (char c in query) if (char.IsControl(c)) throw new CliException(Changed);
            }

            internal void Visit(SerializedProperty p, string label, int index)
            {
                if (p.propertyPath.IndexOf(query, StringComparison.OrdinalIgnoreCase) < 0 &&
                    Shorten(label ?? p.displayName, 128).IndexOf(query, StringComparison.OrdinalIgnoreCase) < 0)
                    return;
                if (count++ != hit) return;
                ordinal = index;
                path = p.propertyPath;
            }

            internal JObject Read(SerializedObject so, string key, int page, JObject request)
            {
                PropertyRows(so, key, page, "", this);
                if (ordinal < 0 && (count != 0 || hit != 0)) throw new CliException(Changed);
                // Keep the real index and all ordinary read-only and prefab
                // restrictions intact. The UI highlights this single result.
                var detail = Detail(so, key, ordinal < 0 ? page : ordinal / PropertyPage);
                int index = ordinal % PropertyPage;
                if (ordinal >= 0 && (string)detail["properties"][index]["path"] != path)
                    throw new CliException(Changed);
                detail["fieldFind"] = new JObject {
                    ["request"]=request.DeepClone(), ["count"]=count,
                    ["index"]=ordinal < 0 ? JValue.CreateNull() : new JValue(index)
                };
                return detail;
            }
        }

        // A non-null checkPath runs the identical bounded page walk without
        // materializing unrelated fields or invoking prefab comparisons. An
        // empty path checks only the readback page for an enabled toggle.
        static JObject PropertyRows(SerializedObject so, string key, int page, string checkPath,
            FieldFind find = null)
        {
            if (page < 0 || page >= Pages(MaxRows + PreviewRows, PropertyPage))
                throw new CliException("Property page is out of range.");
            var fields = new JArray();
            int start = page * PropertyPage, count = 0, extra = 0, matches = 0;
            bool omitted = false;

            // Only materialize values for this page, even in a large component.
            JObject Include(SerializedProperty p, string label = null)
            {
                int index = count++;
                find?.Visit(p, label, index);
                if (index < start || index >= start + PropertyPage) return null;
                if (checkPath != null)
                {
                    // Inline previews occupy rows but never grant write access.
                    if (label == null && p.propertyPath == checkPath) ++matches;
                    return null;
                }
                var row = Property(p);
                if (CanBrowse(p)) row["browseChildren"] = true;
                if (label != null)
                {
                    row["label"] = Shorten(label, 128);
                    row["editable"] = false;
                    row.Remove("coordinateEdit");
                    row.Remove("numberEdit");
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
                        header["reason"] = (CanBrowse(p) ? "Browse to see the remaining " : "Open Unity for the remaining ")
                            + (size - shown) + " items.";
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
                    ? (CanBrowse(p) ? "Browse to see the rest of this group." : "Open Unity for the rest of this group.")
                    : "Inspect the fields below.";
            }

            int canonical = Walk(so, (p, index) => {
                var row = Include(p);
                if (Collection(p) || (p.depth >= MaxDepth && Group(p)))
                    Preview(p, row, "", Math.Min(PreviewRows, extra + RowsPerGroup));
                return true;
            });
            int pages = Pages(count, PropertyPage);
            if (page >= pages) throw new CliException("Property page changed. Refresh the Inspector.");
            if (checkPath != null)
            {
                if (checkPath.Length != 0 && matches != 1)
                    throw new CliException("Field page changed. Refresh the Inspector.");
                return null;
            }
            DescribePrefabFields(so, fields);
            bool truncated = canonical > MaxRows || omitted;
            return new JObject {
                ["key"]=key, ["page"]=page, ["pages"]=pages, ["properties"]=fields, ["fieldFindVersion"]=1,
                ["nextPage"]=page + 1 < pages ? new JValue(page + 1) : JValue.CreateNull(),
                ["truncated"]=truncated,
                ["reason"]=truncated ? (canonical > MaxRows ? "Field limit reached. Open the full component in Unity."
                    : "Inline preview limited. Browse groups here or open the full component in Unity.") : ""
            };
        }

        internal static JObject Read(GameObject go, JObject args) => ReadSlots(go, Components(go), args);

        // A named type and the old page are not sufficient to rediscover
        // a newly added instance. Read the actual ordered slot in this same
        // Editor turn. A component that hides itself must not expose fields.
        internal static JObject ReadAdded(GameObject go, Component added)
        {
            var components = Components(go);
            if (!added || added.gameObject != go) throw new CliException(Changed);
            int index = Array.IndexOf(components, added);
            if (index < 0) throw new CliException(Changed);
            string key = Key(added);
            if (Find(components, key) != added) throw new CliException(Changed);
            var request = new JObject { ["page"] = index / ComponentPage };
            if (!Hidden(added)) request["key"] = key;
            var panel = ReadSlots(go, components, request);
            panel["focusSlot"] = index + 1;
            panel["added"] = new JObject {
                ["slot"] = index + 1, ["key"] = key, ["type"] = added.GetType().AssemblyQualifiedName
            };
            return panel;
        }

        static JObject ReadSlots(GameObject go, Component[] components, JObject args)
        {
            int page = Page(args, "page"), pages = Pages(components.Length, ComponentPage);
            if (page >= pages) throw new CliException("Component page changed. Refresh the Inspector.");
            string key = CliArgs.Str(args, "key", "");
            var target = string.IsNullOrEmpty(key) ? null : Find(components, key);
            if (target && Hidden(target)) throw new CliException("Hidden component. Open it in Unity.");
            var slots = new SlotIndex(args?["browse"]);
            int focus = Page(args, "focusSlot");
            if (args?["browse"] != null && (target || focus != 0)) throw new CliException(Changed);
            if (args?["focusSlot"] != null)
            {
                if (focus < 1 || focus > components.Length || (focus - 1) / ComponentPage != page ||
                    args["expectedSlots"]?.Type != JTokenType.String)
                    throw new CliException(Changed);
                var slot = components[focus - 1];
                if ((slot && !Hidden(slot)) ? target != slot : target != null)
                    throw new CliException(Changed);
            }
            using (var selected = target ? new SerializedObject(target) : null)
            {
                string signature = Fingerprint(go, components, key, selected, slots);
                if (args?["expectedSlots"] != null)
                {
                    // Browser pages carry the membership signature only. An
                    // expanded card also has a separate per-field signature.
                    string membership = target ? Fingerprint(go, components, "", null) : signature;
                    if (args["expectedSlots"].Type != JTokenType.String || (string)args["expectedSlots"] != membership)
                        throw new CliException(Changed);
                }
                var rows = new JArray();
                var end = Math.Min(components.Length, (page + 1) * ComponentPage);
                for (int i = page * ComponentPage; i < end; i++) rows.Add(Row(components[i], i, selected));
                var result = new JObject {
                    ["page"]=page, ["pages"]=pages, ["count"]=components.Length,
                    ["signature"]=signature, ["components"]=rows
                };
                slots.Write(result);
                if (focus != 0) result["focusSlot"] = focus;
                if (args?["fieldFind"] != null)
                {
                    if (!target || args["nested"] != null || args["browse"] != null || args["focusSlot"] != null ||
                        args["expectedSlots"] != null || args["propertyPage"]?.Type != JTokenType.Integer ||
                        args["page"]?.Type != JTokenType.Integer || Array.IndexOf(components, target) / ComponentPage != page ||
                        !(args["fieldFind"] is JObject request))
                        throw new CliException(Changed);
                    result["detail"] = new FieldFind(request, signature)
                        .Read(selected, key, Page(args, "propertyPage"), request);
                }
                else if (args?["nested"] != null)
                {
                    if (!target || args["focusSlot"] != null || args["expectedSlots"] != null ||
                        Array.IndexOf(components, target) / ComponentPage != page ||
                        !(args["nested"] is JObject nested))
                        throw new CliException(Changed);
                    result["detail"] = NestedDetail(selected, key, signature, nested, Page(args, "propertyPage"));
                }
                else if (selected != null) result["detail"] = Detail(selected, key, Page(args, "propertyPage"));
                return result;
            }
        }
    }
}
