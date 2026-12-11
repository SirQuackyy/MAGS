using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

namespace Studio.AgentBridge
{
    /// <summary>
    /// Shared state machine helpers for jobs that enter play mode. All state is kept in the
    /// job's persisted <c>State</c> because entering play mode reloads the domain by default.
    /// </summary>
    internal static class PlayModeHelper
    {
        const long EnterTimeoutMs = 15000;

        /// <summary>
        /// Uses <see cref="EditorSceneManager.playModeStartScene"/> so the user's open (possibly
        /// unsaved) scenes are untouched; the previous value is restored afterwards.
        /// </summary>
        public static void SetStartScene(CliJobContext job, string scenePath)
        {
            SceneAsset previous = EditorSceneManager.playModeStartScene;
            job.State["prevStartScene"] = previous != null ? AssetDatabase.GetAssetPath(previous) : "";
            job.State["startSceneOverridden"] = true;
            if (string.IsNullOrEmpty(scenePath)) return;
            scenePath = ProjectPaths.NormalizeAssetPath(scenePath);
            var asset = AssetDatabase.LoadAssetAtPath<SceneAsset>(scenePath);
            if (asset == null) throw new CliException("scene not found: " + scenePath);
            EditorSceneManager.playModeStartScene = asset;
        }

        public static void RestoreStartScene(CliJobContext job)
        {
            if (!JUtil.Bool(job.State["startSceneOverridden"], false)) return;
            string previous = (string)job.State["prevStartScene"];
            EditorSceneManager.playModeStartScene = string.IsNullOrEmpty(previous)
                ? null
                : AssetDatabase.LoadAssetAtPath<SceneAsset>(previous);
            job.State["startSceneOverridden"] = false;
        }

        public static void Enter(CliJobContext job)
        {
            job.Phase = "entering";
            job.State["enterRequestedUtcMs"] = Bridge.UtcNowMs();
            job.Save();
            EditorApplication.EnterPlaymode();
        }

        /// <summary>Fails the job if play mode could not be entered (e.g. compile errors). Returns true if it failed.</summary>
        public static bool CheckEnterFailed(CliJobContext job)
        {
            if (EditorApplication.isPlayingOrWillChangePlaymode) return false;
            long requested = JUtil.Long(job.State["enterRequestedUtcMs"], Bridge.UtcNowMs());
            if (Bridge.UtcNowMs() - requested < EnterTimeoutMs) return false;
            RestoreStartScene(job);
            job.Fail(EditorUtility.scriptCompilationFailed
                ? "could not enter play mode: fix the script compilation errors first"
                : "could not enter play mode within " + EnterTimeoutMs + " ms");
            return true;
        }

        /// <summary>True once in play mode and <paramref name="frames"/> player frames have elapsed.</summary>
        public static bool IsSettled(CliJobContext job, int frames = 3)
        {
            if (!EditorApplication.isPlaying) return false;
            JToken start = job.State["settleFrame"];
            if (JUtil.IsNull(start))
            {
                job.State["settleFrame"] = Time.frameCount;
                return false;
            }
            return Time.frameCount - JUtil.Int(start, Time.frameCount) >= frames;
        }

        public static void Exit(CliJobContext job)
        {
            job.Phase = "exiting";
            job.Save();
            if (EditorApplication.isPlaying) EditorApplication.ExitPlaymode();
        }

        public static bool IsStopped => !EditorApplication.isPlaying && !EditorApplication.isPlayingOrWillChangePlaymode;

        /// <summary>
        /// PlayMode test runs prompt to save modified scenes, which would block automation.
        /// Refuse up front unless the caller opts in to saving.
        /// </summary>
        public static void EnsureScenesSaved(JObject args)
        {
            bool dirty = false;
            for (int i = 0; i < SceneManager.sceneCount; i++)
            {
                if (SceneManager.GetSceneAt(i).isDirty) dirty = true;
            }
            if (!dirty) return;
            if (CliArgs.Bool(args, "saveDirtyScenes", false))
            {
                if (!EditorSceneManager.SaveOpenScenes()) throw new CliException("failed to save the open scenes");
                return;
            }
            throw new CliException("open scenes have unsaved changes and a PlayMode run would prompt to save them; " +
                                   "save them first or pass saveDirtyScenes:true");
        }
    }
}
