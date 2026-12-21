using System;
using System.IO;
using System.Linq;
using System.Reflection;
using Newtonsoft.Json.Linq;
using NUnit.Framework;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;
using Object = UnityEngine.Object;

public sealed class PreviewHierarchyMoveTests
{
    static readonly BindingFlags Static = BindingFlags.Static | BindingFlags.NonPublic;
    Scene scene;
    string path;
    Object[] selection;
    GameObject shelf, lamp, twin, destination, unrelated;
    int undoGroup;

    static object Call(string method, JObject args)
    {
        var type = AppDomain.CurrentDomain.GetAssemblies()
            .Select(assembly => assembly.GetType("Studio.AgentBridge.EditorObjects")).Single(item => item != null);
        return type.GetMethod(method, Static).Invoke(null, new object[] {args});
    }

    static string Id(GameObject go) => GlobalObjectId.GetGlobalObjectIdSlow(go).ToString();

    GameObject Add(string name, GameObject parent = null)
    {
        var go = new GameObject(name);
        if (parent) go.transform.SetParent(parent.transform, false);
        return go;
    }

    [SetUp]
    public void SetUp()
    {
        if (!File.Exists(".mags-disposable") || !File.Exists("Assets/Editor/PierLab.cs"))
            Assert.Ignore("Disposable North Pier only.");
        var scratch = SceneManager.GetActiveScene();
        Assert.IsTrue(scratch.IsValid() && scratch.isLoaded &&
            string.IsNullOrEmpty(scratch.path) && !EditorSceneManager.IsPreviewScene(scratch) &&
            !EditorApplication.isPlayingOrWillChangePlaymode && SceneManager.sceneCount == 1 &&
            PrefabStageUtility.GetCurrentPrefabStage() == null);
        selection = Selection.objects;
        undoGroup = 0;
        path = null;
        scene = EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);
        shelf = Add("Shelf");
        shelf.transform.position = new Vector3(4, 1, 2);
        lamp = Add("Lantern", shelf);
        twin = Add("Lantern", shelf);
        destination = Add("Display");
        destination.transform.position = new Vector3(-3, 0, 6);
        unrelated = Add("Unrelated");
        path = $"Assets/MagsHierarchyMove-{Guid.NewGuid():N}.unity";
        Assert.IsTrue(EditorSceneManager.SaveScene(scene, path));
        Selection.objects = new Object[] {lamp};
        Undo.IncrementCurrentGroup();
        undoGroup = Undo.GetCurrentGroup();
    }

    [TearDown]
    public void TearDown()
    {
        if (!scene.IsValid()) return;
        if (undoGroup > 0) Undo.RevertAllDownToGroup(undoGroup);
        Selection.objects = selection;
        if (scene.isLoaded) EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);
        if (path != null && File.Exists(path)) Assert.IsTrue(AssetDatabase.DeleteAsset(path));
    }

    JObject Request(string mode, GameObject target = null)
    {
        var snapshot = (JObject)Call("RunReady", new JObject {["action"]="snapshot"});
        Assert.AreEqual(1, (int)snapshot["hierarchyMove"]);
        Assert.AreEqual("", (string)snapshot["hierarchyView"]["reason"]);
        return new JObject {
            ["action"]="hierarchyMove", ["mode"]=mode, ["destination"]=target ? Id(target) : "",
            ["revision"]=snapshot["revision"], ["treeRevision"]=snapshot["treeRevision"],
            ["id"]=Id(lamp), ["scene"]=path, ["sceneSet"]=snapshot["sceneSet"],
            ["editorEpoch"]=snapshot["epoch"], ["expectedEpoch"]=snapshot["epoch"],
            ["expected"]=snapshot["hierarchyView"], ["issuedMs"]=DateTimeOffset.UtcNow.ToUnixTimeMilliseconds(),
        };
    }

    [Test]
    public void SameNamedSiblingMovesOnceAndUndoLeavesTheEarlierEditInPlace()
    {
        Undo.RecordObject(unrelated.transform, "Earlier change");
        unrelated.transform.position = Vector3.up;
        Undo.FlushUndoRecordObjects();
        var before = Request("down", twin);
        var receipt = (JObject)Call("RunReady", before);
        Assert.AreEqual(Id(lamp), (string)receipt["hierarchyMoveReceipt"]["id"]);
        Assert.AreSame(lamp.transform, shelf.transform.GetChild(1));
        Assert.AreSame(twin.transform, shelf.transform.GetChild(0));
        Undo.PerformUndo();
        Assert.AreSame(lamp.transform, shelf.transform.GetChild(0));
        Assert.AreEqual(Vector3.up, unrelated.transform.position);
        Undo.PerformRedo();
        Assert.AreSame(lamp.transform, shelf.transform.GetChild(1));
        Refused(before);
    }

    [Test]
    public void ReparentAndRootPreserveWorldPositionAndOriginalIdentity()
    {
        var world = lamp.transform.position;
        var id = Id(lamp);
        var receipt = (JObject)Call("RunReady", Request("under", destination));
        Assert.AreEqual(Id(destination), (string)receipt["hierarchyMoveReceipt"]["parent"]);
        Assert.AreSame(destination.transform, lamp.transform.parent);
        Assert.AreEqual(world, lamp.transform.position);
        Call("RunReady", Request("root"));
        Assert.IsNull(lamp.transform.parent);
        Assert.AreEqual(world, lamp.transform.position);
        Assert.AreEqual(id, Id(lamp));
        Assert.IsTrue(scene.isDirty);
        Undo.PerformUndo();
        Assert.AreSame(destination.transform, lamp.transform.parent);
        Undo.PerformUndo();
        Assert.AreSame(shelf.transform, lamp.transform.parent);
        Assert.AreEqual(world, lamp.transform.position);
    }

    static void Refused(JObject request)
    {
        var error = Assert.Throws<TargetInvocationException>(() => Call("RunReady", request));
        Assert.AreEqual("CliException", error.InnerException?.GetType().Name, error.ToString());
    }

    [Test]
    public void WrongDestinationCycleAndLostSelectionLeaveTheHierarchyUntouched()
    {
        var child = Add("Child", lamp);
        Assert.IsTrue(EditorSceneManager.SaveScene(scene, path));
        Refused(Request("under", child));
        Refused(Request("up", twin));
        Refused(Request("under", shelf));
        var pending = Request("under", destination);
        Selection.objects = new Object[] {twin};
        Refused(pending);
        Selection.objects = new Object[] {lamp};
        var expired = Request("down", twin);
        expired["issuedMs"] = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds() - 10000;
        Refused(expired);
        Assert.AreSame(lamp.transform, child.transform.parent);
        Assert.AreSame(lamp.transform, shelf.transform.GetChild(0));
        Assert.AreSame(twin.transform, shelf.transform.GetChild(1));
        Assert.IsFalse(scene.isDirty);
    }
}
