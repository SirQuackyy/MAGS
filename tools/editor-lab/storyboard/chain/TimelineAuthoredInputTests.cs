#if UNITY_EDITOR
using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using NUnit.Framework;
using UnityEditor;
using UnityEditor.Animations;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.Playables;
using UnityEngine.SceneManagement;
using UnityEngine.Timeline;
using Object = UnityEngine.Object;

// Install only for the authored-input chain in an isolated Pier Timeline lab.
// The input is the Rust planner's result for story_camera.py's actual saved TOML.
// The other readback suites neither install this file nor require its input.
public sealed class TimelineAuthoredInputTests
{
    const string Input = "Library/MagsCameraPlan.json";
    const string North = "Assets/North Pier.unity";
    const string Existing = "Assets/_Project/Cutscenes/MagsPierCues/MagsPierCues.playable";

    // Fail closed on the entire request, including save, scene, source paths,
    // the two untouched shots and every cue. Never run this expected value.
    const string Expected = @"{'save':false,'plan':{
      'version':1,'name':'pier-lights','title':'Pier lights','scene':null,
      'duration':9.4,'letterbox':0.0,'fadeKeys':[],'warnings':[],
      'rootName':'Cutscene_pier-lights','assetDir':'Assets/_Project/Cutscenes/pier-lights',
      'timelinePath':'Assets/_Project/Cutscenes/pier-lights/pier-lights.playable',
      'signalsDir':'Assets/_Project/Cutscenes/pier-lights/Signals',
      'shots':[
        {'id':'approach','index':0,'start':0.0,'end':2.4,'clipStart':0.0,'blendIn':0.0,
         'description':'Establish the pier and hold on the unlit beacon.',
         'camera':{'preset':'wide','fov':50.0,'space':'subject','subject':'Pier Lantern',
          'lookAt':null,'lookHeight':1.0,'lookForward':false,'follow':false,'keys':[
           {'t':0.0,'offset':[0.0,2.5,10.0]},{'t':1.233,'offset':[0.1,2.4,10.1]},
           {'t':2.4,'offset':[0.0,2.5,10.0]}]}},
        {'id':'beacon','index':1,'start':2.4,'end':7.4,'clipStart':2.0,'blendIn':0.4,
         'description':'Hold on the warm light after the bell.',
         'camera':{'preset':'close','fov':30.0,'space':'subject','subject':'Pier Lantern',
          'lookAt':null,'lookHeight':1.55,'lookForward':false,'follow':false,'keys':[
           {'t':0.0,'offset':[0.0,1.6,1.4]},{'t':5.4,'offset':[0.0,1.6,1.4]}]}},
        {'id':'return','index':2,'start':7.4,'end':9.4,'clipStart':7.4,'blendIn':0.0,
         'description':'Follow the player back to the pier.',
         'camera':{'preset':'tracking','fov':45.0,'space':'subject','subject':'Player',
          'lookAt':null,'lookHeight':1.2,'lookForward':false,'follow':true,'keys':[
           {'t':0.0,'offset':[-1.2,1.8,-4.0]},{'t':2.0,'offset':[-1.2,1.8,-4.0]}]}}],
      'audio':[
        {'time':2.517,'path':'Assets/Cue.wav','line':'beacon_lit','shot':'beacon'},
        {'time':5.4,'path':'Assets/Missing.wav','line':'second_bell','shot':'beacon'}],
      'animations':[{'time':3.3,'target':'Lamp','clip':'Assets/Pulse.anim','duration':1.3,'shot':'beacon'}],
      'signals':[
        {'time':2.517,'name':'Light','kind':'signal','target':null,'trigger':null,'shot':'beacon'},
        {'time':2.517,'name':'Line.beacon_lit','kind':'line','target':null,'trigger':null,'shot':'beacon'},
        {'time':4.8,'name':'Lamp.Dim','kind':'trigger','target':'Lamp','trigger':'Dim','shot':'beacon'},
        {'time':5.4,'name':'Line.second_bell','kind':'line','target':null,'trigger':null,'shot':'beacon'}]}}";

    // The lab asmdef references Unity.Timeline, not the bridge or Newtonsoft.
    static object CheckedRequest(Type json, string input, string id)
    {
        var settingsType = json.Assembly.GetType("Newtonsoft.Json.Linq.JsonLoadSettings", true);
        var settings = Activator.CreateInstance(settingsType);
        var duplicate = settingsType.GetProperty("DuplicatePropertyNameHandling");
        duplicate.SetValue(settings, Enum.Parse(duplicate.PropertyType, "Error"));
        var parse = json.GetMethod("Parse", new[] { typeof(string), settingsType });
        object Parse(string data) => parse.Invoke(null, new[] { data, settings });
        var request = Parse(input);
        var token = json.Assembly.GetType("Newtonsoft.Json.Linq.JToken", true);
        var equal = token.GetMethod("DeepEquals", new[] { token, token });
        Assert.That((bool)equal.Invoke(null, new[] { request, Parse(Expected) }), Is.True,
            "Expected only the complete saved pier-lights replay plan with save disabled.");
        var item = json.GetProperty("Item", new[] { typeof(string) });
        var plan = item.GetValue(request, new object[] { "plan" });
        var value = json.Assembly.GetType("Newtonsoft.Json.Linq.JValue", true);
        void Set(string field, string text) =>
            item.SetValue(plan, Activator.CreateInstance(value, new object[] { text }), new object[] { field });
        Set("name", id);
        Set("rootName", "Cutscene_" + id);
        Set("assetDir", "Assets/" + id);
        Set("timelinePath", "Assets/" + id + "/" + id + ".playable");
        Set("signalsDir", "Assets/" + id + "/Signals");
        return request;
    }

    static bool Unlinked(string path) => (File.GetAttributes(path) & FileAttributes.ReparsePoint) == 0;

    static void RemoveAssets(string folder, string guid, string timeline)
    {
        Assert.That(AssetDatabase.GUIDToAssetPath(guid), Is.EqualTo(folder));
        Assert.That(Unlinked(folder), Is.True);
        string signals = folder + "/Signals";
        string[] allowed = { timeline, folder + "/Lamp.controller", signals };
        foreach (string entry in Directory.GetFileSystemEntries(folder).Select(p => p.Replace('\\', '/')))
            Assert.That(Unlinked(entry) && (entry == signals ? Directory.Exists(entry) : File.Exists(entry)) &&
                allowed.Any(a => entry == a || entry == a + ".meta"),
                "Unexpected entry in test output. Refusing cleanup.");
        if (Directory.Exists(signals))
        {
            string[] names = { "Light", "Line.beacon_lit", "Lamp.Dim", "Line.second_bell" };
            foreach (string entry in Directory.GetFileSystemEntries(signals).Select(p => p.Replace('\\', '/')))
                Assert.That(File.Exists(entry) && Unlinked(entry) && names.Any(n => entry == signals + "/" + n + ".signal" ||
                    entry == signals + "/" + n + ".signal.meta"), "Unexpected signal output.");
        }
        Assert.That(AssetDatabase.DeleteAsset(folder), Is.True);
    }

    [Test]
    public void SavedCameraPlanDrivesActualRigAndExactLampBinding()
    {
        Assert.That(File.Exists(".mags-disposable") && File.Exists(".mags-timeline-issued") &&
            File.Exists("Assets/Editor/PierLab.cs") && File.Exists(North) && File.Exists(Existing) &&
            !File.Exists(".git") && !Directory.Exists(".git") && !EditorApplication.isPlayingOrWillChangePlaymode &&
            Unlinked("Assets") && Unlinked("Library") && File.Exists(Input) && Unlinked(Input) &&
            new FileInfo(Input).Length <= 16384, "Missing isolated Pier authored-input lab.");
        var command = AppDomain.CurrentDomain.GetAssemblies().Select(a =>
            a.GetType("Studio.AgentBridge.CutsceneCommands")).Single(t => t != null);
        var build = command.GetMethod("Build", BindingFlags.Public | BindingFlags.Static);
        var id = "MagsChain_" + Guid.NewGuid().ToString("N");
        string folder = "Assets/" + id, path = folder + "/" + id + ".playable", rootName = "Cutscene_" + id;
        var input = File.ReadAllText(Input);
        var request = CheckedRequest(build.GetParameters().Single().ParameterType, input, id);
        Assert.That(!Directory.Exists(folder) && !File.Exists(folder) && !File.Exists(folder + ".meta"));
        // These references are intentionally unresolved in this lab. Do not
        // import unknown media or bind animation from a namesake project file.
        foreach (var clip in new[] { "Assets/Pulse.anim", "Assets/Cue.wav", "Assets/Missing.wav" })
            Assert.That(!File.Exists(clip) && !Directory.Exists(clip) && !File.Exists(clip + ".meta") &&
                !AssetDatabase.LoadMainAssetAtPath(clip), "Unexpected fixture media.");
        var previous = SceneManager.GetActiveScene();
        Assert.That(previous.IsValid() && previous.isLoaded && !EditorSceneManager.IsPreviewScene(previous) &&
            (string.IsNullOrEmpty(previous.path) || (previous.path == North && !previous.isDirty)));
        // Build calls SaveAssets. Refuse to flush pre-existing dirty project assets.
        Assert.That(Resources.FindObjectsOfTypeAll<Object>().Any(a =>
            a && EditorUtility.IsPersistent(a) && EditorUtility.IsDirty(a) &&
            AssetDatabase.GetAssetPath(a)?.StartsWith("Assets/", StringComparison.Ordinal) == true), Is.False);
        var roots = previous.GetRootGameObjects();
        var selection = Selection.objects;
        var northBytes = File.ReadAllBytes(North);
        var timelineBytes = File.ReadAllBytes(Existing);
        var owned = new List<GameObject>();
        Scene scene = previous;
        string guid = null;
        int group = -1;
        PlayableDirector director = null;
        try
        {
            // An untitled test-runner scene blocks additive NewScene. In that
            // case reserve fresh, unambiguous roots only in its scratch scene.
            if (previous.path == North)
            {
                scene = EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Additive);
                Assert.That(SceneManager.SetActiveScene(scene), Is.True);
            }
            Assert.That(scene.path, Is.Empty);
            string[] names = { rootName, id, "Pier Lantern", "Lamp", "Player" };
            Assert.That(scene.GetRootGameObjects().Any(o => names.Contains(o.name)), Is.False);
            guid = AssetDatabase.CreateFolder("Assets", id);
            Assert.That(AssetDatabase.GUIDToAssetPath(guid), Is.EqualTo(folder));
            GameObject Node(string name)
            {
                var node = new GameObject(name);
                owned.Add(node);
                Assert.That(node.scene, Is.EqualTo(scene));
                return node;
            }
            var output = Node(id);
            output.tag = "MainCamera";
            output.AddComponent<Camera>().enabled = false;
            output.transform.SetAsFirstSibling();
            Assert.That(scene.GetRootGameObjects().First(), Is.EqualTo(output));
            Node("Pier Lantern").transform.position = new Vector3(5, 1, -2);
            Node("Player");
            Undo.IncrementCurrentGroup();
            group = Undo.GetCurrentGroup();
            var lamp = Node("Lamp").AddComponent<Animator>();
            var controller = AnimatorController.CreateAnimatorControllerAtPath(folder + "/Lamp.controller");
            controller.AddParameter("Dim", AnimatorControllerParameterType.Trigger);
            controller.layers[0].stateMachine.AddState("Idle");
            lamp.runtimeAnimatorController = controller;

            var result = build.Invoke(null, new[] { request });
            var item = result.GetType().GetProperty("Item", new[] { typeof(string) });
            string Field(string key) => item.GetValue(result, new object[] { key }).ToString();
            Assert.That(Field("timeline"), Is.EqualTo(path));
            Assert.That(Field("scene"), Is.Empty);
            Assert.That(bool.Parse(Field("saved")), Is.False);
            Assert.That(Field("triggersWired"), Is.EqualTo("1"));
            var root = scene.GetRootGameObjects().Single(o => o.name == rootName);
            director = root.GetComponent<PlayableDirector>();
            var timeline = AssetDatabase.LoadAssetAtPath<TimelineAsset>(path);
            Assert.That(timeline && director && director.playableAsset == timeline);
            VerifyCamera(timeline, director);
            VerifyLamp(timeline, director, lamp, folder);
        }
        finally
        {
            if (director) director.Stop();
            if (group >= 0 && scene.IsValid() && scene.isLoaded)
            {
                var root = scene.GetRootGameObjects().SingleOrDefault(o => o.name == rootName);
                if (root) owned.Add(root);
            }
            owned.Reverse();
            foreach (var obj in owned)
                if (obj && obj.scene == scene)
                {
                    Undo.ClearUndo(obj);
                    Object.DestroyImmediate(obj);
                }
            if (Undo.GetCurrentGroup() == group) Undo.IncrementCurrentGroup();
            if (scene != previous && scene.IsValid() && scene.isLoaded)
            {
                SceneManager.SetActiveScene(previous);
                Assert.That(EditorSceneManager.CloseScene(scene, true));
            }
            Selection.objects = selection;
            if (!string.IsNullOrEmpty(guid)) RemoveAssets(folder, guid, path);
            Assert.That(SceneManager.GetActiveScene(), Is.EqualTo(previous));
            CollectionAssert.AreEqual(roots, previous.GetRootGameObjects());
            CollectionAssert.AreEqual(northBytes, File.ReadAllBytes(North));
            CollectionAssert.AreEqual(timelineBytes, File.ReadAllBytes(Existing));
            Assert.That(File.ReadAllText(Input), Is.EqualTo(input));
        }
    }

    static void VerifyCamera(TimelineAsset timeline, PlayableDirector director)
    {
        var track = timeline.GetOutputTracks().OfType<AnimationTrack>().Single(t => t.name == "Move approach");
        var rig = director.transform.Find("Cameras/Shot_approach/Rig");
        Assert.That(rig && rig.parent.GetComponent<Animator>());
        Assert.That(director.GetGenericBinding(track), Is.EqualTo(rig.parent.GetComponent<Animator>()));
        var move = track.GetClips().Single();
        Assert.That(move.start, Is.Zero);
        Assert.That(move.duration, Is.EqualTo(2.4).Within(.00001));
        var clip = ((AnimationPlayableAsset)move.asset).clip;
        Assert.That(AssetDatabase.GetAssetPath(clip), Is.EqualTo(AssetDatabase.GetAssetPath(timeline)));
        Assert.That(AssetDatabase.IsSubAsset(clip), Is.True);
        // The fixture translates the subject by (5, 1, -2). The independently
        // expected world-space positions must include that translation once.
        var edge = new Vector3(5, 3.5f, 8);
        var middle = new Vector3(5.1f, 3.4f, 8.1f);
        var bindings = AnimationUtility.GetCurveBindings(clip);
        for (int axis = 0; axis < 3; ++axis)
        {
            var binding = bindings.Single(b => b.type == typeof(Transform) && b.path == "Rig" &&
                b.propertyName == "m_LocalPosition." + "xyz"[axis]);
            var keys = AnimationUtility.GetEditorCurve(clip, binding).keys;
            Assert.That(keys.Length, Is.EqualTo(3));
            var values = new[] { edge, middle, edge };
            var times = new[] { 0f, 1.233f, 2.4f };
            for (int i = 0; i < 3; i++)
            {
                Assert.That(keys[i].time, Is.EqualTo(times[i]).Within(.00001f));
                Assert.That(keys[i].value, Is.EqualTo(values[i][axis]).Within(.0001f));
            }
        }
        director.RebuildGraph();
        director.time = 0;
        director.Evaluate();
        Assert.That(Vector3.Distance(rig.position, edge), Is.LessThan(.0002f));
        director.time = 1.233;
        director.Evaluate();
        Assert.That(director.time, Is.EqualTo(1.233).Within(.00001));
        Assert.That(Vector3.Distance(rig.position, middle), Is.LessThan(.0002f));
    }

    static void VerifyLamp(TimelineAsset timeline, PlayableDirector director, Animator lamp, string folder)
    {
        var track = timeline.GetOutputTracks().OfType<SignalTrack>().Single();
        var receiver = director.GetComponent<SignalReceiver>();
        Assert.That(director.GetGenericBinding(track), Is.EqualTo(receiver));
        var marker = track.GetMarkers().OfType<SignalEmitter>().Single(m =>
            AssetDatabase.GetAssetPath(m.asset) == folder + "/Signals/Lamp.Dim.signal");
        Assert.That(marker.time, Is.EqualTo(4.8).Within(.00001));
        var reaction = receiver.GetReaction(marker.asset);
        Assert.That(reaction.GetPersistentEventCount(), Is.EqualTo(1));
        Assert.That(reaction.GetPersistentTarget(0), Is.EqualTo(lamp));
        Assert.That(reaction.GetPersistentMethodName(0), Is.EqualTo(nameof(Animator.SetTrigger)));
        Assert.That(reaction.GetPersistentListenerState(0), Is.Not.EqualTo(UnityEngine.Events.UnityEventCallState.Off));
        int index = Enumerable.Range(0, receiver.Count()).Single(i => receiver.GetSignalAssetAtIndex(i) == marker.asset);
        using var serialized = new SerializedObject(receiver);
        var call = serialized.FindProperty($"m_Events.m_Events.Array.data[{index}].m_PersistentCalls.m_Calls.Array.data[0]");
        Assert.That(call.FindPropertyRelative("m_Arguments.m_StringArgument").stringValue, Is.EqualTo("Dim"));
    }
}
#endif
