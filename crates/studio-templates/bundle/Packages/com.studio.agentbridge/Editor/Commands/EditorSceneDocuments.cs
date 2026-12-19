using System;
using System.IO;
using System.Linq;
using System.Text;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

namespace Studio.AgentBridge
{
    // Only called from Bridge.OnUpdate. Unity owns the chooser, scene writes
    // and any save prompts. The caller never supplies a destination path.
    internal static class EditorSceneDocuments
    {
        static long generation;
        static bool inDialog;
        static long selectionGeneration;

        static EditorSceneDocuments()
        {
            Selection.selectionChanged += () => selectionGeneration++;
            EditorSceneManager.sceneDirtied += scene => generation++;
            EditorSceneManager.sceneOpened += (scene, mode) => generation++;
            EditorSceneManager.sceneClosed += scene => generation++;
            EditorSceneManager.newSceneCreated += (scene, setup, mode) => generation++;
        }

        static bool Ready()
        {
            var active = SceneManager.GetActiveScene();
            return !Application.isBatchMode && !EditorApplication.isPlayingOrWillChangePlaymode &&
                !EditorApplication.isCompiling && !EditorApplication.isUpdating && !BuildPipeline.isBuildingPlayer &&
                JobStore.ExclusiveJob == null && active.IsValid() && active.isLoaded &&
                !EditorSceneManager.IsPreviewScene(active) && PrefabStageUtility.GetCurrentPrefabStage() == null &&
                StageUtility.GetCurrentStageHandle().Equals(StageUtility.GetMainStageHandle());
        }

        internal static string Scope() => ReadScope(false);

        static string ReadScope(bool fromDialog)
        {
            // Document commands are optional. Never break normal polling in an
            // unsupported stage or during a scene transition.
            try
            {
                if ((inDialog && !fromDialog) || !Ready()) return "";
                var key = new StringBuilder(Bridge.Epoch).Append('|').Append(generation);
                var active = SceneManager.GetActiveScene();
                for (int i = 0; i < SceneManager.sceneCount; i++)
                {
                    var scene = SceneManager.GetSceneAt(i);
                    if (!scene.IsValid() || EditorSceneManager.IsPreviewScene(scene)) return "";
                    key.Append('|').Append(scene.GetHashCode()).Append(':').Append(scene == active)
                        .Append(':').Append(scene.isLoaded).Append(':').Append(scene.isDirty)
                        .Append(':').Append(scene.path.Length).Append(':').Append(scene.path);
                }
                return Hash128.Compute(key.ToString()).ToString();
            }
            catch { return ""; }
        }

        internal static string ProjectAsset(string chosen)
        {
            if (string.IsNullOrEmpty(chosen) || !Path.IsPathRooted(chosen)) return null;
            var absolute = chosen.Replace(Path.DirectorySeparatorChar, '/');
            var root = ProjectPaths.RootForward + "/";
            if (!absolute.StartsWith(root + "Assets/", StringComparison.Ordinal)) return null;
            var path = absolute.Substring(root.Length);
            if (path.Length > 768 || !path.EndsWith(".unity", StringComparison.Ordinal) ||
                path.Any(c => char.IsControl(c) || "\\:*?\"<>|".Contains(c)) ||
                path.Split('/').Any(p => p.Length == 0 || p.Length > 240 || p.StartsWith(".") ||
                    p.EndsWith(".") || p.Trim() != p))
                return null;
            return path;
        }

        internal static Scene SaveAsTarget()
        {
            if (Selection.count > 1) return default;
            var selected = Selection.activeGameObject;
            var scene = selected && selected.scene.isLoaded ? selected.scene : SceneManager.GetActiveScene();
            return scene.IsValid() && scene.isLoaded && !EditorSceneManager.IsPreviewScene(scene) ? scene : default;
        }

        static bool Missing(string path)
        {
            try { File.GetAttributes(path); }
            catch (FileNotFoundException) { return true; }
            return false;
        }

        internal static string NewSceneAsset(string chosen)
        {
            if (string.IsNullOrEmpty(chosen) || Path.IsPathRooted(chosen)) return null;
            var path = ProjectAsset(ProjectPaths.RootForward + "/" + chosen);
            if (path == null) return null;
            try
            {
                var full = ProjectPaths.Root;
                var parts = path.Split('/');
                foreach (var part in parts.Take(parts.Length - 1))
                {
                    full = Path.Combine(full, part);
                    var attributes = File.GetAttributes(full);
                    if ((attributes & FileAttributes.ReparsePoint) != 0 ||
                        (attributes & FileAttributes.Directory) == 0) return null;
                }
                full = Path.Combine(full, parts.Last());
                return Missing(full) && Missing(full + ".meta") &&
                    string.IsNullOrEmpty(AssetDatabase.AssetPathToGUID(path, AssetPathToGUIDOptions.OnlyExistingAssets))
                    ? path : null;
            }
            catch (IOException) { return null; }
            catch (UnauthorizedAccessException) { return null; }
        }

        internal static string SaveAs(JObject args, Func<long> revision, Func<long> treeRevision,
            Func<string, string> choose)
        {
            var scope = Scope();
            var epoch = Bridge.Epoch;
            var selectionStamp = selectionGeneration;
            var scene = SaveAsTarget();
            var originalPath = scene.path ?? "";
            var issued = (long?)args["issuedMs"] ?? 0;
            bool Timely(long limit)
            {
                var now = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
                return issued >= now - limit && issued <= now + 1000;
            }
            bool Same(bool fromDialog) =>
                Timely(fromDialog ? 110000 : 5000) && scope.Length != 0 &&
                scope == ReadScope(fromDialog) && selectionStamp == selectionGeneration &&
                scene.IsValid() && scene == SaveAsTarget() && scene.path == originalPath &&
                (string)args["documentScene"] == originalPath && (string)args["sceneSet"] == scope &&
                (string)args["expectedEpoch"] == epoch && (string)args["editorEpoch"] == epoch &&
                epoch == Bridge.Epoch && (string)args["activeScene"] == SceneManager.GetActiveScene().path &&
                (long?)args["revision"] == revision() && (long?)args["treeRevision"] == treeRevision();
            if ((int?)args["sceneDocuments"] != 1 || (int?)args["saveAsScope"] != 1 ||
                args.Properties().Any(p => !new[] { "action", "editorEpoch", "expectedEpoch", "issuedMs",
                    "sceneDocuments", "saveAsScope", "sceneSet", "activeScene", "documentScene", "revision",
                    "treeRevision", "id" }.Contains(p.Name)) || !Same(false))
                throw new CliException("Scene changed before Save As");

            inDialog = true;
            try
            {
                var chosen = choose(scene.name);
                if (string.IsNullOrEmpty(chosen)) throw new CliException("Save cancelled");
                if (!Same(true)) throw new CliException("Scene changed before Save As");
                var path = NewSceneAsset(chosen);
                if (path == null) throw new CliException("Choose an unused path in Assets for Save As");
                if (!EditorSceneManager.SaveScene(scene, path, false) || scene.path != path)
                    throw new CliException("Check the saved scene in Unity");
                return path;
            }
            finally
            {
                generation++;
                inDialog = false;
            }
        }

        static string Identity(string path)
        {
            if (path == null) return null;
            try
            {
                var file = ProjectPaths.Root;
                foreach (var part in path.Split('/'))
                {
                    file = Path.Combine(file, part);
                    if ((File.GetAttributes(file) & FileAttributes.ReparsePoint) != 0) return null;
                }
                if ((File.GetAttributes(file + ".meta") & FileAttributes.ReparsePoint) != 0) return null;
                string guid = AssetDatabase.AssetPathToGUID(path, AssetPathToGUIDOptions.OnlyExistingAssets);
                if (string.IsNullOrEmpty(guid) || AssetDatabase.GUIDToAssetPath(guid) != path ||
                    !AssetDatabase.LoadAssetAtPath<SceneAsset>(path)) return null;
                var info = new FileInfo(file);
                return guid + "|" + AssetDatabase.GetAssetDependencyHash(path) + "|" +
                    info.Length + "|" + info.LastWriteTimeUtc.Ticks;
            }
            catch (IOException) { return null; }
            catch (UnauthorizedAccessException) { return null; }
        }

        internal static string WithConsent(Func<bool> ask, Func<bool> unchanged, Func<string> replace)
        {
            if (!ask()) return "cancelled";
            if (!unchanged()) return "stale";
            return replace();
        }

        internal static string Switch(JObject args, Func<long> revision, Func<long> treeRevision)
        {
            var op = (string)args["action"];
            var epoch = Bridge.Epoch;
            var issued = (long?)args["issuedMs"] ?? 0;
            bool Timely(long limit)
            {
                var now = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
                return issued >= now - limit && issued <= now + 1000;
            }
            var scope = Scope();
            if (scope.Length == 0 || (op != "newScene" && op != "openScene") ||
                (int?)args["sceneDocuments"] != 1 || (string)args["sceneSet"] != scope ||
                (string)args["expectedEpoch"] != epoch || (string)args["editorEpoch"] != epoch ||
                (string)args["activeScene"] != SceneManager.GetActiveScene().path ||
                (long?)args["revision"] != revision() || (long?)args["treeRevision"] != treeRevision() ||
                args.Properties().Any(p => !new[] { "action", "editorEpoch", "expectedEpoch", "issuedMs",
                    "sceneDocuments", "sceneSet", "activeScene", "revision", "treeRevision", "id" }.Contains(p.Name)) ||
                !Timely(5000)) throw new CliException("Scene state changed. Refresh before continuing.");

            var stamp = generation;
            var selection = Selection.activeObject;
            var active = SceneManager.GetActiveScene();
            var scenes = Enumerable.Range(0, SceneManager.sceneCount).Select(i => {
                var scene = SceneManager.GetSceneAt(i);
                return new { scene, scene.path, scene.isLoaded, scene.isDirty };
            }).ToArray();

            bool SameScenes(bool afterPrompt)
            {
                if (!Timely(110000) || !Ready() || epoch != Bridge.Epoch || stamp != generation ||
                    (long?)args["revision"] != revision() || (long?)args["treeRevision"] != treeRevision() ||
                    selection != Selection.activeObject || active != SceneManager.GetActiveScene() ||
                    scenes.Length != SceneManager.sceneCount) return false;
                for (int i = 0; i < scenes.Length; i++)
                {
                    var old = scenes[i];
                    var scene = SceneManager.GetSceneAt(i);
                    if (scene != old.scene || !scene.IsValid() || scene.isLoaded != old.isLoaded) return false;
                    // Unity can save previously untitled scenes inside this prompt.
                    if (afterPrompt && old.isDirty && !scene.isDirty &&
                        (old.path == scene.path || (old.path.Length == 0 && scene.path.Length != 0))) continue;
                    if (scene.path != old.path || scene.isDirty != old.isDirty) return false;
                }
                return true;
            }

            inDialog = true;
            try
            {
                string path = null, identity = null;
                if (op == "openScene")
                {
                    var chosen = EditorUtility.OpenFilePanel("Open project scene", Application.dataPath, "unity");
                    if (string.IsNullOrEmpty(chosen)) return "cancelled";
                    if (!SameScenes(false)) return "stale";
                    path = ProjectAsset(chosen);
                    identity = Identity(path);
                    if (identity == null) return "invalid";
                }
                if (!SameScenes(false)) return "stale";
                return WithConsent(EditorSceneManager.SaveCurrentModifiedScenesIfUserWantsTo,
                    () => SameScenes(true) && (path == null || Identity(path) == identity),
                    () => {
                        var loaded = path == null
                            ? EditorSceneManager.NewScene(NewSceneSetup.DefaultGameObjects, NewSceneMode.Single)
                            : EditorSceneManager.OpenScene(path, OpenSceneMode.Single);
                        if (!loaded.IsValid() || !loaded.isLoaded || loaded != SceneManager.GetActiveScene() ||
                            loaded.path != (path ?? "")) throw new CliException("Check the active scene in Unity.");
                        return path == null ? "created" : "opened";
                    });
            }
            finally
            {
                // Consume the exact scene-set ticket even on cancellation or failure.
                generation++;
                inDialog = false;
            }
        }
    }
}
