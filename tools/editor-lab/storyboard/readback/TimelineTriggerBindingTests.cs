#if UNITY_EDITOR
using System;
using System.IO;
using System.Linq;
using System.Reflection;
using NUnit.Framework;
using UnityEditor;
using UnityEditor.Animations;
using UnityEditor.Events;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.Events;
using UnityEngine.Playables;
using UnityEngine.SceneManagement;
using UnityEngine.Timeline;
using Object = UnityEngine.Object;

// Opt-in Editor assembly in the disposable North Pier clone. Run AddSignals
// directly so the suite never saves, replaces or opens the user's scene or
// calls SaveAssets. Controllers and Timeline assets have a unique owner GUID.
public sealed class TimelineTriggerBindingTests
{
    const BindingFlags Static = BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Static;
    const string Ordinary = "{'name':'Light','kind':'signal','time':0.5}";
    string folder, owner;
    Scene scene;
    Type arrays;
    MethodInfo addSignals;
    object container;
    SignalReceiver receiver;
    PlayableDirector director;
    AnimatorController controller;
    AnimatorOverrideController overrides;
    Animator left, right;
    int serial, wired;
    string warnings;

    GameObject Node(string name, Transform parent = null)
    {
        var node = new GameObject(name);
        SceneManager.MoveGameObjectToScene(node, scene);
        if (parent) node.transform.SetParent(parent, false);
        return node;
    }

    Animator Actor(string side)
    {
        var actor = Node("Gate", Node(side).transform).AddComponent<Animator>();
        Node("Indicator", actor.transform);
        actor.cullingMode = AnimatorCullingMode.AlwaysAnimate;
        actor.runtimeAnimatorController = controller;
        return actor;
    }

    AnimatorState State(AnimatorStateMachine machine, string name, float height)
    {
        var clip = new AnimationClip { name = name };
        AnimationUtility.SetEditorCurve(clip, EditorCurveBinding.FloatCurve("Indicator", typeof(Transform), "m_LocalPosition.y"),
            AnimationCurve.Constant(0f, 1f, height));
        AssetDatabase.AddObjectToAsset(clip, controller);
        var state = machine.AddState(name);
        state.motion = clip;
        return state;
    }

    [SetUp]
    public void SetUp()
    {
        if (!File.Exists(".mags-disposable") || !File.Exists("Assets/Editor/PierLab.cs") ||
            EditorApplication.isPlayingOrWillChangePlaymode ||
            (File.GetAttributes("Assets") & FileAttributes.ReparsePoint) != 0)
            Assert.Ignore("Use an isolated, marked North Pier Timeline lab.");
        var builder = AppDomain.CurrentDomain.GetAssemblies()
            .Select(a => a.GetType("Studio.AgentBridge.CutsceneBuilder")).FirstOrDefault(t => t != null);
        Assert.NotNull(builder, "Timeline-enabled bridge required");
        addSignals = builder.GetMethod("AddSignals", Static);
        Assert.NotNull(addSignals);
        arrays = addSignals.GetParameters()[4].ParameterType;
        var suffix = "MagsTriggerTests_" + Guid.NewGuid().ToString("N");
        folder = "Assets/" + suffix;
        Assert.IsFalse(Directory.Exists(folder) || File.Exists(folder) || File.Exists(folder + ".meta"));
        owner = AssetDatabase.CreateFolder("Assets", suffix);
        try
        {
            Assert.IsNotEmpty(owner);
            Assert.AreEqual(folder, AssetDatabase.GUIDToAssetPath(owner));
            scene = EditorSceneManager.NewPreviewScene();
            var sceneType = builder.Assembly.GetType("Studio.AgentBridge.SceneContainer");
            container = sceneType.GetMethod("ForScene", Static).Invoke(null, new object[] { scene });
            var root = Node("Disposable director");
            receiver = root.AddComponent<SignalReceiver>();
            director = root.AddComponent<PlayableDirector>();
            director.playOnAwake = false;
            controller = AnimatorController.CreateAnimatorControllerAtPath(folder + "/Gate.controller");
            controller.AddParameter("Open", AnimatorControllerParameterType.Trigger);
            controller.AddParameter("Close", AnimatorControllerParameterType.Trigger);
            controller.AddParameter("Enabled", AnimatorControllerParameterType.Bool);
            var machine = controller.layers[0].stateMachine;
            machine.defaultState = State(machine, "Idle", 0);
            ConfigureOpen(machine.AddAnyStateTransition(State(machine, "Opened", 1)));
            left = Actor("Left");
            right = Actor("Right");
        }
        catch
        {
            TearDown();
            throw;
        }
    }

    // The identity test swaps controllers with identical visible routes, including blend timing.
    static void ConfigureOpen(AnimatorStateTransition transition)
    {
        transition.hasExitTime = false;
        transition.canTransitionToSelf = false;
        transition.duration = 0;
        transition.AddCondition(AnimatorConditionMode.If, 0, "Open");
    }

    [TearDown]
    public void TearDown()
    {
        if (scene.IsValid() && scene.isLoaded) EditorSceneManager.ClosePreviewScene(scene);
        if (overrides) Object.DestroyImmediate(overrides);
        if (!string.IsNullOrEmpty(owner) && AssetDatabase.GUIDToAssetPath(owner) == folder &&
            AssetDatabase.IsValidFolder(folder) && (File.GetAttributes(folder) & FileAttributes.ReparsePoint) == 0)
            Assert.IsTrue(AssetDatabase.DeleteAsset(folder), "Could not remove fixture-owned asset folder");
        owner = null;
    }

    static string Trigger(string target = "Left/Gate", string parameter = "Open", string name = "Gate.Open") =>
        "{'name':'" + name + "','kind':'trigger','target':'" + target + "','trigger':'" + parameter + "','time':0.25}";

    SignalEmitter[] Build(params string[] cues)
    {
        var timeline = ScriptableObject.CreateInstance<TimelineAsset>();
        AssetDatabase.CreateAsset(timeline, folder + "/Take" + (++serial) + ".playable");
        director.playableAsset = timeline;
        var list = arrays.GetMethod("Parse", new[] { typeof(string) })
            .Invoke(null, new object[] { "[" + string.Join(",", cues) + "]" });
        var args = new object[] { timeline, director, receiver, container, list, folder,
            Activator.CreateInstance(arrays), Activator.CreateInstance(arrays), 0 };
        int count = (int)addSignals.Invoke(null, args);
        warnings = args[7].ToString();
        wired = (int)args[8];
        var tracks = timeline.GetOutputTracks().OfType<SignalTrack>().ToArray();
        Assert.AreEqual(count == 0 ? 0 : 1, tracks.Length);
        if (count != 0) Assert.AreSame(receiver, director.GetGenericBinding(tracks.Single()));
        var markers = tracks.SelectMany(t => t.GetMarkers()).OfType<SignalEmitter>().ToArray();
        Assert.AreEqual(count, markers.Length);
        Assert.IsTrue(markers.All(m => m.asset && !m.emitOnce && !m.retroactive));
        return markers;
    }

    // In Edit Mode only, make the fixture's runtime-only listener invocable.
    // Exercise the actual SignalReceiver notification and restore its setting.
    void Notify(SignalEmitter marker)
    {
        var reaction = receiver.GetReaction(marker.asset);
        Assert.AreEqual(1, reaction.GetPersistentEventCount());
        var prior = reaction.GetPersistentListenerState(0);
        try
        {
            reaction.SetPersistentListenerState(0, UnityEventCallState.EditorAndRuntime);
            receiver.OnNotify(Playable.Null, marker, null);
        }
        finally { reaction.SetPersistentListenerState(0, prior); }
    }

    [TestCase(false)]
    [TestCase(true)]
    public void TriggerNotificationTransitionsOnlyTheExactLinkedAnimator(bool useOverride)
    {
        if (useOverride)
        {
            overrides = new AnimatorOverrideController(controller);
            left.runtimeAnimatorController = overrides;
        }
        var markers = Build(Trigger(), Trigger());
        Assert.AreEqual(1, wired, warnings);
        Assert.AreEqual(2, markers.Length);
        Assert.AreSame(markers[0].asset, markers[1].asset);
        Assert.AreEqual(1, receiver.Count());
        var reaction = receiver.GetReaction(markers[0].asset);
        Assert.AreSame(left, reaction.GetPersistentTarget(0));
        Assert.AreEqual("SetTrigger", reaction.GetPersistentMethodName(0));
        left.Rebind();
        right.Rebind();
        left.Update(0f);
        right.Update(0f);
        int idle = Animator.StringToHash("Idle");
        Assert.AreEqual(idle, left.GetCurrentAnimatorStateInfo(0).shortNameHash);
        Notify(markers[0]);
        left.Update(.025f);
        left.Update(.025f);
        right.Update(.05f);
        Assert.AreEqual(Animator.StringToHash("Opened"), left.GetCurrentAnimatorStateInfo(0).shortNameHash);
        Assert.AreEqual(idle, right.GetCurrentAnimatorStateInfo(0).shortNameHash);
    }

    [Test]
    public void NoLinkNeedsNeitherAnAnimatorNorAnAutomaticListener()
    {
        Object.DestroyImmediate(left);
        Object.DestroyImmediate(right);
        Assert.IsEmpty(Build());
        Assert.AreEqual(0, wired);
        var marker = Build(Ordinary).Single();
        Assert.AreEqual(folder + "/Light.signal", AssetDatabase.GetAssetPath(marker.asset));
        Assert.AreEqual(.5, marker.time, .00001);
        Assert.AreEqual(0, wired);
        Assert.AreEqual(0, receiver.Count());
        Assert.IsNull(receiver.GetReaction(marker.asset));
    }

    [TestCase("Left/Missing", "Open", "not found")]
    [TestCase("Left", "Open", "add an Animator")]
    [TestCase("Left/Gate", "Enabled", "Bool")]
    [TestCase("Left/Gate", "open", "case-sensitive")]
    [TestCase("Left/Gate", "", "named Trigger")]
    [TestCase("Left//Gate", "Open", "hierarchy path")]
    public void AFailedLinkCannotBreakAnUnrelatedSignal(string target, string parameter, string expected)
    {
        var marker = Build(Trigger(target, parameter), Ordinary).Single();
        Assert.AreEqual(folder + "/Light.signal", AssetDatabase.GetAssetPath(marker.asset));
        Assert.AreEqual(0, wired);
        Assert.AreEqual(0, receiver.Count());
        StringAssert.Contains(expected, warnings);
    }

    [TestCase("root")]
    [TestCase("leaf")]
    [TestCase("controller")]
    public void MissingControllerAndRepeatedNamesCannotFallThroughToAnotherActor(string problem)
    {
        if (problem == "root") Node("Left");
        if (problem == "leaf") Node("Gate", left.transform.parent).AddComponent<Animator>().runtimeAnimatorController = controller;
        if (problem == "controller") left.runtimeAnimatorController = null;
        Assert.IsEmpty(Build(Trigger()));
        Assert.AreEqual(0, wired);
        Assert.AreEqual(0, receiver.Count());
        StringAssert.Contains(problem == "controller" ? "assign an Animator Controller" : "ambiguous", warnings);
    }

    [TestCase("Gate.Open")]
    [TestCase("GATE.OPEN")]
    public void AmbiguousSignalKeysArePreflightedBeforeEitherTargetIsBound(string second)
    {
        Assert.IsEmpty(Build(Trigger(), Trigger("Right/Gate", "Open", second)));
        Assert.AreEqual(0, wired);
        Assert.AreEqual(0, receiver.Count());
        StringAssert.Contains("conflicting", warnings);
    }

    [TestCase("Right/Gate", "Open")]
    [TestCase("Left/Gate", "Close")]
    public void RetargetNeverFiresThePreviousAnimatorOrParameter(string target, string parameter)
    {
        var prior = Build(Trigger()).Single();
        var reaction = receiver.GetReaction(prior.asset);
        Assert.AreEqual(1, wired);
        var marker = Build(Trigger(target, parameter), Ordinary).Single();
        Assert.AreEqual(0, wired);
        Assert.AreNotSame(prior.asset, marker.asset);
        Assert.AreSame(reaction, receiver.GetReaction(prior.asset));
        Assert.AreSame(left, reaction.GetPersistentTarget(0));
        StringAssert.Contains("SignalReceiver", warnings);
    }

    [Test]
    public void RemovingALinkAndReusingItsNameCannotTriggerThePreviousActor()
    {
        var prior = Build(Trigger()).Single();
        var reaction = receiver.GetReaction(prior.asset);
        var remaining = Build("{'name':'Gate.Open','kind':'signal','time':0.5}", Ordinary).Single();
        Assert.AreEqual(0, wired);
        Assert.AreEqual(folder + "/Light.signal", AssetDatabase.GetAssetPath(remaining.asset));
        Assert.AreSame(reaction, receiver.GetReaction(prior.asset));
        Assert.AreSame(left, reaction.GetPersistentTarget(0));
        StringAssert.Contains("SetTrigger", warnings);
    }

    [Test]
    public void AnOrdinarySignalRetainsAnUnrelatedManualAction()
    {
        var prior = Build(Ordinary).Single();
        var reaction = new UnityEvent();
        UnityEventTools.AddBoolPersistentListener(reaction, right.gameObject.SetActive, false);
        receiver.AddReaction(prior.asset, reaction);
        var marker = Build(Ordinary).Single();
        Assert.AreSame(prior.asset, marker.asset);
        Assert.AreSame(reaction, receiver.GetReaction(marker.asset));
        Assert.AreEqual(0, wired);
        Assert.IsTrue(right.gameObject.activeSelf);
        Notify(marker);
        Assert.IsFalse(right.gameObject.activeSelf);
    }

    [Test]
    public void DeveloperWiredReactionWinsWithoutCountingAnAutomaticTrigger()
    {
        var asset = ScriptableObject.CreateInstance<SignalAsset>();
        AssetDatabase.CreateAsset(asset, folder + "/Gate.Open.signal");
        var reaction = new UnityEvent();
        UnityEventTools.AddBoolPersistentListener(reaction, right.gameObject.SetActive, false);
        receiver.AddReaction(asset, reaction);
        var emitted = Build(Trigger()).Single();
        Assert.AreEqual(0, wired);
        Assert.AreSame(asset, emitted.asset);
        Assert.AreSame(reaction, receiver.GetReaction(asset));
        Assert.IsTrue(right.gameObject.activeSelf);
        Notify(emitted);
        Assert.IsFalse(right.gameObject.activeSelf);
        Assert.AreEqual(1, reaction.GetPersistentEventCount());
        StringAssert.Contains("kept", warnings);
    }

    [Serializable]
    sealed class ProbeBlend
    {
        public string kind = null, source = null, offset = null;
        public int slot = 0;
        public bool ordered = false, selfTransition = false;
    }

    [Serializable]
    sealed class ProbeTrigger
    {
        public string name = null;
        public string[] transitions = null, transitionRules = null;
        public ProbeBlend[] transitionBlends = null;
    }

    [Serializable]
    sealed class ProbeReply
    {
        public string target = null, scenePath = null, epoch = null, controller = null, actorKey = null;
        public string[] controllerChain = null;
        public bool truncated = false;
        public ProbeTrigger[] triggers = null;
    }

    string Epoch => (string)addSignals.DeclaringType.Assembly.GetType("Studio.AgentBridge.Bridge")
        .GetProperty("Epoch", Static).GetValue(null);

    ProbeReply Inspect(string target, string extra = "")
    {
        // Resolve by the same registered name that ping advertises. The test
        // asmdef has no compile-time reference to AgentBridge or Newtonsoft.
        var registry = addSignals.DeclaringType.Assembly.GetType("Studio.AgentBridge.CommandRegistry");
        var entry = registry.GetMethod("Find", Static).Invoke(null, new object[] { "cutscene_animator" });
        Assert.NotNull(entry);
        var invoke = entry.GetType().GetMethod("Invoke");
        var json = invoke.GetParameters().Single().ParameterType;
        var request = json.GetMethod("Parse", new[] { typeof(string) }).Invoke(null,
            new object[] { "{'target':'" + target + "'" + extra + "}" });
        return JsonUtility.FromJson<ProbeReply>(invoke.Invoke(entry, new[] { request }).ToString());
    }

    void Declines(string target, string extra, string reason)
    {
        var error = Assert.Throws<TargetInvocationException>(() => Inspect(target, extra));
        Assert.AreEqual("CliException", error.InnerException.GetType().Name);
        StringAssert.Contains(reason, error.InnerException.Message);
    }

    // The live command deliberately rejects preview scenes. Use an owned
    // hierarchy in the marked runner's untitled scene, or a blank additive
    // scratch scene when the clean North Pier fixture is loaded.
    void WithActiveActor(Action<Animator, string> test)
    {
        var previous = SceneManager.GetActiveScene();
        Assert.IsTrue(previous.IsValid() && previous.isLoaded && !EditorSceneManager.IsPreviewScene(previous) &&
            !Directory.Exists(".git") && !File.Exists(".git") &&
            (string.IsNullOrEmpty(previous.path) || (previous.path == "Assets/North Pier.unity" && !previous.isDirty)));
        var priorRoots = previous.GetRootGameObjects();
        var selected = Selection.objects;
        var scratch = previous;
        GameObject parent = null;
        try
        {
            if (!string.IsNullOrEmpty(previous.path))
            {
                scratch = EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Additive);
                Assert.IsTrue(SceneManager.SetActiveScene(scratch));
            }
            Assert.IsTrue(string.IsNullOrEmpty(scratch.path));
            string name = "MagsProbe_" + Guid.NewGuid().ToString("N");
            parent = new GameObject(name);
            Assert.AreEqual(scratch, parent.scene);
            var gate = new GameObject("Gate");
            gate.transform.SetParent(parent.transform, false);
            var actor = gate.AddComponent<Animator>();
            actor.runtimeAnimatorController = controller;
            test(actor, name + "/Gate");
        }
        finally
        {
            if (parent) Object.DestroyImmediate(parent);
            if (scratch != previous && scratch.IsValid() && scratch.isLoaded)
            {
                Assert.IsTrue(SceneManager.SetActiveScene(previous));
                Assert.IsTrue(EditorSceneManager.CloseScene(scratch, true));
            }
            Selection.objects = selected;
            Assert.AreEqual(previous, SceneManager.GetActiveScene());
            CollectionAssert.AreEqual(priorRoots, previous.GetRootGameObjects());
        }
    }

    [TestCase(false)]
    [TestCase(true)]
    public void LookupReturnsOnlyCueTriggersOnTheExactInactiveActorWithoutMutation(bool useOverride)
    {
        WithActiveActor((actor, path) => {
            if (useOverride)
            {
                overrides = new AnimatorOverrideController(controller);
                actor.runtimeAnimatorController = overrides;
            }
            actor.gameObject.SetActive(false);
            var original = actor.runtimeAnimatorController;
            var active = SceneManager.GetActiveScene();
            var roots = active.GetRootGameObjects();
            var selected = Selection.objects;
            bool dirty = active.isDirty, assetDirty = EditorUtility.IsDirty(controller);
            int undo = Undo.GetCurrentGroup();
            var reply = Inspect(path, ",'scenePath':'','editorEpoch':'" + Epoch + "'");
            Assert.AreEqual(path, reply.target);
            Assert.AreEqual("", reply.scenePath);
            Assert.AreEqual(Epoch, reply.epoch);
            Assert.AreEqual(controller.name, reply.controller);
            Assert.That(reply.actorKey, Does.Match("^[a-f0-9]{64}$"));
            Assert.AreEqual(useOverride ? 2 : 1, reply.controllerChain.Length);
            foreach (var key in reply.controllerChain)
            {
                Assert.That(key, Does.Match("^[a-f0-9]{64}$"));
                Assert.AreNotEqual(reply.actorKey, key);
            }
            var again = Inspect(path);
            Assert.AreEqual(reply.actorKey, again.actorKey);
            CollectionAssert.AreEqual(reply.controllerChain, again.controllerChain);
            Assert.IsFalse(reply.truncated);
            CollectionAssert.AreEquivalent(new[] { "Open", "Close" }, reply.triggers.Select(t => t.name).ToArray());
            CollectionAssert.AreEqual(new[] { "Any State → Opened" }, reply.triggers.Single(t => t.name == "Open").transitions);
            Assert.IsEmpty(reply.triggers.Single(t => t.name == "Close").transitions);
            StringAssert.Contains("No exit wait", reply.triggers.Single(t => t.name == "Open").transitionRules.Single());
            Assert.IsEmpty(reply.triggers.Single(t => t.name == "Close").transitionRules);
            var openBlend = reply.triggers.Single(t => t.name == "Open").transitionBlends.Single();
            Assert.AreEqual("state", openBlend.kind);
            Assert.AreEqual(1, openBlend.slot);
            Assert.IsFalse(openBlend.selfTransition);
            Assert.IsEmpty(reply.triggers.Single(t => t.name == "Close").transitionBlends);
            Assert.AreSame(original, actor.runtimeAnimatorController);
            Assert.IsFalse(actor.gameObject.activeSelf);
            Assert.AreEqual(undo, Undo.GetCurrentGroup());
            Assert.AreEqual(dirty, active.isDirty);
            Assert.AreEqual(assetDirty, EditorUtility.IsDirty(controller));
            CollectionAssert.AreEqual(roots, active.GetRootGameObjects());
            CollectionAssert.AreEqual(selected, Selection.objects);

            // Keep all visible labels identical. Replace only one identity
            // between reads, then restore it. These are fixture-owned actors.
            actor.gameObject.name = "FormerGate";
            var replacement = new GameObject("Gate");
            try
            {
                replacement.transform.SetParent(actor.transform.parent, false);
                replacement.SetActive(false);
                replacement.AddComponent<Animator>().runtimeAnimatorController = original;
                var other = Inspect(path);
                Assert.AreEqual(reply.target, other.target);
                Assert.AreEqual(reply.controller, other.controller);
                Assert.AreNotEqual(reply.actorKey, other.actorKey);
                CollectionAssert.AreEqual(reply.controllerChain, other.controllerChain);
            }
            finally
            {
                Object.DestroyImmediate(replacement);
                actor.gameObject.name = "Gate";
            }

            AnimatorOverrideController differentOverride = null;
            try
            {
                if (useOverride)
                {
                    differentOverride = new AnimatorOverrideController(controller);
                    actor.runtimeAnimatorController = differentOverride;
                }
                else
                {
                    var nested = AssetDatabase.CreateFolder(folder, "Alternate");
                    Assert.AreEqual(folder + "/Alternate", AssetDatabase.GUIDToAssetPath(nested));
                    var differentBase = AnimatorController.CreateAnimatorControllerAtPath(folder + "/Alternate/Gate.controller");
                    differentBase.AddParameter("Open", AnimatorControllerParameterType.Trigger);
                    differentBase.AddParameter("Close", AnimatorControllerParameterType.Trigger);
                    differentBase.AddParameter("Enabled", AnimatorControllerParameterType.Bool);
                    var machine = differentBase.layers[0].stateMachine;
                    machine.defaultState = machine.AddState("Idle");
                    ConfigureOpen(machine.AddAnyStateTransition(machine.AddState("Opened")));
                    actor.runtimeAnimatorController = differentBase;
                }
                var swapped = Inspect(path);
                Assert.AreEqual(reply.actorKey, swapped.actorKey);
                Assert.AreEqual(reply.controller, swapped.controller);
                CollectionAssert.AreEqual(reply.triggers.Select(t => JsonUtility.ToJson(t)).ToArray(),
                    swapped.triggers.Select(t => JsonUtility.ToJson(t)).ToArray());
                Assert.AreEqual(reply.controllerChain.Length, swapped.controllerChain.Length);
                Assert.AreNotEqual(reply.controllerChain[0], swapped.controllerChain[0]);
                if (useOverride) Assert.AreEqual(reply.controllerChain[1], swapped.controllerChain[1]);
            }
            finally
            {
                actor.runtimeAnimatorController = original;
                if (differentOverride) Object.DestroyImmediate(differentOverride);
            }
            var restored = Inspect(path);
            Assert.AreEqual(reply.actorKey, restored.actorKey);
            CollectionAssert.AreEqual(reply.controllerChain, restored.controllerChain);
        });
    }

    [Test]
    public void LookupShowsNestedConditionalRoutesAndSkipsMutedTransitions()
    {
        var sub = controller.layers[0].stateMachine.AddStateMachine("Latch");
        var source = sub.AddState("Idle");
        var transition = source.AddTransition(sub.AddState("Closed"));
        transition.AddCondition(AnimatorConditionMode.If, 0, "Close");
        transition.AddCondition(AnimatorConditionMode.If, 0, "Enabled");
        transition.hasExitTime = true;
        transition.exitTime = 0.75f;
        transition.hasFixedDuration = true;
        transition.duration = 0.125f;
        var muted = source.AddTransition(sub.AddState("Unused"));
        muted.AddCondition(AnimatorConditionMode.If, 0, "Close");
        muted.mute = true;

        // Trigger conditions can also live on the edges *between* machines.
        // The inspector must describe the route without following a default
        // state or predicting which exit the Animator will ultimately choose.
        controller.AddParameter("Cycle", AnimatorControllerParameterType.Trigger);
        var root = controller.layers[0].stateMachine;
        var bolt = sub.AddStateMachine("Bolt");
        var locked = bolt.AddState("Locked");
        var enter = root.defaultState.AddTransition(sub);
        enter.AddCondition(AnimatorConditionMode.If, 0, "Cycle");
        enter.hasExitTime = false;
        var entry = sub.AddEntryTransition(bolt);
        entry.AddCondition(AnimatorConditionMode.If, 0, "Cycle");
        entry.AddCondition(AnimatorConditionMode.IfNot, 0, "Enabled");
        var leave = locked.AddExitTransition();
        leave.AddCondition(AnimatorConditionMode.If, 0, "Cycle");
        leave.hasExitTime = true;
        leave.exitTime = 0.625f;
        sub.AddStateMachineExitTransition(bolt).AddCondition(AnimatorConditionMode.If, 0, "Cycle");
        root.AddStateMachineTransition(sub, root.defaultState).AddCondition(AnimatorConditionMode.If, 0, "Cycle");

        WithActiveActor((_, path) => {
            var undo = Undo.GetCurrentGroup();
            bool dirty = EditorUtility.IsDirty(controller);
            var reply = Inspect(path);
            Assert.IsFalse(reply.truncated);
            var cycle = reply.triggers.Single(t => t.name == "Cycle");
            CollectionAssert.AreEquivalent(new[] {
                "Idle → Latch [state machine]",
                "Latch › Entry → Latch › Bolt [state machine]",
                "Latch › Bolt › Locked → Latch › Bolt › [Exit]",
                "Latch › Bolt › [Exit] → Latch › [Exit]",
                "Latch › [Exit] → Idle",
            }, cycle.transitions);
            Assert.AreEqual(cycle.transitions.Length, cycle.transitionRules.Length);
            Assert.AreEqual(cycle.transitions.Length, cycle.transitionBlends.Length);
            string KindFor(string route) => cycle.transitionBlends[Array.IndexOf(cycle.transitions, route)].kind;
            Assert.AreEqual("state", KindFor("Idle → Latch [state machine]"));
            Assert.AreEqual("machine", KindFor("Latch › Entry → Latch › Bolt [state machine]"));
            Assert.AreEqual("state", KindFor("Latch › Bolt › Locked → Latch › Bolt › [Exit]"));
            Assert.AreEqual("machine", KindFor("Latch › [Exit] → Idle"));
            string RuleFor(string route) => cycle.transitionRules[Array.IndexOf(cycle.transitions, route)];
            StringAssert.Contains("Entry decides the next state", RuleFor("Idle → Latch [state machine]"));
            StringAssert.Contains("Enabled = false", RuleFor("Latch › Entry → Latch › Bolt [state machine]"));
            StringAssert.Contains("Exit at 0.625 cycles", RuleFor("Latch › Bolt › Locked → Latch › Bolt › [Exit]"));
            StringAssert.Contains("Check outgoing routes", RuleFor("Latch › Bolt › [Exit] → Latch › [Exit]"));
            StringAssert.Contains("State machine route", RuleFor("Latch › [Exit] → Idle"));
            Assert.AreEqual(undo, Undo.GetCurrentGroup());
            Assert.AreEqual(dirty, EditorUtility.IsDirty(controller));
            Assert.AreSame(sub, enter.destinationStateMachine);
            Assert.AreSame(bolt, entry.destinationStateMachine);
            Assert.IsTrue(leave.isExit);
            CollectionAssert.AreEqual(new[] { "Latch › Idle → Latch › Closed" },
                reply.triggers.Single(t => t.name == "Close").transitions);
            var rule = reply.triggers.Single(t => t.name == "Close").transitionRules.Single();
            StringAssert.Contains("Exit at 0.75 cycles", rule);
            StringAssert.Contains("Blend 0.125 s", rule);
            StringAssert.Contains("Also requires Enabled = true", rule);
        });
    }

    [Test]
    public void LookupSeparatesAlternativeConditionsForTheSameDestination()
    {
        controller.AddParameter("Speed", AnimatorControllerParameterType.Float);
        var machine = controller.layers[0].stateMachine;
        var state = machine.AddState("Closing");
        machine.anyStateTransitions.Single().canTransitionToSelf = true;
        var muted = machine.defaultState.AddTransition(state);
        muted.AddCondition(AnimatorConditionMode.If, 0, "Close");
        muted.mute = true;
        foreach (bool enabled in new[] { false, true })
        {
            var t = machine.defaultState.AddTransition(state);
            t.hasExitTime = false;
            t.hasFixedDuration = false;
            t.duration = 0.25f;
            t.interruptionSource = enabled ? TransitionInterruptionSource.DestinationThenSource :
                TransitionInterruptionSource.SourceThenDestination;
            t.orderedInterruption = enabled;
            t.offset = enabled ? 0.625f : 0.125f;
            t.AddCondition(AnimatorConditionMode.If, 0, "Close");
            t.AddCondition(enabled ? AnimatorConditionMode.If : AnimatorConditionMode.IfNot, 0, "Enabled");
            t.AddCondition(AnimatorConditionMode.Greater, 2.5f, "Speed");
        }
        WithActiveActor((_, path) => {
            var before = Undo.GetCurrentGroup();
            var reply = Inspect(path);
            Assert.IsTrue(reply.triggers.Single(t => t.name == "Open").transitionBlends.Single().selfTransition);
            var choices = reply.triggers.Single(t => t.name == "Close");
            CollectionAssert.AreEqual(new[] { 2, 3 }, choices.transitionBlends.Select(b => b.slot));
            CollectionAssert.AreEqual(new[] { "sourceThenDestination", "destinationThenSource" },
                choices.transitionBlends.Select(b => b.source));
            CollectionAssert.AreEqual(new[] { false, true }, choices.transitionBlends.Select(b => b.ordered));
            CollectionAssert.AreEqual(new[] { "0.125", "0.625" }, choices.transitionBlends.Select(b => b.offset));
            CollectionAssert.AreEqual(new[] { "Idle → Closing", "Idle → Closing" }, choices.transitions);
            Assert.AreEqual(2, choices.transitionRules.Length);
            StringAssert.Contains("Enabled = false", choices.transitionRules[0]);
            StringAssert.Contains("Enabled = true", choices.transitionRules[1]);
            foreach (var rule in choices.transitionRules)
            {
                StringAssert.Contains("Blend 0.25 × source length", rule);
                StringAssert.Contains("Speed > 2.5", rule);
            }
            Assert.AreEqual(before, Undo.GetCurrentGroup());
        });
    }

    [Test]
    public void LookupRefusesUnsafePathsWrongSceneSessionAndUnsupportedArguments()
    {
        WithActiveActor((_, path) => {
            foreach (string bad in new[] { "/Gate", "C:/Secret", "Root/./Gate", "Root/../Gate", "Root//Gate",
                "Root/ Gate", "Root /Gate", "Root/Gate/", new string('x', 257), new string('é', 129) })
                Declines(bad, "", "hierarchy path");
            Declines(path.ToLowerInvariant(), "", "not found");
            Declines(path, ",'scenePath':'Assets/North Pier.unity'", "active scene");
            Declines(path, ",'editorEpoch':'expired'", "session changed");
            Declines(path, ",'save':true", "exact Animator");
            Declines(path, ",'scenePath':null", "exact Animator");
        });
    }

    [TestCase(true)]
    [TestCase(false)]
    public void LookupCountsInactiveDuplicatesAtEveryHierarchyLevel(bool duplicateRoot)
    {
        WithActiveActor((actor, path) => {
            var duplicate = new GameObject(duplicateRoot ? actor.transform.parent.name : "Gate");
            try
            {
                if (!duplicateRoot) duplicate.transform.SetParent(actor.transform.parent, false);
                duplicate.SetActive(false);
                Declines(path, "", "ambiguous");
            }
            finally { Object.DestroyImmediate(duplicate); }
        });
    }

    [Test]
    public void LookupDistinguishesMissingControllerMissingAnimatorAndAnEmptyTriggerList()
    {
        WithActiveActor((actor, path) => {
            actor.runtimeAnimatorController = null;
            Declines(path, "", "assign an Animator Controller");
            Declines(actor.transform.parent.name, "", "add an Animator");
            var empty = AnimatorController.CreateAnimatorControllerAtPath(folder + "/NoTriggers.controller");
            empty.AddParameter("Speed", AnimatorControllerParameterType.Float);
            actor.runtimeAnimatorController = empty;
            var result = Inspect(path);
            Assert.IsEmpty(result.triggers);
            Assert.IsFalse(result.truncated);
        });
    }

    [Test]
    public void LookupMarksUnsupportedNamesAndBoundedTriggerAndTransitionListsPartial()
    {
        controller.AddParameter("Not a cue token", AnimatorControllerParameterType.Trigger);
        WithActiveActor((_, path) => {
            var filtered = Inspect(path);
            Assert.IsTrue(filtered.truncated);
            Assert.AreEqual(2, filtered.triggers.Length);
            for (int i = 0; i < 65; i++)
                controller.AddParameter("Extra_" + i, AnimatorControllerParameterType.Trigger);
            var machine = controller.layers[0].stateMachine;
            for (int i = 0; i < 10; i++)
                machine.defaultState.AddTransition(machine.AddState("Close_" + i)).AddCondition(AnimatorConditionMode.If, 0, "Close");
            var result = Inspect(path);
            Assert.IsTrue(result.truncated);
            Assert.AreEqual(64, result.triggers.Length);
            Assert.AreEqual(8, result.triggers.Single(t => t.name == "Close").transitions.Length);
        });
    }
}
#endif
