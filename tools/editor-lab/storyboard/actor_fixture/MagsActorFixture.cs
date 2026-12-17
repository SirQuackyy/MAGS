#if UNITY_EDITOR
using System;
using System.IO;
using System.Linq;
using System.Security.Cryptography;
using System.Text;
using UnityEditor;
using UnityEditor.Animations;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

// Installed only by actor_fixture/check.py in a closed, marked clone. No
// InitializeOnLoad, menu item, bridge command, or automatic retry.
public static class MagsActorFixture
{
    const string Plan = "8fb41ac13cd3deb62ba0f5674e7efe05e10761c28bf56c04a5386b3da6c423e4";
    const string North = "Assets/North Pier.unity";
    const string Timeline = "Assets/_Project/Cutscenes/MagsPierCues/MagsPierCues.playable";
    const string Bridge = "Packages/com.studio.agentbridge/Editor/";
    const string Record = ".mags-actor-fixture";
    const string Script = "Assets/Editor/MagsActorFixture.cs";
    const string Folder = "Assets/MagsActorFixture";
    const string ScenePath = Folder + "/Beacon.unity";
    const string Controller = Folder + "/Beacon.controller";
    static readonly string[] Inputs = {
        ".mags-disposable", ".mags-timeline-issued", "Assets/Editor/PierLab.cs", North, North + ".meta",
        Timeline, Timeline + ".meta", "Design/cutscenes/MagsPierCues.toml", "Assets/MagsPierCues/Bell.wav",
        "Assets/MagsPierCues/Reply.wav", Bridge + "Commands/CutsceneAnimator.cs",
        Bridge + "Commands/CutsceneCommands.cs", Bridge + "Core/Bridge.cs"
    };

    [Serializable]
    sealed class Intent
    {
        public string ticket = null, rootHash = null, script = null;
        public string[] hashes = null;
        public bool blends = false;
    }

    [Serializable]
    sealed class Receipt
    {
        public string ticket, scene, controller, target, sceneHash, controllerHash;
        public int pid;
        public bool clean, blends;
    }

    static void Need(bool ok, string why)
    {
        if (!ok) throw new InvalidOperationException("MAGS Actor fixture: " + why);
    }

    static void Local(string path)
    {
        for (string current = path; !string.IsNullOrEmpty(current); current = Path.GetDirectoryName(current))
            Need((File.GetAttributes(current) & FileAttributes.ReparsePoint) == 0, "linked path");
    }

    static void Absent(string path)
    {
        string parent = Path.GetDirectoryName(path);
        Need(!Directory.EnumerateFileSystemEntries(string.IsNullOrEmpty(parent) ? "." : parent)
            .Any(p => string.Equals(Path.GetFileName(p), Path.GetFileName(path), StringComparison.OrdinalIgnoreCase)),
            "existing destination or previous attempt");
    }

    static string Digest(Stream source)
    {
        using var hash = SHA256.Create();
        return BitConverter.ToString(hash.ComputeHash(source)).Replace("-", "").ToLowerInvariant();
    }

    static string Hash(string path)
    {
        Local(path);
        using var file = File.OpenRead(path);
        return Digest(file);
    }

    static void Create(string path, string text)
    {
        using var file = new FileStream(path, FileMode.CreateNew, FileAccess.Write, FileShare.None);
        var bytes = Encoding.UTF8.GetBytes(text);
        file.Write(bytes, 0, bytes.Length);
        file.Flush(true);
    }

    static void CheckInputs(Intent intent)
    {
        Need(intent.hashes != null && Inputs.Select(Hash).SequenceEqual(intent.hashes) &&
            Hash(Script) == intent.script && File.ReadAllText(".mags-timeline-issued") == Plan,
            "changed fixture inputs or bridge");
    }

    public static void BuildFixture()
    {
        string root = new DirectoryInfo(Application.dataPath).Parent.FullName.Replace('\\', '/');
        var argv = Environment.GetCommandLineArgs();
        int flag = Array.IndexOf(argv, "-magsActorTicket");
        Need(flag > 0 && flag < argv.Length - 1 && flag == Array.LastIndexOf(argv, "-magsActorTicket") &&
            Guid.TryParseExact(argv[flag + 1], "N", out _) && !Application.isBatchMode &&
            !argv.Any(a => string.Equals(a, "-quit", StringComparison.OrdinalIgnoreCase)) &&
            Application.unityVersion == "6000.5.10f1" && new DirectoryInfo(root).Name == "Lab" &&
            Path.GetFullPath(".").TrimEnd('/', '\\').Replace('\\', '/') == root, "wrong launch or lab identity");
        Absent(".git");
        Local(Record + "/prepared.json");
        Need(new FileInfo(Record + "/prepared.json").Length <= 16384, "oversized ticket");
        var intent = JsonUtility.FromJson<Intent>(File.ReadAllText(Record + "/prepared.json"));
        using var identity = new MemoryStream(Encoding.UTF8.GetBytes(root));
        Need(intent != null && intent.ticket == argv[flag + 1] && intent.rootHash == Digest(identity),
            "ticket belongs to another clone");
        CheckInputs(intent);
        Absent(Record + "/issued");
        Absent(Record + "/ready.json");
        Absent(Folder);
        Absent(Folder + ".meta");
        Need(!EditorApplication.isPlayingOrWillChangePlaymode && !EditorApplication.isCompiling &&
            !EditorApplication.isUpdating && StageUtility.GetCurrentStageHandle().Equals(StageUtility.GetMainStageHandle()),
            "open the idle main stage");
        var previous = SceneManager.GetActiveScene();
        Need(SceneManager.sceneCount == 1 && previous.IsValid() && previous.isLoaded && !previous.isDirty &&
            !EditorSceneManager.IsPreviewScene(previous) && (string.IsNullOrEmpty(previous.path) || previous.path == North),
            "expected only a clean startup or North Pier scene");

        // Persist intent before the first asset creation. A partial result is
        // evidence to inspect, never an excuse to overwrite or replay.
        Create(Record + "/issued", intent.ticket);
        string folderGuid = AssetDatabase.CreateFolder("Assets", "MagsActorFixture");
        Need(!string.IsNullOrEmpty(folderGuid) && AssetDatabase.GUIDToAssetPath(folderGuid) == Folder,
            "unexpected folder identity");
        Local(Folder);
        Need(!Directory.EnumerateFileSystemEntries(Folder).Any(), "destination is not empty");
        var controller = AnimatorController.CreateAnimatorControllerAtPath(Controller);
        Need(controller && AssetDatabase.GetAssetPath(controller) == Controller, "controller was not created");
        controller.name = "Beacon";
        controller.AddParameter("LightUp", AnimatorControllerParameterType.Trigger);
        controller.AddParameter("Unused", AnimatorControllerParameterType.Trigger);
        controller.AddParameter("Powered", AnimatorControllerParameterType.Bool);
        var graph = controller.layers.Single().stateMachine;
        var idle = graph.AddState("Idle");
        graph.defaultState = idle;
        var edge = idle.AddTransition(graph.AddState("Lit"));
        edge.hasExitTime = false;
        edge.duration = 0;
        if (intent.blends)
        {
            edge.hasFixedDuration = true;
            edge.duration = 0.25f;
            edge.interruptionSource = TransitionInterruptionSource.DestinationThenSource;
            edge.orderedInterruption = true;
            edge.offset = 0.125f;
        }
        edge.AddCondition(AnimatorConditionMode.If, 0, "LightUp");
        EditorUtility.SetDirty(controller);
        AssetDatabase.SaveAssetIfDirty(controller);

        var scene = EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);
        var pier = new GameObject("Pier");
        var beacon = new GameObject("Beacon", typeof(Animator));
        beacon.transform.SetParent(pier.transform, false);
        beacon.GetComponent<Animator>().runtimeAnimatorController = controller;
        Absent(ScenePath);
        Absent(ScenePath + ".meta");
        Need(EditorSceneManager.SaveScene(scene, ScenePath) && !scene.isDirty, "could not save the new scene");

        // Verify the saved reference on a reopened scene, independently of
        // the subsequent Rust bridge request and without firing a trigger.
        var saved = EditorSceneManager.OpenScene(ScenePath, OpenSceneMode.Single);
        var target = saved.GetRootGameObjects().Single();
        var animator = target.GetComponentsInChildren<Animator>(true).Single();
        var loaded = animator.runtimeAnimatorController as AnimatorController;
        Need(saved == SceneManager.GetActiveScene() && saved.path == ScenePath && !saved.isDirty &&
            target.name == "Pier" && animator.transform.parent == target.transform &&
            animator.name == "Beacon" && animator.isActiveAndEnabled && loaded && loaded.name == "Beacon" &&
            AssetDatabase.GetAssetPath(loaded) == Controller && !EditorUtility.IsDirty(loaded), "unexpected saved binding");
        var parameters = loaded.parameters;
        Need(parameters.Length == 3 && parameters.Where(p => p.type == AnimatorControllerParameterType.Trigger)
            .Select(p => p.name).OrderBy(n => n).SequenceEqual(new[] { "LightUp", "Unused" }) &&
            parameters.Any(p => p.name == "Powered" && p.type == AnimatorControllerParameterType.Bool),
            "unexpected controller parameters");
        var first = loaded.layers.Single().stateMachine.defaultState;
        var route = first.transitions.Single();
        var condition = route.conditions.Single();
        Need(first.name == "Idle" && route.destinationState.name == "Lit" && !route.hasExitTime &&
            condition.mode == AnimatorConditionMode.If && condition.parameter == "LightUp", "missing LightUp transition");
        Need(intent.blends
            ? route.hasFixedDuration && route.duration == 0.25f && route.orderedInterruption &&
                route.interruptionSource == TransitionInterruptionSource.DestinationThenSource && route.offset == 0.125f
            : route.duration == 0, "wrong saved blend settings");
        CheckInputs(intent);
        var ready = new Receipt {
            blends = intent.blends,
            ticket = intent.ticket, pid = System.Diagnostics.Process.GetCurrentProcess().Id,
            scene = ScenePath, controller = Controller, target = "Pier/Beacon", clean = true,
            sceneHash = Hash(ScenePath), controllerHash = Hash(Controller)
        };
        Create(Record + "/ready.json", JsonUtility.ToJson(ready));
        Debug.Log("MAGS_ACTOR_FIXTURE_READY");
    }
}
#endif
