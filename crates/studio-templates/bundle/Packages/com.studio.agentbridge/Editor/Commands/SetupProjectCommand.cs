using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.SceneManagement;
#if STUDIO_HAS_URP
using UnityEngine.Rendering.Universal;
#endif

namespace Studio.AgentBridge
{
    /// <summary>
    /// Idempotent first-run setup: render pipeline asset, input handling, player names,
    /// the docs/project-layout.md folder tree and a Main scene first in Build Settings.
    /// </summary>
    internal static class SetupProjectCommand
    {
        const string SettingsFolder = "Assets/_Project/Settings";
        const string MainScenePath = "Assets/_Project/Scenes/Main.unity";

        static readonly string[] Folders =
        {
            "Assets/_Project/Scripts",
            "Assets/_Project/Tests/PlayMode",
            "Assets/_Project/Tests/EditMode",
            "Assets/_Project/Art/Models",
            "Assets/_Project/Art/Animations",
            "Assets/_Project/Art/Sprites",
            "Assets/_Project/Audio",
            "Assets/_Project/UI",
            "Assets/_Project/Data",
            "Assets/_Project/Localization",
            "Assets/_Project/Prefabs",
            "Assets/_Project/Scenes",
            "Assets/_Project/Settings",
        };

        [CliCommand("setup_project", Description = "Configure render pipeline, input handling, player names, folders and the Main scene.")]
        public static object Run(JObject args)
        {
            string pipeline = CliArgs.Str(args, "pipeline", "URP");
            if (pipeline != "URP" && pipeline != "HDRP" && pipeline != "Builtin")
                throw new CliException("pipeline must be URP, HDRP or Builtin");
            bool inputSystem = CliArgs.Bool(args, "inputSystem", true);
            bool createFolders = CliArgs.Bool(args, "createFolders", true);
            bool createMainScene = CliArgs.Bool(args, "createMainScene", true);

            var missing = new JArray();
            var notes = new JArray();
            var foldersCreated = new JArray();
            bool needsRestart = false;

            string companyName = CliArgs.Str(args, "companyName");
            string productName = CliArgs.Str(args, "productName");
            if (!string.IsNullOrEmpty(companyName)) PlayerSettings.companyName = companyName;
            if (!string.IsNullOrEmpty(productName)) PlayerSettings.productName = productName;

            if (createFolders)
            {
                foreach (string folder in Folders)
                {
                    if (AssetDatabase.IsValidFolder(folder)) continue;
                    AssetFolders.Ensure(folder);
                    foldersCreated.Add(folder);
                }
            }

            string pipelineAsset = null;
            switch (pipeline)
            {
                case "URP":
                    pipelineAsset = SetupUrp(missing, notes);
                    break;
                case "HDRP":
                    if (!IsPackageInstalled("com.unity.render-pipelines.high-definition"))
                        missing.Add("com.unity.render-pipelines.high-definition");
                    else
                        notes.Add("HDRP asset creation is not automated; run Window > Rendering > HDRP Wizard");
                    pipelineAsset = CurrentPipelinePath();
                    break;
                case "Builtin":
                    AssignPipeline(null);
                    break;
            }

            if (inputSystem)
            {
#if STUDIO_HAS_INPUTSYSTEM
                needsRestart = SetActiveInputHandlerBoth(notes);
#else
                missing.Add("com.unity.inputsystem");
#endif
            }

            string scene = null;
            if (createMainScene) scene = EnsureMainScene(notes);

            AssetDatabase.SaveAssets();
            return new JObject
            {
                ["pipelineAsset"] = pipelineAsset,
                ["scene"] = scene,
                ["foldersCreated"] = foldersCreated,
                ["missingPackages"] = missing,
                ["needsRestart"] = needsRestart,
                ["notes"] = notes,
            };
        }

        static bool IsPackageInstalled(string name)
        {
            try
            {
                return UnityEditor.PackageManager.PackageInfo.FindForAssetPath("Packages/" + name) != null;
            }
            catch (Exception)
            {
                return false;
            }
        }

        static string CurrentPipelinePath()
        {
            RenderPipelineAsset current = GraphicsSettings.defaultRenderPipeline;
            return current != null ? AssetDatabase.GetAssetPath(current) : null;
        }

        /// <summary>Sets the pipeline on Graphics settings and every quality level (null = built-in).</summary>
        static void AssignPipeline(RenderPipelineAsset asset)
        {
            GraphicsSettings.defaultRenderPipeline = asset;
            int current = QualitySettings.GetQualityLevel();
            for (int i = 0; i < QualitySettings.names.Length; i++)
            {
                QualitySettings.SetQualityLevel(i, false);
                QualitySettings.renderPipeline = asset;
            }
            QualitySettings.SetQualityLevel(current, false);
        }

        static string SetupUrp(JArray missing, JArray notes)
        {
#if STUDIO_HAS_URP
            string assetPath = SettingsFolder + "/URP-Default.asset";
            string rendererPath = SettingsFolder + "/URP-Default-Renderer.asset";
            AssetFolders.Ensure(SettingsFolder);

            var asset = AssetDatabase.LoadAssetAtPath<UniversalRenderPipelineAsset>(assetPath);
            if (asset == null)
            {
                ScriptableRendererData renderer = AssetDatabase.LoadAssetAtPath<ScriptableRendererData>(rendererPath);
                if (renderer == null) renderer = CreateRenderer(rendererPath, notes);
                asset = UniversalRenderPipelineAsset.Create(renderer);
                AssetDatabase.CreateAsset(asset, assetPath);
                EditorUtility.SetDirty(asset);
            }
            AssignPipeline(asset);
            return assetPath;
#else
            missing.Add("com.unity.render-pipelines.universal");
            return CurrentPipelinePath();
#endif
        }

#if STUDIO_HAS_URP
        /// <summary>
        /// Prefers URP's own (internal) editor factory, which fills default shader and
        /// post-processing resources; falls back to a plain instance plus the package's
        /// default PostProcessData.
        /// </summary>
        static ScriptableRendererData CreateRenderer(string rendererPath, JArray notes)
        {
            try
            {
                MethodInfo factory = typeof(UniversalRenderPipelineAsset).GetMethods(BindingFlags.Static | BindingFlags.NonPublic | BindingFlags.Public)
                    .FirstOrDefault(m => m.Name == "CreateRendererAsset" && m.GetParameters().Length >= 2 &&
                                         m.GetParameters()[0].ParameterType == typeof(string));
                if (factory != null)
                {
                    ParameterInfo[] ps = factory.GetParameters();
                    var callArgs = new object[ps.Length];
                    callArgs[0] = rendererPath;
                    for (int i = 1; i < ps.Length; i++)
                    {
                        Type pt = ps[i].ParameterType;
                        if (pt.IsEnum) callArgs[i] = Enum.IsDefined(pt, "UniversalRenderer") ? Enum.Parse(pt, "UniversalRenderer") : Enum.ToObject(pt, 1);
                        else if (pt == typeof(bool)) callArgs[i] = false;   // relativePath: use rendererPath as-is
                        else if (pt == typeof(string)) callArgs[i] = "Renderer";
                        else callArgs[i] = ps[i].HasDefaultValue ? ps[i].DefaultValue : null;
                    }
                    var created = factory.Invoke(null, callArgs) as ScriptableRendererData;
                    if (created != null && AssetDatabase.Contains(created))
                    {
                        notes.Add("renderer created with URP's editor factory at " + AssetDatabase.GetAssetPath(created));
                        return created;
                    }
                }
            }
            catch (Exception e)
            {
                notes.Add("URP editor factory unavailable (" + (e.InnerException ?? e).Message + "); using fallback renderer");
            }

            var data = ScriptableObject.CreateInstance<UniversalRendererData>();
            FieldInfo postProcess = typeof(UniversalRendererData).GetField("postProcessData", BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic);
            if (postProcess != null)
            {
                UnityEngine.Object defaults = AssetDatabase.LoadAssetAtPath(
                    "Packages/com.unity.render-pipelines.universal/Runtime/Data/PostProcessData.asset", postProcess.FieldType);
                if (defaults != null) postProcess.SetValue(data, defaults);
            }
            AssetDatabase.CreateAsset(data, rendererPath);
            notes.Add("renderer created with the fallback path; open it once in the Inspector if shaders show as missing");
            return data;
        }
#endif

#if STUDIO_HAS_INPUTSYSTEM
        /// <summary>Player Settings > Active Input Handling = Both (2). Returns true when it changed (Editor restart required).</summary>
        static bool SetActiveInputHandlerBoth(JArray notes)
        {
            UnityEngine.Object[] objects = AssetDatabase.LoadAllAssetsAtPath("ProjectSettings/ProjectSettings.asset");
            if (objects == null || objects.Length == 0)
            {
                notes.Add("could not load ProjectSettings.asset to set Active Input Handling");
                return false;
            }
            using (var so = new SerializedObject(objects[0]))
            {
                SerializedProperty prop = so.FindProperty("activeInputHandler");
                if (prop == null)
                {
                    notes.Add("ProjectSettings has no activeInputHandler property in this Unity version");
                    return false;
                }
                if (prop.intValue == 2) return false;
                prop.intValue = 2;
                so.ApplyModifiedPropertiesWithoutUndo();
            }
            notes.Add("Active Input Handling set to Both; restart the Editor to apply");
            return true;
        }
#endif

        static string EnsureMainScene(JArray notes)
        {
            if (AssetDatabase.LoadAssetAtPath<SceneAsset>(MainScenePath) == null)
            {
                if (EditorApplication.isPlayingOrWillChangePlaymode) throw new CliException("cannot create the Main scene in play mode");
                AssetFolders.Ensure("Assets/_Project/Scenes");

                bool untitledLoaded = false, untitledDirty = false;
                for (int i = 0; i < SceneManager.sceneCount; i++)
                {
                    Scene s = SceneManager.GetSceneAt(i);
                    if (!string.IsNullOrEmpty(s.path)) continue;
                    untitledLoaded = true;
                    untitledDirty |= s.isDirty;
                }

                if (untitledLoaded)
                {
                    // Unity allows only one untitled scene; replace a pristine one, refuse to drop edits.
                    if (untitledDirty)
                        throw new CliException("an unsaved Untitled scene is open; save or discard it before setup_project creates Main.unity");
                    Scene main = EditorSceneManager.NewScene(NewSceneSetup.DefaultGameObjects, NewSceneMode.Single);
                    if (!EditorSceneManager.SaveScene(main, MainScenePath)) throw new CliException("failed to save " + MainScenePath);
                }
                else
                {
                    Scene main = EditorSceneManager.NewScene(NewSceneSetup.DefaultGameObjects, NewSceneMode.Additive);
                    bool saved = EditorSceneManager.SaveScene(main, MainScenePath);
                    EditorSceneManager.CloseScene(main, true);
                    if (!saved) throw new CliException("failed to save " + MainScenePath);
                }
                notes.Add("created " + MainScenePath);
            }

            List<EditorBuildSettingsScene> scenes = EditorBuildSettings.scenes.Where(s => s.path != MainScenePath).ToList();
            scenes.Insert(0, new EditorBuildSettingsScene(MainScenePath, true));
            EditorBuildSettings.scenes = scenes.ToArray();
            return MainScenePath;
        }
    }
}
