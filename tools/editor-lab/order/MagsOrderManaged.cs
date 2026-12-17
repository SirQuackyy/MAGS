// Installed only by operate_inclusion.py. No automatic startup or remote quit API.
using System;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Security.Cryptography;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

public static class MagsOrderManaged
{
    const string Request = "Library/MagsOrderClose";
    const string Nonce = ".mags-order-run";
    const string Issued = ".mags-order-inclusion.json";
    const string Settings = "ProjectSettings/EditorBuildSettings.asset";
    static readonly string[] Paths = { "Assets/North Pier.unity", "Assets/MagsDisabled.unity", "Assets/Harbour.unity" };

    static bool Local(string path) => File.Exists(path) &&
        (File.GetAttributes(path) & FileAttributes.ReparsePoint) == 0;

    static string Digest(string path)
    {
        if (!Local(path) || new FileInfo(path).Length > 1048576) throw new IOException();
        using (var hash = SHA256.Create())
        using (var source = File.OpenRead(path))
            return BitConverter.ToString(hash.ComputeHash(source)).Replace("-", "").ToLowerInvariant();
    }

    static bool Restored(string[] guids)
    {
        var list = EditorBuildSettings.scenes;
        return UnityEditor.Build.Profile.BuildProfile.GetActiveBuildProfile() == null &&
            list.Length == Paths.Length && list.Select((slot,i) => slot != null &&
                slot.path == Paths[i] && slot.enabled == (i != 1) &&
                slot.guid.ToString() == guids[i] && AssetDatabase.AssetPathToGUID(Paths[i]) == guids[i]).All(v => v);
    }

    static bool Idle(Scene scene)
    {
        if (Application.isBatchMode || EditorApplication.isCompiling || EditorApplication.isUpdating ||
            EditorApplication.isPlayingOrWillChangePlaymode || BuildPipeline.isBuildingPlayer ||
            PrefabStageUtility.GetCurrentPrefabStage() != null ||
            !StageUtility.GetCurrentStageHandle().Equals(StageUtility.GetMainStageHandle()) ||
            SceneManager.sceneCount != 1 || scene != SceneManager.GetActiveScene() ||
            !scene.IsValid() || !scene.isLoaded || scene.isDirty || scene.path != Paths[0]) return false;
        foreach (var name in new[] { "inbox", "outbox", "jobs", "requests" })
        {
            string path = "Library/AgentBridge/" + name;
            if (!Directory.Exists(path) || (File.GetAttributes(path) & FileAttributes.ReparsePoint) != 0 ||
                Directory.EnumerateFileSystemEntries(path).Any()) return false;
        }
        return true;
    }

    public static void Prepare()
    {
        string[] args = Environment.GetCommandLineArgs();
        int index = Array.IndexOf(args, "-magsOrderRun");
        if (index < 0 || index+1 >= args.Length || Array.LastIndexOf(args, "-magsOrderRun") != index ||
            !Guid.TryParseExact(args[index+1], "N", out _) || !Local(Nonce) || !Local(Issued) ||
            File.ReadAllText(Nonce) != args[index+1] || File.Exists(Request) ||
            Digest(Paths[0]) != "e6e384f3e86a0ab5cf4ba704d3be15450aa3b65d886747ca0a236fce9c9fffad" ||
            Digest(Paths[2]) != "2dab5017419a2ee28505c5594da8f22a492895f3ae30dd8afc70a6a0c52ddc1a")
            throw new InvalidOperationException("Expected the private North Pier order operator.");

        string ticket = Digest(Issued), nonce = args[index+1];
        int pid = System.Diagnostics.Process.GetCurrentProcess().Id;
        MagsOrderLab.Prepare();
        var scene = SceneManager.GetActiveScene();
        var guids = Paths.Select(p => AssetDatabase.AssetPathToGUID(p)).ToArray();
        var sources = Paths.SelectMany(p => new[] { p, p+".meta" }).ToDictionary(p => p, Digest);
        if (guids.Any(g => g.Length != 32) || guids.Distinct().Count() != 3 || !Restored(guids) ||
            scene.isDirty || sources[Paths[1]] != sources[Paths[2]])
            throw new InvalidOperationException("Incorrect scene setup.");

        // A domain reload discards this registration. Never re-arm it on startup.
        EditorApplication.update += CheckOnce;
        void CheckOnce()
        {
            if (!File.Exists(Request)) return;
            EditorApplication.update -= CheckOnce;
            try
            {
                if (!Local(Request) || new FileInfo(Request).Length > 256) throw new IOException();
                File.Move(Request, Request+".consumed");
                string command = File.ReadAllText(Request+".consumed");
                var age = DateTime.UtcNow - File.GetLastWriteTimeUtc(Request+".consumed");
                // The fixture lives outside the package assembly. Check the exact
                // internal generation of both the bridge and loaded document set.
                const BindingFlags Flags = BindingFlags.Static | BindingFlags.NonPublic;
                var bridge = Type.GetType("Studio.AgentBridge.Bridge, Studio.AgentBridge.Editor", true);
                var docs = bridge.Assembly.GetType("Studio.AgentBridge.EditorSceneDocuments", true);
                var epoch = (string)bridge.GetProperty("Epoch", Flags).GetValue(null);
                var scope = (string)docs.GetMethod("Scope", Flags).Invoke(null, null);
                if (age.TotalSeconds < -1 || age.TotalSeconds > 8 || string.IsNullOrEmpty(scope) ||
                    string.IsNullOrEmpty(epoch) || !Local(Nonce) || File.ReadAllText(Nonce) != nonce ||
                    !Local(".mags-disposable") || !Local(".mags-build-order") || Digest(Issued) != ticket ||
                    File.ReadAllText("Library/MagsOrderReady") != pid.ToString() ||
                    command != string.Join("|", nonce, pid.ToString(), epoch, scope, Digest(Settings)) ||
                    sources.Any(item => Digest(item.Key) != item.Value) || !Restored(guids) || !Idle(scene))
                    throw new InvalidOperationException();
                File.Move(Request+".consumed", Request+".verified");
            }
            catch
            {
                File.WriteAllText(Request+".refused", "Close preconditions changed.");
                return;
            }
            EditorApplication.Exit(0);
        }
    }
}
