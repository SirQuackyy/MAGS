using System;
using System.Linq;
using System.Reflection;
using Newtonsoft.Json.Linq;
using NUnit.Framework;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

// Scratch hierarchy and receipt semantics only. No writes, saves or selection changes.
public sealed class LightingProbeSafetyTests
{
    const BindingFlags Internal = BindingFlags.Static | BindingFlags.NonPublic;
    const string Lights = "Studio Light Probes", Reflections = "Studio Reflection Probes";
    Type commands;
    Scene active, preview;
    bool dirty;
    UnityEngine.Object selection;

    [SetUp]
    public void Start()
    {
        commands = AppDomain.CurrentDomain.GetAssemblies().Select(a =>
            a.GetType("Studio.AgentBridge.LightingCommands")).First(t => t != null);
        active = SceneManager.GetActiveScene();
        dirty = active.isDirty;
        selection = Selection.activeObject;
        preview = EditorSceneManager.NewPreviewScene();
    }

    [TearDown]
    public void End()
    {
        if (preview.IsValid()) EditorSceneManager.ClosePreviewScene(preview);
        Assert.AreEqual(active, SceneManager.GetActiveScene());
        Assert.AreEqual(dirty, active.isDirty);
        Assert.AreEqual(selection, Selection.activeObject);
    }

    GameObject Add(string name, GameObject parent = null)
    {
        var go = EditorUtility.CreateGameObjectWithHideFlags(name, HideFlags.HideAndDontSave);
        SceneManager.MoveGameObjectToScene(go, preview);
        if (parent) go.transform.SetParent(parent.transform);
        return go;
    }

    GameObject[] Nodes() => (GameObject[])commands.GetMethod("ProbeNodes", Internal)
        .Invoke(null, new object[] { preview });

    static void Refused(TestDelegate action)
    {
        var error = Assert.Throws<TargetInvocationException>(action);
        Assert.AreEqual("CliException", error.InnerException.GetType().Name);
    }

    [TestCase("artist")]
    [TestCase("child")]
    [TestCase("duplicate")]
    [TestCase("extra")]
    [TestCase("reflection")]
    public void ANameCollisionNeverAuthorizesEitherRoot(string problem)
    {
        var artist = Add(Lights);
        if (problem != "artist") artist.AddComponent<LightProbeGroup>();
        if (problem == "child") Add("Artist's camera", artist);
        if (problem == "duplicate") Add(Lights).AddComponent<LightProbeGroup>();
        if (problem == "extra") artist.AddComponent<BoxCollider>();
        if (problem == "reflection") Add("Unrelated mesh", Add(Reflections));
        var roots = preview.GetRootGameObjects();
        Refused(() => Nodes());
        CollectionAssert.AreEquivalent(roots, preview.GetRootGameObjects());
        Assert.IsTrue(artist);
    }

    [Test]
    public void EvenAnExactShapeRequiresIndependentProof()
    {
        Assert.IsEmpty(Nodes());
        var light = Add(Lights);
        light.AddComponent<LightProbeGroup>();
        var root = Add(Reflections);
        var child = Add("Reflection Probe 1", root);
        child.AddComponent<ReflectionProbe>();
        CollectionAssert.AreEqual(new[] { light, root, child }, Nodes());
        Refused(() => commands.GetMethod("ProbeOwnership", Internal)
            .Invoke(null, new object[] { preview, false }));
        CollectionAssert.AreEqual(new[] { light, root, child }, Nodes());
    }

    GameObject Editable(string name, GameObject parent = null)
    {
        var obj = Add(name, parent);
        obj.hideFlags = HideFlags.None;
        obj.transform.hideFlags = HideFlags.None;
        return obj;
    }

    [TestCase("positions")]
    [TestCase("size")]
    [TestCase("transform")]
    [TestCase("component")]
    [TestCase("state")]
    public void SavingCannotAdoptEditedValuesOrReplacedComponents(string change)
    {
        var light = Editable(Lights);
        var group = light.AddComponent<LightProbeGroup>();
        group.probePositions = new[] { Vector3.zero, Vector3.right };
        var child = Editable("Reflection Probe 1", Editable(Reflections));
        var probe = child.AddComponent<ReflectionProbe>();
        var nodes = Nodes();
        var verify = (Action<GameObject[]>)commands.GetMethod("CaptureLightingWrite", Internal)
            .Invoke(null, new object[] { nodes });
        verify(Nodes());
        if (change == "positions") group.probePositions = new[] { Vector3.zero, Vector3.left };
        if (change == "size") probe.size += Vector3.one;
        if (change == "transform") child.transform.localPosition = Vector3.forward;
        if (change == "state") child.SetActive(false);
        if (change == "component")
        {
            UnityEngine.Object.DestroyImmediate(probe);
            child.AddComponent<ReflectionProbe>();
        }
        CollectionAssert.AreEqual(nodes, Nodes(), "Same objects and shape across save");
        var error = Assert.Catch(() => verify(Nodes()));
        Assert.AreEqual("CliException", error.GetType().Name);
        StringAssert.Contains("changed during save", error.Message);
    }

    [TestCase("custom", false)]
    [TestCase("artist", false)]
    [TestCase("artist", true)]
    [TestCase("duplicate", true)]
    [TestCase("volume", false)]
    [TestCase("volume", true)]
    public void ExistingVolumeNamesDoNotPermitReassignmentOrRemoval(string collision, bool enabled)
    {
        const string name = "Studio Lighting Volume";
        var target = Editable(collision == "custom" ? "Artist root" : name);
        if (collision == "duplicate") Editable(name);
        if (collision == "volume")
        {
            var type = AppDomain.CurrentDomain.GetAssemblies().Select(a =>
                a.GetType("UnityEngine.Rendering.Volume")).First(t => t != null);
            target.AddComponent(type);
        }
        var spec = new JObject { ["name"] = target.name, ["enabled"] = enabled };
        var before = preview.GetRootGameObjects();
        var components = target.GetComponents<Component>();
        Refused(() => commands.GetMethod("OwnedVolume", Internal).Invoke(null, new object[] { preview, spec }));
        Refused(() => commands.GetMethod("CheckLightingTargets", Internal).Invoke(null,
            new object[] { preview, new JObject { ["volume"] = spec } }));
        CollectionAssert.AreEqual(before, preview.GetRootGameObjects());
        CollectionAssert.AreEqual(components, target.GetComponents<Component>());
    }

    [Test]
    public void AbsentVolumeAllowsFirstApplyAndDisabledNoOp()
    {
        var method = commands.GetMethod("OwnedVolume", Internal);
        foreach (bool enabled in new[] { true, false })
            Assert.IsNull(method.Invoke(null, new object[] { preview, new JObject { ["enabled"] = enabled } }));
        Assert.IsEmpty(preview.GetRootGameObjects());
        // An otherwise valid 256-bit fingerprint alone cannot stand in for
        // the independent local file issued by a confirmed scene save.
        string unknown = Guid.NewGuid().ToString("N") + Guid.NewGuid().ToString("N");
        Refused(() => commands.GetMethod("LightingProof", Internal).Invoke(null,
            new object[] { "owned-volume-", unknown, false, "unowned" }));
    }

    [TestCase("scene")]
    [TestCase("scope")]
    [TestCase("guid")]
    [TestCase("owned")]
    [TestCase("dependency")]
    [TestCase("op")]
    [TestCase("save")]
    [TestCase("file")]
    [TestCase("ticket")]
    public void ChangedSceneOwnershipOrOperationRequiresNewReview(string key)
    {
        var original = new JObject { ["scene"]="Assets/A.unity", ["scope"]="epoch", ["guid"]="id", ["owned"]="nodes",
            ["dependency"]="v1", ["op"]="place", ["save"]=true, ["ticket"]="lease", ["file"]="bytes" };
        var match = commands.GetMethod("MatchProbeReview", Internal);
        var copy = (JObject)original.DeepClone();
        match.Invoke(null, new object[] { original, copy });
        copy[key] = "different";
        Refused(() => match.Invoke(null, new object[] { original, copy }));
        Refused(() => match.Invoke(null, new object[] { original, null }));
    }

    [TestCase("place")]
    [TestCase("clear")]
    public void VersionOneCannotSkipReview(string action)
    {
        var original = Add(Lights);
        Refused(() => commands.GetMethod("ManageProbes", Internal)
            .Invoke(null, new object[] { new JObject(), action }));
        Assert.IsTrue(original);
    }
}
