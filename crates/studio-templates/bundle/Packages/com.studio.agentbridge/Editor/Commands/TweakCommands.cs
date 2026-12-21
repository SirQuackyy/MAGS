using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Security.Cryptography;
using System.Text;
using Newtonsoft.Json;
using Newtonsoft.Json.Linq;
using Studio.Tweaks;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

namespace Studio.AgentBridge
{
    /// <summary>
    /// Live tweak panel (0.7.0): <c>tweak_list</c>, <c>tweak_set</c>, <c>tweak_pending</c> and
    /// <c>tweak_persist</c> for fields marked <see cref="TweakableAttribute"/>.
    /// <list type="bullet">
    /// <item>Play Mode: values change live (no Undo). The first change of each field records its
    /// original value; when Play Mode ends the current values are captured as <i>pending</i>
    /// changes (<c>Library/AgentBridge/tweak-session.json</c>) and the studio asks which to keep.</item>
    /// <item>Edit Mode: changes go through SerializedObject with Undo and mark the scene/asset dirty.</item>
    /// <item><c>tweak_persist</c> (Edit Mode only) writes the kept values into scenes, prefabs and
    /// ScriptableObjects and reverts discarded asset/prefab changes. Nothing is persisted silently.</item>
    /// </list>
    /// </summary>
    internal static class TweakCommands
    {
        const int MaxChanges = 200;

        [CliCommand("tweak_list", AllowWhilePlaying = true,
            Description = "List [Tweakable] fields: live objects in loaded scenes (Play Mode) or open scenes, ScriptableObject assets and optionally prefabs (Edit Mode), with current values and ranges.")]
        public static object List(JObject args)
        {
            bool playing = EditorApplication.isPlaying;
            bool includeAssets = CliArgs.Bool(args, "includeAssets", true);
            bool includePrefabs = CliArgs.Bool(args, "includePrefabs", false) && !playing;
            string filter = CliArgs.Str(args, "filter", "") ?? "";
            int maxTargets = Mathf.Clamp(CliArgs.Int(args, "maxTargets", 300), 1, 2000);
            int maxPrefabs = Mathf.Clamp(CliArgs.Int(args, "maxPrefabs", 300), 1, 5000);
            string[] folders = CliArgs.StrArray(args, "folders");
            if (folders == null || folders.Length == 0) folders = new[] { "Assets" };
            folders = folders.Select(ProjectPaths.NormalizeAssetPath).ToArray();

            var targets = new JArray();
            var skipped = new JArray();
            bool truncated = false;
            var seen = new HashSet<UnityEngine.Object>();

            List<Type> componentTypes = TweakIndex.DeclaringTypes.Where(t => typeof(MonoBehaviour).IsAssignableFrom(t)).ToList();
            List<Type> assetTypes = TweakIndex.DeclaringTypes.Where(t => typeof(ScriptableObject).IsAssignableFrom(t)).ToList();

            // ------------------------------------------------------------- scene objects
            foreach (Scene scene in TweakTargets.LoadedScenes(playing))
            {
                foreach (GameObject root in scene.GetRootGameObjects())
                {
                    foreach (Type t in componentTypes)
                    {
                        foreach (Component c in root.GetComponentsInChildren(t, true))
                        {
                            if (c == null || !seen.Add(c)) continue;
                            if (targets.Count >= maxTargets)
                            {
                                truncated = true;
                                continue;
                            }
                            TweakTarget target = TweakTargets.ForSceneComponent(scene, c);
                            JObject entry = Describe(target, c, filter, skipped);
                            if (entry != null) targets.Add(entry);
                        }
                    }
                }
            }

            // --------------------------------------------------- ScriptableObject assets
            if (includeAssets)
            {
                foreach (Type t in assetTypes)
                {
                    foreach (string guid in AssetDatabase.FindAssets("t:" + t.Name, folders))
                    {
                        string path = AssetDatabase.GUIDToAssetPath(guid);
                        UnityEngine.Object asset = AssetDatabase.LoadAssetAtPath(path, t);
                        if (asset == null || !seen.Add(asset)) continue;
                        if (targets.Count >= maxTargets)
                        {
                            truncated = true;
                            continue;
                        }
                        var target = new TweakTarget { Kind = "asset", Path = path, Object = "", Component = asset.GetType().FullName };
                        JObject entry = Describe(target, asset, filter, skipped);
                        if (entry != null) targets.Add(entry);
                    }
                }
            }

            // ------------------------------------------------------- prefabs (Edit Mode)
            int prefabsScanned = 0;
            if (includePrefabs && componentTypes.Count > 0)
            {
                foreach (string guid in AssetDatabase.FindAssets("t:Prefab", folders))
                {
                    if (prefabsScanned >= maxPrefabs)
                    {
                        truncated = true;
                        break;
                    }
                    prefabsScanned++;
                    string path = AssetDatabase.GUIDToAssetPath(guid);
                    GameObject root = AssetDatabase.LoadAssetAtPath<GameObject>(path);
                    if (root == null) continue;
                    foreach (Type t in componentTypes)
                    {
                        foreach (Component c in root.GetComponentsInChildren(t, true))
                        {
                            if (c == null || !seen.Add(c)) continue;
                            if (targets.Count >= maxTargets)
                            {
                                truncated = true;
                                continue;
                            }
                            TweakTarget target = TweakTargets.ForPrefabComponent(path, root, c);
                            JObject entry = Describe(target, c, filter, skipped);
                            if (entry != null) targets.Add(entry);
                        }
                    }
                }
            }

            return new JObject
            {
                ["playing"] = playing,
                ["editScope"] = EditorApplication.isPlayingOrWillChangePlaymode == playing ? Bridge.Epoch : null,
                ["targets"] = targets,
                ["truncated"] = truncated,
                ["prefabsScanned"] = prefabsScanned,
                ["skipped"] = skipped,
                ["pending"] = TweakSession.PendingCount,
                ["touched"] = TweakSession.TouchedCount,
            };
        }

        /// <summary>One target with its tweakable fields, or null when it has none (or the filter rejects it).</summary>
        static JObject Describe(TweakTarget target, UnityEngine.Object obj, string filter, JArray skipped)
        {
            List<TweakFieldInfo> fields = TweakIndex.For(obj.GetType());
            if (fields.Count == 0) return null;
            string label = TweakTargets.Label(target, obj);
            if (filter.Length > 0 &&
                label.IndexOf(filter, StringComparison.OrdinalIgnoreCase) < 0 &&
                target.Key.IndexOf(filter, StringComparison.OrdinalIgnoreCase) < 0 &&
                !fields.Any(f => (f.Attr.Group ?? "").IndexOf(filter, StringComparison.OrdinalIgnoreCase) >= 0))
            {
                return null;
            }
            var list = new JArray();
            using (var so = new SerializedObject(obj))
            {
                foreach (TweakFieldInfo fi in fields)
                {
                    SerializedProperty p = so.FindProperty(fi.Field.Name);
                    string kind = p != null ? TweakValues.KindOf(p) : null;
                    if (kind == null)
                    {
                        if (skipped.Count < 50)
                        {
                            skipped.Add($"{obj.GetType().Name}.{fi.Field.Name}: " +
                                        (p == null ? "not serialized (make it public or add [SerializeField])" : "unsupported type " + p.propertyType));
                        }
                        continue;
                    }
                    list.Add(TweakValues.DescribeField(p, fi, kind));
                }
            }
            if (list.Count == 0) return null;
            return new JObject
            {
                ["target"] = target.ToJson(),
                ["key"] = target.Key,
                ["label"] = label,
                ["type"] = obj.GetType().Name,
                ["fields"] = list,
            };
        }

        [CliCommand("tweak_set", AllowWhilePlaying = true,
            Description = "Set [Tweakable] fields: {target, field, value} or {changes:[...]}. Play Mode: live, captured for the keep/discard prompt when play ends. Edit Mode: Undo + dirty.")]
        public static object Set(JObject args)
        {
            if (args.TryGetValue("expectedScope", out JToken scope) &&
                (scope.Type != JTokenType.String ||
                 !String.Equals((string)scope, Bridge.Epoch, StringComparison.Ordinal) ||
                 EditorApplication.isPlayingOrWillChangePlaymode != EditorApplication.isPlaying))
                throw new CliException("The Tweak session changed. Refresh the fields before editing.");

            JArray changes = Changes(args);
            bool playing = EditorApplication.isPlaying;
            bool save = CliArgs.Bool(args, "save", false) && !playing;
            var applied = new JArray();
            var errors = new JArray();
            using (var ctx = new PersistContext(openScenes: false))
            {
                foreach (JToken ch in changes)
                {
                    try
                    {
                        applied.Add(Apply(ch as JObject, playing, ctx));
                    }
                    catch (CliException e)
                    {
                        errors.Add(ErrorFor(ch, e.Message));
                    }
                }
                if (save) ctx.SaveAll();
                if (applied.Count == 0 && errors.Count > 0)
                    throw new CliException((string)errors[0]["error"]);
                return new JObject
                {
                    ["playing"] = playing,
                    ["applied"] = applied,
                    ["errors"] = errors,
                    ["saved"] = save ? ctx.Report() : null,
                    ["pending"] = TweakSession.PendingCount,
                    ["touched"] = TweakSession.TouchedCount,
                };
            }
        }

        [CliCommand("tweak_pending", AllowWhilePlaying = true,
            Description = "Changes captured when Play Mode ended (value now vs original), waiting for the studio's keep/discard decision.")]
        public static object Pending(JObject args)
        {
            string reviewToken = TweakSession.ReviewToken;
            return new JObject
            {
                ["playing"] = EditorApplication.isPlaying,
                ["pending"] = TweakSession.DescribePending(),
                ["reviewScope"] = reviewToken != null ? Bridge.Epoch : null,
                ["reviewToken"] = reviewToken,
                ["touched"] = TweakSession.TouchedCount,
                ["capturedUtcMs"] = TweakSession.CapturedUtcMs,
            };
        }

        [CliCommand("tweak_persist",
            Description = "Edit Mode: keep (write into scenes/prefabs/assets and save) or discard pending play-mode changes by id, and/or persist explicit {changes}.")]
        public static object Persist(JObject args)
        {
            if (EditorApplication.isPlayingOrWillChangePlaymode)
                throw new CliException("tweak_persist runs in Edit Mode only — exit Play Mode first");
            if (args.ContainsKey("reviewToken") || args.ContainsKey("reviewScope"))
            {
                string token = TweakSession.ReviewToken;
                if (PrefabStageUtility.GetCurrentPrefabStage() != null ||
                    (string)args["reviewScope"] != Bridge.Epoch ||
                    token == null || (string)args["reviewToken"] != token)
                    throw new CliException("The Play Mode review changed. Inspect the current capture.");
                if (!args.ContainsKey("discard"))
                    return ApplyReview(args);
                if (args.Properties().Any(p => p.Name != "reviewScope" && p.Name != "reviewToken" && p.Name != "discard"))
                    throw new CliException("Discard needs only the exact reviewed changes.");
            }
            var keep = new HashSet<string>(CliArgs.StrArray(args, "keep") ?? new string[0], StringComparer.Ordinal);
            var discard = new HashSet<string>(CliArgs.StrArray(args, "discard") ?? new string[0], StringComparer.Ordinal);
            bool discardRest = CliArgs.Bool(args, "discardRest", false);
            JArray explicitChanges = args["changes"] as JArray;
            if (explicitChanges != null && explicitChanges.Count > MaxChanges)
                throw new CliException($"at most {MaxChanges} changes per call");

            var kept = new JArray();
            var discarded = new JArray();
            var applied = new JArray();
            var errors = new JArray();
            var done = new List<string>();

            using (var ctx = new PersistContext(openScenes: true))
            {
                foreach (JObject p in TweakSession.Pending.OfType<JObject>())
                {
                    string id = (string)p["id"];
                    bool isKeep = keep.Contains(id);
                    bool isDiscard = discard.Contains(id) || (discardRest && !isKeep);
                    if (!isKeep && !isDiscard) continue;
                    string kind = (string)p["target"]?["kind"] ?? "";
                    try
                    {
                        if (isKeep)
                        {
                            if (!JUtil.Bool(p["persistable"], true))
                                throw new CliException((string)p["reason"] ?? "this change cannot be persisted");
                            Apply(new JObject { ["target"] = p["target"], ["field"] = p["field"], ["value"] = p["value"] }, false, ctx);
                            kept.Add(id);
                        }
                        else
                        {
                            // Play Mode already reverted scene objects; assets and prefabs keep
                            // play-mode edits, so put the original value back.
                            if ((kind == "asset" || kind == "prefab") && !JUtil.IsNull(p["original"]))
                                Apply(new JObject { ["target"] = p["target"], ["field"] = p["field"], ["value"] = p["original"] }, false, ctx);
                            discarded.Add(id);
                        }
                        done.Add(id);
                    }
                    catch (CliException e)
                    {
                        errors.Add(new JObject { ["id"] = id, ["error"] = e.Message });
                        if (isDiscard) done.Add(id); // nothing to keep: drop it anyway
                    }
                }

                if (explicitChanges != null)
                {
                    foreach (JToken ch in explicitChanges)
                    {
                        try
                        {
                            applied.Add(Apply(ch as JObject, false, ctx));
                        }
                        catch (CliException e)
                        {
                            errors.Add(ErrorFor(ch, e.Message));
                        }
                    }
                }

                ctx.SaveAll();
                TweakSession.Remove(done);
                JObject report = ctx.Report();
                report["kept"] = kept;
                report["discarded"] = discarded;
                report["applied"] = applied;
                report["errors"] = errors;
                report["pending"] = TweakSession.PendingCount;
                return report;
            }
        }

        static JObject ApplyReview(JObject args)
        {
            if (args.Properties().Any(p => p.Name != "reviewScope" && p.Name != "reviewToken" && p.Name != "keep"))
                throw new CliException("Choose only entries from the reviewed scene capture.");
            string[] ids = CliArgs.StrArray(args, "keep") ?? Array.Empty<string>();
            var selection = new HashSet<string>(ids, StringComparer.Ordinal);
            if (ids.Length == 0 || ids.Length > MaxChanges || selection.Count != ids.Length)
                throw new CliException("Choose between 1 and 200 distinct changes to keep.");

            var prepared = new List<(JObject row, Component component)>();
            foreach (JObject row in TweakSession.Pending.OfType<JObject>())
            {
                if (!selection.Remove((string)row["id"])) continue;
                if (!TweakSession.CanReview(row))
                    throw new CliException("This field has no saved target in the current Play capture.");
                TweakTarget target = TweakTarget.From(row["target"]);
                var component = TweakSession.ReviewTarget(row, target);
                if (!component || (component.gameObject.hideFlags & HideFlags.NotEditable) != 0 ||
                    (component.hideFlags & HideFlags.NotEditable) != 0)
                    throw new CliException("The reviewed component moved, was removed or is read-only.");

                var field = TweakIndex.Find(component.GetType(), (string)row["field"]);
                using (var serialized = new SerializedObject(component))
                {
                    var property = field != null ? serialized.FindProperty(field.Field.Name) : null;
                    string kind = property != null ? TweakValues.KindOf(property) : null;
                    if (kind != (string)row["kind"] || kind == null ||
                        !JToken.DeepEquals(TweakValues.Read(property, kind), row["reviewOriginal"]) ||
                        !JToken.DeepEquals(TweakValues.Clamp(row["value"], kind, field.Attr, property), row["value"]))
                        throw new CliException("A reviewed field or its original value changed. No fields were applied.");
                }
                prepared.Add((row, component));
            }
            if (selection.Count != 0)
                throw new CliException("One or more selected changes are no longer in the capture.");

            Undo.FlushUndoRecordObjects();
            Undo.IncrementCurrentGroup();
            int group = Undo.GetCurrentGroup();
            Undo.SetCurrentGroupName("Keep Play Mode Tweaks");
            try
            {
                using (var context = new PersistContext(openScenes: false))
                {
                    foreach (var change in prepared)
                    {
                        JObject row = change.row;
                        if (!change.component)
                            throw new CliException("The reviewed component became unavailable.");
                        Apply(new JObject { ["target"] = row["target"], ["field"] = row["field"], ["value"] = row["value"] },
                            false, context, change.component);
                    }
                }
                Undo.FlushUndoRecordObjects();
                Undo.CollapseUndoOperations(group);
                TweakSession.Remove(ids);
            }
            catch
            {
                Undo.RevertAllDownToGroup(group);
                throw;
            }
            return new JObject
            {
                ["kept"] = new JArray(ids),
                ["pending"] = TweakSession.PendingCount,
                ["saved"] = false,
            };
        }

        static JArray Changes(JObject args)
        {
            JArray changes = args["changes"] as JArray;
            if (changes == null)
            {
                if (JUtil.IsNull(args["target"])) throw new CliException("pass {target, field, value} or {changes:[{target, field, value}, ...]}");
                changes = new JArray { new JObject { ["target"] = args["target"], ["field"] = args["field"], ["value"] = args["value"] } };
            }
            if (changes.Count == 0) throw new CliException("changes is empty");
            if (changes.Count > MaxChanges) throw new CliException($"at most {MaxChanges} changes per call");
            return changes;
        }

        static JObject ErrorFor(JToken change, string message)
        {
            var o = new JObject { ["error"] = message };
            if (change is JObject c)
            {
                o["target"] = c["target"];
                o["field"] = c["field"];
            }
            return o;
        }

        /// <summary>Apply one {target, field, value}; returns {key, field, value} with the value read back.</summary>
        static JObject Apply(JObject change, bool playing, PersistContext ctx, UnityEngine.Object reviewed = null)
        {
            if (change == null) throw new CliException("each change must be an object {target, field, value}");
            TweakTarget target = TweakTarget.From(change["target"]);
            string field = CliArgs.RequireStr(change, "field");
            if (!change.ContainsKey("value")) throw new CliException("change for '" + field + "' has no value");
            UnityEngine.Object obj = reviewed ?? ctx.Resolve(target, playing);
            TweakFieldInfo fi = TweakIndex.Find(obj.GetType(), field);
            if (fi == null)
            {
                string known = string.Join(", ", TweakIndex.For(obj.GetType()).Select(f => f.Field.Name));
                throw new CliException($"{obj.GetType().Name}.{field} is not a [Tweakable] field (tweakable: {(known.Length > 0 ? known : "none")}); use prefab_wire for other fields");
            }
            using (var so = new SerializedObject(obj))
            {
                SerializedProperty p = so.FindProperty(fi.Field.Name);
                string kind = p != null ? TweakValues.KindOf(p) : null;
                if (kind == null) throw new CliException($"{obj.GetType().Name}.{field} is not serialized or has an unsupported type");
                JToken before = TweakValues.Read(p, kind);
                JToken value = TweakValues.Clamp(change["value"], kind, fi.Attr, p);
                SerializedValueUtil.Assign(p, value, NoReferences);
                if (playing)
                {
                    TweakSession.Touch(target, fi, kind, TweakTargets.Label(target, obj), before, obj);
                    so.ApplyModifiedPropertiesWithoutUndo();
                }
                else
                {
                    so.ApplyModifiedProperties(); // records Undo
                    ctx.MarkChanged(target, obj);
                }
                so.Update();
                return new JObject
                {
                    ["key"] = target.Key,
                    ["field"] = fi.Field.Name,
                    ["value"] = TweakValues.Read(so.FindProperty(fi.Field.Name), kind),
                    ["before"] = before,
                };
            }
        }

        static UnityEngine.Object NoReferences(JToken reference, Type fieldType)
        {
            throw new CliException("object reference fields are not tweakable");
        }
    }

    // ===================================================================== index

    internal sealed class TweakFieldInfo
    {
        public FieldInfo Field;
        public TweakableAttribute Attr;
    }

    /// <summary>[Tweakable] fields by declaring type (TypeCache; rebuilt after each domain reload).</summary>
    internal static class TweakIndex
    {
        static List<TweakFieldInfo> s_all;
        static List<Type> s_declaring;
        static readonly Dictionary<Type, List<TweakFieldInfo>> s_byType = new Dictionary<Type, List<TweakFieldInfo>>();

        static void Build()
        {
            if (s_all != null) return;
            var all = new List<TweakFieldInfo>();
            foreach (FieldInfo f in TypeCache.GetFieldsWithAttribute<TweakableAttribute>())
            {
                if (f.IsStatic || f.IsLiteral || f.IsInitOnly) continue;
                Type d = f.DeclaringType;
                // open generic bases cannot be searched for; concrete subclasses still inherit nothing here
                if (d == null || d.ContainsGenericParameters) continue;
                if (!typeof(MonoBehaviour).IsAssignableFrom(d) && !typeof(ScriptableObject).IsAssignableFrom(d)) continue;
                var attr = f.GetCustomAttribute<TweakableAttribute>();
                if (attr == null) continue;
                all.Add(new TweakFieldInfo { Field = f, Attr = attr });
            }
            s_all = all;
            s_declaring = all.Select(f => f.Field.DeclaringType).Distinct().OrderBy(t => t.FullName, StringComparer.Ordinal).ToList();
        }

        public static List<Type> DeclaringTypes
        {
            get
            {
                Build();
                return s_declaring;
            }
        }

        /// <summary>Tweakable fields of a concrete type (base-class fields first, declaration order).</summary>
        public static List<TweakFieldInfo> For(Type concrete)
        {
            Build();
            if (s_byType.TryGetValue(concrete, out List<TweakFieldInfo> cached)) return cached;
            var chain = new List<Type>();
            for (Type t = concrete; t != null && t != typeof(MonoBehaviour) && t != typeof(ScriptableObject); t = t.BaseType) chain.Insert(0, t);
            var list = new List<TweakFieldInfo>();
            foreach (Type t in chain)
                list.AddRange(s_all.Where(f => f.Field.DeclaringType == t).OrderBy(f => f.Field.MetadataToken));
            s_byType[concrete] = list;
            return list;
        }

        public static TweakFieldInfo Find(Type concrete, string field)
        {
            return For(concrete).FirstOrDefault(f => f.Field.Name == field);
        }
    }

    // ==================================================================== values

    internal static class TweakValues
    {
        /// <summary>float | int | bool | enum | color | vector2 | vector3 | vector4 | string, or null when unsupported.</summary>
        public static string KindOf(SerializedProperty p)
        {
            switch (p.propertyType)
            {
                case SerializedPropertyType.Float: return "float";
                case SerializedPropertyType.Integer: return "int";
                case SerializedPropertyType.Boolean: return "bool";
                case SerializedPropertyType.Enum: return "enum";
                case SerializedPropertyType.Color: return "color";
                case SerializedPropertyType.Vector2: return "vector2";
                case SerializedPropertyType.Vector3: return "vector3";
                case SerializedPropertyType.Vector4: return "vector4";
                case SerializedPropertyType.String: return "string";
                default: return null;
            }
        }

        public static JObject DescribeField(SerializedProperty p, TweakFieldInfo fi, string kind)
        {
            var o = new JObject
            {
                ["field"] = fi.Field.Name,
                ["label"] = string.IsNullOrEmpty(fi.Attr.Label) ? ObjectNames.NicifyVariableName(fi.Field.Name) : fi.Attr.Label,
                ["group"] = fi.Attr.Group ?? "",
                ["kind"] = kind,
                ["value"] = Read(p, kind),
            };
            if (fi.Attr.HasRange)
            {
                o["min"] = JsonValue.Round(fi.Attr.Min);
                o["max"] = JsonValue.Round(fi.Attr.Max);
            }
            if (fi.Attr.Step > 0f) o["step"] = JsonValue.Round(fi.Attr.Step);
            if (kind == "enum") o["enumNames"] = new JArray(p.enumNames);
            return o;
        }

        public static JToken Read(SerializedProperty p, string kind)
        {
            switch (kind)
            {
                case "float": return JsonValue.Round(p.floatValue);
                case "int": return p.longValue;
                case "bool": return p.boolValue;
                case "string": return p.stringValue;
                case "enum":
                {
                    int i = p.enumValueIndex;
                    string[] names = p.enumNames;
                    return i >= 0 && i < names.Length ? (JToken)names[i] : (JToken)p.intValue;
                }
                case "color":
                {
                    Color c = p.colorValue;
                    return new JArray { JsonValue.Round(c.r), JsonValue.Round(c.g), JsonValue.Round(c.b), JsonValue.Round(c.a) };
                }
                case "vector2": return new JArray { JsonValue.Round(p.vector2Value.x), JsonValue.Round(p.vector2Value.y) };
                case "vector3": return JsonValue.Vec(p.vector3Value);
                case "vector4":
                {
                    Vector4 v = p.vector4Value;
                    return new JArray { JsonValue.Round(v.x), JsonValue.Round(v.y), JsonValue.Round(v.z), JsonValue.Round(v.w) };
                }
                default: return JValue.CreateNull();
            }
        }

        /// <summary>
        /// Coerces and clamps a value for a field: numbers clamp to [min, max] (when set) and snap to
        /// step; ints round; vector components clamp individually; colour channels stay ≥ 0; enums
        /// accept a name or an index. The studio applies the same rules before sending.
        /// </summary>
        public static JToken Clamp(JToken v, string kind, TweakableAttribute a, SerializedProperty p)
        {
            if (JUtil.IsNull(v)) throw new CliException($"value for '{p.name}' is null");
            switch (kind)
            {
                case "float":
                    return Number(v, a, p, false);
                case "int":
                    return (long)Number(v, a, p, true);
                case "bool":
                    if (v.Type == JTokenType.Boolean) return v;
                    if (v.Type == JTokenType.Integer || v.Type == JTokenType.Float) return v.ToObject<double>() != 0.0;
                    if (v.Type == JTokenType.String && bool.TryParse((string)v, out bool b)) return b;
                    throw new CliException($"'{p.name}' expects true/false");
                case "enum":
                {
                    string[] names = p.enumNames;
                    if (v.Type == JTokenType.Integer)
                    {
                        int i = v.ToObject<int>();
                        if (i < 0 || i >= names.Length) throw new CliException($"'{p.name}' enum index {i} out of range 0..{names.Length - 1}");
                        return names[i];
                    }
                    string s = v.Type == JTokenType.String ? (string)v : v.ToString(Formatting.None);
                    string match = names.FirstOrDefault(n => string.Equals(n, s, StringComparison.OrdinalIgnoreCase));
                    if (match == null) throw new CliException($"'{p.name}' expects one of: {string.Join(", ", names)}");
                    return match;
                }
                case "color":
                {
                    JArray arr = v as JArray;
                    if (v.Type == JTokenType.String) arr = HexColor((string)v, p);
                    if (arr == null || arr.Count < 3 || arr.Count > 4) throw new CliException($"'{p.name}' expects [r, g, b, a] (0..1) or \"#RRGGBB(AA)\"");
                    var outArr = new JArray();
                    for (int i = 0; i < 4; i++)
                    {
                        double c = i < arr.Count ? Finite(arr[i], p) : 1.0;
                        outArr.Add(Math.Max(0.0, c));
                    }
                    return outArr;
                }
                case "vector2":
                case "vector3":
                case "vector4":
                {
                    int n = kind[6] - '0';
                    string[] keys = { "x", "y", "z", "w" };
                    var outArr = new JArray();
                    for (int i = 0; i < n; i++)
                    {
                        JToken c = v is JArray arr ? (i < arr.Count ? arr[i] : null) : (v as JObject)?[keys[i]];
                        if (c == null) throw new CliException($"'{p.name}' expects {n} numbers [{string.Join(", ", keys.Take(n))}]");
                        outArr.Add(Number(c, a, p, false));
                    }
                    return outArr;
                }
                case "string":
                    return v.Type == JTokenType.String ? v : (JToken)v.ToString(Formatting.None);
                default:
                    throw new CliException($"'{p.name}' has an unsupported type");
            }
        }

        static double Finite(JToken v, SerializedProperty p)
        {
            double d;
            if (v.Type == JTokenType.Integer || v.Type == JTokenType.Float) d = v.ToObject<double>();
            else if (v.Type == JTokenType.String && double.TryParse((string)v, System.Globalization.NumberStyles.Float, System.Globalization.CultureInfo.InvariantCulture, out double parsed)) d = parsed;
            else throw new CliException($"'{p.name}' expects a number, got {v.ToString(Formatting.None)}");
            if (double.IsNaN(d) || double.IsInfinity(d)) throw new CliException($"'{p.name}' must be a finite number");
            return d;
        }

        static double Number(JToken v, TweakableAttribute a, SerializedProperty p, bool integer)
        {
            double d = Finite(v, p);
            if (a.Step > 0f)
            {
                double origin = a.HasRange ? a.Min : 0.0;
                d = origin + Math.Round((d - origin) / a.Step) * a.Step;
            }
            if (a.HasRange) d = Math.Min(a.Max, Math.Max(a.Min, d));
            if (integer) d = Math.Round(d);
            return Math.Round(d, 6);
        }

        static JArray HexColor(string s, SerializedProperty p)
        {
            string h = s.Trim().TrimStart('#');
            if ((h.Length != 6 && h.Length != 8) || !h.All(Uri.IsHexDigit)) throw new CliException($"'{p.name}': bad colour \"{s}\"");
            var arr = new JArray();
            for (int i = 0; i < h.Length; i += 2) arr.Add(Math.Round(Convert.ToInt32(h.Substring(i, 2), 16) / 255.0, 6));
            if (arr.Count == 3) arr.Add(1.0);
            return arr;
        }
    }

    // =================================================================== targets

    /// <summary>
    /// Where a tweakable field lives. kind: <c>scene</c> (object in a loaded scene; path = scene
    /// path, or its name when unsaved / "DontDestroyOnLoad"), <c>prefab</c> (component inside a
    /// prefab asset; object = path below the prefab root) or <c>asset</c> (ScriptableObject).
    /// </summary>
    internal sealed class TweakTarget
    {
        public string Kind = "scene";
        public string Path = "";
        public string Object = "";
        public string Component = "";
        public int Index;
        public int Occurrence;

        /// <summary>Stable id: <c>kind|path|object|component|index|occurrence</c> (same format in the studio).</summary>
        public string Key => $"{Kind}|{Path}|{Object}|{Component}|{Index}|{Occurrence}";

        public JObject ToJson()
        {
            return new JObject
            {
                ["kind"] = Kind,
                ["path"] = Path,
                ["object"] = Object,
                ["component"] = Component,
                ["index"] = Index,
                ["occurrence"] = Occurrence,
            };
        }

        /// <summary>Accepts the JSON object form or the key string.</summary>
        public static TweakTarget From(JToken t)
        {
            if (JUtil.IsNull(t)) throw new CliException("missing target");
            if (t.Type == JTokenType.String) return FromKey((string)t);
            if (!(t is JObject o)) throw new CliException("target must be an object {kind, path, object, component, index, occurrence} or its key string");
            var r = new TweakTarget
            {
                Kind = (string)o["kind"] ?? "scene",
                Path = (string)o["path"] ?? "",
                Object = (string)o["object"] ?? "",
                Component = (string)o["component"] ?? "",
                Index = JUtil.Int(o["index"], 0),
                Occurrence = JUtil.Int(o["occurrence"], 0),
            };
            r.Validate();
            return r;
        }

        public static TweakTarget FromKey(string key)
        {
            string[] parts = (key ?? "").Split('|');
            if (parts.Length < 6) throw new CliException("bad target key: " + key);
            int n = parts.Length;
            var r = new TweakTarget
            {
                Kind = parts[0],
                Path = parts[1],
                Object = string.Join("|", parts, 2, n - 5),
                Component = parts[n - 3],
            };
            if (!int.TryParse(parts[n - 2], out r.Index) || !int.TryParse(parts[n - 1], out r.Occurrence))
                throw new CliException("bad target key: " + key);
            r.Validate();
            return r;
        }

        void Validate()
        {
            if (Kind != "scene" && Kind != "prefab" && Kind != "asset") throw new CliException("target kind must be scene, prefab or asset");
            if (string.IsNullOrEmpty(Path)) throw new CliException("target path is empty");
            // assets and saved scenes are AssetDatabase paths; unsaved scenes / DontDestroyOnLoad go by name
            if (Kind != "scene" || Path.EndsWith(".unity", StringComparison.OrdinalIgnoreCase)) Path = ProjectPaths.NormalizeAssetPath(Path);
            if (Index < 0 || Occurrence < 0) throw new CliException("target index/occurrence must be ≥ 0");
        }
    }

    internal static class TweakTargets
    {
        public const string DontDestroyOnLoad = "DontDestroyOnLoad";

        public static IEnumerable<Scene> LoadedScenes(bool playing)
        {
            for (int i = 0; i < SceneManager.sceneCount; i++)
            {
                Scene s = SceneManager.GetSceneAt(i);
                if (s.IsValid() && s.isLoaded) yield return s;
            }
            if (playing)
            {
                Scene ddol = DontDestroyOnLoadScene();
                if (ddol.IsValid() && ddol.isLoaded) yield return ddol;
            }
        }

        static Scene DontDestroyOnLoadScene()
        {
            var probe = new GameObject("__studio_tweak_probe") { hideFlags = HideFlags.HideAndDontSave };
            UnityEngine.Object.DontDestroyOnLoad(probe);
            Scene s = probe.scene;
            UnityEngine.Object.DestroyImmediate(probe);
            return s;
        }

        public static string ScenePath(Scene s) => string.IsNullOrEmpty(s.path) ? s.name : s.path;

        public static Scene FindLoadedScene(string path, bool playing)
        {
            // only probe for DontDestroyOnLoad when that is the scene asked for
            foreach (Scene s in LoadedScenes(playing && path == DontDestroyOnLoad))
            {
                if (ScenePath(s) == path) return s;
            }
            return default;
        }

        public static TweakTarget ForSceneComponent(Scene scene, Component c)
        {
            string path = JsonValue.HierarchyPath(c.transform);
            List<GameObject> same = FindAllByPath(scene.GetRootGameObjects(), path, includeRootName: true);
            return new TweakTarget
            {
                Kind = "scene",
                Path = ScenePath(scene),
                Object = path,
                Component = c.GetType().FullName,
                Index = Array.IndexOf(c.gameObject.GetComponents(c.GetType()), c),
                Occurrence = Math.Max(0, same.IndexOf(c.gameObject)),
            };
        }

        public static TweakTarget ForPrefabComponent(string assetPath, GameObject root, Component c)
        {
            string full = JsonValue.HierarchyPath(c.transform);
            string rel = c.transform == root.transform ? "" : full.Substring(root.name.Length + 1);
            List<GameObject> same = rel.Length == 0 ? new List<GameObject> { root } : FindAllByPath(new[] { root }, rel, includeRootName: false);
            return new TweakTarget
            {
                Kind = "prefab",
                Path = assetPath,
                Object = rel,
                Component = c.GetType().FullName,
                Index = Array.IndexOf(c.gameObject.GetComponents(c.GetType()), c),
                Occurrence = Math.Max(0, same.IndexOf(c.gameObject)),
            };
        }

        /// <summary>
        /// Every object at a '/'-separated path (duplicate names allowed). With
        /// <paramref name="includeRootName"/> the first segment names a root; otherwise the path
        /// starts below the given roots.
        /// </summary>
        public static List<GameObject> FindAllByPath(IEnumerable<GameObject> roots, string path, bool includeRootName)
        {
            string[] segs = (path ?? "").Split(new[] { '/' }, StringSplitOptions.RemoveEmptyEntries);
            var current = new List<Transform>();
            int start = 0;
            if (includeRootName)
            {
                if (segs.Length == 0) return new List<GameObject>();
                current.AddRange(roots.Where(r => r.name == segs[0]).Select(r => r.transform));
                start = 1;
            }
            else
            {
                current.AddRange(roots.Select(r => r.transform));
            }
            for (int i = start; i < segs.Length; i++)
            {
                var next = new List<Transform>();
                foreach (Transform t in current)
                {
                    for (int k = 0; k < t.childCount; k++)
                    {
                        Transform ch = t.GetChild(k);
                        if (ch.name == segs[i]) next.Add(ch);
                    }
                }
                current = next;
            }
            return current.Select(t => t.gameObject).ToList();
        }

        public static string Label(TweakTarget t, UnityEngine.Object obj)
        {
            string type = obj.GetType().Name;
            switch (t.Kind)
            {
                case "asset": return $"{System.IO.Path.GetFileNameWithoutExtension(t.Path)} ({type})";
                case "prefab":
                {
                    string prefab = System.IO.Path.GetFileNameWithoutExtension(t.Path);
                    return $"{prefab}{(t.Object.Length > 0 ? "/" + t.Object : "")} ({type}, prefab)";
                }
                default:
                    return $"{t.Object}{(t.Occurrence > 0 ? " #" + (t.Occurrence + 1) : "")} ({type})";
            }
        }

        public static Component PickComponent(GameObject go, TweakTarget t)
        {
            Type type = TypeResolver.ComponentType(t.Component);
            Component[] comps = go.GetComponents(type);
            if (t.Index >= comps.Length) throw new CliException($"'{go.name}' has {comps.Length} {type.Name} component(s); index {t.Index} is out of range");
            return comps[t.Index];
        }
    }

    /// <summary>Resolves targets, opening scenes when persisting, and saves what changed.</summary>
    internal sealed class PersistContext : IDisposable
    {
        readonly bool _openScenes;
        readonly List<SceneHandle> _opened = new List<SceneHandle>();
        readonly Dictionary<string, Scene> _changedScenes = new Dictionary<string, Scene>(StringComparer.Ordinal);
        readonly HashSet<string> _dirtyBefore = new HashSet<string>(StringComparer.Ordinal);
        readonly List<UnityEngine.Object> _changedAssets = new List<UnityEngine.Object>();
        readonly JArray _savedScenes = new JArray();
        readonly JArray _unsavedScenes = new JArray();
        readonly JArray _savedAssets = new JArray();

        public PersistContext(bool openScenes)
        {
            _openScenes = openScenes;
        }

        public UnityEngine.Object Resolve(TweakTarget t, bool playing)
        {
            switch (t.Kind)
            {
                case "asset":
                {
                    Type type = string.IsNullOrEmpty(t.Component) ? null : TypeResolver.ObjectType(t.Component);
                    UnityEngine.Object main = AssetDatabase.LoadMainAssetAtPath(t.Path);
                    if (main == null) throw new CliException("asset not found: " + t.Path);
                    if (type == null || type.IsInstanceOfType(main)) return main;
                    UnityEngine.Object[] subs = AssetDatabase.LoadAllAssetsAtPath(t.Path).Where(o => o != null && type.IsInstanceOfType(o)).ToArray();
                    if (t.Index >= subs.Length) throw new CliException($"{t.Path} has no {type.Name} #{t.Index}");
                    return subs[t.Index];
                }
                case "prefab":
                {
                    GameObject root = AssetDatabase.LoadAssetAtPath<GameObject>(t.Path);
                    if (root == null) throw new CliException("prefab not found: " + t.Path);
                    List<GameObject> matches = t.Object.Length == 0 ? new List<GameObject> { root } : TweakTargets.FindAllByPath(new[] { root }, t.Object, includeRootName: false);
                    if (t.Occurrence >= matches.Count) throw new CliException($"'{t.Object}' not found in {t.Path}");
                    return TweakTargets.PickComponent(matches[t.Occurrence], t);
                }
                default:
                {
                    Scene scene = TweakTargets.FindLoadedScene(t.Path, playing);
                    if (!scene.IsValid())
                    {
                        if (!_openScenes || playing || !t.Path.EndsWith(".unity", StringComparison.OrdinalIgnoreCase))
                            throw new CliException($"scene '{t.Path}' is not loaded");
                        SceneHandle h = SceneHandle.Open(t.Path);
                        _opened.Add(h);
                        scene = h.Scene;
                    }
                    if (!_changedScenes.ContainsKey(TweakTargets.ScenePath(scene)) && scene.isDirty) _dirtyBefore.Add(TweakTargets.ScenePath(scene));
                    List<GameObject> matches = TweakTargets.FindAllByPath(scene.GetRootGameObjects(), t.Object, includeRootName: true);
                    if (t.Occurrence >= matches.Count)
                        throw new CliException($"object '{t.Object}' not found in scene '{t.Path}'" + (t.Object.Contains("(Clone)") ? " (it was spawned at runtime — tweak its prefab instead)" : ""));
                    return TweakTargets.PickComponent(matches[t.Occurrence], t);
                }
            }
        }

        public void MarkChanged(TweakTarget t, UnityEngine.Object obj)
        {
            if (obj is Component c && t.Kind == "scene")
            {
                if (PrefabUtility.IsPartOfPrefabInstance(c)) PrefabUtility.RecordPrefabInstancePropertyModifications(c);
                Scene s = c.gameObject.scene;
                EditorSceneManager.MarkSceneDirty(s);
                _changedScenes[TweakTargets.ScenePath(s)] = s;
            }
            else
            {
                EditorUtility.SetDirty(obj);
                if (!_changedAssets.Contains(obj)) _changedAssets.Add(obj);
            }
        }

        /// <summary>
        /// Saves changed assets/prefabs, and changed scenes that had no other unsaved edits
        /// (scenes that were already dirty are only marked dirty, so your own work is never saved behind your back).
        /// </summary>
        public void SaveAll()
        {
            foreach (UnityEngine.Object o in _changedAssets)
            {
                if (o == null) continue;
                AssetDatabase.SaveAssetIfDirty(o);
                _savedAssets.Add(AssetDatabase.GetAssetPath(o));
            }
            _changedAssets.Clear();
            foreach (KeyValuePair<string, Scene> kv in _changedScenes)
            {
                bool openedByUs = _opened.Any(h => h.Scene == kv.Value);
                if (_dirtyBefore.Contains(kv.Key) && !openedByUs)
                {
                    _unsavedScenes.Add(kv.Key);
                    continue;
                }
                if (!EditorSceneManager.SaveScene(kv.Value)) throw new CliException("failed to save scene " + kv.Key);
                _savedScenes.Add(kv.Key);
            }
            _changedScenes.Clear();
        }

        public JObject Report()
        {
            return new JObject
            {
                ["savedScenes"] = _savedScenes,
                ["unsavedScenes"] = _unsavedScenes,
                ["savedAssets"] = _savedAssets,
            };
        }

        public void Dispose()
        {
            foreach (SceneHandle h in _opened) h.Dispose();
            _opened.Clear();
        }
    }

    // =================================================================== session

    /// <summary>
    /// Play-mode tweak session in <c>Library/AgentBridge/tweak-session.json</c> (survives the
    /// domain reload of leaving Play Mode): fields touched while playing (with their original
    /// value) and, once Play Mode ends, the captured pending changes.
    /// </summary>
    [InitializeOnLoad]
    internal static class TweakSession
    {
        static JObject s_state;

        static string StatePath => System.IO.Path.Combine(BridgePaths.Root, "tweak-session.json");

        static TweakSession()
        {
            EditorApplication.playModeStateChanged += OnPlayModeChanged;
        }

        static JObject State
        {
            get
            {
                if (s_state == null)
                {
                    try
                    {
                        if (File.Exists(StatePath)) s_state = JObject.Parse(File.ReadAllText(StatePath));
                    }
                    catch (Exception)
                    {
                        s_state = null;
                    }
                    if (s_state == null) s_state = new JObject();
                    if (!(s_state["touched"] is JArray)) s_state["touched"] = new JArray();
                    if (!(s_state["pending"] is JArray)) s_state["pending"] = new JArray();
                }
                return s_state;
            }
        }

        static JArray Touched => (JArray)State["touched"];
        public static JArray Pending => (JArray)State["pending"];
        public static int PendingCount => Pending.Count;
        public static int TouchedCount => Touched.Count;
        public static long CapturedUtcMs => JUtil.Long(State["capturedUtcMs"], 0);

        static void Save()
        {
            BridgePaths.EnsureDirectoriesSafe();
            if (!AtomicFile.TryWrite(StatePath, State.ToString(Formatting.Indented), out string error))
                Debug.LogWarning("[Studio] tweak session: could not write " + StatePath + ": " + error);
        }

        static string Id(TweakTarget t, string field) => t.Key + "#" + field;

        /// <summary>First change of a field while playing: remember where it came from.</summary>
        public static void Touch(TweakTarget t, TweakFieldInfo fi, string kind, string label, JToken original, UnityEngine.Object obj)
        {
            string id = Id(t, fi.Field.Name);
            if (Touched.OfType<JObject>().Any(o => (string)o["id"] == id)) return;
            Touched.Add(new JObject
            {
                ["id"] = id,
                ["target"] = t.ToJson(),
                ["field"] = fi.Field.Name,
                ["label"] = label + " · " + (string.IsNullOrEmpty(fi.Attr.Label) ? ObjectNames.NicifyVariableName(fi.Field.Name) : fi.Attr.Label),
                ["kind"] = kind,
                ["original"] = original,
                ["reviewObject"] = t.Kind == "scene" && NotPersistableReason(t) == null ? PerfCommands.ObjectId(obj) : null,
            });
            Save();
        }

        static string ReviewCapture => (string)State["reviewCapture"];

        public static string ReviewToken
        {
            get
            {
                if (EditorApplication.isPlaying || EditorApplication.isPlayingOrWillChangePlaymode ||
                    ReviewCapture == null || Pending.Count == 0) return null;
                using (var hash = SHA256.Create())
                    return Convert.ToBase64String(hash.ComputeHash(Encoding.UTF8.GetBytes(
                        ReviewCapture + "\n" + Pending.ToString(Formatting.None))));
            }
        }

        public static bool CanReview(JObject entry) =>
            ReviewCapture != null && (string)entry["reviewCapture"] == ReviewCapture &&
            entry["reviewObject"]?.Type == JTokenType.String && JUtil.Bool(entry["persistable"], false) &&
            !JUtil.IsNull(entry["value"]) && !JUtil.IsNull(entry["reviewOriginal"]) &&
            !JToken.DeepEquals(entry["reviewOriginal"], entry["value"]);

        public static JArray DescribePending()
        {
            var rows = (JArray)Pending.DeepClone();
            foreach (JObject row in rows.OfType<JObject>())
            {
                bool reviewable = CanReview(row);
                if (reviewable && !ReviewTarget(row, TweakTarget.From(row["target"])))
                {
                    row["reviewReason"] = "The saved scene component is unavailable.";
                    reviewable = false;
                }
                row["reviewable"] = reviewable;
            }
            return rows;
        }

        public static Component ReviewTarget(JObject entry, TweakTarget target)
        {
            if (target.Kind != "scene" || NotPersistableReason(target) != null ||
                !GlobalObjectId.TryParse((string)entry["reviewObject"], out var id) ||
                id.identifierType != 2 || id.targetObjectId == 0 ||
                AssetDatabase.AssetPathToGUID(target.Path) != id.assetGUID.ToString())
                return null;
            var component = GlobalObjectId.GlobalObjectIdentifierToObjectSlow(id) as Component;
            return component && component.gameObject.scene.path == target.Path &&
                component.GetType().FullName == target.Component && GlobalObjectId.GetGlobalObjectIdSlow(component).Equals(id)
                ? component : null;
        }

        static void OnPlayModeChanged(PlayModeStateChange change)
        {
            if (change == PlayModeStateChange.ExitingEditMode && ReviewCapture != null)
            {
                State.Remove("reviewCapture");
                Save();
            }
            if (change == PlayModeStateChange.ExitingPlayMode) Capture();
        }

        /// <summary>Read the live value of every touched field while the objects still exist.</summary>
        static void Capture()
        {
            if (Touched.Count == 0) return;
            string capture = Guid.NewGuid().ToString("N");
            using (var ctx = new PersistContext(openScenes: false))
            {
                foreach (JObject touched in Touched.OfType<JObject>().ToList())
                {
                    string id = (string)touched["id"];
                    var entry = (JObject)touched.DeepClone();
                    try
                    {
                        TweakTarget t = TweakTarget.From(touched["target"]);
                        UnityEngine.Object obj = entry["reviewObject"]?.Type == JTokenType.String
                            ? ReviewTarget(entry, t) ?? throw new CliException("The original component is unavailable.")
                            : ctx.Resolve(t, playing: true);
                        using (var so = new SerializedObject(obj))
                        {
                            SerializedProperty p = so.FindProperty((string)touched["field"]);
                            entry["value"] = p != null ? TweakValues.Read(p, (string)touched["kind"]) : JValue.CreateNull();
                        }
                        string reason = NotPersistableReason(t);
                        entry["persistable"] = reason == null;
                        if (reason != null) entry["reason"] = reason;
                    }
                    catch (Exception e)
                    {
                        entry["value"] = JValue.CreateNull();
                        entry["persistable"] = false;
                        entry["reason"] = "could not read the value at the end of Play Mode: " + e.Message;
                    }
                    entry["reviewCapture"] = capture;
                    entry["reviewOriginal"] = entry["original"]?.DeepClone();
                    // Legacy keep/discard retains its earliest original across runs.
                    JObject old = Pending.OfType<JObject>().FirstOrDefault(o => (string)o["id"] == id);
                    if (old != null)
                    {
                        entry["original"] = old["original"];
                        old.Remove();
                    }
                    Pending.Add(entry);
                }
            }
            Touched.Clear();
            State["capturedUtcMs"] = Bridge.UtcNowMs();
            State["reviewCapture"] = capture;
            Save();
        }

        static string NotPersistableReason(TweakTarget t)
        {
            if (t.Kind != "scene") return null;
            if (t.Path == TweakTargets.DontDestroyOnLoad) return "object lives in DontDestroyOnLoad — set the value on its prefab or in the scene that creates it";
            if (!t.Path.EndsWith(".unity", StringComparison.OrdinalIgnoreCase)) return "the scene has never been saved";
            if (t.Object.Contains("(Clone)")) return "spawned at runtime (not part of the scene) — tweak its prefab instead";
            return null;
        }

        public static void Remove(IEnumerable<string> ids)
        {
            var set = new HashSet<string>(ids, StringComparer.Ordinal);
            if (set.Count == 0) return;
            foreach (JObject o in Pending.OfType<JObject>().Where(o => set.Contains((string)o["id"])).ToList()) o.Remove();
            Save();
        }
    }
}
