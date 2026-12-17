#if UNITY_EDITOR
using System;
using System.IO;
using System.Linq;
using System.Security.Cryptography;
using System.Text;
using UnityEditor;
using UnityEngine.Timeline;
using UnityEngine.Playables;
using System.Reflection;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

// Installed only by camera_fixture/check.py in a closed, marked clone. No
// InitializeOnLoad, menu item, bridge command, or automatic retry.
public static class MagsCameraFixture
{
    const string Plan = "8fb41ac13cd3deb62ba0f5674e7efe05e10761c28bf56c04a5386b3da6c423e4";
    const string North = "Assets/North Pier.unity";
    const string Timeline = "Assets/_Project/Cutscenes/MagsPierCues/MagsPierCues.playable";
    const string Bridge = "Packages/com.studio.agentbridge/Editor/";
    const string Record = ".mags-camera-fixture";
    const string Script = "Assets/Editor/MagsCameraFixture.cs";
    const string Folder = "Assets/_Project/Cutscenes/MagsCameraImport";
    const string ScenePath = "Assets/MagsCameraImport.unity";
    const string Playable = Folder + "/MagsCameraImport.playable";
    const string Document = "Design/cutscenes/MagsCameraImport.toml";
    const string DigestPlan = "f584ebbeac3ff6d55b93497a523f2ce63caf9582418c23b508317f859e9efd31";
    const string Request = "960ad1c06c344702df0e6940865a5ed536b0e6318de2f5532300ad5b4c3a8fa2";
    const string CuePlan = "757ead41718e9ad9a1f1717524b142e8d99526a493787b3adca9febbbb4f4b76";
    const string CueRequest = "4705969d48c3ff940c077cd23f2b5d2b5cd5c3201a131a192950a56b4df7fe3a";
    const string CurvePlan = "bd52fbe58966a2bd9a4493e9d8e5ce4065aec92f19393ff2a05cee6d7c2f0f49";
    const string CurveRequest = "2e6b6412bc0996776d4ccc4132f76c699f5cc63bc67350ab832fa70cfe47d722";
    const string MotionPlan = "59b7ea4f23a4638a9fff92bd3457c616e409c96922773cd4e1c4464f45127014";
    const string MotionRequest = "688ab84b1f37eb35fb57b9b3a4b373c0d547e8fd152a687fbd7a792116fe9e09";
    const string AnimationPath = "Assets/MagsCameraAction.anim";
    static readonly string[] Inputs = {
        ".mags-disposable", ".mags-timeline-issued", "Assets/Editor/PierLab.cs", North, North + ".meta",
        Timeline, Timeline + ".meta", "Design/cutscenes/MagsPierCues.toml", "Assets/MagsPierCues/Bell.wav",
        "Assets/MagsPierCues/Reply.wav", Bridge + "Commands/CutsceneAnimator.cs",
        Bridge + "Commands/CutsceneCommands.cs", Bridge + "Core/Bridge.cs",
        Bridge + "Commands/CutsceneCameraRead.cs", Bridge + "Commands/CutsceneProvenance.cs",
        Bridge + "Commands/CutsceneCueRead.cs"
    };

    [Serializable]
    sealed class Intent
    {
        public string ticket = null, rootHash = null, script = null, request = null, document = null;
        public string[] hashes = null;
        public bool cue = false, cuePair = false, curve = false, motion = false, motionParts = false;
    }

    [Serializable]
    sealed class Receipt
    {
        public string ticket, sceneHash, timelineHash, timelineMeta, plan;
        public int pid, firstX, voiceMillis, markerMillis, checkedAxes;
        public string curveMode, animationHash, animationMeta;
        public int motionMillis, startMillis;
        public bool clean, artistTrack;
    }

    static void Need(bool ok, string why)
    {
        if (!ok) throw new InvalidOperationException("MAGS Camera fixture: " + why);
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
        Need(!(intent.cue && intent.curve || intent.motion && (intent.cue || intent.curve)), "ambiguous replay mode");
        Need(!intent.cuePair || intent.cue, "paired timing requires the dialogue fixture");
        Need(!intent.motionParts || intent.motion, "partial timing requires the animation fixture");
        string requestHash = intent.cue ? CueRequest : intent.curve ? CurveRequest : intent.motion ? MotionRequest : Request;
        Need(intent.hashes != null && Inputs.Select(Hash).SequenceEqual(intent.hashes) &&
            Hash(Script) == intent.script && Hash(Record + "/request.json") == requestHash &&
            intent.request == requestHash && Hash(Document) == intent.document && File.ReadAllText(".mags-timeline-issued") == Plan,
            "changed fixture inputs or bridge");
    }

    public static void BuildFixture()
    {
        string root = new DirectoryInfo(Application.dataPath).Parent.FullName.Replace('\\', '/');
        var argv = Environment.GetCommandLineArgs();
        int flag = Array.IndexOf(argv, "-magsCameraTicket");
        Need(flag > 0 && flag < argv.Length - 1 && flag == Array.LastIndexOf(argv, "-magsCameraTicket") &&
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
        Absent(Record + "/advance");
        Absent(Record + "/changed.json");
        Absent(ScenePath);
        Absent(ScenePath + ".meta");
        if (intent.motion)
        {
            Absent(AnimationPath);
            Absent(AnimationPath + ".meta");
        }
        Local("Assets/_Project/Cutscenes");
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
        var scene = EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);
        ArmClose(intent, scene);
        var output = new GameObject("Output", typeof(Camera));
        output.tag = "MainCamera";
        var lantern = new GameObject("Lantern");
        lantern.transform.position = new Vector3(4, 1, -2);
        if (intent.motion)
        {
            lantern.AddComponent<Animator>();
            var source = new AnimationClip { name = "MagsCameraAction" };
            source.SetCurve("", typeof(Transform), "m_LocalPosition.y", AnimationCurve.Linear(0, 1, 1, 2));
            Absent(AnimationPath);
            Absent(AnimationPath + ".meta");
            AssetDatabase.CreateAsset(source, AnimationPath);
            AssetDatabase.SaveAssetIfDirty(source);
            Need(AssetDatabase.LoadAssetAtPath<AnimationClip>(AnimationPath) == source &&
                source.length == 1 && !EditorUtility.IsDirty(source), "unexpected animation source");
        }
        Need(EditorSceneManager.SaveScene(scene, ScenePath) && !scene.isDirty, "cannot save fixture scene");
        var command = AppDomain.CurrentDomain.GetAssemblies().Select(a =>
            a.GetType("Studio.AgentBridge.CutsceneCommands")).Single(t => t != null);
        var build = command.GetMethod("BuildVerified", BindingFlags.Public | BindingFlags.Static);
        var parse = build.GetParameters().Single().ParameterType.GetMethod("Parse", new[] { typeof(string) });
        var args = parse.Invoke(null, new object[] { File.ReadAllText(Record + "/request.json") });
        var result = build.Invoke(null, new[] { args });
        string Field(string key) => result.GetType().GetProperty("Item", new[] { typeof(string) })
            .GetValue(result, new object[] { key }).ToString();
        Need(Field("timeline") == Playable && Field("planSha256") == (intent.cue ? CuePlan : intent.curve ? CurvePlan : intent.motion ? MotionPlan : DigestPlan) &&
            bool.Parse(Field("planVerified")) && bool.Parse(Field("saved")), "wrong or unverified build");
        var first = Change(intent, false);
        Create(Record + "/ready.json", JsonUtility.ToJson(first));
        Debug.Log("MAGS_CAMERA_FIXTURE_READY");

        // Accept exactly one explicit race injection from the native replay,
        // only against the untouched fresh fixture. No poll survives a reload.
        double deadline = EditorApplication.timeSinceStartup + 1800;
        void Advance()
        {
            if (EditorApplication.timeSinceStartup > deadline)
            {
                EditorApplication.update -= Advance;
                return;
            }
            if (!File.Exists(Record + "/advance") || File.Exists(Record + "/close")) return;
            EditorApplication.update -= Advance;
            Local(Record + "/advance");
            Local(Record + "/replay");
            Need(File.ReadAllText(Record + "/advance") == intent.ticket &&
                File.ReadAllText(Record + "/replay") == intent.ticket &&
                Hash(Playable) == first.timelineHash && Hash(Playable + ".meta") == first.timelineMeta &&
                Hash(ScenePath) == first.sceneHash &&
                (!intent.motion || Hash(AnimationPath) == first.animationHash && Hash(AnimationPath + ".meta") == first.animationMeta),
                "wrong request or modified fixture");
            Absent(Record + "/changed.json");
            var next = Change(intent, true);
            Create(Record + "/changed.json", JsonUtility.ToJson(next));
            Debug.Log("MAGS_CAMERA_FIXTURE_CHANGED");
        }
        EditorApplication.update += Advance;
    }

    [Serializable]
    sealed class Lease
    {
        public string ticket, nonce, recoverySha256;
        public int pid;
        public bool dirty;
    }

    // No global quit command. This callback exists only in the session that
    // created the new scratch scene, not after a reload or an ordinary launch.
    static void ArmClose(Intent intent, Scene owned)
    {
        Absent(Record + "/close");
        Absent(Record + "/closing.json");
        var lease = new Lease { ticket = intent.ticket, nonce = Guid.NewGuid().ToString("N"),
            pid = System.Diagnostics.Process.GetCurrentProcess().Id, recoverySha256 = "" };
        Create(Record + "/lease.json", JsonUtility.ToJson(lease));
        double next = 0, expiry = EditorApplication.timeSinceStartup + 14400;
        void Close()
        {
            if (EditorApplication.timeSinceStartup < next) return;
            next = EditorApplication.timeSinceStartup + .25;
            if (next >= expiry) { EditorApplication.update -= Close; return; }
            if (!File.Exists(Record + "/close") || EditorApplication.isUpdating ||
                EditorApplication.isCompiling || EditorApplication.isPlayingOrWillChangePlaymode) return;
            EditorApplication.update -= Close;
            Local(Record + "/close");
            Absent(".git");
            Need(File.ReadAllText(Record + "/close") == lease.ticket + ":" + lease.nonce &&
                Inputs.Select(Hash).SequenceEqual(intent.hashes) && Hash(Script) == intent.script &&
                SceneManager.sceneCount == 1 && owned.IsValid() && owned.isLoaded &&
                SceneManager.GetActiveScene() == owned && (owned.path == ScenePath || string.IsNullOrEmpty(owned.path)) &&
                StageUtility.GetCurrentStageHandle().Equals(StageUtility.GetMainStageHandle()) &&
                !AnimationMode.InAnimationMode(), "wrong ticket, stage or scene during close");
            Need(!Resources.FindObjectsOfTypeAll<UnityEngine.Object>().Any(a => a &&
                EditorUtility.IsPersistent(a) && EditorUtility.IsDirty(a) &&
                AssetDatabase.GetAssetPath(a)?.StartsWith("Assets/", StringComparison.Ordinal) == true),
                "unsaved project asset during close");
            lease.dirty = owned.isDirty;
            if (lease.dirty)
            {
                // Never overwrite the reference scene or an earlier attempt.
                string recovery = "Assets/MagsCameraRecovery_" + intent.ticket + ".unity";
                Absent(recovery);
                Absent(recovery + ".meta");
                Need(EditorSceneManager.SaveScene(owned, recovery, true) && File.Exists(recovery),
                    "cannot preserve the scratch scene");
                lease.recoverySha256 = Hash(recovery);
            }
            Create(Record + "/closing.json", JsonUtility.ToJson(lease));
            EditorApplication.Exit(0);
        }
        EditorApplication.update += Close;
    }

    // Edit the position transition only. Use the actual Editor tangent
    // commands, independently of the bridge's builder or classification.
    static void Curves(AnimationClip clip, bool hold, bool edit)
    {
        var mode = hold ? AnimationUtility.TangentMode.Constant : AnimationUtility.TangentMode.Linear;
        void CheckAxis(string axis, float start, float end)
        {
            var binding = EditorCurveBinding.FloatCurve("Rig", typeof(Transform), "m_LocalPosition." + axis);
            var c = AnimationUtility.GetEditorCurve(clip, binding);
            Need(c != null && c.length == 2 && c[0].time == 0 && c[1].time == 2 &&
                c[0].value == start && c[1].value == end, "camera key moved or changed");
            if (edit)
            {
                if (hold) Need(c.Evaluate(1) == (start + end) * .5f, "expected the earlier linear curve");
                for (int i = 0; i < 2; i++)
                {
                    AnimationUtility.SetKeyBroken(c, i, true);
                    AnimationUtility.SetKeyLeftTangentMode(c, i, mode);
                    AnimationUtility.SetKeyRightTangentMode(c, i, mode);
                }
                AnimationUtility.SetEditorCurve(clip, binding, c);
            }
            else
            {
                Need(AnimationUtility.GetKeyRightTangentMode(c, 0) == mode &&
                    AnimationUtility.GetKeyLeftTangentMode(c, 1) == mode &&
                    c.Evaluate(1) == (hold ? start : (start + end) * .5f), "wrong saved position curve");
            }
        }
        CheckAxis("x", 7, 6);
        CheckAxis("y", 4, 5);
        CheckAxis("z", 8, 9);
    }

    static Receipt Change(Intent intent, bool second)
    {
        CheckInputs(intent);
        var scene = SceneManager.GetActiveScene();
        Need(!EditorApplication.isPlayingOrWillChangePlaymode && !EditorApplication.isUpdating &&
            !EditorApplication.isCompiling && !AnimationMode.InAnimationMode() &&
            scene.isLoaded && !scene.isDirty && scene.path == ScenePath && SceneManager.sceneCount == 1,
            "expected only our clean active camera scene");
        var director = scene.GetRootGameObjects().Single(g => g.name == "Cutscene_MagsCameraImport")
            .GetComponent<PlayableDirector>();
        Local(Playable);
        Local(Playable + ".meta");
        var timeline = AssetDatabase.LoadAssetAtPath<TimelineAsset>(Playable);
        Need(director && director.playableAsset == timeline && !EditorUtility.IsDirty(timeline) &&
            !AssetDatabase.LoadAllAssetsAtPath(Playable).Any(a => !a || EditorUtility.IsDirty(a)),
            "modified or wrong camera source");
        var move = timeline.GetOutputTracks().OfType<AnimationTrack>().Single(t => t.name == "Move pier");
        var clip = ((AnimationPlayableAsset)move.GetClips().Single().asset).clip;
        Need(clip && clip.name == "Camera_pier" && AssetDatabase.GetAssetPath(clip) == Playable,
            "wrong clip identity");
        string meta = Hash(Playable + ".meta");
        if (!second)
        {
            var other = timeline.CreateTrack<ActivationTrack>(null, "Artist lane");
            var custom = other.CreateDefaultClip();
            custom.start = .25;
            custom.duration = .8;
            EditorUtility.SetDirty(other);
        }
        int voiceMillis = 0, markerMillis = 0, motionMillis = 0, startMillis = 0;
        string animationHash = "", animationMeta = "";
        if (intent.motion)
        {
            animationHash = Hash(AnimationPath);
            animationMeta = Hash(AnimationPath + ".meta");
            var actor = scene.GetRootGameObjects().Single(o => o.name == "Lantern").GetComponent<Animator>();
            var actionTrack = timeline.GetOutputTracks().OfType<AnimationTrack>().Single(t => t.name == "Lantern");
            var action = actionTrack.GetClips().Single();
            var source = AssetDatabase.LoadAssetAtPath<AnimationClip>(AnimationPath);
            Need(actor && actor.enabled && director.GetGenericBinding(actionTrack) == actor &&
                source && !EditorUtility.IsDirty(source) && source.length == 1 &&
                ((AnimationPlayableAsset)action.asset).clip == source && action.clipIn == 0 && action.timeScale == 1 &&
                Math.Abs(action.start - (intent.motionParts && second ? .625 : .4)) < 1e-9 &&
                Math.Abs(action.duration - (second ? .825 : .6)) < 1e-9,
                "unexpected motion, binding or timing");
            // A stale first review must fail even when its selected start hasn't changed.
            if (intent.motionParts && !second) action.start = .625;
            action.duration = second ? .75 : .825;
            EditorUtility.SetDirty(actionTrack);
            motionMillis = (int)Math.Round(action.duration * 1000);
            startMillis = (int)Math.Round(action.start * 1000);
        }
        else if (intent.cue)
        {
            var audio = timeline.GetOutputTracks().OfType<AudioTrack>().Single();
            var voice = audio.GetClips().Single();
            var signals = timeline.GetOutputTracks().OfType<SignalTrack>().Single();
            var marker = signals.GetMarkers().OfType<SignalEmitter>().Single();
            var reply = ((AudioPlayableAsset)voice.asset).clip;
            Need(voice.displayName == "reply" && reply && reply.frequency == 48000 && reply.samples == 36000 &&
                AssetDatabase.GetAssetPath(reply) == "Assets/MagsPierCues/Reply.wav" &&
                AssetDatabase.GetAssetPath(marker.asset) == Folder + "/Signals/Line.reply.signal" &&
                Math.Abs(marker.time - (intent.cuePair && second ? .475 : .3)) < 1e-9 && Math.Abs(voice.start - (second ? .625 : .3)) < 1e-9,
                "wrong linked line or previous timing");
            // The second Editor edit changes only the unselected voice.
            if (intent.cuePair && !second)
            {
                marker.time = .475;
                EditorUtility.SetDirty(marker);
                EditorUtility.SetDirty(signals);
            }
            voice.start = second ? .875 : .625;
            EditorUtility.SetDirty(audio);
            voiceMillis = (int)Math.Round(voice.start * 1000);
            markerMillis = (int)Math.Round(marker.time * 1000);
        }
        else if (intent.curve)
        {
            Curves(clip, second, true);
            EditorUtility.SetDirty(clip);
        }
        else
        {
            void Axis(string axis, float a, float b) => AnimationUtility.SetEditorCurve(clip,
                EditorCurveBinding.FloatCurve("Rig", typeof(Transform), "m_LocalPosition." + axis),
                AnimationCurve.Linear(0, a, 2, b));
            Axis("x", second ? 7 : 5, 6);
            if (!second)
            {
                Axis("y", 4, 5);
                Axis("z", 8, 9);
            }
            EditorUtility.SetDirty(clip);
        }
        EditorUtility.SetDirty(timeline);
        AssetDatabase.SaveAssetIfDirty(timeline);
        if (intent.cuePair)
        {
            var line = timeline.GetOutputTracks().OfType<SignalTrack>().Single().GetMarkers().OfType<SignalEmitter>().Single();
            Need(markerMillis == 475 && Math.Abs(line.time - .475) < 1e-9 && !EditorUtility.IsDirty(line) &&
                voiceMillis == (second ? 875 : 625), "the split dialogue pair was not saved");
        }
        if (intent.curve) Curves(clip, second, false);
        if (intent.motion) Need(Hash(AnimationPath) == animationHash && Hash(AnimationPath + ".meta") == animationMeta,
            "the Timeline trim changed the source animation");
        var lane = timeline.GetRootTracks().Single(t => t.name == "Artist lane").GetClips().Single();
        Need(!scene.isDirty && !EditorUtility.IsDirty(clip) && !EditorUtility.IsDirty(timeline) &&
            Hash(Playable + ".meta") == meta && Math.Abs(lane.start - .25) < 1e-6 &&
            Math.Abs(lane.duration - .8) < 1e-6, "artist track, scene, save or metadata mismatch");
        CheckInputs(intent);
        return new Receipt { ticket = intent.ticket, pid = System.Diagnostics.Process.GetCurrentProcess().Id,
            motionMillis = motionMillis, startMillis = startMillis, animationHash = animationHash, animationMeta = animationMeta,
            firstX = intent.cue || intent.motion ? 0 : intent.curve || second ? 3 : 1, voiceMillis = voiceMillis, markerMillis = markerMillis,
            curveMode = !intent.curve ? "" : second ? "hold" : "linear", checkedAxes = intent.curve ? 3 : 0,
            clean = true, artistTrack = true, sceneHash = Hash(ScenePath),
            timelineHash = Hash(Playable), timelineMeta = meta, plan = intent.cue ? CuePlan : intent.curve ? CurvePlan : intent.motion ? MotionPlan : DigestPlan };
    }
}
#endif
