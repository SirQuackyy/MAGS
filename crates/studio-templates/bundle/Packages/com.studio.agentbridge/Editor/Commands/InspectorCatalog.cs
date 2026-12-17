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
        static JObject Row(GameObject go, Entry entry)
        {
            string issue = EditorInspectorEdit.DescribeAddIssue(go, entry.Type, out var required);
            var row = new JObject {
                ["type"] = entry.Id, ["name"] = entry.Name, ["menu"] = entry.Menu, ["reason"] = issue
            };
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
            int pages = Math.Max(1, (matches.Length + size - 1) / size);
            int page = Mathf.Clamp((int?)args["page"] ?? 0, 0, pages - 1);
            return new JObject {
                ["signature"] = EditorInspector.Signature(go, ""), ["assemblySearch"] = true,
                ["query"] = query, ["count"] = matches.Length, ["page"] = page, ["pages"] = pages,
                ["items"] = new JArray(matches.Skip(page * size).Take(size).Select(e => Row(go, e)))
            };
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
