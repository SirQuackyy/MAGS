// Inspect ordinary serialized groups without expanding the inline preview.
// Only a separately verified, bounded script collection can offer item edits.
// Never invoke a custom Editor or a CLR getter.
using System;
using System.Collections.Generic;
using System.IO;
using System.Security.Cryptography;
using UnityEngine;
using Newtonsoft.Json.Linq;
using UnityEditor;

namespace Studio.AgentBridge
{
    internal static partial class EditorInspector
    {
        const int BrowseDepth = 12;

        static bool CanBrowse(SerializedProperty p, HashSet<long> ancestors = null)
        {
            if (p == null || p.depth >= BrowseDepth || p.isFixedBuffer || p.propertyPath.Length > 512)
                return false;
            if (p.propertyType == SerializedPropertyType.ManagedReference)
                return !p.serializedObject.isEditingMultipleObjects && !p.hasMultipleDifferentValues &&
                    p.hasVisibleChildren && !string.IsNullOrEmpty(p.managedReferenceFullTypename) &&
                    p.managedReferenceId >= 0 && !(ancestors?.Contains(p.managedReferenceId) ?? false);
            return p.propertyType == SerializedPropertyType.Generic &&
                (Collection(p) ? p.arraySize > 0 : Group(p));
        }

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

        // A collection is not a bag of writable paths. Only direct, bounded
        // script fields with a known declaration can produce an edit offer.
        // Native arrays (including materials), managed references, nested
        // objects and fields with custom drawers retain read-only browsing.
        const int MaxEditableItems = 256;
        static JObject ElementOffer(SerializedProperty parent, string key, JObject route)
        {
            if (!(parent.serializedObject.targetObject is MonoBehaviour c) ||
                !(route["trail"] is JArray trail) || trail.Count != 0 || parent.depth != 0 ||
                !Collection(parent) || parent.arraySize < 1 || parent.arraySize > MaxEditableItems ||
                parent.propertyPath.Length > 480 || parent.propertyPath.Contains(".") ||
                !string.IsNullOrEmpty(Restriction(parent)) || EditorInspectorDrawers.Owns(parent) ||
                PrefabOrigin(c) == "unresolved") return null;
            var field = EditorInspectorEdit.ScriptField(parent);
            if (field == null || field.IsInitOnly || field.IsStatic ||
                field.IsDefined(typeof(PropertyAttribute),true) || field.IsDefined(typeof(SerializeReference),true) ||
                field.IsDefined(typeof(HideInInspector),true) || field.IsDefined(typeof(NonSerializedAttribute),true) ||
                (!field.IsPublic && !field.IsDefined(typeof(SerializeField),true))) return null;
            var type = field.FieldType;
            var element = type.IsArray && type.GetArrayRank() == 1 ? type.GetElementType() :
                type.IsGenericType && type.GetGenericTypeDefinition() == typeof(List<>) ?
                    type.GetGenericArguments()[0] : null;
            var kind = element == typeof(int) ? "int" : element == typeof(float) ? "float" :
                element == typeof(bool) ? "bool" : element == typeof(Vector2) ? "vector2" :
                element == typeof(Vector3) ? "vector3" : element == typeof(Vector4) ? "vector4" : null;
            if (kind == null || EditorInspectorDrawers.OwnsElement(element)) return null;
            int slot = Array.IndexOf(Components(c.gameObject),c) + 1;
            if (slot <= 0 || Key(c) != key) return null;
            string digest = ElementDigest(parent,kind);
            if (digest == null) return null;
            return new JObject {
                ["version"]=1, ["parent"]=parent.propertyPath, ["slot"]=slot, ["count"]=parent.arraySize,
                ["kind"]=kind, ["digest"]=digest, ["key"]=key
            };
        }

        // Include every sibling, even on another page. Fingerprint the exact
        // native values and their override flags, not a formatted JSON preview.
        // Only the edited item's own override may change on an instance.
        internal static string ElementDigest(SerializedProperty parent, string kind, int edited = -1)
        {
            if (parent == null || !Collection(parent) || parent.arraySize < 1 || parent.arraySize > MaxEditableItems)
                return null;
            using var stream = new MemoryStream();
            using var writer = new BinaryWriter(stream);
            writer.Write(parent.propertyPath);
            writer.Write(kind);
            writer.Write(parent.arraySize);
            bool Real(float value)
            {
                writer.Write(value);
                return float.IsFinite(value);
            }
            for (int i=0; i<parent.arraySize; i++)
            {
                using var item=parent.GetArrayElementAtIndex(i);
                if (item==null || !item.editable || item.isFixedBuffer || item.hasMultipleDifferentValues ||
                    item.propertyPath!=parent.propertyPath+".Array.data["+i+"]") return null;
                if (i!=edited) writer.Write(item.prefabOverride);
                switch (item.propertyType)
                {
                    case SerializedPropertyType.Boolean when kind=="bool": writer.Write(item.boolValue); break;
                    case SerializedPropertyType.Integer when kind=="int" && item.numericType==SerializedPropertyNumericType.Int32:
                        writer.Write(item.intValue); break;
                    case SerializedPropertyType.Float when kind=="float" && item.numericType==SerializedPropertyNumericType.Float:
                        if (!Real(item.floatValue)) return null;
                        break;
                    case SerializedPropertyType.Vector2 when kind=="vector2":
                        var xy=item.vector2Value;
                        if (!Real(xy.x) || !Real(xy.y)) return null;
                        break;
                    case SerializedPropertyType.Vector3 when kind=="vector3":
                        var xyz=item.vector3Value;
                        if (!Real(xyz.x) || !Real(xyz.y) || !Real(xyz.z)) return null;
                        break;
                    case SerializedPropertyType.Vector4 when kind=="vector4":
                        var xyzw=item.vector4Value;
                        if (!Real(xyzw.x) || !Real(xyzw.y) || !Real(xyzw.z) || !Real(xyzw.w)) return null;
                        break;
                    default: return null;
                }
            }
            writer.Flush();
            stream.Position=0;
            using var sha=SHA256.Create();
            return BitConverter.ToString(sha.ComputeHash(stream)).Replace("-","").ToLowerInvariant();
        }

        internal static int CheckElement(Component component, JObject args)
        {
            if (!(args["elementEdit"] is JObject offer) || !(args["nested"] is JObject nested) ||
                args["key"]?.Type!=JTokenType.String || (string)args["key"]!=Key(component) ||
                args["kind"]?.Type!=JTokenType.String || args["path"]?.Type!=JTokenType.String ||
                !JToken.DeepEquals(args["kind"],offer["kind"]) ||
                !JToken.DeepEquals(args["signature"],nested["signature"])) throw new CliException(Changed);
            foreach (var arg in args.Properties())
                switch (arg.Name)
                {
                    case "action": case "op": case "id": case "editorEpoch": case "revision":
                    case "key": case "path": case "kind": case "signature": case "value":
                    case "page": case "propertyPage": case "elementEdit": case "elementIndex": case "nested": break;
                    default: throw new CliException(Changed);
                }
            int slot=Ordinal(offer["slot"]), index=Ordinal(args["elementIndex"]);
            if (slot<1 || Ordinal(args["page"])!=(slot-1)/ComponentPage ||
                Ordinal(args["propertyPage"])!=index/PropertyPage) throw new CliException(Changed);
            // Rebuild the original root row and bounds from the supplied
            // ordinals. Never seek to a path chosen by the client.
            var detail=Read(component.gameObject,args)["detail"];
            if (!JToken.DeepEquals(detail["elementEdit"],offer) ||
                !(detail["properties"] is JArray rows) || index%PropertyPage>=rows.Count ||
                !JToken.DeepEquals(rows[index%PropertyPage]["path"],args["path"]) ||
                !JToken.DeepEquals(rows[index%PropertyPage]["elementIndex"],args["elementIndex"]))
                throw new CliException(Changed);
            return index;
        }

        internal static JObject ReadEditedElement(GameObject go, JObject args)
        {
            var route=(JObject)args["nested"].DeepClone();
            route["signature"]=Signature(go,(string)args["key"]);
            return Read(go,new JObject {["key"]=args["key"],["page"]=args["page"],
                ["propertyPage"]=args["propertyPage"],["nested"]=route});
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
                // IDs are local to the inspected component. Reject repeated
                // references only on the active trail so sibling aliases are readable.
                var ancestors = new HashSet<long>();
                void Enter(SerializedProperty field)
                {
                    if (!CanBrowse(field, ancestors)) throw new CliException(Changed);
                    if (field.propertyType == SerializedPropertyType.ManagedReference)
                        ancestors.Add(field.managedReferenceId);
                }
                if (parent == null || parent.propertyPath != path) throw new CliException(Changed);
                Enter(parent);
                foreach (var step in trail)
                {
                    SerializedProperty next = null;
                    Window(parent, Ordinal(step), 1, (child, _) => next = child.Copy(), out _);
                    parent.Dispose();
                    parent = next;
                    Enter(parent);
                }

                bool array = Collection(parent);
                JObject offer=null;
                if (array)
                {
                    // A failed edit capability check must not hide a readable page.
                    try { offer=ElementOffer(parent,key,route); }
                    catch (Exception) { offer=null; }
                }
                int start = page * PropertyPage;
                var rows = new JArray();
                int count = Window(parent, start, PropertyPage, (child, i) => {
                    var row = Property(child);
                    if (array) row["label"] = "[" + i + "] " + Shorten(child.displayName, 96);
                    row["editable"] = false;
                    if (offer!=null && (string)row["kind"]==(string)offer["kind"])
                    {
                        // A legacy desktop still sees editable=false.
                        row["elementIndex"]=i;
                    }
                    if (CanBrowse(child, ancestors))
                    {
                        row["browseChildren"] = true;
                        row["reason"] = child.propertyType == SerializedPropertyType.ManagedReference
                            ? "Browse the saved reference fields." : "Browse nested fields.";
                    }
                    else if (child.propertyType == SerializedPropertyType.ManagedReference &&
                        ancestors.Contains(child.managedReferenceId))
                        row["reason"] = "References an object already in this preview.";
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
                var detail = new JObject {
                    ["key"]=key, ["nested"]=route.DeepClone(), ["parentPath"]=parent.propertyPath,
                    ["elementCount"]=count, ["page"]=page, ["pages"]=pages, ["properties"]=rows,
                    ["nextPage"]=page + 1 < pages ? new JValue(page + 1) : JValue.CreateNull(),
                    ["truncated"]=limited,
                    ["reason"]=limited ? "Field limit reached. Open the full group in Unity." : ""
                };
                if (offer!=null) detail["elementEdit"]=offer;
                return detail;
            }
            finally { parent?.Dispose(); }
        }
    }
}
