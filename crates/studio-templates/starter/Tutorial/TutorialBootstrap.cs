using System;
using System.IO;
using UnityEngine;
using UnityEngine.SceneManagement;

namespace Game.Starter
{
    /// <summary>
    /// First-time user experience: on the first play, starts the studio-generated tutorial
    /// (Resources/StudioTutorial.asset) in its start scene until it is completed. Set
    /// <see cref="Enabled"/> = false (e.g. from a main-menu script in a
    /// RuntimeInitializeOnLoadMethod(BeforeSceneLoad)) to start it yourself with
    /// <see cref="StartNow"/>; listen to <see cref="TutorialRunner.Completed"/> to continue the
    /// onboarding (unlock menus, load the first level).
    /// </summary>
    public static class TutorialBootstrap
    {
        public const string ResourceName = "StudioTutorial";
        /// <summary>Name of the runner object it creates (the studio's AI tester reads <c>StudioTutorial:TutorialRunner.CurrentPrompt</c>).</summary>
        public const string RunnerName = "StudioTutorial";
        /// <summary>Editor-only flag file written by GameDev Agent Studio ("Force start on next Play", AI tutorial test).</summary>
        public const string ForceFlag = "tutorial-force-start";

        public static bool Enabled = true;

        static TutorialSequence s_pending;

        [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.SubsystemRegistration)]
        static void ResetStatics()
        {
            Enabled = true;
            s_pending = null;
            SceneManager.sceneLoaded -= OnSceneLoaded;
        }

        [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
        static void Boot()
        {
            if (!Enabled) return;
            TutorialSequence seq = Resources.Load<TutorialSequence>(ResourceName);
            if (seq == null || seq.steps == null || seq.steps.Count == 0) return;
            bool force = ForceRequested();
            if (!force && (!seq.autoStart || TutorialProgress.IsCompleted(seq.sequenceId))) return;
            if (TutorialRunner.Instance != null) return; // a runner placed in the scene starts itself
            if (force || SceneMatches(SceneManager.GetActiveScene(), seq.startScene))
            {
                StartNow(seq, force);
                return;
            }
            s_pending = seq;
            SceneManager.sceneLoaded -= OnSceneLoaded;
            SceneManager.sceneLoaded += OnSceneLoaded;
        }

        static void OnSceneLoaded(Scene scene, LoadSceneMode mode)
        {
            if (s_pending == null || !SceneMatches(scene, s_pending.startScene)) return;
            SceneManager.sceneLoaded -= OnSceneLoaded;
            TutorialSequence seq = s_pending;
            s_pending = null;
            if (Enabled && !TutorialProgress.IsCompleted(seq.sequenceId) && TutorialRunner.Instance == null) StartNow(seq, false);
        }

        static bool SceneMatches(Scene scene, string wanted)
        {
            if (string.IsNullOrEmpty(wanted)) return true;
            return string.Equals(scene.name, wanted, StringComparison.OrdinalIgnoreCase) || string.Equals(scene.path, wanted, StringComparison.OrdinalIgnoreCase);
        }

        /// <summary>Start (or restart) a tutorial now. <paramref name="seq"/> null = Resources/StudioTutorial.</summary>
        public static TutorialRunner StartNow(TutorialSequence seq, bool force)
        {
            TutorialRunner r = TutorialRunner.Instance;
            if (r == null)
            {
                var go = new GameObject(RunnerName);
                r = go.AddComponent<TutorialRunner>();
            }
            r.Begin(seq, force);
            return r;
        }

        /// <summary>True in the Editor while the studio's force-start flag exists (Library/AgentBridge/).</summary>
        public static bool ForceRequested()
        {
#if UNITY_EDITOR
            try
            {
                DirectoryInfo project = Directory.GetParent(Application.dataPath);
                return project != null && File.Exists(Path.Combine(project.FullName, "Library", "AgentBridge", ForceFlag));
            }
            catch (Exception)
            {
                return false;
            }
#else
            return false;
#endif
        }
    }
}
