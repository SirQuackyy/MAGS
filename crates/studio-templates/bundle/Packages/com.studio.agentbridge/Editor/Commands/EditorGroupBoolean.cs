using System;
using System.Collections.Generic;
using System.Linq;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;
using Object = UnityEngine.Object;

namespace Studio.AgentBridge
{
    // Compare serialized component data and confirm supported edits through Unity.
    internal static class EditorGroupBoolean
    {
        const string Stale = "The reviewed components changed or expired. Review the group again.";
        sealed class Offer
        {
            internal string Token, Field, Epoch;
            internal bool Value;
            internal long Revision, Tree;
            internal Component[] Components;
            internal string[] Signatures;
            internal JArray Targets;
            internal double Expires;
            internal int QuietUpdates;
        }

        static Offer pending;

        static EditorGroupBoolean()
        {
            Selection.selectionChanged += Invalidate;
            EditorApplication.hierarchyChanged += Invalidate;
            Undo.undoRedoPerformed += Invalidate;
        }

        static void Invalidate()
        {
            pending = null;
            EditorApplication.update -= Observe;
        }

        static void Observe()
        {
            var offer = pending;
            if (offer == null) return;
            if (EditorApplication.timeSinceStartup >= offer.Expires || !SelectionMatches(offer.Components))
                Invalidate();
            else if (offer.QuietUpdates < 2)
                offer.QuietUpdates++;
        }

        static string PathFor(string field, Type type)
        {
            if (field == "isTrigger" && (type == typeof(BoxCollider) || type == typeof(SphereCollider)
                || type == typeof(CapsuleCollider))) return "m_IsTrigger";
            if (field == "useGravity" && type == typeof(Rigidbody)) return "m_UseGravity";
            throw new CliException("Use Unity to edit this component across multiple objects.");
        }

        static bool Read(Component component, string path)
        {
            if (path == null)
            {
                var issue = EditorInspectorEdit.ToggleIssue(component);
                if (issue != "") throw new CliException(issue);
                return EditorUtility.GetObjectEnabled(component) == 1;
            }
            using (var record = new SerializedObject(component))
            using (var property = record.FindProperty(path))
            {
                if (property == null || !property.editable || property.propertyType != SerializedPropertyType.Boolean)
                    throw new CliException("This property is not editable in the group.");
                return property.boolValue;
            }
        }

        static string Signature(Component component, string key)
        {
            // Bind parent, scene-instance slots and the prefab source the
            // review represents, including a source edit with equal values.
            var path = new JArray();
            for (var t = component.transform; t; t = t.parent)
                path.Add(new JArray(EditorInspector.Key(t), t.name, t.GetSiblingIndex()));
            var source = PrefabUtility.GetCorrespondingObjectFromSource(component);
            if (source)
            {
                path.Add(EditorInspector.Key(source));
                path.Add(AssetDatabase.GetAssetDependencyHash(AssetDatabase.GetAssetPath(source)).ToString());
            }
            path.Add(EditorInspector.Signature(component.gameObject, key));
            return path.ToString(Newtonsoft.Json.Formatting.None);
        }

        static (JArray Members, List<(Component Component, int Slot)> Matches) MatchComponents(
            JObject args, JObject state, Dictionary<string, GameObject> map, long snapshotRevision, bool exactAssembly)
        {
            if (EditorApplication.isPlayingOrWillChangePlaymode || PrefabStageUtility.GetCurrentPrefabStage() != null ||
                args["expectedEpoch"]?.Type != JTokenType.String || (string)args["expectedEpoch"] != Bridge.Epoch ||
                args["revision"]?.Type != JTokenType.Integer || (long)args["revision"] != (long)state["revision"] ||
                args["treeRevision"]?.Type != JTokenType.Integer || (long)args["treeRevision"] != snapshotRevision ||
                snapshotRevision != (long)state["treeRevision"] ||
                !(state["selectionGroup"] is JObject group) || !(group["members"] is JArray members) ||
                !(args["expected"] is JArray expected) || expected.Count != members.Count ||
                members.Count < 2 || members.Count > 16 || members.Count != Selection.count)
                throw new CliException(Stale);

            string type = CliArgs.RequireStr(args, "type");
            string assembly = exactAssembly ? CliArgs.RequireStr(args, "assembly") : null;
            var matched = new List<(Component Component, int Slot)>();
            var active = SceneManager.GetActiveScene();
            for (int i = 0; i < members.Count; i++)
            {
                if (expected[i].Type != JTokenType.String ||
                    (string)expected[i] != (string)members[i]["id"] ||
                    !map.TryGetValue((string)expected[i], out var go) || !go ||
                    EditorObjects.Id(go) != (string)expected[i] || go.scene != active ||
                    EditorSceneManager.IsPreviewScene(go.scene))
                    throw new CliException(Stale);

                var slots = go.GetComponents<Component>();
                if (slots.Length > 64 || slots.Any(component => !component))
                    throw new CliException("Resolve missing scripts or inspect this group in Unity.");
                var matches = slots.Select((component, slot) => (component, slot))
                    .Where(entry => entry.component.GetType().FullName == type &&
                        (assembly == null || entry.component.GetType().Assembly.GetName().Name == assembly))
                    .ToArray();
                if (matches.Length != 1)
                    throw new CliException("Review objects with one matching component each.");
                matched.Add(matches[0]);
            }
            var components = matched.Select(entry => entry.Component).ToArray();
            if (!SelectionMatches(components) || components.Distinct().Count() != components.Length)
                throw new CliException(Stale);
            return (expected, matched);
        }

        const int FieldsPerPage = 8, FieldLimit = 128;

        static JObject Compare(JObject args, JObject state, Dictionary<string, GameObject> map,
            long snapshotRevision)
        {
            if (args["page"]?.Type != JTokenType.Integer || (long)args["page"] < 0 ||
                (long)args["page"] >= FieldLimit / FieldsPerPage)
                throw new CliException("Component comparison page is out of range.");
            int page = (int)args["page"], count = 0;
            var (expected, matches) = MatchComponents(args, state, map, snapshotRevision, true);
            var fields = new JArray();
            var records = new List<SerializedObject>();
            try
            {
                foreach (var (component, _) in matches)
                {
                    if (EditorUtility.IsPersistent(component) ||
                        (component.hideFlags & HideFlags.HideInInspector) != 0)
                        throw new CliException("Inspect this protected component in Unity.");
                    records.Add(new SerializedObject(component));
                }
                using var first = records[0].GetIterator();
                bool enter = true;
                while (first.NextVisible(enter))
                {
                    enter = false;
                    if (first.depth != 0 || first.propertyPath == "m_Script" ||
                        first.propertyPath == "m_Enabled") continue;
                    int index = count++;
                    if (index >= FieldLimit) break;
                    if (index < page * FieldsPerPage || index >= (page + 1) * FieldsPerPage) continue;
                    string path = first.propertyPath;
                    if (path.Length > 512)
                        throw new CliException("Inspect this long field path in Unity.");
                    var values = new JArray();
                    foreach (var record in records)
                    {
                        using var field = record.FindProperty(path);
                        if (field == null || field.depth != 0 || field.propertyType != first.propertyType)
                            throw new CliException("The selected components have different serialized layouts.");
                        JObject row = EditorInspector.Property(field);
                        // A collection summary can describe its size but cannot establish value equality.
                        string kind = (string)row["kind"];
                        bool comparable = (kind is "bool" or "int" or "float" or "enum" or
                            "vector2" or "vector3" or "vector4" or "color" or "string") ||
                            field.propertyType == SerializedPropertyType.Hash128;
                        var value = row["value"];
                        if (kind == "string" && value?.Type == JTokenType.String)
                        {
                            // Quotes distinguish empty text from an absent value.
                            // Escape controls so multi-line text fits in the comparison row.
                            value = new JValue(Newtonsoft.Json.JsonConvert.ToString((string)value));
                        }
                        if (kind == "enum" && value?.Type == JTokenType.Integer)
                        {
                            // Include the serialized choice index so duplicate display names
                            // cannot make two different choices look equal.
                            int choice = (int)value;
                            value = new JValue((string)row["options"][choice] + " (#" + choice + ")");
                        }
                        string display = value == null || value.Type == JTokenType.Null ? "" :
                            value.Type == JTokenType.String ? (string)value :
                            value.ToString(Newtonsoft.Json.Formatting.None);
                        bool shortened = display.Length > 160;
                        int end = shortened && char.IsHighSurrogate(display[159]) ? 159 : 160;
                        values.Add(new JObject {
                            ["value"] = shortened ? display.Substring(0, end) + "…" : display,
                            ["comparable"] = comparable && !shortened && value != null && value.Type != JTokenType.Null,
                            ["override"] = field.prefabOverride
                        });
                    }
                    string label = first.displayName;
                    fields.Add(new JObject {
                        ["path"] = path,
                        ["label"] = label.Length > 128 ? label.Substring(0, 128) : label,
                        ["values"] = values
                    });
                }
            }
            finally { foreach (var record in records) record.Dispose(); }
            if (page > 0 && count <= page * FieldsPerPage)
                throw new CliException("Component fields changed. Compare the first page again.");
            return new JObject {
                ["comparison"] = true, ["expected"] = expected.DeepClone(),
                ["type"] = args["type"].DeepClone(), ["assembly"] = args["assembly"].DeepClone(),
                ["page"] = page, ["pages"] = Math.Max(1, (Math.Min(count, FieldLimit) + FieldsPerPage - 1) / FieldsPerPage),
                ["limited"] = count > FieldLimit, ["fields"] = fields
            };
        }

        static Offer Capture(JObject args, JObject state, Dictionary<string, GameObject> map, long snapshotRevision)
        {
            if (args["value"]?.Type != JTokenType.Boolean) throw new CliException(Stale);
            string field = CliArgs.RequireStr(args, "field");
            bool enabled = field == "enabled";
            bool value = (bool)args["value"];
            var (expected, matches) = MatchComponents(args, state, map, snapshotRevision, enabled);
            var components = new List<Component>();
            var signatures = new List<string>();
            var targets = new JArray();
            for (int i = 0; i < matches.Count; i++)
            {
                var (component, slot) = matches[i];
                string path = enabled ? null : PathFor(field, component.GetType());
                if (EditorInspectorEdit.ComponentIssue(component) != "" ||
                    PrefabUtility.GetPrefabInstanceStatus(component.gameObject) == PrefabInstanceStatus.MissingAsset ||
                    PrefabUtility.IsPartOfImmutablePrefab(component))
                    throw new CliException("Open protected or unresolved components in Unity.");
                string key = EditorInspector.Key(component);
                targets.Add(new JObject
                {
                    ["id"] = expected[i].DeepClone(), ["key"] = key, ["slot"] = slot + 1,
                    ["before"] = Read(component, path)
                });
                components.Add(component);
                signatures.Add(Signature(component, key));
            }
            if (targets.All(x => (bool)x["before"] == value))
                throw new CliException("All selected components already have this value.");
            return new Offer
            {
                Field = field, Value = value, Components = components.ToArray(), Targets = targets,
                Signatures = signatures.ToArray(), Epoch = Bridge.Epoch, Tree = snapshotRevision,
                Revision = (long)state["revision"]
            };
        }

        static bool SelectionMatches(IList<Component> components) =>
            Selection.count == components.Count && components.All(c => c) &&
            Selection.activeObject == components[0].gameObject &&
            new HashSet<Object>(components.Select(c => c.gameObject)).SetEquals(Selection.objects);

        internal static JObject Run(JObject args, Func<JObject> state, Dictionary<string, GameObject> map,
            long snapshotRevision)
        {
            string stage = CliArgs.RequireStr(args, "stage");
            if (stage == "compare") return Compare(args, state(), map, snapshotRevision);
            if (stage == "review")
            {
                Invalidate();
                var offer = Capture(args, state(), map, snapshotRevision);
                offer.Token = Guid.NewGuid().ToString("N");
                offer.Expires = EditorApplication.timeSinceStartup + 60;
                pending = offer;
                EditorApplication.update += Observe;
                return new JObject
                {
                    ["token"] = offer.Token, ["field"] = offer.Field, ["value"] = offer.Value,
                    ["targets"] = offer.Targets.DeepClone()
                };
            }
            var shown = pending;
            if (shown == null || (string)args["token"] != shown.Token) throw new CliException(Stale);
            // Consume even on a late cancellation, refusal or uncertain reply.
            Invalidate();
            if (stage == "cancel") return new JObject { ["cancelled"] = true };
            if (stage != "apply" || shown.QuietUpdates < 2 || !JToken.DeepEquals(args["targets"], shown.Targets))
                throw new CliException(Stale);
            void Verify()
            {
                var current = Capture(args, state(), map, snapshotRevision);
                if (EditorApplication.timeSinceStartup >= shown.Expires || shown.Epoch != current.Epoch ||
                    shown.Tree != current.Tree || shown.Revision != current.Revision || shown.Field != current.Field ||
                    shown.Value != current.Value || !shown.Components.SequenceEqual(current.Components) ||
                    !shown.Signatures.SequenceEqual(current.Signatures) || !JToken.DeepEquals(shown.Targets, current.Targets))
                    throw new CliException(Stale);
            }
            Verify();
            bool enabled = shown.Field == "enabled";
            string path = enabled ? null : PathFor(shown.Field, shown.Components[0].GetType());
            var changed = shown.Components.Where((_, i) => (bool)shown.Targets[i]["before"] != shown.Value).ToArray();
            var scene = shown.Components[0].gameObject.scene;
            void Readback()
            {
                if (!SelectionMatches(shown.Components) ||
                    shown.Components.Any(component => component.gameObject.scene != scene || Read(component, path) != shown.Value))
                    throw new CliException("Unity did not confirm the reviewed component values.");
            }
            string label = enabled ? "MAGS Toggle Selected " + shown.Components[0].GetType().Name :
                shown.Field == "isTrigger" ? "MAGS Edit Selected Collider Triggers" : "MAGS Edit Selected Rigidbody Gravity";
            EditorInspectorEdit.GroupChange(shown.Components[0].gameObject, label, () =>
            {
                if (enabled)
                {
                    Undo.RecordObjects(changed, label);
                    foreach (var component in changed)
                    {
                        if (!component || Read(component, path) == shown.Value) throw new CliException(Stale);
                        EditorUtility.SetObjectEnabled(component, shown.Value);
                        if (PrefabUtility.IsPartOfPrefabInstance(component))
                            PrefabUtility.RecordPrefabInstancePropertyModifications(component);
                    }
                }
                else
                {
                    using (var record = new SerializedObject(changed))
                    using (var property = record.FindProperty(path))
                    {
                        if (property == null || !property.editable || property.propertyType != SerializedPropertyType.Boolean ||
                            (changed.Length > 1 && !record.isEditingMultipleObjects) ||
                            property.hasMultipleDifferentValues || property.boolValue == shown.Value)
                            throw new CliException(Stale);
                        property.boolValue = shown.Value;
                        if (!record.ApplyModifiedProperties()) throw new CliException("Unity rejected the group edit.");
                    }
                }
                Readback();
            }, Readback, Verify);
            return new JObject
            {
                ["applied"] = true, ["field"] = shown.Field, ["value"] = shown.Value,
                ["changed"] = changed.Length, ["targets"] = shown.Targets.DeepClone()
            };
        }
    }
}
