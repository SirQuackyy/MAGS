// Separate one-use observer for an opted-in draft output study. Never starts
// a bake. Never included in the AgentBridge package or read-only relay.
using System;
using System.IO;
using System.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

public static partial class MagsBakeStudyFixture
{
    const string OutputCode = "Assets/Editor/MagsBakeOutputWitness.cs";
    const string OutputLease = ".mags-bake-output";
    const string OutputArmed = "Library/MagsBakeOutputArmed";
    const string Spent = "Library/MagsBakeOutputSpent";
    const string Finish = "Library/MagsBakeOutputFinish.json";
    const string Sealed = "Library/MagsBakeOutputSealed.json";

    [Serializable]
    sealed class OutputProof
    {
        public string nonce = "", ticket = "", sceneHash = "", data = "";
        public int pid = 0, maps = 0, starts, saves, completions;
        public bool clean;
    }

    static partial void WatchOutput(Scene scene, Lease lease, Evidence v)
    {
        var args = Environment.GetCommandLineArgs();
        int at = Array.IndexOf(args, "-magsBakeOutput");
        Require(at > 0 && at == Array.LastIndexOf(args, "-magsBakeOutput") && at + 1 < args.Length &&
            args[at+1] == "draft-only" && Local(OutputCode, 65536) && Local(OutputLease, 128));
        string owner = lease.nonce + ":" + Hash(File.ReadAllBytes(OutputCode));
        Require(File.ReadAllText(OutputLease) == owner);
        foreach (string path in new[] { OutputArmed, Spent, Finish, Sealed })
            Require(!Directory.EnumerateFileSystemEntries("Library", Path.GetFileName(path)).Any());
        WriteOnce(OutputArmed, owner);
        int completed = 0, cancelled = 0;
        void Completed() { completed++; }
        void Cancelled() { cancelled++; }
        void End()
        {
            Lightmapping.bakeCompleted -= Completed;
            Lightmapping.bakeCancelled -= Cancelled;
            EditorApplication.update -= Tick;
        }
        bool Stable() => lease.expires > DateTimeOffset.UtcNow.ToUnixTimeMilliseconds() &&
            scene.IsValid() && scene.isLoaded && scene == SceneManager.GetActiveScene() &&
            SceneManager.sceneCount == 1 && scene.path == ScenePath && scene.rootCount == 3 &&
            AssetDatabase.GUIDToAssetPath(v.guid) == ScenePath &&
            Local(ScenePath, 1024 * 1024) && Local(ScenePath + ".meta", 65536) &&
            Hash(File.ReadAllBytes(ScenePath + ".meta")) == v.metaHash &&
            !EditorApplication.isPlayingOrWillChangePlaymode && !EditorApplication.isUpdating &&
            !EditorApplication.isCompiling && !BuildPipeline.isBuildingPlayer && !Lightmapping.isRunning &&
            !AnimationMode.InAnimationMode() && PrefabStageUtility.GetCurrentPrefabStage() == null &&
            StageUtility.GetCurrentStageHandle().Equals(StageUtility.GetMainStageHandle()) &&
            Local(".mags-disposable", 0) && !File.Exists(".git") && !Directory.Exists(".git") &&
            Local(OutputArmed, 128) && File.ReadAllText(OutputArmed) == owner &&
            Local(OutputLease, 128) && File.ReadAllText(OutputLease) == owner &&
            !File.Exists(Close) && !File.Exists(NativeRead) &&
            !Directory.EnumerateFileSystemEntries("Library/AgentBridge/inbox").Any() &&
            !Directory.EnumerateFileSystemEntries("Library/AgentBridge/jobs", "*.json").Any();
        void Tick()
        {
            if (lease.expires <= DateTimeOffset.UtcNow.ToUnixTimeMilliseconds() ||
                scene != SceneManager.GetActiveScene() || EditorApplication.isPlayingOrWillChangePlaymode)
            { End(); return; }
            if (!Local(Finish, 2048)) return;
            End(); // A conflicting receipt permanently disarms the exit.
            var proof = JsonUtility.FromJson<OutputProof>(File.ReadAllText(Finish));
            Require(Stable() && proof.nonce == lease.nonce && proof.pid == v.pid &&
                v.pid == System.Diagnostics.Process.GetCurrentProcess().Id &&
                Guid.TryParseExact(proof.ticket, "N", out _) && Local(Spent, 128) &&
                File.ReadAllText(Spent) == lease.nonce + ":" + proof.ticket &&
                v.starts == 1 && completed == 1 && cancelled == 0 && v.undos == 0 && v.saves == 1 &&
                Hash(File.ReadAllBytes(ScenePath)) == proof.sceneHash && proof.sceneHash != v.sceneHash);
            bool Produced(string p) => p.StartsWith("Assets/Bake Study/", StringComparison.Ordinal) &&
                !p.Substring("Assets/Bake Study/".Length).Contains("/") && Local(p, 64 * 1024 * 1024);
            bool Outputs()
            {
                var maps = LightmapSettings.lightmaps;
                return Lightmapping.lightingDataAsset && Produced(proof.data) &&
                    AssetDatabase.GetAssetPath(Lightmapping.lightingDataAsset) == proof.data &&
                    AssetDatabase.GetAssetPath(Lightmapping.lightingSettings) == "Assets/MAGS-" + proof.ticket + ".lighting" &&
                    RenderSettings.sun && RenderSettings.sun.lightmapBakeType == LightmapBakeType.Baked &&
                    proof.maps > 0 && maps != null && maps.Length == proof.maps &&
                    maps.All(m => m != null && m.lightmapColor && Produced(AssetDatabase.GetAssetPath(m.lightmapColor)));
            }
            Require(Outputs());
            // Only persist the already verified generated links of this one new scene.
            if (scene.isDirty) Require(EditorSceneManager.SaveScene(scene));
            Require(Stable() && Outputs() && !scene.isDirty && v.starts == 1 && completed == 1 &&
                cancelled == 0 && v.undos == 0 && (v.saves == 1 || v.saves == 2));
            proof.clean = true;
            proof.sceneHash = Hash(File.ReadAllBytes(ScenePath));
            proof.starts = v.starts;
            proof.saves = v.saves;
            proof.completions = completed;
            WriteOnce(Sealed, JsonUtility.ToJson(proof));
            EditorApplication.Exit(0);
        }
        Lightmapping.bakeCompleted += Completed;
        Lightmapping.bakeCancelled += Cancelled;
        EditorApplication.update += Tick;
    }
}
