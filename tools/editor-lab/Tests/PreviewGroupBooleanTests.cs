using System;
using System.Collections;
using System.IO;
using System.Linq;
using System.Reflection;
using Newtonsoft.Json.Linq;
using NUnit.Framework;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;
using UnityEngine.TestTools;
using Object = UnityEngine.Object;

public sealed class PreviewGroupBooleanTests
{
    const BindingFlags Static = BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic;
    GameObject first, second, neighbor;
    Object[] previous;
    int unrelatedUndo;
    Type commands, objects;

    static Type Find(string name) => AppDomain.CurrentDomain.GetAssemblies()
        .Select(a => a.GetType("Studio.AgentBridge." + name)).Single(t => t != null);

    JObject State() => (JObject)objects.GetMethod("State", Static).Invoke(null, null);
    string Id(GameObject go) => (string)objects.GetMethod("Id", Static).Invoke(null, new object[] { go });

    [UnitySetUp]
    public IEnumerator Setup()
    {
        if (!File.Exists(".mags-disposable") || !File.Exists("Assets/Editor/PierLab.cs"))
            Assert.Ignore("Disposable North Pier EditMode only.");
        var scene = SceneManager.GetActiveScene();
        Assert.That(scene.IsValid() && scene.isLoaded && string.IsNullOrEmpty(scene.path) &&
            !EditorSceneManager.IsPreviewScene(scene));
        previous = Selection.objects;
        commands = Find("EditorGroupBoolean");
        objects = Find("EditorObjects");
        first = new GameObject("Shared name");
        second = new GameObject("Shared name");
        neighbor = new GameObject("Shared name");
        Undo.IncrementCurrentGroup();
        unrelatedUndo = Undo.GetCurrentGroup();
        Undo.RecordObject(neighbor.transform, "An unrelated move");
        neighbor.transform.localPosition = Vector3.right;
        Undo.FlushUndoRecordObjects();
        Undo.IncrementCurrentGroup();
        // Register before selecting to allow deferred Editor notifications.
        bool selected = false;
        void OnSelection() => selected = true;
        Selection.selectionChanged += OnSelection;
        try
        {
            Selection.objects = new Object[] { first, second };
            foreach (var item in Updates(4)) yield return item;
            if (selected)
                foreach (var item in Updates(2)) yield return item;
            Assert.That((int)State()["selectionGroup"]["count"], Is.EqualTo(2));
        }
        finally { Selection.selectionChanged -= OnSelection; }
    }

    [TearDown]
    public void Teardown()
    {
        if (!neighbor) return;
        Undo.RevertAllDownToGroup(unrelatedUndo);
        Selection.objects = previous;
        foreach (var go in new[] { first, second, neighbor })
            if (go) Object.DestroyImmediate(go);
    }

    static IEnumerable Updates(int count)
    {
        int frames = 0;
        void Increment() => frames++;
        EditorApplication.update += Increment;
        var deadline = EditorApplication.timeSinceStartup + 5;
        try
        {
            while (frames < count)
            {
                Assert.Less(EditorApplication.timeSinceStartup, deadline, "Missing Editor updates");
                yield return null;
            }
        }
        finally { EditorApplication.update -= Increment; }
    }

    IEnumerable AfterHierarchy(Action change)
    {
        bool hierarchyChanged = false;
        void OnHierarchy() => hierarchyChanged = true;
        EditorApplication.hierarchyChanged += OnHierarchy;
        try
        {
            change();
            // Use the unselected fixture object to guarantee observable work.
            // Later hierarchy notifications correctly expire Unity review offers.
            neighbor.name += ".";
            var deadline = EditorApplication.timeSinceStartup + 5;
            while (!hierarchyChanged)
            {
                Assert.Less(EditorApplication.timeSinceStartup, deadline, "Missing hierarchy notification");
                yield return null;
            }
            foreach (var item in Updates(3)) yield return item;
        }
        finally { EditorApplication.hierarchyChanged -= OnHierarchy; }
    }

    JObject Run(JObject args)
    {
        var map = new[] { first, second, neighbor }.ToDictionary(Id);
        long tree = (long)State()["treeRevision"];
        return (JObject)commands.GetMethod("Run", Static)
            .Invoke(null, new object[] { args, (Func<JObject>)State, map, tree });
    }

    void Reject(JObject args) => Assert.That(Assert.Throws<TargetInvocationException>(() => Run(args))
        .InnerException?.GetType().Name, Is.EqualTo("CliException"));

    JObject Request(Type type, string field, bool value)
    {
        var state = State();
        return new JObject
        {
            ["stage"] = "review", ["type"] = type.FullName, ["field"] = field, ["value"] = value,
            ["revision"] = state["revision"], ["treeRevision"] = state["treeRevision"],
            ["expectedEpoch"] = state["epoch"],
            ["expected"] = new JArray(state["selectionGroup"]["members"].Select(o => o["id"]))
        };
    }

    JObject Review(JObject args, string stage)
    {
        var receipt = Run(args);
        Assert.That(((string)receipt["token"]).Length, Is.EqualTo(32));
        args["targets"] = receipt["targets"];
        args["token"] = receipt["token"];
        args["stage"] = stage;
        return args;
    }

    [UnityTest]
    public IEnumerator MixedTriggerCancelsRejectsReplayAndUndoesOneGroup()
    {
        BoxCollider a = null, b = null, untouched = null;
        foreach (var item in AfterHierarchy(() =>
        {
            a = first.AddComponent<BoxCollider>();
            b = second.AddComponent<BoxCollider>();
            untouched = neighbor.AddComponent<BoxCollider>();
            b.isTrigger = true;
        })) yield return item;

        JObject RequestOn() => Request(typeof(BoxCollider), "isTrigger", true);
        var tooEarly = Review(RequestOn(), "apply");
        Reject(tooEarly);
        var cancel = Review(RequestOn(), "cancel");
        Assert.That((bool)Run(cancel)["cancelled"]);
        Assert.That(a.isTrigger, Is.False);
        Assert.That(b.isTrigger, Is.True);
        var apply = Review(RequestOn(), "apply");
        var rows = (JArray)apply["targets"];
        Assert.That((bool)rows.Single(r => (string)r["id"] == Id(first))["before"], Is.False);
        Assert.That((bool)rows.Single(r => (string)r["id"] == Id(second))["before"], Is.True);
        foreach (var item in Updates(3)) yield return item;
        Assert.That((int)Run(apply)["changed"], Is.EqualTo(1));
        Assert.That(a.isTrigger && b.isTrigger && !untouched.isTrigger);
        Reject(apply);
        Undo.PerformUndo();
        Assert.That(!a.isTrigger && b.isTrigger && !untouched.isTrigger);
        Assert.That(neighbor.transform.localPosition, Is.EqualTo(Vector3.right));
    }

    [UnityTest]
    public IEnumerator GravityRejectsStaleValuesAndAppliesTwoSlots()
    {
        Rigidbody a = null, b = null;
        foreach (var item in AfterHierarchy(() =>
        {
            a = first.AddComponent<Rigidbody>();
            b = second.AddComponent<Rigidbody>();
        })) yield return item;
        var stale = Review(Request(typeof(Rigidbody), "useGravity", false), "apply");
        foreach (var item in Updates(3)) yield return item;
        b.useGravity = false;
        Reject(stale);
        Assert.That(a.useGravity && !b.useGravity);
        foreach (var item in AfterHierarchy(() => b.useGravity = true)) yield return item;
        var apply = Review(Request(typeof(Rigidbody), "useGravity", false), "apply");
        foreach (var item in Updates(3)) yield return item;
        Assert.That((int)Run(apply)["changed"], Is.EqualTo(2));
        Assert.That(!a.useGravity && !b.useGravity);
        Undo.PerformUndo();
        Assert.That(a.useGravity && b.useGravity);
    }
    [UnityTest]
    public IEnumerator ComponentHeaderReviewsMixedRendererStateAndUndoesOnlyTheExactTargets()
    {
        MeshRenderer a = null, b = null, untouched = null;
        foreach (var item in AfterHierarchy(() =>
        {
            a = first.AddComponent<MeshRenderer>();
            b = second.AddComponent<MeshRenderer>();
            untouched = neighbor.AddComponent<MeshRenderer>();
            b.enabled = false;
        })) yield return item;

        JObject EnabledRequest(Type type)
        {
            var request = Request(type, "enabled", true);
            request["assembly"] = type.Assembly.GetName().Name;
            return request;
        }

        var wrongAssembly = EnabledRequest(typeof(MeshRenderer));
        wrongAssembly["assembly"] = "Unrelated.Assembly";
        Reject(wrongAssembly);
        Reject(EnabledRequest(typeof(Transform)));

        var cancel = Review(EnabledRequest(typeof(MeshRenderer)), "cancel");
        Assert.That((bool)Run(cancel)["cancelled"]);
        Assert.That(a.enabled && !b.enabled && untouched.enabled);

        var apply = Review(EnabledRequest(typeof(MeshRenderer)), "apply");
        var rows = (JArray)apply["targets"];
        Assert.That((bool)rows.Single(r => (string)r["id"] == Id(first))["before"], Is.True);
        Assert.That((bool)rows.Single(r => (string)r["id"] == Id(second))["before"], Is.False);
        foreach (var item in Updates(3)) yield return item;
        Assert.That((int)Run(apply)["changed"], Is.EqualTo(1));
        Assert.That(a.enabled && b.enabled && untouched.enabled);
        Reject(apply);
        Undo.PerformUndo();
        Assert.That(a.enabled && !b.enabled && untouched.enabled);
        Assert.That(neighbor.transform.localPosition, Is.EqualTo(Vector3.right));
    }
    [UnityTest]
    public IEnumerator FieldSnapshotKeepsMixedValuesAndRejectsStaleOrAmbiguousTargets()
    {
        var a = first.AddComponent<BoxCollider>();
        var b = second.AddComponent<BoxCollider>();
        b.isTrigger = true;
        foreach (var item in Updates(4)) yield return item;

        var request = Request(typeof(BoxCollider), "isTrigger", false);
        request["stage"] = "compare";
        request["assembly"] = typeof(BoxCollider).Assembly.GetName().Name;
        request["page"] = 0;
        request.Remove("value");
        request.Remove("field");
        var initialUndo = Undo.GetCurrentGroup();
        var state = State();
        var result = Run(request);
        Assert.That((bool)result["comparison"]);
        Assert.That(JToken.DeepEquals(result["expected"], request["expected"]));
        Assert.That(result["token"], Is.Null);
        var trigger = result["fields"].Single(row => (string)row["path"] == "m_IsTrigger");
        var values = trigger["values"];
        for (int i = 0; i < 2; ++i)
        {
            Assert.That((bool)values[i]["comparable"]);
            Assert.That((string)values[i]["value"],
                Is.EqualTo((string)request["expected"][i] == Id(first) ? "false" : "true"));
        }
        Assert.That(Undo.GetCurrentGroup(), Is.EqualTo(initialUndo));
        Assert.That(JToken.DeepEquals(State(), state));
        Assert.That(!a.isTrigger && b.isTrigger);

        var outOfScope = (JObject)request.DeepClone();
        outOfScope["page"] = 16;
        Reject(outOfScope);
        outOfScope["page"] = 0;
        outOfScope["assembly"] = "Other.Assembly";
        Reject(outOfScope);

        second.AddComponent<BoxCollider>();
        foreach (var item in Updates(3)) yield return item;
        Reject(request);
        state = State();
        request["revision"] = state["revision"];
        request["treeRevision"] = state["treeRevision"];
        Reject(request);
    }

    [UnityTest]
    public IEnumerator FieldComparisonDistinguishesEmptyAndMultilineText()
    {
        first.AddComponent<TextMesh>().text = "";
        second.AddComponent<TextMesh>().text = "North\nPier";
        foreach (var item in Updates(4)) yield return item;

        var request = Request(typeof(TextMesh), "unused", false);
        request["stage"] = "compare";
        request["assembly"] = typeof(TextMesh).Assembly.GetName().Name;
        request["page"] = 0;
        request.Remove("value");
        request.Remove("field");

        var result = Run(request);
        var values = result["fields"].Single(row => (string)row["path"] == "m_Text")["values"];
        for (int i = 0; i < 2; ++i)
        {
            Assert.That((bool)values[i]["comparable"]);
            Assert.That((string)values[i]["value"], Is.EqualTo(
                (string)request["expected"][i] == Id(first) ? "\"\"" : "\"North\\nPier\""));
        }
    }

}
