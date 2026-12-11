using System;
using System.IO;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

namespace Studio.AgentBridge
{
    /// <summary>
    /// Deterministic prefab/scene edits through SerializedObject — agents never edit
    /// .prefab/.unity YAML as text.
    /// </summary>
    internal static class PrefabWireCommand
    {
        [CliCommand("prefab_wire",
            Description = "Edit a prefab or scene: set_field, add_component, remove_component, create_child, create_prefab.")]
        public static object Run(JObject args)
        {
            string op = CliArgs.RequireStr(args, "op");
            if (op == "create_prefab") return CreatePrefab(args);

            string assetPath = ProjectPaths.NormalizeAssetPath(CliArgs.RequireStr(args, "assetPath"));
            string objectPath = CliArgs.Str(args, "objectPath", "");
            var changed = new JArray();

            if (assetPath.EndsWith(".prefab", StringComparison.OrdinalIgnoreCase))
            {
                if (AssetDatabase.LoadAssetAtPath<GameObject>(assetPath) == null)
                    throw new CliException("prefab not found: " + assetPath);
                GameObject root = PrefabUtility.LoadPrefabContents(assetPath);
                try
                {
                    ApplyOp(op, args, SceneContainer.ForPrefab(root), objectPath, changed);
                    PrefabUtility.SaveAsPrefabAsset(root, assetPath, out bool saved);
                    if (!saved) throw new CliException("SaveAsPrefabAsset failed for " + assetPath);
                }
                finally
                {
                    PrefabUtility.UnloadPrefabContents(root);
                }
                return new JObject { ["changed"] = changed, ["saved"] = true, ["assetPath"] = assetPath };
            }

            if (assetPath.EndsWith(".unity", StringComparison.OrdinalIgnoreCase))
            {
                using (SceneHandle handle = SceneHandle.Open(assetPath))
                {
                    bool wasDirty = handle.Scene.isDirty;
                    ApplyOp(op, args, SceneContainer.ForScene(handle.Scene), objectPath, changed);
                    handle.Save();
                    return new JObject
                    {
                        ["changed"] = changed,
                        ["saved"] = true,
                        ["assetPath"] = assetPath,
                        ["sceneWasDirty"] = wasDirty,
                    };
                }
            }

            throw new CliException("assetPath must be a .prefab or .unity asset: " + assetPath);
        }

        static void ApplyOp(string op, JObject args, SceneContainer container, string objectPath, JArray changed)
        {
            switch (op)
            {
                case "set_field":
                    SetField(args, container, objectPath, changed);
                    break;
                case "add_component":
                    AddComponent(args, container, objectPath, changed);
                    break;
                case "remove_component":
                    RemoveComponent(args, container, objectPath, changed);
                    break;
                case "create_child":
                    CreateChild(args, container, objectPath, changed);
                    break;
                default:
                    throw new CliException($"unknown op '{op}'; expected set_field, add_component, remove_component, create_child or create_prefab");
            }
        }

        static void SetField(JObject args, SceneContainer container, string objectPath, JArray changed)
        {
            GameObject go = container.Find(objectPath);
            string componentName = CliArgs.RequireStr(args, "component");
            string field = CliArgs.RequireStr(args, "field");
            UnityEngine.Object target = componentName == "GameObject"
                ? go
                : (UnityEngine.Object)ComponentFinder.Get(go, componentName, CliArgs.Int(args, "componentIndex", 0));

            JToken value;
            if (!JUtil.IsNull(args["assetRef"])) value = args["assetRef"];
            else if (!JUtil.IsNull(args["objectRef"])) value = args["objectRef"];
            else if (args.ContainsKey("value")) value = args["value"] ?? JValue.CreateNull();
            else throw new CliException("set_field needs one of: value, assetRef, objectRef");

            using (var so = new SerializedObject(target))
            {
                SerializedProperty prop = so.FindProperty(field);
                if (prop == null)
                {
                    throw new CliException($"{target.GetType().Name} on '{JsonValue.HierarchyPath(go.transform)}' has no serialized field '{field}'. " +
                                           "Top-level fields: " + string.Join(", ", SerializedValueUtil.TopLevelPaths(so)));
                }
                SerializedValueUtil.Assign(prop, value, (reference, fieldType) => ResolveReference(reference, fieldType, container));
                so.ApplyModifiedProperties();
            }
            changed.Add($"{JsonValue.HierarchyPath(go.transform)}:{target.GetType().Name}.{field}");
        }

        static void AddComponent(JObject args, SceneContainer container, string objectPath, JArray changed)
        {
            GameObject go = container.Find(objectPath);
            Type type = TypeResolver.ComponentType(CliArgs.RequireStr(args, "component"));
            if (typeof(Transform).IsAssignableFrom(type)) throw new CliException("Transform components cannot be added");
            Component c = Undo.AddComponent(go, type);
            if (c == null) throw new CliException($"could not add {type.Name} to '{go.name}' (DisallowMultipleComponent or a conflicting component?)");
            changed.Add($"{JsonValue.HierarchyPath(go.transform)}:+{type.Name}");
        }

        static void RemoveComponent(JObject args, SceneContainer container, string objectPath, JArray changed)
        {
            GameObject go = container.Find(objectPath);
            Component c = ComponentFinder.Get(go, CliArgs.RequireStr(args, "component"), CliArgs.Int(args, "componentIndex", 0));
            if (c is Transform) throw new CliException("Transform components cannot be removed");
            string typeName = c.GetType().Name;
            Undo.DestroyObjectImmediate(c);
            changed.Add($"{JsonValue.HierarchyPath(go.transform)}:-{typeName}");
        }

        static void CreateChild(JObject args, SceneContainer container, string objectPath, JArray changed)
        {
            string name = CliArgs.Str(args, "name");
            string prefab = CliArgs.Str(args, "prefab");
            GameObject parent = string.IsNullOrEmpty(objectPath?.Trim('/'))
                ? container.PrefabRoot // null for scenes: create at the scene root
                : container.Find(objectPath);

            GameObject child;
            if (!string.IsNullOrEmpty(prefab))
            {
                prefab = ProjectPaths.NormalizeAssetPath(prefab);
                var asset = AssetDatabase.LoadAssetAtPath<GameObject>(prefab);
                if (asset == null) throw new CliException("prefab not found: " + prefab);
                child = parent != null
                    ? (GameObject)PrefabUtility.InstantiatePrefab(asset, parent.transform)
                    : (GameObject)PrefabUtility.InstantiatePrefab(asset, container.Scene);
                if (child == null) throw new CliException("could not instantiate " + prefab);
                if (!string.IsNullOrEmpty(name)) child.name = name;
            }
            else
            {
                child = new GameObject(string.IsNullOrEmpty(name) ? "GameObject" : name);
                if (parent != null) child.transform.SetParent(parent.transform, false);
                else SceneManager.MoveGameObjectToScene(child, container.Scene);
            }
            Undo.RegisterCreatedObjectUndo(child, "Agent Bridge create_child");
            changed.Add(JsonValue.HierarchyPath(child.transform));
        }

        static object CreatePrefab(JObject args)
        {
            string fromModel = ProjectPaths.NormalizeAssetPath(CliArgs.RequireStr(args, "fromModel"));
            string saveAs = ProjectPaths.NormalizeAssetPath(CliArgs.RequireStr(args, "saveAs"));
            if (!saveAs.StartsWith("Assets/", StringComparison.Ordinal) || !saveAs.EndsWith(".prefab", StringComparison.OrdinalIgnoreCase))
                throw new CliException("saveAs must be an Assets/.../*.prefab path");
            if (AssetDatabase.LoadAssetAtPath<GameObject>(saveAs) != null && !CliArgs.Bool(args, "overwrite", false))
                throw new CliException("a prefab already exists at " + saveAs + " (pass overwrite:true to replace it)");
            bool variant = CliArgs.Bool(args, "variant", true);

            var model = AssetDatabase.LoadAssetAtPath<GameObject>(fromModel);
            if (model == null) throw new CliException("no model/GameObject asset at " + fromModel);
            AssetFolders.Ensure(Path.GetDirectoryName(saveAs)?.Replace('\\', '/') ?? "Assets");

            // A preview scene keeps the user's open scenes clean (no dirty flag).
            Scene preview = EditorSceneManager.NewPreviewScene();
            try
            {
                var instance = (GameObject)PrefabUtility.InstantiatePrefab(model, preview);
                if (instance == null) throw new CliException("could not instantiate " + fromModel);
                if (!variant && PrefabUtility.IsPartOfPrefabInstance(instance))
                    PrefabUtility.UnpackPrefabInstance(instance, PrefabUnpackMode.Completely, InteractionMode.AutomatedAction);
                PrefabUtility.SaveAsPrefabAsset(instance, saveAs, out bool ok);
                if (!ok) throw new CliException("SaveAsPrefabAsset failed for " + saveAs);
            }
            finally
            {
                EditorSceneManager.ClosePreviewScene(preview);
            }
            return new JObject
            {
                ["changed"] = new JArray { saveAs },
                ["saved"] = true,
                ["prefabPath"] = saveAs,
                ["variant"] = variant,
            };
        }

        /// <summary>
        /// Object reference forms: null; "Assets/..." (asset path); {path|guid, subAsset?};
        /// {objectPath, component?} (an object inside the same prefab/scene).
        /// </summary>
        static UnityEngine.Object ResolveReference(JToken reference, Type fieldType, SceneContainer container)
        {
            if (JUtil.IsNull(reference)) return null;
            if (reference.Type == JTokenType.String) return LoadAsset((string)reference, null, null, fieldType);
            if (reference is JObject o)
            {
                if (!JUtil.IsNull(o["objectPath"]))
                {
                    GameObject go = container.Find((string)o["objectPath"]);
                    string component = (string)o["component"];
                    if (!string.IsNullOrEmpty(component))
                        return ComponentFinder.Get(go, component, JUtil.Int(o["componentIndex"], 0));
                    if (fieldType == typeof(GameObject) || fieldType == typeof(UnityEngine.Object)) return go;
                    if (typeof(Component).IsAssignableFrom(fieldType))
                    {
                        Component c = go.GetComponent(fieldType);
                        if (c == null) throw new CliException($"'{go.name}' has no {fieldType.Name} component for this reference");
                        return c;
                    }
                    return go;
                }
                if (!JUtil.IsNull(o["path"]) || !JUtil.IsNull(o["guid"]))
                    return LoadAsset((string)o["path"], (string)o["guid"], (string)o["subAsset"], fieldType);
            }
            throw new CliException("object reference must be null, an asset path, {path|guid[, subAsset]} or {objectPath[, component]}");
        }

        internal static UnityEngine.Object LoadAsset(string path, string guid, string subAsset, Type fieldType)
        {
            if (!string.IsNullOrEmpty(guid))
            {
                path = AssetDatabase.GUIDToAssetPath(guid);
                if (string.IsNullOrEmpty(path)) throw new CliException("no asset with guid " + guid);
            }
            path = ProjectPaths.NormalizeAssetPath(path);

            if (!string.IsNullOrEmpty(subAsset))
            {
                foreach (UnityEngine.Object a in AssetDatabase.LoadAllAssetsAtPath(path))
                {
                    if (a != null && a.name == subAsset && fieldType.IsInstanceOfType(a)) return a;
                }
                throw new CliException($"no sub-asset '{subAsset}' of type {fieldType.Name} in {path}");
            }

            UnityEngine.Object main = AssetDatabase.LoadAssetAtPath(path, fieldType);
            if (main != null) return main;
            foreach (UnityEngine.Object a in AssetDatabase.LoadAllAssetsAtPath(path))
            {
                if (a != null && fieldType.IsInstanceOfType(a)) return a;
            }
            if (AssetDatabase.LoadMainAssetAtPath(path) == null) throw new CliException("asset not found: " + path);
            throw new CliException($"no asset of type {fieldType.Name} at {path}");
        }
    }
}
