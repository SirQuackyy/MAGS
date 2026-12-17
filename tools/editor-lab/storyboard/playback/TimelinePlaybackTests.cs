#if UNITY_EDITOR
using System;
using System.Collections;
using System.IO;
using System.Linq;
using System.Reflection;
using NUnit.Framework;
using UnityEditor;
using UnityEditor.Animations;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.Events;
using UnityEngine.Playables;
using UnityEngine.SceneManagement;
using UnityEngine.TestTools;
using UnityEngine.Timeline;
using Object = UnityEngine.Object;

// Editor-hosted PlayMode only. The test runner calls Setup after creating
// its bootstrap scene, then Cleanup after leaving PlayMode. No production
// scene or controller is opened, modified or used as the playback fixture.
public sealed class TimelinePlaybackTests : IPrebuildSetup, IPostBuildCleanup
{
    const string Evidence = "Library/MagsTimelinePlayback/";
    const string Ownership = "Pier.Timeline.Playback.Owner";
    const string Triggered = "Triggered", Control = "Control";
    const double Marker = .5, Duration = 1.25;
    // Allow Timeline tick rounding, not a late frame. A stalled Editor cannot
    // demonstrate prompt delivery even when the next evaluation fires a signal.
    const double TickTolerance = .0000001, FrameTolerance = .0001, MaxStep = .100;
    const int MaxTransitionFrames = 3;
    Scene loaded;

    static bool Local(string path) => (File.GetAttributes(path) & FileAttributes.ReparsePoint) == 0;

    static string Ticket()
    {
        Assert.That(File.Exists(".mags-disposable") && File.Exists(".mags-timeline-issued") &&
            File.Exists("Assets/Editor/PierLab.cs") && File.Exists("Assets/North Pier.unity") &&
            File.Exists("Assets/_Project/Cutscenes/MagsPierCues/MagsPierCues.playable") &&
            !File.Exists(".git") && !Directory.Exists(".git") &&
            Local("Assets") && Local("Library") && Local(Evidence.TrimEnd('/')) &&
            Local(Evidence + "issued"), "Use a marked, isolated, one-shot Pier playback lab.");
        string ticket = File.ReadAllText(Evidence + "issued");
        Assert.That(Guid.TryParseExact(ticket, "N", out _), Is.True);
        return ticket;
    }

    static void WriteOnce(string name, string body)
    {
        using var stream = new FileStream(Evidence + name, FileMode.CreateNew, FileAccess.Write);
        using var writer = new StreamWriter(stream);
        writer.Write(body);
    }

    static string Folder(string ticket) => "Assets/MagsPlayback_" + ticket;

    static AnimatorController MakeController(string folder)
    {
        var controller = AnimatorController.CreateAnimatorControllerAtPath(folder + "/Lamp.controller");
        controller.AddParameter("Dim", AnimatorControllerParameterType.Trigger);
        var machine = controller.layers[0].stateMachine;
        AnimatorState Pose(string name, float height)
        {
            var clip = new AnimationClip { name = name };
            AnimationUtility.SetEditorCurve(clip,
                EditorCurveBinding.FloatCurve("Indicator", typeof(Transform), "m_LocalPosition.y"),
                AnimationCurve.Constant(0, 1, height));
            AssetDatabase.AddObjectToAsset(clip, controller);
            var state = machine.AddState(name);
            state.motion = clip;
            return state;
        }
        var idle = Pose("Idle", .25f);
        machine.defaultState = idle;
        var transition = idle.AddTransition(Pose("Dimmed", 1.5f));
        transition.hasExitTime = false;
        transition.duration = 0;
        transition.AddCondition(AnimatorConditionMode.If, 0, "Dim");
        EditorUtility.SetDirty(controller);
        AssetDatabase.SaveAssetIfDirty(controller);
        return controller;
    }

    // Both cases use a genuine generated Timeline. The control has the same
    // marker and an ordinary signal, without the optional Animator request.
    const string Request = @"{'save':false,'plan':{'version':1,'name':'@CASE@',
      'rootName':'Cutscene_@CASE@','assetDir':'@DIR@','timelinePath':'@DIR@/@CASE@.playable',
      'signalsDir':'@DIR@/Signals','duration':1.25,'shots':[{
        'index':0,'id':'lamp','start':0,'clipStart':0,'blendIn':0,'end':1.25,
        'camera':{'space':'world','fov':45,'keys':[{'t':0,'offset':[0,1,-4]},
          {'t':1.25,'offset':[0,1,-4]}]}}],
      'signals':[{'time':0.5,'name':'Lamp.Dim',@KIND@}],
      'audio':[],'animations':[],'fadeKeys':[],'letterbox':0}}";

    static string Describe(Scene scene) => !scene.IsValid() ? "invalid" :
        $"handle={scene.handle} loaded={scene.isLoaded} preview={EditorSceneManager.IsPreviewScene(scene)} " +
        $"untitled={string.IsNullOrEmpty(scene.path)} dirty={scene.isDirty}";

    static void Activate(Scene target, string phase)
    {
        var before = EditorSceneManager.GetActiveScene();
        Assert.That(target.IsValid() && target.isLoaded && !EditorSceneManager.IsPreviewScene(target),
            $"{phase} invalid target [{Describe(target)}], active [{Describe(before)}]");
        // NewScene(Additive) can already have selected this scene. A redundant
        // SetActiveScene can return false. Verify the resulting scene identity.
        bool? requested = before == target ? (bool?)null : EditorSceneManager.SetActiveScene(target);
        var actual = EditorSceneManager.GetActiveScene();
        string message = $"{phase} before [{Describe(before)}], target [{Describe(target)}], " +
            $"switch={requested?.ToString() ?? "unnecessary"}, active [{Describe(actual)}], count={SceneManager.sceneCount}";
        Debug.Log("MAGS_PLAYBACK_SCENE " + message);
        Assert.That(actual == target && actual.isLoaded, message);
    }

    static void BuildScene(string folder, string take, AnimatorController controller)
    {
        var previous = EditorSceneManager.GetActiveScene();
        var scratch = EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Additive);
        try
        {
            Assert.That(scratch != previous && scratch.IsValid() && scratch.isLoaded &&
                string.IsNullOrEmpty(scratch.path) && scratch.rootCount == 0,
                $"{take} expected a new empty scene [{Describe(scratch)}], bootstrap [{Describe(previous)}]");
            Activate(scratch, take + " setup");
            var output = new GameObject("Playback output", typeof(Camera));
            Assert.That(output.scene, Is.EqualTo(scratch), take + " output created in a different scene");
            output.tag = "MainCamera";
            output.GetComponent<Camera>().enabled = false;
            foreach (string name in new[] { "Lamp", "OtherLamp" })
            {
                var target = new GameObject(name);
                new GameObject("Indicator").transform.SetParent(target.transform, false);
                var animator = target.AddComponent<Animator>();
                animator.cullingMode = AnimatorCullingMode.AlwaysAnimate;
                animator.runtimeAnimatorController = controller;
                Assert.That(target.scene, Is.EqualTo(scratch));
            }
            var command = AppDomain.CurrentDomain.GetAssemblies()
                .Select(a => a.GetType("Studio.AgentBridge.CutsceneCommands")).Single(t => t != null);
            var build = command.GetMethod("Build", BindingFlags.Public | BindingFlags.Static);
            var parse = build.GetParameters().Single().ParameterType.GetMethod("Parse", new[] { typeof(string) });
            var kind = take == Triggered ? "'kind':'trigger','target':'Lamp','trigger':'Dim'" : "'kind':'signal'";
            var text = Request.Replace("@DIR@", folder).Replace("@CASE@", take).Replace("@KIND@", kind);
            var args = parse.Invoke(null, new object[] { text });
            Assert.That(EditorSceneManager.GetActiveScene() == scratch && scratch.rootCount == 3,
                $"{take} target drift before Build [{Describe(EditorSceneManager.GetActiveScene())}]");
            var result = build.Invoke(null, new[] { args });
            var item = result.GetType().GetProperty("Item", new[] { typeof(string) });
            string Field(string key) => item.GetValue(result, new object[] { key }).ToString();
            Assert.That(Field("timeline"), Is.EqualTo(folder + "/" + take + ".playable"));
            Assert.That(Field("triggersWired"), Is.EqualTo(take == Triggered ? "1" : "0"));
            Assert.That(Field("signals"), Is.EqualTo("1"));
            Assert.That(bool.Parse(Field("saved")), Is.False);
            string path = folder + "/" + take + ".unity";
            Assert.That(!File.Exists(path) && !File.Exists(path + ".meta") &&
                EditorSceneManager.GetActiveScene() == scratch && scratch.isLoaded &&
                scratch.GetRootGameObjects().Count(o => o.name == "Cutscene_" + take) == 1,
                $"{take} unsafe save target or missing director [{Describe(scratch)}]");
            bool saved = EditorSceneManager.SaveScene(scratch, path);
            Assert.That(saved && scratch.path == path && !scratch.isDirty && File.Exists(path),
                $"{take} SaveScene returned {saved}, actual [{Describe(scratch)}]");
        }
        finally
        {
            // Close only our new scene. Keep the test runner's original scene
            // active, including when activation failed before object creation.
            if (scratch != previous && scratch.IsValid() && scratch.isLoaded)
            {
                if (EditorSceneManager.GetActiveScene() == scratch && previous.IsValid() && previous.isLoaded)
                    EditorSceneManager.SetActiveScene(previous);
                bool closed = EditorSceneManager.CloseScene(scratch, true);
                Assert.That(!scratch.IsValid() || !scratch.isLoaded,
                    $"{take} CloseScene returned {closed}, actual [{Describe(scratch)}]");
            }
            Activate(previous, take + " restore");
        }
    }

    public void Setup()
    {
        string ticket = Ticket();
        var bootstrap = SceneManager.GetActiveScene();
        Assert.That(!EditorApplication.isPlayingOrWillChangePlaymode &&
            bootstrap.path.StartsWith("Assets/InitTestScene", StringComparison.Ordinal) &&
            Guid.TryParseExact(bootstrap.name.Substring("InitTestScene".Length), "D", out _) &&
            SceneManager.sceneCount == 1, "Expected only the test runner's bootstrap scene.");
        Assert.That(!Resources.FindObjectsOfTypeAll<Object>().Any(a => a && EditorUtility.IsPersistent(a)
            && EditorUtility.IsDirty(a) && AssetDatabase.GetAssetPath(a)?.StartsWith("Assets/") == true),
            "Refusing to flush another asset's edits.");
        string folder = Folder(ticket);
        Assert.That(!File.Exists(folder) && !Directory.Exists(folder) && !File.Exists(folder + ".meta"));
        WriteOnce("started", ticket);
        var guid = AssetDatabase.CreateFolder("Assets", Path.GetFileName(folder));
        Assert.That(AssetDatabase.GUIDToAssetPath(guid), Is.EqualTo(folder));
        SessionState.SetString(Ownership, ticket + guid);
        var selection = Selection.objects;
        try
        {
            var controller = MakeController(folder);
            BuildScene(folder, Triggered, controller);
            BuildScene(folder, Control, controller);
            WriteOnce("ready", ticket);
        }
        finally
        {
            Selection.objects = selection;
        }
    }

    public void Cleanup()
    {
        string owner = SessionState.GetString(Ownership, "");
        if (string.IsNullOrEmpty(owner)) return;
        string ticket = Ticket(), folder = Folder(ticket);
        Assert.That(!Application.isPlaying && owner == ticket + AssetDatabase.AssetPathToGUID(folder) &&
            AssetDatabase.IsValidFolder(folder) && Local(folder));
        string[] files = { "Lamp.controller", "Triggered.playable", "Control.playable",
            "Triggered.unity", "Control.unity", "Signals.meta" };
        foreach (var path in Directory.GetFileSystemEntries(folder))
        {
            string name = Path.GetFileName(path);
            Assert.That(Local(path));
            if (name == "Signals" && Directory.Exists(path))
            {
                foreach (var entry in Directory.GetFileSystemEntries(path))
                    Assert.That(File.Exists(entry) && Local(entry) &&
                        (Path.GetFileName(entry) == "Lamp.Dim.signal" || Path.GetFileName(entry) == "Lamp.Dim.signal.meta"));
            }
            else Assert.That(File.Exists(path) && files.Any(f => name == f || name == f + ".meta"),
                "Unexpected file in the test output. Refusing cleanup.");
        }
        Assert.That(AssetDatabase.DeleteAsset(folder));
        SessionState.EraseString(Ownership);
        WriteOnce("cleaned", ticket);
    }

    [UnityTest]
    public IEnumerator TimelineTriggersOnlyTheBoundLamp() => Play(Triggered);

    [UnityTest]
    public IEnumerator OrdinarySignalLeavesBothLampsIdle() => Play(Control);

    [Serializable]
    sealed class Observation
    {
        public string ticket, take;
        public int links, deliveries, frames, deliveredFrame, transitionFrame = -1;
        public int previousFrame = -1, crossingFrame = -1;
        public double marker, deliveredTime, maximumTime, previousTime, crossingTime, deliveredDelta;
        public float lampHeight, otherHeight;
        public bool dimmed, otherIdle;

        // Coroutine polling may run before or after the director's update.
        // Observe both the poll and the notification, freezing the first
        // crossing even if the reaction is delayed until a subsequent update.
        public void Observe(double time)
        {
            if (crossingFrame >= 0) return;
            if (time < marker - TickTolerance)
            {
                previousFrame = Time.frameCount;
                previousTime = time;
            }
            else
            {
                crossingFrame = Time.frameCount;
                crossingTime = time;
            }
        }
    }

    static bool State(Animator actor, string name) =>
        actor.GetCurrentAnimatorStateInfo(0).shortNameHash == Animator.StringToHash(name);

    static float Height(Animator actor) => actor.transform.Find("Indicator").localPosition.y;

    IEnumerator Play(string take)
    {
        string ticket = Ticket(), folder = Folder(ticket), path = folder + "/" + take + ".unity";
        Assert.That(Application.isPlaying && Time.timeScale > 0 && File.ReadAllText(Evidence + "ready") == ticket);
        Assert.That(!SceneManager.GetSceneByPath(path).isLoaded && !SceneManager.GetSceneByPath("Assets/North Pier.unity").isLoaded);
        yield return EditorSceneManager.LoadSceneAsyncInPlayMode(path, new LoadSceneParameters(LoadSceneMode.Additive));
        loaded = SceneManager.GetSceneByPath(path);
        Assert.That(loaded.IsValid() && loaded.isLoaded);
        GameObject Find(string name) => loaded.GetRootGameObjects().Single(o => o.name == name);
        var lamp = Find("Lamp").GetComponent<Animator>();
        var other = Find("OtherLamp").GetComponent<Animator>();
        Assert.That(AssetDatabase.GetAssetPath(lamp.runtimeAnimatorController), Is.EqualTo(folder + "/Lamp.controller"));
        Assert.That(other.runtimeAnimatorController, Is.EqualTo(lamp.runtimeAnimatorController));
        var director = Find("Cutscene_" + take).GetComponent<PlayableDirector>();
        var receiver = director.GetComponent<SignalReceiver>();
        var timeline = (TimelineAsset)director.playableAsset;
        Assert.That(AssetDatabase.GetAssetPath(timeline), Is.EqualTo(folder + "/" + take + ".playable"));
        Assert.That(!director.playOnAwake && director.state != PlayState.Playing && director.timeUpdateMode == DirectorUpdateMode.GameTime);
        Assert.That(timeline.duration, Is.EqualTo(Duration).Within(.0001));
        var track = timeline.GetOutputTracks().OfType<SignalTrack>().Single();
        Assert.That(director.GetGenericBinding(track), Is.EqualTo(receiver));
        var marker = track.GetMarkers().OfType<SignalEmitter>().Single();
        Assert.That(AssetDatabase.GetAssetPath(marker.asset), Is.EqualTo(folder + "/Signals/Lamp.Dim.signal"));
        Assert.That(marker.time, Is.EqualTo(Marker).Within(TickTolerance));
        var reaction = receiver.GetReaction(marker.asset);
        bool trigger = take == Triggered;
        if (trigger)
        {
            Assert.That(reaction, Is.Not.Null);
            Assert.That(reaction.GetPersistentTarget(0), Is.EqualTo(lamp));
            Assert.That(reaction.GetPersistentMethodName(0), Is.EqualTo("SetTrigger"));
        }
        else
        {
            Assert.That(reaction, Is.Null);
            // Only attach a passive observer to the otherwise unbound signal.
            reaction = new UnityEvent();
            receiver.AddReaction(marker.asset, reaction);
        }
        var obs = new Observation { ticket = ticket, take = take, marker = marker.time,
            links = reaction.GetPersistentEventCount() };
        Assert.That(obs.links, Is.EqualTo(trigger ? 1 : 0));
        reaction.AddListener(() =>
        {
            obs.deliveries++;
            obs.deliveredFrame = Time.frameCount;
            obs.deliveredTime = director.time;
            obs.deliveredDelta = Time.deltaTime;
            obs.Observe(obs.deliveredTime);
        });
        yield return null;
        yield return null;
        Assert.That(State(lamp, "Idle") && State(other, "Idle") && obs.deliveries == 0);
        Assert.That(Height(lamp), Is.EqualTo(.25f).Within(.0001f));
        int start = Time.frameCount;
        double timeout = Time.realtimeSinceStartupAsDouble + 12;
        director.Play();
        do
        {
            yield return null;
            obs.frames++;
            obs.Observe(director.time);
            obs.maximumTime = Math.Max(obs.maximumTime, director.time);
            Assert.That(Time.realtimeSinceStartupAsDouble, Is.LessThan(timeout), "Director stalled.");
            Assert.That(State(other, "Idle"), "The unbound lamp moved.");
            if (!trigger || obs.deliveries == 0)
                Assert.That(State(lamp, "Idle"), "Lamp changed without a signal.");
            if (State(lamp, "Dimmed") && obs.transitionFrame < 0)
                obs.transitionFrame = Time.frameCount;
        } while (director.state == PlayState.Playing);
        yield return null;
        yield return null;
        Assert.That(obs.deliveries, Is.EqualTo(1));
        Assert.That(obs.deliveredFrame, Is.GreaterThan(start));
        var timing = $"previous {obs.previousTime:R} @ {obs.previousFrame}, " +
            $"crossing {obs.crossingTime:R} @ {obs.crossingFrame}, " +
            $"delivery {obs.deliveredTime:R} @ {obs.deliveredFrame}, delta {obs.deliveredDelta:R}";
        Assert.That(obs.previousFrame > start && obs.previousFrame <= obs.crossingFrame &&
            obs.crossingFrame - obs.previousFrame <= 1 && obs.crossingFrame == obs.deliveredFrame &&
            obs.previousTime >= 0 && obs.previousTime < obs.marker - TickTolerance &&
            obs.crossingTime >= obs.marker - TickTolerance &&
            Math.Abs(obs.deliveredTime - obs.crossingTime) <= TickTolerance,
            "Expected delivery on the first marker crossing. " + timing);
        Assert.That(obs.deliveredDelta > 0 && obs.deliveredDelta <= MaxStep &&
            obs.crossingTime - obs.previousTime <= obs.deliveredDelta + FrameTolerance,
            "Marker crossing exceeded one bounded game frame. " + timing);
        Assert.That(obs.maximumTime > Marker && obs.maximumTime >= obs.deliveredTime - TickTolerance &&
            obs.maximumTime <= Duration + .001, timing);
        obs.dimmed = State(lamp, "Dimmed");
        obs.otherIdle = State(other, "Idle");
        obs.lampHeight = Height(lamp);
        obs.otherHeight = Height(other);
        Assert.That(obs.dimmed, Is.EqualTo(trigger));
        Assert.That(obs.otherIdle);
        Assert.That(trigger ? obs.transitionFrame >= obs.deliveredFrame &&
            obs.transitionFrame - obs.deliveredFrame <= MaxTransitionFrames : obs.transitionFrame == -1,
            $"Unexpected Animator transition on frame {obs.transitionFrame}. " + timing);
        Assert.That(obs.lampHeight, Is.EqualTo(trigger ? 1.5f : .25f).Within(.0001f));
        Assert.That(obs.otherHeight, Is.EqualTo(.25f).Within(.0001f));
        WriteOnce(take + ".json", JsonUtility.ToJson(obs));
    }

    [UnityTearDown]
    public IEnumerator Release()
    {
        if (loaded.IsValid() && loaded.isLoaded)
            yield return SceneManager.UnloadSceneAsync(loaded);
    }
}
#endif
