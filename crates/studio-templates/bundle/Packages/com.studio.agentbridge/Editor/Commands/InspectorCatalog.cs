using System;
using System.Collections.Generic;
using System.Linq;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.Compilation;
using UnityEditor.SceneManagement;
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
            if (issue == EditorInspectorEdit.ParticlesRequired)
            {
                try
                {
                    var offer = ParticleOffer(go, entry.Type);
                    if (offer != null) row["particlePair"] = offer;
                }
                catch (Exception) { /* Keep the Unity handoff and single-slot refusal. */ }
                return row;
            }
            if (issue == EditorInspectorEdit.UrpRequired)
            {
                // Plain Add stays blocked, including for older clients. The
                // review below can authorize only the exact built-in pair.
                try
                {
                    var offer = UrpOffer(go, entry.Type);
                    if (offer != null) row["urpPair"] = offer;
                }
                catch (Exception) { /* Leave the Unity handoff available. */ }
                return row;
            }
            if (required == typeof(AudioBehaviour) && AudioFilter(entry.Type))
            {
                // AudioBehaviour is only a base class. Never manufacture a
                // scene-wide listener to satisfy an effect's dependency.
                row["reason"] = "Add an Audio Source first or use an existing listener in Unity.";
                try
                {
                    var offer = AudioOffer(go, entry.Type);
                    if (offer != null) row["audioPair"] = offer;
                }
                catch (Exception) { /* Keep the ordinary add blocked. */ }
                return row;
            }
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
            if (candidates.Length == 1 && candidates[0].Type == required)
            {
                string block = EditorInspectorEdit.AddIssue(go, required);
                if (block == "") row["prerequisite"] = candidates[0].Id;
                else if (block == EditorInspectorEdit.UrpRequired)
                {
                    // A dependency link still opens a new, read-only search.
                    // It must never dispatch either member of the pair.
                    try
                    {
                        if (UrpOffer(go, required) != null) row["prerequisite"] = candidates[0].Id;
                    }
                    catch (Exception) { /* Keep the regular Unity handoff. */ }
                }
            }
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

        // Compare the complete offer against the exact catalog page again
        // after any pending records have been flushed when opening Undo.
        static JObject VerifyOffer(GameObject go, JObject args, string op, string key, Action attached)
        {
            const string stale = "Object, scene or component changed. Reopen Add Component.";
            attached?.Invoke();
            if (!go || (string)args["op"] != op || args["type"]?.Type != JTokenType.String ||
                args["query"]?.Type != JTokenType.String || args["page"]?.Type != JTokenType.Integer ||
                !(args[key] is JObject offer) || args.Properties().Any(p =>
                    !new[] { "action", "id", "revision", "editorEpoch", "op", "type", "query", "page",
                        "signature", "label", key, "treeRevision", "sceneSet" }.Contains(p.Name)))
                throw new CliException(stale);
            var page = Page(go, args);
            var items = page["items"].OfType<JObject>().Where(item =>
                JToken.DeepEquals(item["type"], args["type"])).ToArray();
            if (items.Length != 1 || !JToken.DeepEquals(items[0][key], offer) ||
                !JToken.DeepEquals(items[0]["name"], args["label"]) ||
                !JToken.DeepEquals(page["signature"], args["signature"]) ||
                !JToken.DeepEquals(page["query"], args["query"]) ||
                !JToken.DeepEquals(page["page"], args["page"])) throw new CliException(stale);
            return offer;
        }

        static Type UrpData(Type primary)
        {
#if STUDIO_HAS_URP
            if (primary == typeof(Camera)) return typeof(UnityEngine.Rendering.Universal.UniversalAdditionalCameraData);
            if (primary == typeof(Light)) return typeof(UnityEngine.Rendering.Universal.UniversalAdditionalLightData);
#endif
            return null;
        }

        // Read the actual active pipeline, including quality-level overrides.
        // Do not load assets or call the URP extension getters, which can add
        // missing data as a side effect. A transient pipeline gets no offer.
        static string PipelineProof(out string label)
        {
            label = "";
#if STUDIO_HAS_URP
            var active = UnityEngine.Rendering.GraphicsSettings.currentRenderPipeline;
            if (!(active is UnityEngine.Rendering.Universal.UniversalRenderPipelineAsset) ||
                !EditorUtility.IsPersistent(active) || string.IsNullOrWhiteSpace(active.name) ||
                active.name.Length > 128 || active.name.Any(char.IsControl)) return "";
            var identity = GlobalObjectId.GetGlobalObjectIdSlow(active);
            if (identity.identifierType == 0 || identity.targetObjectId == 0) return "";
            label = active.name;
            return Hash128.Compute($"{Bridge.Epoch}|{identity}|{EditorUtility.GetDirtyCount(active)}|{QualitySettings.GetQualityLevel()}").ToString();
#else
            return "";
#endif
        }

        static bool PairTarget(GameObject go) =>
            !PrefabUtility.IsPartOfPrefabInstance(go) && !string.IsNullOrWhiteSpace(go.name) &&
            go.name.Length <= 256 && !go.name.Any(char.IsControl) &&
            (EditorSceneManager.IsPreviewScene(go.scene) ||
             (go.scene == UnityEngine.SceneManagement.SceneManager.GetActiveScene() &&
              !string.IsNullOrEmpty(go.scene.path)));

        // Unity adds its native renderer along with the system. Never issue a
        // second Add to repair a missing renderer or reuse an existing one.
        static JObject ParticleOffer(GameObject go, Type requested)
        {
            var system = typeof(ParticleSystem);
            var renderer = typeof(ParticleSystemRenderer);
            if ((requested != system && requested != renderer) || !PairTarget(go) ||
                go.GetComponent<Renderer>() || go.GetComponent<ParticleSystem>() ||
                Entries.Count(e => e.Type == system) != 1 || Entries.Count(e => e.Type == renderer) != 1 ||
                EditorInspectorEdit.AddIssue(go, system) != EditorInspectorEdit.ParticlesRequired ||
                EditorInspectorEdit.AddIssue(go, renderer) != EditorInspectorEdit.ParticlesRequired)
                return null;
            return new JObject {
                ["version"]=1, ["owner"]=EditorObjects.Id(go), ["ownerName"]=go.name, ["scene"]=go.scene.path,
                ["primary"]=requested.AssemblyQualifiedName,
                ["extra"]=(requested == system ? renderer : system).AssemblyQualifiedName,
                ["count"]=go.GetComponents<Component>().Length, ["playOnAwake"]=false, ["loop"]=false
            };
        }

        static bool ParticleDefaults(ParticleSystem system)
        {
            if (!system || system.isPlaying) return false;
            var main = system.main;
            return !main.playOnAwake && !main.loop;
        }

        internal static Component[] AddParticles(GameObject go, JObject args, Action attached)
        {
            const string stale = "Could not verify the particle system and renderer. Check Unity before continuing.";
            JObject Current() => VerifyOffer(go, args, "addParticles", "particlePair", attached);
            var offer = Current();
            var scene = go.scene;
            var before = go.GetComponents<Component>();
            var pair = new Component[2];
            int group = -1;
            void Owner()
            {
                if (Undo.GetCurrentGroup() != group || !go || go.scene != scene || !PairTarget(go) ||
                    EditorApplication.isPlayingOrWillChangePlaymode || EditorInspectorEdit.HierarchyIssue(go) != "" ||
                    go.name != (string)offer["ownerName"] || EditorObjects.Id(go) != (string)offer["owner"] ||
                    (!EditorSceneManager.IsPreviewScene(scene) && (Selection.count != 1 || Selection.activeGameObject != go)))
                    throw new CliException(stale);
            }
            void Readback()
            {
                Owner();
                if (!pair[0] || !pair[1] || pair[0].gameObject != go || pair[1].gameObject != go ||
                    !ParticleDefaults(pair[0] as ParticleSystem) || !(pair[1] is ParticleSystemRenderer) ||
                    !go.GetComponents<Component>().SequenceEqual(before.Concat(pair)))
                    throw new CliException(stale);
            }
            EditorInspectorEdit.GroupChange(go, "MAGS Add Particle System and Renderer", () =>
            {
                group = Undo.GetCurrentGroup();
                var system = Undo.AddComponent(go, typeof(ParticleSystem)) as ParticleSystem;
                Owner();
                var parts = go.GetComponents<Component>();
                if (!system || parts.Length != before.Length + 2 || !parts.Take(before.Length).SequenceEqual(before) ||
                    parts[before.Length] != system || !(parts[before.Length + 1] is ParticleSystemRenderer renderer))
                    throw new CliException(stale);
                pair[0] = system;
                pair[1] = renderer;
                // Only the newly added emitter is configured. Do not stop
                // child systems, start a preview or create/assign materials.
                Undo.RecordObject(system, "Configure one-shot emitter");
                Owner();
                if (system.isPlaying) system.Stop(false, ParticleSystemStopBehavior.StopEmittingAndClear);
                var main = system.main;
                main.playOnAwake = false;
                main.loop = false;
                Readback();
            }, Readback, () => Current());
            return pair;
        }

        internal static JObject ReadParticles(GameObject go, Component[] pair, string requested)
        {
            bool renderer = requested == typeof(ParticleSystemRenderer).AssemblyQualifiedName;
            var slots = go.GetComponents<Component>();
            if ((!renderer && requested != typeof(ParticleSystem).AssemblyQualifiedName) ||
                pair == null || pair.Length != 2 || !pair[0] || !pair[1] || slots.Length < 3 ||
                slots[slots.Length-2] != pair[0] || slots[slots.Length-1] != pair[1] ||
                !ParticleDefaults(pair[0] as ParticleSystem) || !(pair[1] is ParticleSystemRenderer))
                throw new CliException("Particle slots or defaults changed. Check Unity.");
            var page = EditorInspector.ReadAdded(go, pair[renderer ? 1 : 0]);
            var companion = pair[renderer ? 0 : 1];
            page["added"]["companion"] = new JObject {
                ["type"]=companion.GetType().AssemblyQualifiedName, ["slot"]=slots.Length - (renderer ? 1 : 0),
                ["key"]=EditorInspector.Key(companion)
            };
            page["added"]["particleDefaults"] = new JObject { ["playOnAwake"]=false, ["loop"]=false };
            return page;
        }

        static bool AudioFilter(Type t) => t == typeof(AudioChorusFilter) || t == typeof(AudioDistortionFilter) ||
            t == typeof(AudioEchoFilter) || t == typeof(AudioHighPassFilter) || t == typeof(AudioLowPassFilter) ||
            t == typeof(AudioReverbFilter);

        static JObject AudioOffer(GameObject go, Type filter)
        {
            // This is reached only when the filter's native AudioBehaviour
            // requirement is unsatisfied. Existing endpoints use normal Add.
            if (!PairTarget(go) || go.GetComponent<AudioBehaviour>() || go.GetComponent(filter) ||
                Entries.Count(e => e.Type == typeof(AudioSource)) != 1 ||
                EditorInspectorEdit.AddIssue(go, typeof(AudioSource)) != "") return null;
            return new JObject {
                ["version"]=1, ["owner"]=EditorObjects.Id(go), ["ownerName"]=go.name, ["scene"]=go.scene.path,
                ["primary"]=filter.AssemblyQualifiedName, ["extra"]=typeof(AudioSource).AssemblyQualifiedName,
                ["count"]=go.GetComponents<Component>().Length, ["playOnAwake"]=false, ["clipAssigned"]=false
            };
        }

        static bool SilentSource(Component component)
        {
            if (!(component is AudioSource source) || !source || source.playOnAwake || source.isPlaying)
                return false;
#if UNITY_6000_0_OR_NEWER
            return !source.resource;
#else
            return !source.clip;
#endif
        }

        static JObject UrpOffer(GameObject go, Type primary)
        {
            var extra = UrpData(primary);
            if (extra == null || go.GetComponent(primary) || go.GetComponent(extra) || !PairTarget(go)) return null;
            var pipeline = PipelineProof(out var label);
            if (string.IsNullOrEmpty(pipeline) || Entries.Count(e => e.Type == extra) != 1) return null;
            return new JObject {
                ["version"]=1, ["owner"]=EditorObjects.Id(go), ["ownerName"]=go.name, ["scene"]=go.scene.path,
                ["primary"]=primary.AssemblyQualifiedName, ["extra"]=extra.AssemblyQualifiedName,
                ["count"]=go.GetComponents<Component>().Length, ["pipeline"]=pipeline, ["pipelineName"]=label
            };
        }

        internal static Component[] AddUrpPair(GameObject go, JObject args, Action attached) =>
            AddReviewedPair(go, args, attached, false);

        internal static Component[] AddAudioPair(GameObject go, JObject args, Action attached) =>
            AddReviewedPair(go, args, attached, true);

        static Component[] AddReviewedPair(GameObject go, JObject args, Action attached, bool audio)
        {
            const string stale = "Could not verify both components. Check the Inspector in Unity.";
            JObject Current() => VerifyOffer(go, args, audio ? "addAudioFilter" : "addUrp",
                audio ? "audioPair" : "urpPair", attached);
            var offer = Current();
            var picked = Entries.Single(e => e.Id == (string)args["type"]).Type;
            var first = audio ? typeof(AudioSource) : picked;
            var second = audio ? picked : UrpData(picked);
            if (second == null || (audio && !AudioFilter(second))) throw new CliException(stale);
            var before = go.GetComponents<Component>();
            var pair = new Component[2];
            int group = -1;
            var scene = go.scene;
            void CheckOwner()
            {
                // An AddComponent callback can change the selection or pipeline
                // between writes. The first write itself changes the revision.
                if (Undo.GetCurrentGroup() != group || !go || go.scene != scene || go.name != (string)offer["ownerName"] ||
                    EditorObjects.Id(go) != (string)offer["owner"] || PrefabUtility.IsPartOfPrefabInstance(go) ||
                    (!EditorSceneManager.IsPreviewScene(scene) && (Selection.count != 1 ||
                     Selection.activeGameObject != go || scene != UnityEngine.SceneManagement.SceneManager.GetActiveScene())) ||
                    (!audio && (PipelineProof(out var label) != (string)offer["pipeline"] ||
                                label != (string)offer["pipelineName"])))
                    throw new CliException(stale);
            }
            void Readback()
            {
                CheckOwner();
                if (!pair[0] || !pair[1] || pair[0].GetType() != first || pair[1].GetType() != second ||
                    (audio && (!SilentSource(pair[0]) || go.GetComponent<AudioListener>())) ||
                    pair.Any(c => c.gameObject != go) || !go.GetComponents<Component>().SequenceEqual(before.Concat(pair)))
                    throw new CliException(stale);
            }
            // Neither an implicit add nor an unrelated third component can be
            // accepted as a reviewed member. Do not save, focus or ping assets.
            string title = audio ? "Audio Source and " + picked.Name : picked.Name + " and URP Data";
            EditorInspectorEdit.GroupChange(go, "MAGS Add " + title, () =>
            {
                group = Undo.GetCurrentGroup();
                pair[0] = Undo.AddComponent(go, first);
                CheckOwner();
                if (!pair[0] || pair[0].GetType() != first ||
                    !go.GetComponents<Component>().SequenceEqual(before.Concat(new[] { pair[0] })) ||
                    EditorInspectorEdit.AddIssue(go, second) != "")
                    throw new CliException(stale);
                if (audio)
                {
                    var source = (AudioSource)pair[0];
                    Undo.RecordObject(source, "Disable Play On Awake");
                    CheckOwner();
                    source.playOnAwake = false;
                    if (!SilentSource(source)) throw new CliException(stale);
                    CheckOwner();
                }
                pair[1] = Undo.AddComponent(go, second);
                Readback();
            }, Readback, () => Current());
            return pair;
        }

        internal static JObject ReadUrpPair(GameObject go, Component[] pair) => ReadPair(go, pair, false);
        internal static JObject ReadAudioPair(GameObject go, Component[] pair) => ReadPair(go, pair, true);

        static JObject ReadPair(GameObject go, Component[] pair, bool audio)
        {
            // A pair can straddle the eight-slot page break. Always open the
            // requested component, even if its prerequisite came first.
            var parts = go.GetComponents<Component>();
            if (pair == null || pair.Length != 2 || !pair[0] || !pair[1] || parts.Length < 3 ||
                parts[parts.Length - 2] != pair[0] || parts[parts.Length - 1] != pair[1] ||
                (audio ? !SilentSource(pair[0]) || !AudioFilter(pair[1].GetType()) || go.GetComponent<AudioListener>()
                       : UrpData(pair[0].GetType()) != pair[1].GetType()))
                throw new CliException("Component slots changed. Refresh the Inspector.");
            var page = EditorInspector.ReadAdded(go, pair[audio ? 1 : 0]);
            var companion = pair[audio ? 0 : 1];
            var receipt = new JObject {
                ["type"]=companion.GetType().AssemblyQualifiedName, ["slot"]=parts.Length - (audio ? 1 : 0),
                ["key"]=EditorInspector.Key(companion)
            };
            if (audio)
            {
                receipt["playOnAwake"] = false;
                receipt["clipAssigned"] = false;
            }
            page["added"]["companion"] = receipt;
            return page;
        }

        // This route is deliberately separate from add. An older package
        // cannot interpret the request as permission to alter the parent.
        internal static GameObject CreateUiChild(GameObject go, JObject args, Action attached)
        {
            var offer = VerifyOffer(go, args, "createUiChild", "uiChild", attached);
            void Verify() => VerifyOffer(go, args, "createUiChild", "uiChild", attached);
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
