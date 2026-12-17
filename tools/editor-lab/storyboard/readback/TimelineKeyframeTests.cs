#if UNITY_EDITOR
using System;
using System.IO;
using System.Linq;
using System.Reflection;
using NUnit.Framework;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.Playables;
using UnityEngine.SceneManagement;
using UnityEngine.Timeline;
using Object = UnityEngine.Object;

// Exercise the public command boundary in a marked test project. The fixture
// never opens, saves, rewires or plays the North Pier scene or its director.
public sealed class TimelineKeyframeTests
{
    const string North = "Assets/North Pier.unity";
    const string PierTimeline = "Assets/_Project/Cutscenes/MagsPierCues/MagsPierCues.playable";
    const float Epsilon = 0.0002f;
    const double Cut = 2, MoveStart = 1.5, End = 6, TimelineEnd = 20;
    static readonly float[] Times = { 0, 1, 1.5f, 2.75f, 3.75f, 4.5f };
    static readonly Vector3[] Points = {
        new Vector3(-3, 1, 5), new Vector3(-3, 1, 5), new Vector3(2, 4, -1),
        new Vector3(6, -2, 3), new Vector3(.5f, 2, 7), new Vector3(.5f, 2, 7)
    };

    // Offsets below are already in plan time. The second shot cuts at 2 s,
    // with 0.5 s of pre-roll. Its first authored pose holds through 2.5 s
    // and the last pose holds from 5.25 s until the next cut. The three
    // following shots share identical padded world keys for direct comparison.
    // The final two-key shot omits cameraInterpolation, as older plans do.
    const string Request = @"{
      ""save"":false, ""plan"":{
        ""version"":1,""name"":""@ID@"",""rootName"":""Cutscene_@ID@"",
        ""assetDir"":""Assets/@ID@"",""timelinePath"":""Assets/@ID@/@ID@.playable"",
        ""signalsDir"":""Assets/@ID@/Signals"",""duration"":20,
        ""shots"":[
          {""id"":""anchor"",""index"":0,""start"":0,""clipStart"":0,""end"":2,""blendIn"":0,
           ""camera"":{""space"":""subject"",""subject"":""Anchor_@ID@"",""fov"":55,""follow"":false,
             ""keys"":[{""t"":0,""offset"":[1,2,3]},{""t"":0.75,""offset"":[-2,0.5,4]},
                     {""t"":1.5,""offset"":[3,0,2]},{""t"":2,""offset"":[3,0,2]}]}},
          {""id"":""sweep"",""index"":1,""start"":2,""clipStart"":1.5,""end"":6,""blendIn"":0.5,
           ""camera"":{""space"":""world"",""fov"":43,""follow"":false,
             ""keys"":[{""t"":0,""offset"":[-3,1,5]},{""t"":1,""offset"":[-3,1,5]},
                     {""t"":1.5,""offset"":[2,4,-1]},{""t"":2.75,""offset"":[6,-2,3]},
                     {""t"":3.75,""offset"":[0.5,2,7]},{""t"":4.5,""offset"":[0.5,2,7]}]}},
          {""id"":""auto"",""index"":2,""start"":6,""clipStart"":6,""end"":10,""blendIn"":0,
           ""cameraInterpolation"":""auto"",""camera"":{""space"":""world"",""keys"":[
             {""t"":0,""offset"":[-2,5,1]},{""t"":1,""offset"":[-2,5,1]},
             {""t"":3,""offset"":[6,1,-7]},{""t"":4,""offset"":[6,1,-7]}]}},
          {""id"":""linear"",""index"":3,""start"":10,""clipStart"":10,""end"":14,""blendIn"":0,
           ""cameraInterpolation"":""linear"",""camera"":{""space"":""world"",""keys"":[
             {""t"":0,""offset"":[-2,5,1]},{""t"":1,""offset"":[-2,5,1]},
             {""t"":3,""offset"":[6,1,-7]},{""t"":4,""offset"":[6,1,-7]}]}},
          {""id"":""hold"",""index"":4,""start"":14,""clipStart"":14,""end"":18,""blendIn"":0,
           ""cameraInterpolation"":""hold"",""camera"":{""space"":""world"",""keys"":[
             {""t"":0,""offset"":[-2,5,1]},{""t"":1,""offset"":[-2,5,1]},
             {""t"":3,""offset"":[6,1,-7]},{""t"":4,""offset"":[6,1,-7]}]}},
          {""id"":""legacy"",""index"":5,""start"":18,""clipStart"":18,""end"":20,""blendIn"":0,
           ""camera"":{""space"":""world"",""keys"":[
             {""t"":0,""offset"":[-2,5,1]},{""t"":2,""offset"":[6,1,-7]}]}}
        ],""animations"":[],""audio"":[],""signals"":[],""fadeKeys"":[],""letterbox"":0
      }}";

    string id, folder, folderGuid, path, mode, beforeNorth, beforeTimeline;
    Object[] selection;
    Scene previous, scene;
    GameObject anchor, output, root;
    PlayableDirector director;
    TimelineAsset timeline;
    bool ownsScene, issued;
    int undoGroup;
    GameObject[] previousRoots;

    static string Digest(string file)
    {
        if (!File.Exists(file)) return null;
        using var hash = System.Security.Cryptography.SHA256.Create();
        using var bytes = File.OpenRead(file);
        return Convert.ToBase64String(hash.ComputeHash(bytes));
    }

    static object Build(string request, string command)
    {
        // The test asmdef has no bridge or Newtonsoft assembly reference.
        var type = AppDomain.CurrentDomain.GetAssemblies().Select(a =>
            a.GetType("Studio.AgentBridge.CutsceneCommands")).Single(t => t != null);
        var build = type.GetMethod(command, BindingFlags.Public | BindingFlags.Static);
        Assert.That(build, Is.Not.Null);
        var json = build.GetParameters().Single().ParameterType;
        var parse = json.GetMethod("Parse", new[] { typeof(string) });
        Assert.That(parse, Is.Not.Null);
        var args = parse.Invoke(null, new object[] { request });
        return build.Invoke(null, new[] { args });
    }

    [OneTimeSetUp]
    public void BuildIsolatedCameraPlan()
    {
        Assert.That(File.Exists(".mags-disposable") && File.Exists("Assets/Editor/PierLab.cs") &&
            File.Exists(North) && !File.Exists(".git") && !Directory.Exists(".git") &&
            !EditorApplication.isPlayingOrWillChangePlaymode &&
            (File.GetAttributes("Assets") & FileAttributes.ReparsePoint) == 0,
            "A marked North Pier EditMode lab is required.");
        previous = SceneManager.GetActiveScene();
        Assert.That(previous.IsValid() && previous.isLoaded && !EditorSceneManager.IsPreviewScene(previous), Is.True);
        selection = Selection.objects;
        previousRoots = previous.GetRootGameObjects();
        beforeNorth = Digest(North);
        beforeTimeline = Digest(PierTimeline);
        // Build calls SaveAssets. Abort before creating anything rather than
        // flushing another open asset's changes along with the new Timeline.
        Assert.That(Resources.FindObjectsOfTypeAll<Object>().Any(a =>
            a && EditorUtility.IsPersistent(a) && EditorUtility.IsDirty(a) &&
            AssetDatabase.GetAssetPath(a)?.StartsWith("Assets/", StringComparison.Ordinal) == true),
            Is.False, "A project asset was already dirty.");
        id = "MagsKeyframes_" + Guid.NewGuid().ToString("N");
        folder = "Assets/" + id;
        path = folder + "/" + id + ".playable";
        Assert.That(!Directory.Exists(folder) && !File.Exists(folder) && !File.Exists(folder + ".meta"), Is.True);
        folderGuid = AssetDatabase.CreateFolder("Assets", id);
        Assert.That(AssetDatabase.GUIDToAssetPath(folderGuid), Is.EqualTo(folder));

        // Unity refuses additive NewScene when the test runner already owns
        // an untitled scratch scene. In that case use its disposable roots
        // only, never save it, and leave any runner-owned objects untouched.
        if (string.IsNullOrEmpty(previous.path))
        {
            scene = previous;
        }
        else
        {
            Assert.That(previous.path, Is.EqualTo(North));
            Assert.That(previous.isDirty, Is.False);
            scene = EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Additive);
            ownsScene = true;
            Assert.That(SceneManager.SetActiveScene(scene), Is.True);
        }
        Assert.That(scene.path, Is.Empty);
        Assert.That(scene.GetRootGameObjects().Any(g => g.name == "Cutscene_" + id ||
            g.name == "Anchor_" + id || g.name == "Output_" + id), Is.False);
        anchor = new GameObject("Anchor_" + id);
        anchor.transform.position = new Vector3(10, 2, -5);
        anchor.transform.rotation = Quaternion.Euler(0, 90, 0);
        output = new GameObject("Output_" + id, typeof(Camera));
        output.tag = "MainCamera";
        output.GetComponent<Camera>().enabled = false;
        Assert.That(anchor.scene == scene && output.scene == scene, Is.True);
        // A runner may supply its own tagged camera. The builder searches
        // roots in order. A fixture-owned first root prevents any fallback
        // to the runner's camera, even when Cinemachine is installed.
        output.transform.SetAsFirstSibling();
        Assert.That(scene.GetRootGameObjects().First(), Is.EqualTo(output));
        Undo.IncrementCurrentGroup();
        undoGroup = Undo.GetCurrentGroup();
        issued = true;
        var result = Build(Request.Replace("@ID@", id), "BuildCurves");
        var item = result.GetType().GetProperty("Item", new[] { typeof(string) });
        string Field(string key) => item.GetValue(result, new object[] { key }).ToString();
        Assert.That(Field("timeline"), Is.EqualTo(path));
        Assert.That(bool.Parse(Field("saved")), Is.False);
        mode = Field("cameraMode");
        Assert.That(mode, Is.EqualTo("cameras").Or.EqualTo("cinemachine"));
        root = scene.GetRootGameObjects().Single(g => g.name == "Cutscene_" + id);
        director = root.GetComponent<PlayableDirector>();
        timeline = AssetDatabase.LoadAssetAtPath<TimelineAsset>(path);
        Assert.That(File.Exists(path) && timeline && director, Is.True);
        Assert.That(director.playableAsset, Is.EqualTo(timeline));
        Assert.That(director.playOnAwake, Is.False);
        Assert.That(director.extrapolationMode, Is.EqualTo(DirectorWrapMode.None));
        Assert.That(timeline.duration, Is.EqualTo(TimelineEnd).Within(0.00001));
    }

    Transform Rig(string shot) => root.transform.Find("Cameras/Shot_" + shot + "/Rig");

    [TestCase("unbound camera")]
    [TestCase("wrong time")]
    [TestCase("disabled camera")]
    [TestCase("redirected move")]
    [TestCase("disabled move")]
    public void VerifiedPreviewsCannotUseAnUnrelatedCamera(string change)
    {
        var preview = AppDomain.CurrentDomain.GetAssemblies().Select(a => a.GetType("Studio.AgentBridge.CutscenePreview"))
            .Single(t => t != null).GetMethod("RequireShot", BindingFlags.NonPublic | BindingFlags.Static);
        Assert.NotNull(preview);
        double time = 3;
        Camera Check() => (Camera)preview.Invoke(null, new object[] { director, "sweep", time });
        var expected = mode == "cameras" ? Rig("sweep").GetComponent<Camera>() : output.GetComponent<Camera>();
        var shotTrack = timeline.GetOutputTracks().Single(t => t.name == (mode == "cameras" ? "Shot sweep" : "Shots"));
        var move = timeline.GetOutputTracks().Single(t => t.name == "Move sweep");
        var shotBinding = director.GetGenericBinding(shotTrack);
        var moveBinding = director.GetGenericBinding(move);
        var mover = (Animator)moveBinding;
        bool moving = mover.enabled;
        bool enabled = expected.enabled;
        try
        {
            if (mode == "cinemachine") expected.enabled = true;
            Assert.AreSame(expected, Check());
            if (change == "wrong time") time = 0.5;
            if (change == "unbound camera") director.ClearGenericBinding(shotTrack);
            if (change == "redirected move")
                director.SetGenericBinding(move, Rig("anchor").parent.GetComponent<Animator>());
            if (change == "disabled camera") expected.enabled = false;
            if (change == "disabled move") mover.enabled = false;
            var error = Assert.Throws<TargetInvocationException>(() => Check());
            Assert.AreEqual("CliException", error.InnerException.GetType().Name);
        }
        finally
        {
            // SetUp creates one real Timeline for this entire fixture.
            director.SetGenericBinding(shotTrack, shotBinding);
            director.SetGenericBinding(move, moveBinding);
            mover.enabled = moving;
            expected.enabled = enabled;
        }
        Assert.AreSame(shotBinding, director.GetGenericBinding(shotTrack));
        Assert.AreSame(moveBinding, director.GetGenericBinding(move));
    }

    static void At(Vector3 actual, Vector3 expected, double time)
    {
        Assert.That(Vector3.Distance(actual, expected), Is.LessThan(Epsilon),
            $"At {time:F4}s expected {expected:F4} but sampled {actual:F4}");
    }

    [Test]
    public void PersistedMoveUsesRigChildBindingsAndEveryPaddedLocalKey()
    {
        var moves = timeline.GetOutputTracks().OfType<AnimationTrack>().ToArray();
        Assert.That(moves.Length, Is.EqualTo(6));
        var track = moves.Single(t => t.name == "Move sweep");
        var anim = Rig("sweep").parent.GetComponent<Animator>();
        Assert.That(anim, Is.Not.Null);
        Assert.That(director.GetGenericBinding(track), Is.EqualTo(anim));
        var move = track.GetClips().Single();
        Assert.That(move.start, Is.EqualTo(MoveStart).Within(0.00001));
        Assert.That(move.duration, Is.EqualTo(End - MoveStart).Within(0.00001));
        Assert.That(move.clipIn, Is.Zero);
        Assert.That(move.timeScale, Is.EqualTo(1));
        var playable = (AnimationPlayableAsset)move.asset;
        Assert.That(playable.removeStartOffset, Is.False);
        var clip = playable.clip;
        Assert.That(AssetDatabase.GetAssetPath(clip), Is.EqualTo(path));
        Assert.That(AssetDatabase.IsSubAsset(clip), Is.True);
        Assert.That(clip.length, Is.EqualTo(End - MoveStart).Within(Epsilon));
        var bindings = AnimationUtility.GetCurveBindings(clip)
            .Where(b => b.propertyName.Contains("Position")).ToArray();
        Assert.That(bindings.Length, Is.EqualTo(3));
        for (int axis = 0; axis < 3; ++axis)
        {
            var binding = bindings.Single(b => b.propertyName == "m_LocalPosition." + "xyz"[axis]);
            Assert.That(binding.path, Is.EqualTo("Rig"));
            Assert.That(binding.type, Is.EqualTo(typeof(Transform)));
            var curve = AnimationUtility.GetEditorCurve(clip, binding);
            var keys = curve.keys;
            Assert.That(keys.Length, Is.EqualTo(Times.Length));
            for (int i = 0; i < Times.Length; i++)
            {
                Assert.That(keys[i].time, Is.EqualTo(Times[i]).Within(Epsilon));
                Assert.That(keys[i].value, Is.EqualTo(Points[i][axis]).Within(Epsilon));
            }
            foreach (float t in new[] { 0.25f, 0.5f, 0.875f })
                Assert.That(curve.Evaluate(t), Is.EqualTo(Points[0][axis]).Within(Epsilon));
            foreach (float t in new[] { 3.875f, 4.25f, 4.5f })
                Assert.That(curve.Evaluate(t), Is.EqualTo(Points[5][axis]).Within(Epsilon));
        }
    }

    void Sample(double time)
    {
        director.time = time;
        director.Evaluate();
        Assert.That(director.time, Is.EqualTo(time).Within(0.00001));
    }

    [Test]
    public void DirectorSamplesAuthoredWorldKeysHoldsAndReverseSeeks()
    {
        director.RebuildGraph();
        var rig = Rig("sweep");
        Sample(Cut);
        // Sample both holds before the next camera takes over.
        foreach (var entry in new[] { (2.125, 0), (2.5, 1), (3.0, 2), (4.25, 3),
            (5.25, 4), (5.75, 5), (End - 1.0 / 60, 5), (3.0, 2), (2.25, 0) })
        {
            Sample(entry.Item1);
            Assert.That(rig.gameObject.activeInHierarchy, Is.True);
            At(rig.position, Points[entry.Item2], entry.Item1);
        }
    }

    [Test]
    public void SubjectOffsetsRespectYawAndPlainCameraActivationStartsAtTheCut()
    {
        director.RebuildGraph();
        var first = Rig("anchor");
        var second = Rig("sweep");
        Sample(0);
        Sample(0.75);
        At(first.position, new Vector3(14, 2.5f, -3), 0.75);
        Sample(1.5);
        At(first.position, new Vector3(12, 2, -8), 1.5);
        Sample(1.875);
        At(first.position, new Vector3(12, 2, -8), 1.875);
        if (mode == "cameras")
        {
            var track = timeline.GetOutputTracks().OfType<ActivationTrack>().Single(t => t.name == "Shot sweep");
            Assert.That(director.GetGenericBinding(track), Is.EqualTo(second.parent.gameObject));
            Assert.That(track.GetClips().Single().start, Is.EqualTo(Cut).Within(0.00001));
            Assert.That(first.GetComponent<Camera>().isActiveAndEnabled, Is.True);
            Assert.That(second.GetComponent<Camera>().isActiveAndEnabled, Is.False);
            Sample(Cut + 1.0 / 60);
            Assert.That(first.GetComponent<Camera>().isActiveAndEnabled, Is.False);
            Assert.That(second.GetComponent<Camera>().isActiveAndEnabled, Is.True);
        }
        else
        {
            var shots = timeline.GetOutputTracks().Single(t => t.GetType().Name == "CinemachineTrack");
            var sweep = shots.GetClips().Single(c => c.displayName == "sweep");
            Assert.That(sweep.start, Is.EqualTo(MoveStart).Within(0.00001));
        }
    }

    [TestCase("auto", 6)]
    [TestCase("linear", 10)]
    [TestCase("hold", 14)]
    [TestCase("legacy", 18)]
    public void PositionCurvesAndDirectorAgreeBetweenKeysAndAcrossPadding(string shot, int start)
    {
        var track = timeline.GetOutputTracks().OfType<AnimationTrack>().Single(t => t.name == "Move " + shot);
        var move = track.GetClips().Single();
        Assert.That(move.start, Is.EqualTo(start).Within(0.00001));
        bool legacy = shot == "legacy";
        var clip = ((AnimationPlayableAsset)move.asset).clip;
        Assert.That(AssetDatabase.GetAssetPath(clip), Is.EqualTo(path));
        var a = new Vector3(-2, 5, 1);
        var b = new Vector3(6, 1, -7);
        Vector3 Expected(float t)
        {
            float u = Mathf.Clamp01((t - (legacy ? 0 : 1)) / 2f);
            // The padded Auto segment has stationary endpoints, just like
            // the original two-key easing. A midpoint alone misses Linear.
            if (shot == "hold") u = t < 3 ? 0 : 1;
            else if (shot != "linear") u = u * u * (3 - 2 * u);
            return Vector3.Lerp(a, b, u);
        }
        var times = legacy ? new[] { 0f, 2f } : new[] { 0f, 1f, 3f, 4f };
        var samples = legacy ? new[] { .5f, 1f, 1.5f, 1.875f, .5f } :
            new[] { .25f, .875f, 1.5f, 2f, 2.5f, 2.9375f, 3.0625f, 3.75f, 1.5f };
        var bindings = AnimationUtility.GetCurveBindings(clip);
        for (int axis = 0; axis < 3; axis++)
        {
            var binding = bindings.Single(bnd => bnd.path == "Rig" && bnd.type == typeof(Transform)
                && bnd.propertyName == "m_LocalPosition." + "xyz"[axis]);
            var curve = AnimationUtility.GetEditorCurve(clip, binding);
            CollectionAssert.AreEqual(times, curve.keys.Select(k => k.time).ToArray());
            foreach (float t in times.Concat(samples))
                Assert.That(curve.Evaluate(t), Is.EqualTo(Expected(t)[axis]).Within(Epsilon),
                    $"{shot} curve {axis} at local time {t}");
        }

        director.RebuildGraph();
        var rig = Rig(shot);
        Sample(start);
        foreach (float t in samples)
        {
            Sample(start + t);
            Assert.That(rig.gameObject.activeInHierarchy, Is.True);
            At(rig.position, Expected(t), start + t);
        }
    }

    [Test]
    public void InvalidOrDefaultOnlyCurveRequestsCannotReplaceTheExistingRig()
    {
        var before = Digest(path);
        var guid = AssetDatabase.AssetPathToGUID(path);
        var original = scene.GetRootGameObjects();
        var dirty = scene.isDirty;
        int group = Undo.GetCurrentGroup();
        string valid = Request.Replace("@ID@", id);
        void Refused(string input, string command)
        {
            Assert.That(input, Is.Not.EqualTo(valid), "Refusing to rebuild with an unmodified positive fixture.");
            var error = Assert.Throws<TargetInvocationException>(() => Build(input, command));
            Assert.That(error.InnerException.GetType().Name, Is.EqualTo("CliException"));
            StringAssert.Contains("cameraInterpolation", error.InnerException.Message);
            Assert.That(root && director && timeline && director.playableAsset == timeline, Is.True);
            CollectionAssert.AreEqual(original, scene.GetRootGameObjects());
            Assert.That(scene.isDirty, Is.EqualTo(dirty));
            Assert.That(Undo.GetCurrentGroup(), Is.EqualTo(group));
            Assert.That(AssetDatabase.AssetPathToGUID(path), Is.EqualTo(guid));
            Assert.That(Digest(path), Is.EqualTo(before));
        }
        // An invalid *last* shot cannot bypass preflight just because an
        // earlier shot already requested Linear or Hold.
        const string last = "\"id\":\"legacy\"";
        foreach (string value in new[] { "\"ease\"", "\"Linear\"", "\"\"", "null", "1", "true", "[]", "{}" })
        {
            string input = valid.Replace(last, last + ",\"cameraInterpolation\":" + value);
            Refused(input, "BuildCurves");
            Refused(input, "Build");
        }
        const string motion = "\"cameraInterpolation\":\"hold\",\"camera\":{";
        Refused(valid.Replace(motion, motion + "\"follow\":true,"), "BuildCurves");
        Refused(valid.Replace(motion + "\"space\":\"world\",\"keys\":",
            motion + "\"space\":\"world\",\"keys\":[],\"ignored\":"), "BuildCurves");
        const string field = "\"cameraInterpolation\":";
        Refused(valid.Replace(field + "\"linear\"", field + "\"auto\"")
            .Replace(field + "\"hold\"", field + "\"auto\""), "BuildCurves");
    }

    [OneTimeTearDown]
    public void RemoveOnlyOwnedOutputs()
    {
        if (selection == null) return;
        try
        {
            if (director) director.Stop();
            if (issued && !root && scene.IsValid() && scene.isLoaded && !string.IsNullOrEmpty(id))
                root = scene.GetRootGameObjects().SingleOrDefault(g => g.name == "Cutscene_" + id);
            foreach (GameObject owned in new[] { root, anchor, output })
            {
                if (!owned || owned.scene != scene || !owned.name.EndsWith(id, StringComparison.Ordinal)) continue;
                Undo.ClearUndo(owned);
                Object.DestroyImmediate(owned);
            }
            if (issued && Undo.GetCurrentGroup() == undoGroup) Undo.IncrementCurrentGroup();
            if (ownsScene && scene.IsValid() && scene.isLoaded)
            {
                SceneManager.SetActiveScene(previous);
                Assert.That(EditorSceneManager.CloseScene(scene, true), Is.True);
            }
        }
        finally
        {
            Selection.objects = selection;
            if (!string.IsNullOrEmpty(folderGuid) && AssetDatabase.GUIDToAssetPath(folderGuid) == folder)
            {
                Assert.That((File.GetAttributes(folder) & FileAttributes.ReparsePoint) == 0, Is.True);
                string[] allowed = { path, path + ".meta", folder + "/Signals", folder + "/Signals.meta" };
                foreach (string entry in Directory.GetFileSystemEntries(folder))
                    Assert.That(allowed.Contains(entry.Replace('\\','/')) &&
                        (File.GetAttributes(entry) & FileAttributes.ReparsePoint) == 0, Is.True,
                        "Unexpected output in test folder. Refusing recursive cleanup.");
                if (Directory.Exists(folder + "/Signals"))
                    Assert.That(Directory.GetFileSystemEntries(folder + "/Signals"), Is.Empty);
                Assert.That(AssetDatabase.DeleteAsset(folder), Is.True);
            }
            Assert.That(SceneManager.GetActiveScene(), Is.EqualTo(previous));
            CollectionAssert.AreEqual(previousRoots, previous.GetRootGameObjects());
            Assert.That(Digest(North), Is.EqualTo(beforeNorth));
            Assert.That(Digest(PierTimeline), Is.EqualTo(beforeTimeline));
        }
    }
}
#endif
