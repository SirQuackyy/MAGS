// Copied only by lighting_bake_scene.py into the Editor folder of an empty Lab.
// There is no automatic startup, reload hook, bake, save of an existing scene or close.
using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Security.Cryptography;
using System.Text;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

public static partial class MagsBakeStudyFixture
{
    const string ScenePath = "Assets/Bake Study.unity";
    const string LeasePath = ".mags-bake-study";
    const string Source = "Assets/Editor/MagsBakeStudyFixture.cs";
    const string Issued = "Library/MagsBakeStudyIssued";
    const string Ready = "Library/MagsBakeStudyReady.json";
    const string Stop = "Library/MagsBakeStudyRead";
    const string Final = "Library/MagsBakeStudyFinal.json";
    const string NativeRead = "Library/MagsBakeStudyNativeRead";
    const string NativeFinal = "Library/MagsBakeStudyNativeFinal.json";
    const string Close = "Library/MagsBakeStudyClose";
    const string Closing = "Library/MagsBakeStudyClosing.json";

    [Serializable]
    sealed class Lease
    {
        public string nonce = "", root = "", source = "";
        public long expires = 0;
    }

    [Serializable]
    sealed class Evidence
    {
        public int pid, saves, starts, dirtyEvents, undos, observations;
        public string nonce, scene, guid, sceneHash, metaHash, fingerprint, initialLighting;
        public bool clean, running, assigned, hasData;
    }

    static string Hash(byte[] bytes)
    {
        using var sha = SHA256.Create();
        return BitConverter.ToString(sha.ComputeHash(bytes)).Replace("-", "").ToLowerInvariant();
    }

    static bool Local(string file, int max)
    {
        var f = new FileInfo(file);
        return f.Exists && (f.Attributes & FileAttributes.ReparsePoint) == 0 && f.Length <= max;
    }

    static void WriteOnce(string path, string value)
    {
        using var stream = new FileStream(path, FileMode.CreateNew, FileAccess.Write, FileShare.None);
        using var text = new StreamWriter(stream, new UTF8Encoding(false));
        text.Write(value);
    }

    static void Require(bool valid)
    {
        if (!valid) throw new InvalidOperationException("Bake review needs a fresh, explicitly armed, empty Lab.");
    }

    // Unity 6 creates these root assets on the first URP import, before -executeMethod.
    // No general .asset exception. Verify both the main object type and its local metadata.
    static bool PipelineDefault(string path)
    {
        string name = path.Replace('\\', '/');
        string expected = name switch
        {
            "Assets/DefaultVolumeProfile.asset" => "UnityEngine.Rendering.VolumeProfile",
            "Assets/UniversalRenderPipelineGlobalSettings.asset" =>
                "UnityEngine.Rendering.Universal.UniversalRenderPipelineGlobalSettings",
            _ => null
        };
        return expected != null && Local(path + ".meta", 65536) &&
            AssetDatabase.GetMainAssetTypeAtPath(name)?.FullName == expected;
    }

    static void EmptyAssets()
    {
        // Reject unrelated inputs, output folders, case variants, broken links and orphan metadata.
        int count = 0;
        var folders = new Queue<string>();
        folders.Enqueue("Assets");
        while (folders.Count > 0)
        {
            foreach (var entry in Directory.EnumerateFileSystemEntries(folders.Dequeue()))
            {
                Require(++count < 300 && (File.GetAttributes(entry) & FileAttributes.ReparsePoint) == 0);
                if (Directory.Exists(entry))
                {
                    Require(new[] {"Editor", "Tests", "PlayMode"}.Contains(Path.GetFileName(entry)));
                    folders.Enqueue(entry);
                }
                else
                {
                    Require(Local(entry, 1024 * 1024));
                    var baseName = entry.EndsWith(".meta", StringComparison.OrdinalIgnoreCase)
                        ? entry.Substring(0, entry.Length - 5) : entry;
                    Require(Directory.Exists(baseName) || (File.Exists(baseName) &&
                        (new[] {".cs", ".asmdef"}.Contains(Path.GetExtension(baseName)) || PipelineDefault(baseName))));
                }
            }
        }
    }

    static Lease Check()
    {
        var args = Environment.GetCommandLineArgs();
        bool Option(string key, string value)
        {
            int at = Array.IndexOf(args, key);
            return at > 0 && at + 1 < args.Length && args[at + 1] == value && at == Array.LastIndexOf(args, key);
        }
        var root = new DirectoryInfo(Application.dataPath).Parent;
        Require(root?.Name == "Lab" && Directory.GetCurrentDirectory() == root.FullName &&
            Option("-executeMethod", "MagsBakeStudyFixture.Create") && Option("-magsBakeCreate", "one-new-scene") &&
            !Application.isBatchMode && Application.unityVersion == "6000.5.10f1" &&
            !EditorApplication.isPlayingOrWillChangePlaymode && !Lightmapping.isRunning &&
            StageUtility.GetCurrentStageHandle().Equals(StageUtility.GetMainStageHandle()) &&
            Local(".mags-disposable", 0) && Local(LeasePath, 2048) && Local(Source, 65536) &&
            Local("Assets/Editor/PierLab.cs", 65536) && Local("ProjectSettings/ProjectVersion.txt", 2048));
        for (var p = root; p != null; p = p.Parent)
            Require((p.Attributes & FileAttributes.ReparsePoint) == 0 &&
                !Directory.Exists(Path.Combine(p.FullName, ".git")) && !File.Exists(Path.Combine(p.FullName, ".git")) &&
                (p == root || !Directory.Exists(Path.Combine(p.FullName, "ProjectSettings"))));
        foreach (string name in new[] {"Assets", "Library", "Packages", "ProjectSettings"})
            Require(Directory.Exists(name) && (File.GetAttributes(name) & FileAttributes.ReparsePoint) == 0);
        var lease = JsonUtility.FromJson<Lease>(File.ReadAllText(LeasePath));
        long left = lease.expires - DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
        Require(left > 0 && left <= 3600000 && Guid.TryParseExact(lease.nonce, "N", out _) &&
            lease.root == Hash(Encoding.UTF8.GetBytes(root.FullName)) &&
            lease.source == Hash(File.ReadAllBytes(Source)));
        foreach (string marker in new[] {Issued, Ready, Stop, Final, NativeRead, NativeFinal, Close, Closing})
            Require(!Directory.EnumerateFileSystemEntries("Library", Path.GetFileName(marker)).Any());
        EmptyAssets();
        Require(SceneManager.sceneCount <= 1);
        if (SceneManager.sceneCount == 1)
        {
            var active = SceneManager.GetActiveScene();
            Require(active.IsValid() && active.isLoaded && !active.isDirty && string.IsNullOrEmpty(active.path) &&
                active.GetRootGameObjects().All(o => o.name == "Main Camera" || o.name == "Directional Light"));
        }
        return lease;
    }

    // Unity 6000.5.10f1 can seed even NewSceneSetup.EmptyScene with its
    // built-in default lighting reference. This only identifies that single
    // resource, never a project asset, a similarly named object or a bake.
    const string BuiltinGuid = "0000000000000000f000000000000000";

    static bool DefaultLighting(LightingDataAsset data)
    {
        var path = AssetDatabase.GetAssetPath(data);
        if (!string.IsNullOrEmpty(path) && path != "Resources/unity_builtin_extra" &&
            path != "Library/unity default resources") return false;
        if (AssetDatabase.TryGetGUIDAndLocalFileIdentifier(data, out string guid, out long local))
            return guid == BuiltinGuid && local == 20201;
        var id = GlobalObjectId.GetGlobalObjectIdSlow(data);
        return id.assetGUID.ToString() == BuiltinGuid && id.targetObjectId == 20201 && id.targetPrefabId == 0;
    }

    static void NewStudyOnly(Scene scene, Lease lease)
    {
        EmptyAssets();
        Require(scene.IsValid() && scene.isLoaded && scene == SceneManager.GetActiveScene() &&
            SceneManager.sceneCount == 1 && string.IsNullOrEmpty(scene.path) && scene.rootCount == 3 &&
            StageUtility.GetCurrentStageHandle().Equals(StageUtility.GetMainStageHandle()) &&
            !EditorApplication.isPlayingOrWillChangePlaymode && !Lightmapping.isRunning &&
            (LightmapSettings.lightmaps?.Length ?? 0) == 0 &&
            !(Lightmapping.TryGetLightingSettings(out var settings) && settings) &&
            string.IsNullOrEmpty(AssetDatabase.AssetPathToGUID(ScenePath)) &&
            Local(Issued, 32) && File.ReadAllText(Issued) == lease.nonce &&
            Local(LeasePath, 2048) && JsonUtility.FromJson<Lease>(File.ReadAllText(LeasePath)).nonce == lease.nonce &&
            Local(Source, 65536) && Hash(File.ReadAllBytes(Source)) == lease.source &&
            DateTimeOffset.UtcNow.ToUnixTimeMilliseconds() < lease.expires);
    }

    static string PrepareLighting(Scene scene, LightingDataAsset initial, Lease lease)
    {
        NewStudyOnly(scene, lease);
        var data = Lightmapping.GetLightingDataAssetForScene(scene);
        Require(data == initial && data == Lightmapping.lightingDataAsset);
        if (!data) return "empty";
        if (!DefaultLighting(data))
            throw new InvalidOperationException("Unrecognized lighting reference. The study scene was not saved.");
        // Detach only the binding of this newly created, unsaved scene. Never
        // clear lighting data, delete outputs or modify the resource itself.
        Lightmapping.SetLightingDataAssetForScene(scene, null);
        NewStudyOnly(scene, lease);
        Require(data && DefaultLighting(data) && !Lightmapping.GetLightingDataAssetForScene(scene) &&
            !Lightmapping.lightingDataAsset);
        return "detached-unity-20201";
    }

    // Only this explicitly requested, one-shot initializer creates a new scene.
    // Erased by the compiler in the normal read-only Lab. The extra source
    // file exists only in an explicitly prepared, new output study.
    static partial void WatchOutput(Scene scene, Lease lease, Evidence evidence);

    public static void Create()
    {
        var lease = Check();
        WriteOnce(Issued, lease.nonce);
        var scene = EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);
        Require(scene.IsValid() && scene.isLoaded && scene == SceneManager.GetActiveScene() &&
            SceneManager.sceneCount == 1 && string.IsNullOrEmpty(scene.path) && scene.rootCount == 0);
        var initial = Lightmapping.GetLightingDataAssetForScene(scene);
        var floor = GameObject.CreatePrimitive(PrimitiveType.Cube);
        floor.name = "GI receiver";
        floor.transform.localScale = new Vector3(4, .2f, 4);
        GameObjectUtility.SetStaticEditorFlags(floor, StaticEditorFlags.ContributeGI);
        floor.GetComponent<MeshRenderer>().receiveGI = ReceiveGI.Lightmaps;
        var sun = new GameObject("Study sun").AddComponent<Light>();
        sun.type = LightType.Directional;
        sun.lightmapBakeType = LightmapBakeType.Realtime;
        sun.transform.rotation = Quaternion.Euler(45, -45, 0);
        RenderSettings.sun = sun;
        var camera = new GameObject("Main Camera").AddComponent<Camera>();
        camera.tag = "MainCamera";
        camera.transform.position = new Vector3(4, 3, -5);
        camera.transform.LookAt(Vector3.zero);
        var lighting = PrepareLighting(scene, initial, lease);
        Debug.Log("MAGS_BAKE_INITIAL_LIGHTING " + lighting);
        Require(EditorSceneManager.SaveScene(scene, ScenePath) && !scene.isDirty && scene.path == ScenePath);
        var evidence = new Evidence {
            pid = System.Diagnostics.Process.GetCurrentProcess().Id,
            nonce = lease.nonce, scene = ScenePath, guid = AssetDatabase.AssetPathToGUID(ScenePath),
            initialLighting = lighting
        };
        Observe(scene, lease, evidence);
        WatchOutput(scene, lease, evidence);
        Debug.Log("MAGS_BAKE_STUDY_READY");
    }

    static void Observe(Scene scene, Lease lease, Evidence v)
    {
        void Snapshot()
        {
            Require(scene.IsValid() && scene.isLoaded && scene == SceneManager.GetActiveScene() &&
                scene.path == ScenePath && scene.rootCount == 3 && SceneManager.sceneCount == 1 &&
                AssetDatabase.GUIDToAssetPath(v.guid) == ScenePath &&
                Local(ScenePath, 1024 * 1024) && Local(ScenePath + ".meta", 65536));
            var objects = scene.GetRootGameObjects();
            var floor = objects.Single(o => o.name == "GI receiver");
            var sun = objects.Single(o => o.name == "Study sun").GetComponent<Light>();
            Require(objects.All(o => !PrefabUtility.IsPartOfPrefabInstance(o) && o.activeInHierarchy) &&
                objects.Single(o => o.name == "Main Camera").GetComponent<Camera>() &&
                (GameObjectUtility.GetStaticEditorFlags(floor) & StaticEditorFlags.ContributeGI) != 0 &&
                floor.GetComponent<MeshRenderer>().receiveGI == ReceiveGI.Lightmaps &&
                sun && sun.enabled && sun.type == LightType.Directional &&
                sun.lightmapBakeType == LightmapBakeType.Realtime && sun == RenderSettings.sun);
            v.fingerprint = Hash(Encoding.UTF8.GetBytes(EditorJsonUtility.ToJson(floor.GetComponent<MeshRenderer>()) +
                EditorJsonUtility.ToJson(sun) + EditorJsonUtility.ToJson(sun.transform)));
            v.sceneHash = Hash(File.ReadAllBytes(ScenePath));
            v.metaHash = Hash(File.ReadAllBytes(ScenePath + ".meta"));
            v.clean = !scene.isDirty;
            v.running = Lightmapping.isRunning;
            v.hasData = Lightmapping.GetLightingDataAssetForScene(scene) || Lightmapping.lightingDataAsset ||
                (LightmapSettings.lightmaps?.Length ?? 0) != 0;
            v.assigned = Lightmapping.TryGetLightingSettings(out var assigned) && assigned;
            Require(v.clean && !v.running && !v.hasData && !v.assigned);
        }
        // Keep observing after the protocol check, so an optional native pass
        // and the explicit close can independently attest the same scene.
        Snapshot();
        string baseline = JsonUtility.ToJson(v);
        string leaseHash = Hash(File.ReadAllBytes(LeasePath));
        bool inspected = false, native = false;
        void Unchanged()
        {
            Snapshot();
            int observations = v.observations;
            v.observations = 0;
            bool same = JsonUtility.ToJson(v) == baseline;
            v.observations = observations;
            Require(same && Local(LeasePath, 2048) && Hash(File.ReadAllBytes(LeasePath)) == leaseHash &&
                Local(Issued, 32) && File.ReadAllText(Issued) == lease.nonce &&
                Local(Ready, 8192) && File.ReadAllText(Ready) == baseline &&
                Local(Source, 65536) && Hash(File.ReadAllBytes(Source)) == lease.source &&
                Local(".mags-disposable", 0) && !File.Exists(".git") && !Directory.Exists(".git"));
        }
        void Saving(Scene _, string path) { v.saves++; }
        void Started() { v.starts++; }
        void Dirty(Scene _) { v.dirtyEvents++; }
        void UndoPerformed() { v.undos++; }
        void End()
        {
            EditorSceneManager.sceneSaving -= Saving;
            EditorSceneManager.sceneDirtied -= Dirty;
            Lightmapping.bakeStarted -= Started;
            Undo.undoRedoPerformed -= UndoPerformed;
            EditorApplication.update -= Tick;
        }
        void Tick()
        {
            if (DateTimeOffset.UtcNow.ToUnixTimeMilliseconds() >= lease.expires ||
                EditorApplication.isPlayingOrWillChangePlaymode || scene != SceneManager.GetActiveScene())
            { End(); return; }
            v.observations++;
            if (!inspected && Local(Stop, 32) && File.ReadAllText(Stop) == lease.nonce)
            {
                inspected = true;
                Unchanged();
                WriteOnce(Final, JsonUtility.ToJson(v));
            }
            if (inspected && !native && Local(NativeRead, 32) && File.ReadAllText(NativeRead) == lease.nonce)
            {
                native = true;
                Unchanged();
                WriteOnce(NativeFinal, JsonUtility.ToJson(v));
            }
            if (!Local(Close, 128)) return;
            // One dispatch only. Any unverified state permanently disarms the
            // exit callback for this session, even if a later update is clean.
            End();
            string intent = lease.nonce + ":" + v.pid + ":" + v.sceneHash;
            Require(inspected && File.ReadAllText(Close) == intent &&
                v.pid == System.Diagnostics.Process.GetCurrentProcess().Id &&
                !EditorApplication.isUpdating && !EditorApplication.isCompiling && !BuildPipeline.isBuildingPlayer &&
                !AnimationMode.InAnimationMode() && PrefabStageUtility.GetCurrentPrefabStage() == null &&
                StageUtility.GetCurrentStageHandle().Equals(StageUtility.GetMainStageHandle()) &&
                !Directory.EnumerateFileSystemEntries("Library/AgentBridge/inbox").Any() &&
                !Directory.EnumerateFileSystemEntries("Library/AgentBridge/jobs", "*.json").Any());
            Unchanged();
            Require(!Resources.FindObjectsOfTypeAll<UnityEngine.Object>().Any(a => a &&
                EditorUtility.IsPersistent(a) && EditorUtility.IsDirty(a) &&
                AssetDatabase.GetAssetPath(a)?.StartsWith("Assets/", StringComparison.Ordinal) == true));
            WriteOnce(Closing, JsonUtility.ToJson(v));
            EditorApplication.Exit(0);
        }
        WriteOnce(Ready, baseline);
        EditorSceneManager.sceneSaving += Saving;
        EditorSceneManager.sceneDirtied += Dirty;
        Lightmapping.bakeStarted += Started;
        Undo.undoRedoPerformed += UndoPerformed;
        EditorApplication.update += Tick;
    }
}
