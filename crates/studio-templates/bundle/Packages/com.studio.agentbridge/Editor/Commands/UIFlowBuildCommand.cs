using System;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;
using UnityEngine.UIElements;

namespace Studio.AgentBridge
{
    /// <summary>
    /// <c>ui_flow_build</c>: after the studio generated the UI flow (screens' UXML/USS, flow.json,
    /// UIFlowConfig.asset, the ui-flow starter kit), import it, check every screen's UXML is
    /// referenced, and — with <c>addToScene</c> — add (or update) a "UI Flow" GameObject with a
    /// UIDocument (PanelSettings: an existing one, or a new 1920×1080 scale-with-screen-size asset)
    /// and the kit's UIFlowRouter pointing at the config. The kit is reached by type name, so the
    /// bridge compiles without it.
    /// </summary>
    internal static class UIFlowBuildCommand
    {
        const string RouterType = "Game.Starter.UIFlow.UIFlowRouter";
        const string ConfigType = "Game.Starter.UIFlow.UIFlowConfig";
        const string PanelSettingsPath = "Assets/_Project/UI/Flow/FlowPanelSettings.asset";

        [CliCommand("ui_flow_build", Description = "Import the generated UI flow (UIFlowConfig.asset + screens), check it, and optionally add a UIDocument + UIFlowRouter to the open scene.")]
        public static object Run(JObject args)
        {
            if (EditorApplication.isPlaying) throw new CliException("leave Play Mode first");
            string configPath = ProjectPaths.NormalizeAssetPath(CliArgs.Str(args, "config", "Assets/_Project/UI/Flow/UIFlowConfig.asset"));
            AssetDatabase.Refresh();
            if (EditorApplication.isCompiling)
            {
                return new JObject { ["pending"] = true, ["reason"] = "Unity is compiling the ui-flow kit / controllers — call again when compilation finished" };
            }
            Type configType = FindType<ScriptableObject>(ConfigType);
            Type routerType = FindType<MonoBehaviour>(RouterType);
            if (configType == null || routerType == null)
                throw new CliException("the ui-flow starter kit is not compiled (Game.Starter.UIFlow) — install it from the studio's UI flow tab and let Unity compile");
            AssetDatabase.ImportAsset(configPath, ImportAssetOptions.ForceSynchronousImport);
            ScriptableObject config = AssetDatabase.LoadAssetAtPath<ScriptableObject>(configPath);
            if (config == null || !configType.IsInstanceOfType(config))
                throw new CliException("no UIFlowConfig at " + configPath + " — build the UI flow in the studio first");

            var warnings = new JArray();
            var screens = new JArray();
            var so = new SerializedObject(config);
            SerializedProperty flow = so.FindProperty("flow");
            if (flow == null || flow.objectReferenceValue == null) warnings.Add("UIFlowConfig.flow (flow.json) is not assigned — rebuild the UI flow");
            SerializedProperty list = so.FindProperty("screens");
            if (list != null)
            {
                for (int i = 0; i < list.arraySize; i++)
                {
                    SerializedProperty item = list.GetArrayElementAtIndex(i);
                    string id = item.FindPropertyRelative("id")?.stringValue ?? "";
                    UnityEngine.Object uxml = item.FindPropertyRelative("uxml")?.objectReferenceValue;
                    screens.Add(new JObject { ["id"] = id, ["uxml"] = uxml != null ? AssetDatabase.GetAssetPath(uxml) : null, ["ok"] = uxml is VisualTreeAsset });
                    if (!(uxml is VisualTreeAsset)) warnings.Add("screen '" + id + "' has no imported UXML");
                }
            }

            var result = new JObject { ["config"] = configPath, ["screens"] = screens, ["warnings"] = warnings };
            if (!CliArgs.Bool(args, "addToScene", false)) return result;

            Scene scene = SceneManager.GetActiveScene();
            if (!scene.IsValid()) throw new CliException("no open scene");
            Component router = FindRouter(routerType);
            GameObject go;
            if (router != null)
            {
                go = router.gameObject;
                Undo.RecordObject(router, "UI Flow config");
            }
            else
            {
                go = new GameObject("UI Flow");
                Undo.RegisterCreatedObjectUndo(go, "UI Flow");
                go.AddComponent<UIDocument>();
                router = Undo.AddComponent(go, routerType);
            }
            var doc = go.GetComponent<UIDocument>();
            if (doc.panelSettings == null)
            {
                Undo.RecordObject(doc, "UI Flow panel settings");
                doc.panelSettings = PanelSettingsAsset(warnings);
            }
            var rso = new SerializedObject(router);
            SerializedProperty cfg = rso.FindProperty("config");
            if (cfg != null)
            {
                cfg.objectReferenceValue = config;
                rso.ApplyModifiedProperties();
            }
            else
            {
                warnings.Add("UIFlowRouter has no 'config' field — assign the UIFlowConfig in the Inspector");
            }
            EditorSceneManager.MarkSceneDirty(scene);
            bool saved = false;
            if (CliArgs.Bool(args, "save", true) && !string.IsNullOrEmpty(scene.path)) saved = EditorSceneManager.SaveScene(scene);
            result["router"] = StudioRequests.HierarchyPath(go.transform);
            result["panelSettings"] = doc.panelSettings != null ? AssetDatabase.GetAssetPath(doc.panelSettings) : null;
            result["scene"] = scene.path;
            result["saved"] = saved;
            return result;
        }

        static Type FindType<TBase>(string fullName)
        {
            foreach (Type t in TypeCache.GetTypesDerivedFrom<TBase>())
            {
                if (t.FullName == fullName) return t;
            }
            return null;
        }

        static Component FindRouter(Type routerType)
        {
#if UNITY_6000_7_OR_NEWER
            UnityEngine.Object[] found = UnityEngine.Object.FindObjectsByType(routerType, FindObjectsInactive.Include);
#else
            UnityEngine.Object[] found = UnityEngine.Object.FindObjectsByType(routerType, FindObjectsInactive.Include, FindObjectsSortMode.None);
#endif
            return found.Length > 0 ? found[0] as Component : null;
        }

        /// <summary>The project's PanelSettings, or a new scale-with-screen-size one (1920×1080, match 0.5).</summary>
        static PanelSettings PanelSettingsAsset(JArray warnings)
        {
            string[] existing = AssetDatabase.FindAssets("t:PanelSettings");
            if (existing.Length > 0) return AssetDatabase.LoadAssetAtPath<PanelSettings>(AssetDatabase.GUIDToAssetPath(existing[0]));
            AssetFolders.Ensure("Assets/_Project/UI/Flow");
            var ps = ScriptableObject.CreateInstance<PanelSettings>();
            ps.scaleMode = PanelScaleMode.ScaleWithScreenSize;
            ps.referenceResolution = new Vector2Int(1920, 1080);
            ps.match = 0.5f;
            string[] themes = AssetDatabase.FindAssets("t:ThemeStyleSheet");
            if (themes.Length > 0) ps.themeStyleSheet = AssetDatabase.LoadAssetAtPath<ThemeStyleSheet>(AssetDatabase.GUIDToAssetPath(themes[0]));
            else warnings.Add("no ThemeStyleSheet in the project: default controls are unstyled (the generated USS styles the flow's elements) — create one via Assets > Create > UI Toolkit > Default Runtime Theme File");
            AssetDatabase.CreateAsset(ps, PanelSettingsPath);
            return ps;
        }
    }
}
