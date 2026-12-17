#if UNITY_EDITOR
using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using NUnit.Framework;
using Unity.Cinemachine;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.Playables;
using UnityEngine.SceneManagement;
using UnityEngine.Timeline;

// Only install in the marked two-shot lab after saving MagsPierProof.
// The tests open the saved scene additively if Unity Test Runner unloaded it.
public sealed class TimelineBlendTests
{
    const string PathInProject = "Assets/North Pier.unity";
    const string Name = "Cutscene_MagsPierProof";
    Scene scene;
    bool opened;
    PlayableDirector director;
    CinemachineBrain brain;
    CinemachineCamera wide, close;
    CinemachineTrack shots;
    Camera output;
    MethodInfo require;
    string plan;

    [SetUp]
    public void Load()
    {
        Assert.IsTrue(File.Exists(".mags-disposable") && File.Exists(".mags-timeline-issued"));
        plan = File.ReadAllText("Library/MagsBlendPlan.sha256").Trim();
        Assert.IsTrue(plan.Length == 64 && plan.All(Uri.IsHexDigit));
        scene = SceneManager.GetSceneByPath(PathInProject);
        if (!scene.isLoaded)
        {
            scene = EditorSceneManager.OpenScene(PathInProject, OpenSceneMode.Additive);
            opened = true;
        }
        Assert.IsFalse(scene.isDirty);
        director = scene.GetRootGameObjects().Single(g => g.name == Name).GetComponent<PlayableDirector>();
        wide = Rig("approach");
        close = Rig("beacon");
        shots = ((TimelineAsset)director.playableAsset).GetOutputTracks().OfType<CinemachineTrack>().Single();
        brain = (CinemachineBrain)director.GetGenericBinding(shots);
        output = brain.OutputCamera;
        Assert.AreSame(brain.gameObject, output.gameObject);
        Assert.IsNull(CinemachineCore.SoloCamera);
        require = Type.GetType("Studio.AgentBridge.CutscenePreview, Studio.AgentBridge.Editor", true)
            .GetMethod("RequireShot", BindingFlags.NonPublic | BindingFlags.Static);
        Assert.NotNull(require);
    }

    CinemachineCamera Rig(string id) => director.transform.Find("Cameras/Shot_" + id + "/Rig")
        .GetComponent<CinemachineCamera>();

    [TearDown]
    public void Unload()
    {
        if (opened && scene.isLoaded) EditorSceneManager.CloseScene(scene, true);
        opened = false;
    }

    void Refused(string reason)
    {
        var error = Assert.Throws<TargetInvocationException>(() =>
            require.Invoke(null, new object[] { director, "approach", 2.2d }));
        Assert.AreEqual("Studio.AgentBridge.CliException", error.InnerException.GetType().FullName);
        StringAssert.Contains(reason.ToLowerInvariant(), error.InnerException.Message.ToLowerInvariant());
    }

    [Test]
    public void RejectsDisabledIncomingCameraWhileSamplingOutgoingShot()
    {
        Assert.IsTrue(close.enabled);
        try { close.enabled = false; Refused("binding"); }
        finally { close.enabled = true; }
    }

    [Test]
    public void RejectsRetargetedIncomingCameraWhileSamplingOutgoingShot()
    {
        var shot = (CinemachineShot)shots.GetClips().Single(c => c.displayName == "beacon").asset;
        var key = shot.VirtualCamera.exposedName;
        var original = director.GetReferenceValue(key, out bool valid);
        Assert.IsTrue(valid);
        Assert.AreSame(close, original);
        try { director.SetReferenceValue(key, wide); Refused("binding"); }
        finally { director.SetReferenceValue(key, original); }
    }

    [Test]
    public void RejectsSoloOverride()
    {
        try { CinemachineCore.SoloCamera = close; Refused("solo"); }
        finally { CinemachineCore.SoloCamera = null; }
    }

    [Test]
    public void RejectsRedirectedBrainBeforeEvaluation()
    {
        var other = new GameObject("Foreign output", typeof(Camera));
        try
        {
            brain.ControlledObject = other;
            Refused("output");
        }
        finally
        {
            brain.ControlledObject = null;
            UnityEngine.Object.DestroyImmediate(other);
        }
    }

    [Test]
    public void RejectsPhysicalCameraBeforeAnyLensChange()
    {
        Assert.IsFalse(output.usePhysicalProperties);
        try { output.usePhysicalProperties = true; Refused("physical"); }
        finally { output.usePhysicalProperties = false; }
    }

    void Preview()
    {
        var method = require.DeclaringType.Assembly.GetType("Studio.AgentBridge.CutsceneCommands")
            .GetMethod("PreviewVerified", BindingFlags.Public | BindingFlags.Static);
        var json = method.GetParameters().Single().ParameterType;
        string data = @"{'root':'Cutscene_MagsPierProof','scenePath':'Assets/North Pier.unity',
            'timelinePath':'Assets/_Project/Cutscenes/MagsPierProof/MagsPierProof.playable',
            'planSha256':'@PLAN@','width':160,'height':90,'times':[
            {'t':1.99,'shot':'approach'},{'t':2.0,'shot':'approach'},{'t':2.2,'shot':'approach'},
            {'t':2.4,'shot':'beacon'},{'t':2.41,'shot':'beacon'},{'t':2.2,'shot':'approach'},
            {'t':1.99,'shot':'approach'}]}".Replace("@PLAN@", plan);
        var request = json.GetMethod("Parse", new[] { typeof(string) }).Invoke(null, new object[] { data });
        method.Invoke(null, new[] { request });
    }

    [Test]
    public void SamplesBothDirectionsWithAnActualHalfBlendAndRestoresOutput()
    {
        double initial = director.time;
        var mode = brain.UpdateMethod;
        var position = output.transform.position;
        var rotation = output.transform.rotation;
        var fov = output.fieldOfView;
        var weights = new List<float>();
        var positions = new List<Vector3>();
        void Record(CinemachineBrain b)
        {
            if (b != brain || b.UpdateMethod != CinemachineBrain.UpdateMethods.ManualUpdate) return;
            if (b.ActiveBlend != null)
            {
                Assert.AreSame(wide, b.ActiveBlend.CamA);
                Assert.AreSame(close, b.ActiveBlend.CamB);
                weights.Add(b.ActiveBlend.BlendWeight);
            }
            else
            {
                Assert.IsTrue(ReferenceEquals(b.ActiveVirtualCamera, wide) || ReferenceEquals(b.ActiveVirtualCamera, close));
                weights.Add(ReferenceEquals(b.ActiveVirtualCamera, wide) ? 0f : 1f);
            }
            positions.Add(output.transform.position);
        }
        CinemachineCore.CameraUpdatedEvent.AddListener(Record);
        try { Preview(); }
        finally { CinemachineCore.CameraUpdatedEvent.RemoveListener(Record); }
        Assert.AreEqual(7, weights.Count, string.Join(", ", weights));
        float[] expected = { 0, 0, .5f, 1, 1, .5f, 0 };
        for (int i = 0; i < weights.Count; i++)
            Assert.AreEqual(expected[i], weights[i], .001f, "Sample " + i);
        Assert.Less(Vector3.Distance(positions[2], positions[5]), .001f);
        Assert.Greater(Vector3.Distance(positions[2], positions[0]), .1f);
        Assert.Greater(Vector3.Distance(positions[2], positions[4]), .1f);
        Assert.AreEqual(mode, brain.UpdateMethod);
        Assert.AreEqual(initial, director.time);
        Assert.AreEqual(position, output.transform.position);
        Assert.Less(Quaternion.Angle(rotation, output.transform.rotation), .01f);
        Assert.AreEqual(fov, output.fieldOfView);
    }

    [Test]
    public void ThrowingCameraCallbackCannotLeakTimingOverride()
    {
        float old = CinemachineCore.UniformDeltaTimeOverride;
        var mode = brain.UpdateMethod;
        double time = director.time;
        void Throw(CinemachineBrain b)
        {
            if (b == brain && b.UpdateMethod == CinemachineBrain.UpdateMethods.ManualUpdate)
                throw new InvalidOperationException("fixture camera callback");
        }
        try
        {
            CinemachineCore.UniformDeltaTimeOverride = .0625f;
            CinemachineCore.CameraUpdatedEvent.AddListener(Throw);
            var error = Assert.Throws<TargetInvocationException>(Preview);
            StringAssert.Contains("fixture camera callback", error.GetBaseException().Message);
            Assert.AreEqual(.0625f, CinemachineCore.UniformDeltaTimeOverride);
            Assert.AreEqual(mode, brain.UpdateMethod);
            Assert.AreEqual(time, director.time);
        }
        finally
        {
            CinemachineCore.CameraUpdatedEvent.RemoveListener(Throw);
            CinemachineCore.UniformDeltaTimeOverride = old;
        }
    }
}
#endif
