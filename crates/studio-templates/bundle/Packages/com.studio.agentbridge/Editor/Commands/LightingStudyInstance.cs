#if UNITY_6000_0_OR_NEWER && STUDIO_HAS_URP
using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;
using UnityEngine.Rendering.Universal;

namespace Studio.AgentBridge
{
    internal static partial class LightingStudy
    {
        // Deliberately narrow. Edits to a nested rig, a variant or a light
        // added to a prefab need a separate override review in the Editor.
        sealed class LinkedSun
        {
            readonly Light light, source;
            readonly string path, asset, id, original, others;
            readonly HashSet<string> inheritedOverrides;
            readonly int count;

            public static LinkedSun Inspect(Light light)
            {
                var go = light.gameObject;
                if (!PrefabUtility.IsPartOfPrefabInstance(go) ||
                    PrefabUtility.GetPrefabInstanceStatus(go) != PrefabInstanceStatus.Connected ||
                    PrefabUtility.GetPrefabAssetType(go) != PrefabAssetType.Regular ||
                    PrefabUtility.GetOutermostPrefabInstanceRoot(go) != go ||
                    PrefabUtility.IsPartOfImmutablePrefab(go) || go.transform.childCount != 0)
                    return null;
                Light source = PrefabUtility.GetCorrespondingObjectFromSource(light);
                if (!source || source.type != LightType.Directional || source.transform.parent ||
                    source.transform.childCount != 0 || !EditorUtility.IsPersistent(source))
                    return null;
                var path = AssetDatabase.GetAssetPath(source);
                if (!path.StartsWith("Assets/", StringComparison.Ordinal) || !path.EndsWith(".prefab", StringComparison.Ordinal))
                    return null;
                var components = go.GetComponents<Component>();
                if (components.Length != source.GetComponents<Component>().Length ||
                    components.Any(c => !(c is Transform || c is Light || c is UniversalAdditionalLightData) ||
                        !PrefabUtility.GetCorrespondingObjectFromSource(c))) return null;
                var changes = PrefabUtility.GetPropertyModifications(go) ?? Array.Empty<PropertyModification>();
                if (changes.Length > 128 || changes.Any(m => m == null || !m.target || string.IsNullOrEmpty(m.propertyPath)))
                    return null;
                return new LinkedSun(light, source, path, changes);
            }

            LinkedSun(Light light, Light source, string path, PropertyModification[] mods)
            {
                this.light = light;
                this.source = source;
                this.path = path;
                id = EditorObjects.Id(light.gameObject);
                asset = AssetDatabase.GetAssetDependencyHash(path).ToString();
                original = Content();
                others = Unrelated();
                inheritedOverrides = new HashSet<string>(mods.Where(m => m.target == source).Select(m => m.propertyPath));
                count = Instances();
            }

            int Instances() => LightingCommands.SceneComponents<Light>(light.gameObject.scene)
                .Count(c => PrefabUtility.GetCorrespondingObjectFromSource(c) == source);

            public JObject Describe() => new JObject {
                ["asset"] = Path.GetFileName(path), ["id"] = id,
                ["count"] = count, ["overrides"] = inheritedOverrides.Count
            };

            public string Id => id;
            public bool Current() => light && source && EditorObjects.Id(light.gameObject) == id &&
                PrefabUtility.GetPrefabInstanceStatus(light.gameObject) == PrefabInstanceStatus.Connected &&
                PrefabUtility.GetCorrespondingObjectFromSource(light) == source &&
                AssetDatabase.GetAssetPath(source) == path &&
                AssetDatabase.GetAssetDependencyHash(path).ToString() == asset &&
                Instances() == count;

            // Signature includes serialized content and prefabOverride flags.
            public string Content() =>
                EditorInspector.Signature(light.gameObject, EditorInspector.Key(light)) +
                EditorInspector.Signature(light.gameObject, EditorInspector.Key(light.transform));

            static bool SunField(string path) =>
                path == "m_Enabled" || path == "m_Intensity" || path == "m_Color" ||
                path.StartsWith("m_Color.", StringComparison.Ordinal) ||
                path == "m_Shadows.m_Type" || path == "m_Shadows.m_Strength";

            // Hash independent properties and override flags individually,
            // including any pre-existing indirect-light or rendering overrides.
            string Unrelated()
            {
                var values = new System.Text.StringBuilder();
                using var so = new SerializedObject(light);
                using var p = so.GetIterator();
                bool enter = true;
                while (p.Next(enter))
                {
                    enter = p.propertyPath == "m_Shadows";
                    if (enter || SunField(p.propertyPath)) continue;
                    values.Append(p.propertyPath).Append(':').Append(p.contentHash).Append(':').Append(p.prefabOverride).Append(';');
                }
                return values.ToString();
            }

            public void Record(bool restore)
            {
                if (!Current()) throw new CliException("Prefab source or instance changed.");
                PrefabUtility.RecordPrefabInstancePropertyModifications(light);
                PrefabUtility.RecordPrefabInstancePropertyModifications(light.transform);
                Undo.FlushUndoRecordObjects();
                if (restore)
                {
                    // Unity can retain a field override even when its value
                    // equals the asset. Remove only overrides this study added.
                    // Never replace an entire prefab modification array.
                    var changes = PrefabUtility.GetPropertyModifications(light.gameObject) ?? Array.Empty<PropertyModification>();
                    foreach (var m in changes)
                    {
                        if (m.target != source || !SunField(m.propertyPath) || inheritedOverrides.Contains(m.propertyPath)) continue;
                        using var so = new SerializedObject(light);
                        using var p = so.FindProperty(m.propertyPath);
                        if (p == null || p.isDefaultOverride)
                            throw new CliException("Review this override in Unity.");
                        if (p.prefabOverride) PrefabUtility.RevertPropertyOverride(p, InteractionMode.UserAction);
                    }
                    Undo.FlushUndoRecordObjects();
                }
                if (!Current() || Unrelated() != others || (restore && Content() != original))
                    throw new CliException("Unity could not isolate the instance change. Inspect its overrides.");
            }
        }
    }
}
#endif
