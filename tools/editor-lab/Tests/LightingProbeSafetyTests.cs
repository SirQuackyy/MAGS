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
