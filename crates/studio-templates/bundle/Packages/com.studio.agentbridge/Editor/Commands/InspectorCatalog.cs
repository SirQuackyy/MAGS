using System;
using System.Collections.Generic;
using System.Linq;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.Compilation;
using UnityEngine;

namespace Studio.AgentBridge
{
    // Resolve add operations only against the same Editor-domain inventory used
    // by the picker. Never construct a type from a caller-provided string.
    internal static class InspectorCatalog
    {
        sealed class Entry
        {
            internal Type Type;
            internal string Id, Name, Menu, SearchIdentity;
        }

        static Entry[] entries;
        static Entry[] Entries => entries ?? (entries = Discover());

        static Entry[] Discover()
        {
            var editorOnly = new HashSet<string>(CompilationPipeline.GetAssemblies()
                .Where(a => (a.flags & AssemblyFlags.EditorAssembly) != 0).Select(a => a.name));
            var rows = new List<Entry>();
            foreach (var t in TypeCache.GetTypesDerivedFrom<Component>())
            {
                if (t.IsAbstract || t.ContainsGenericParameters || t.IsInterface ||
                    !t.IsClass || t.IsDefined(typeof(ObsoleteAttribute), true) ||
                    t.Assembly.IsDynamic || t.AssemblyQualifiedName == null) continue;
                string assembly = t.Assembly.GetName().Name;
                if (editorOnly.Contains(assembly) || assembly.StartsWith("UnityEditor", StringComparison.Ordinal)
                    || assembly.EndsWith(".Editor", StringComparison.Ordinal)) continue;
                var attr = Attribute.GetCustomAttribute(t, typeof(AddComponentMenu), false) as AddComponentMenu;
                if (attr != null && string.IsNullOrWhiteSpace(attr.componentMenu)) continue;
                var label = ObjectNames.NicifyVariableName(t.Name);
                rows.Add(new Entry {
                    Type = t, Id = t.AssemblyQualifiedName, Name = label,
                    SearchIdentity = t.FullName + ", " + assembly,
                    Menu = attr?.componentMenu ?? ((typeof(MonoBehaviour).IsAssignableFrom(t)
                        ? "Scripts/" + (t.Namespace ?? assembly) : (t.Namespace ?? assembly)) + "/" + label)
                });
            }
            return rows.OrderBy(e => e.Name, StringComparer.OrdinalIgnoreCase)
                .ThenBy(e => e.Id, StringComparer.Ordinal).ToArray();
        }

        // Catalog links only locate another row. Never make the source addable
        // or install an implicit dependency. Skip abstract classes, conflicting
        // types, duplicate full names and dependencies that need another step.
        static JObject Row(GameObject go, Entry entry, Lazy<JObject> uiChild)
        {
            string issue = EditorInspectorEdit.DescribeAddIssue(go, entry.Type, out var required);
            var row = new JObject {
                ["type"] = entry.Id, ["name"] = entry.Name, ["menu"] = entry.Menu, ["reason"] = issue
            };
            if (required == typeof(RectTransform) || entry.Type == typeof(RectTransform))
            {
                // This is never permission to add the requested component or
                // replace a Transform. Old clients continue to show a blocked row.
                row["reason"] = go.transform is RectTransform ? "RectTransform already attached." :
                    "Needs a UI object. Create a RectTransform child in Unity.";
                string type = entry.Type.FullName;
                if (string.IsNullOrEmpty(type) || type.Length > 96 || type.Any(char.IsControl) ||
                    Entries.Count(e => string.Equals(e.Type.FullName, type, StringComparison.OrdinalIgnoreCase)) != 1)
                    return row;
                var preview = uiChild.Value;
                if (preview == null) return row;
                row["uiChild"] = preview.DeepClone();
                row["uiChild"]["forType"] = entry.Id;
                return row;
            }
            string query = required?.FullName;
            if (string.IsNullOrEmpty(query) || query.Length > 96 || required == entry.Type ||
                query.Any(c => !char.IsLetterOrDigit(c) && c != '.' && c != '_' && c != '+')) return row;
            var candidates = Entries.Where(e => string.Equals(e.Type.FullName, query,
                StringComparison.OrdinalIgnoreCase)).Take(2).ToArray();
            if (candidates.Length == 1 && candidates[0].Type == required &&
                EditorInspectorEdit.AddIssue(go, required) == "")
                row["prerequisite"] = candidates[0].Id;
            return row;
        }

        internal static JObject Page(GameObject go, JObject args)
        {
            string query = ((string)args["query"] ?? "").Trim();
            if (query.Length > 96) throw new CliException("Search with up to 96 characters.");
            const int size = 8;
            bool Match(string text) => text.IndexOf(query, StringComparison.OrdinalIgnoreCase) >= 0;
            var matches = Entries.Where(e => Match(e.Name) || Match(e.Menu) || Match(e.SearchIdentity))
                .OrderByDescending(e => string.Equals(e.Type.FullName,query,StringComparison.OrdinalIgnoreCase))
                .ThenByDescending(e => string.Equals(e.Name,query,StringComparison.OrdinalIgnoreCase)
                    || string.Equals(e.Type.Name,query,StringComparison.OrdinalIgnoreCase))
                .ThenByDescending(e => e.Name.StartsWith(query,StringComparison.OrdinalIgnoreCase)).ToArray();
            // Unsupported metadata disables this offer without hiding the
            // rest of the catalog. A missing offer also fails revalidation.
            var uiChild = new Lazy<JObject>(() =>
            {
                try { return EditorInspectorEdit.UiChildPreview(go); }
                catch (Exception) { return null; }
            });
            int pages = Math.Max(1, (matches.Length + size - 1) / size);
            int page = Mathf.Clamp((int?)args["page"] ?? 0, 0, pages - 1);
            return new JObject {
                ["signature"] = EditorInspector.Signature(go, ""), ["assemblySearch"] = true,
                ["query"] = query, ["count"] = matches.Length, ["page"] = page, ["pages"] = pages,
                ["items"] = new JArray(matches.Skip(page * size).Take(size).Select(e => Row(go, e, uiChild)))
            };
        }

        // This route is deliberately separate from add. An older package
        // cannot interpret the request as permission to alter the parent.
        internal static GameObject CreateUiChild(GameObject go, JObject args, Action attached)
        {
            const string stale = "UI parent or component changed. Reopen Add Component.";
            if ((string)args["op"] != "createUiChild" || args["type"]?.Type != JTokenType.String ||
                args["query"]?.Type != JTokenType.String || args["page"]?.Type != JTokenType.Integer ||
                !(args["uiChild"] is JObject offer) || args.Properties().Any(p =>
                    !new[] { "action", "id", "revision", "editorEpoch", "op", "type", "query", "page",
                        "signature", "label", "uiChild", "treeRevision", "sceneSet" }.Contains(p.Name)))
                throw new CliException(stale);
            void Verify()
            {
                attached?.Invoke();
                if (!go) throw new CliException(stale);
                var page = Page(go, args);
                var items = page["items"].OfType<JObject>().Where(item =>
                    JToken.DeepEquals(item["type"], args["type"])).ToArray();
                if (items.Length != 1 || !JToken.DeepEquals(items[0]["uiChild"], offer) ||
                    !JToken.DeepEquals(items[0]["name"], args["label"]) ||
                    !JToken.DeepEquals(page["signature"], args["signature"]) ||
                    !JToken.DeepEquals(page["query"], args["query"]) ||
                    !JToken.DeepEquals(page["page"], args["page"])) throw new CliException(stale);
            }
            Verify();
            var parent = go.transform;
            var ancestor = parent.parent;
            var position = parent.localPosition;
            var rotation = parent.localRotation;
            var scale = parent.localScale;
            bool active = go.activeSelf;
            var children = Enumerable.Range(0, parent.childCount).Select(parent.GetChild).ToArray();
            var name = (string)offer["name"];
            var layer = (int)offer["layer"];
            var center = new Vector2(.5f, .5f);
            var size = new Vector2(100f, 100f);
            GameObject child = null;
            RectTransform rect = null;
            void Readback()
            {
                if (!go || !parent || !child || !rect || child.scene != go.scene || rect.parent != parent ||
                    go.transform != parent || parent.parent != ancestor || go.activeSelf != active ||
                    go.name != (string)offer["parentName"] || go.layer != layer ||
                    !parent.localPosition.Equals(position) || !parent.localScale.Equals(scale) ||
                    !parent.localRotation.Equals(rotation) || (string)args["signature"] != EditorInspector.Signature(go, "") ||
                    parent.childCount != children.Length + 1 || parent.GetChild(children.Length) != rect ||
                    children.Where((s, i) => !s || parent.GetChild(i) != s).Any() ||
                    child.name != name || child.layer != layer || !child.activeSelf || rect.childCount != 0 ||
                    child.GetComponents<Component>().Length != 1 || rect.anchorMin != center || rect.anchorMax != center ||
                    rect.pivot != center || rect.sizeDelta != size || rect.anchoredPosition3D != Vector3.zero ||
                    rect.localScale != Vector3.one || rect.localRotation != Quaternion.identity)
                    throw new CliException("Unity could not verify the new UI child. Check the hierarchy.");
            }
            const string label = "MAGS Create UI Child";
            EditorInspectorEdit.GroupChange(go, label, () =>
            {
                child = new GameObject(name, typeof(RectTransform));
                if (child.scene != go.scene)
                    UnityEngine.SceneManagement.SceneManager.MoveGameObjectToScene(child, go.scene);
                Undo.RegisterCreatedObjectUndo(child, label);
                rect = (RectTransform)child.transform;
                Undo.SetTransformParent(rect, parent, false, label);
                Undo.RecordObject(child, label);
                child.layer = layer;
                Undo.RecordObject(rect, label);
                rect.anchorMin = rect.anchorMax = rect.pivot = center;
                rect.sizeDelta = size;
                rect.anchoredPosition3D = Vector3.zero;
                rect.localScale = Vector3.one;
                rect.localRotation = Quaternion.identity;
                Readback();
            }, Readback, Verify);
            return child;
        }

        internal static void CheckType(string id)
        {
            if (!Entries.Any(e => e.Id == id)) throw new CliException("Component is no longer available. Search again.");
        }

        // An invalidation hint only. The authoritative signature and property
        // eligibility are recomputed independently when committing an edit.
        internal static string Stamp(GameObject go)
        {
            var stamp = new System.Text.StringBuilder();
            stamp.Append(EditorInspectorEdit.HierarchyIssue(go));
            foreach (var c in go.GetComponents<Component>())
            {
                if (c) stamp.Append(EditorInspector.Key(c)).Append('.').Append(EditorUtility.GetDirtyCount(c));
                stamp.Append('/');
            }
            return Hash128.Compute(stamp.ToString()).ToString();
        }
    }
}
