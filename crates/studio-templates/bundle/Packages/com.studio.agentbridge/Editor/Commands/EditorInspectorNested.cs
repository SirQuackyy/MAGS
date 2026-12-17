// Inspect ordinary serialized groups without expanding the component's inline
// preview or the set of paths eligible for edits. No custom Editor or CLR getter.
using System;
using Newtonsoft.Json.Linq;
using UnityEditor;

namespace Studio.AgentBridge
{
    internal static partial class EditorInspector
    {
        const int BrowseDepth = 12;

        static bool CanBrowse(SerializedProperty p) => p != null && p.depth < BrowseDepth &&
            p.propertyType == SerializedPropertyType.Generic && !p.isFixedBuffer &&
            p.propertyPath.Length <= 512 && (Collection(p) ? p.arraySize > 0 : Group(p));

        static int Ordinal(JToken token)
        {
            if (token?.Type != JTokenType.Integer || !int.TryParse(token.ToString(), out int n) || n < 0)
                throw new CliException(Changed);
            return n;
        }

        // Visit just the requested window. Array reads seek directly to the
        // requested indices, even on the last page. Groups skip subtrees and
        // count only their immediate visible children, with a finite scan cap.
        static int Window(SerializedProperty parent, int start, int length,
            Action<SerializedProperty, int> visit, out bool limited)
        {
            limited = false;
            if (Collection(parent))
            {
                int size = parent.arraySize;
                if (start >= size) throw new CliException(Changed);
                int end = start + Math.Min(length, size - start);
                for (int i = start; i < end; i++)
                {
                    using var element = parent.GetArrayElementAtIndex(i);
                    if (element == null) throw new CliException(Changed);
                    visit(element, i);
                }
                return size;
            }
            int count = 0;
            using var child = parent.Copy();
            bool enter = true;
            while (child.NextVisible(enter) && child.depth > parent.depth)
            {
                enter = false;
                if (child.depth != parent.depth + 1) throw new CliException(Changed);
                if (count == MaxRows) { limited = true; break; }
                if (count >= start && count - start < length) visit(child, count);
                count++;
            }
            if (start >= count) throw new CliException(Changed);
            return count;
        }

        static JObject NestedDetail(SerializedObject so, string key, string signature, JObject route, int page)
        {
            // A caller supplies ordinals only. Recompute the visible source row
            // under this exact component revision, never accept a caller's path.
            if (route.Count != 4 || route["signature"]?.Type != JTokenType.String ||
                (string)route["signature"] != signature || !(route["trail"] is JArray trail) ||
                trail.Count >= BrowseDepth || page < 0 || page >= Pages(int.MaxValue, PropertyPage))
                throw new CliException(Changed);
            int index = Ordinal(route["index"]), sourcePage = Ordinal(route["sourcePage"]);
            var origin = (JArray)Detail(so, key, sourcePage)["properties"];
            if (index >= origin.Count || (bool?)origin[index]["browseChildren"] != true)
                throw new CliException(Changed);
            string path = (string)origin[index]["path"];
            var parent = so.FindProperty(path);
            try
            {
                if (!CanBrowse(parent) || parent.propertyPath != path) throw new CliException(Changed);
                foreach (var step in trail)
                {
                    SerializedProperty next = null;
                    Window(parent, Ordinal(step), 1, (child, _) => next = child.Copy(), out _);
                    parent.Dispose();
                    parent = next;
                    if (!CanBrowse(parent)) throw new CliException(Changed);
                }

                bool array = Collection(parent);
                int start = page * PropertyPage;
                var rows = new JArray();
                int count = Window(parent, start, PropertyPage, (child, i) => {
                    var row = Property(child);
                    if (array) row["label"] = "[" + i + "] " + Shorten(child.displayName, 96);
                    row["editable"] = false;
                    if (CanBrowse(child))
                    {
                        row["browseChildren"] = true;
                        row["reason"] = "Browse nested fields.";
                    }
                    else if (string.IsNullOrEmpty((string)row["reason"]))
                        row["reason"] = "Read only in this preview.";
                    // Find follows a reference from a verified root page. A
                    // nested ordinal does not identify a root property.
                    row.Remove("targetId");
                    if ((string)row["referenceStatus"] == "scene") row["referenceStatus"] = "preview";
                    rows.Add(row);
                }, out bool limited);
                DescribePrefabFields(so, rows);
                int pages = Pages(count, PropertyPage);
                return new JObject {
                    ["key"]=key, ["nested"]=route.DeepClone(), ["parentPath"]=parent.propertyPath,
                    ["elementCount"]=count, ["page"]=page, ["pages"]=pages, ["properties"]=rows,
                    ["nextPage"]=page + 1 < pages ? new JValue(page + 1) : JValue.CreateNull(),
                    ["truncated"]=limited,
                    ["reason"]=limited ? "Field limit reached. Open the full group in Unity." : ""
                };
            }
            finally { parent?.Dispose(); }
        }
    }
}
