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
using Object=UnityEngine.Object;

// Real, per-node eye/picking locks need the runner's own unsaved main-stage
// scene. Never change an existing object, globally reset locks, or save.
public sealed class PreviewInspectorProtectionTests
{
    const BindingFlags Static=BindingFlags.Static|BindingFlags.NonPublic|BindingFlags.Public;
    GameObject root, subject, peer;
    BoxCollider box;
    Object[] original;
    static object Call(string owner,string method,params object[] args)
    {
        var type=AppDomain.CurrentDomain.GetAssemblies()
            .Select(a=>a.GetType("Studio.AgentBridge."+owner)).Single(t=>t!=null);
        return type.GetMethod(method,Static).Invoke(null,args);
    }
    static JObject State() => (JObject)Call("EditorObjects","State");
    string Stamp() => (string)Call("InspectorCatalog","Stamp",subject);
    JObject Review(string op)
    {
        var key=op=="add" ? "" : (string)Call("EditorInspector","Key",box);
        var args=new JObject {["op"]=op,["key"]=key,
            ["signature"]=(string)Call("EditorInspector","Signature",subject,key)};
        if (op=="set") { args["path"]="m_IsTrigger"; args["value"]=true; }
        if (op=="toggle") args["value"]=false;
        if (op=="add") args["type"]=typeof(SphereCollider).AssemblyQualifiedName;
        return args;
    }

    [SetUp]
    public void SetUp()
    {
        if (!File.Exists(".mags-disposable") || !File.Exists("Assets/Editor/PierLab.cs") ||
            EditorApplication.isPlayingOrWillChangePlaymode) Assert.Ignore("Disposable EditMode lab only.");
        var scene=SceneManager.GetActiveScene();
        Assert.IsTrue(scene.IsValid() && scene.isLoaded && string.IsNullOrEmpty(scene.path) &&
            !EditorSceneManager.IsPreviewScene(scene),"Requires the runner's unsaved scratch scene");
        original=Selection.objects;
        root=new GameObject("Inspector protection fixture");
        var shelf=new GameObject("Shelf");
        shelf.transform.SetParent(root.transform,false);
        var intermediate=new GameObject("Intermediate");
        intermediate.transform.SetParent(shelf.transform,false);
        subject=new GameObject("Lantern");
        subject.transform.SetParent(intermediate.transform,false);
        box=subject.AddComponent<BoxCollider>();
        peer=new GameObject("Lantern");
        peer.transform.SetParent(root.transform,false);
        Selection.objects=new Object[]{subject};
    }

    [TearDown]
    public void TearDown()
    {
        if (!root) return;
        Selection.objects=original;
        foreach (var c in root.GetComponentsInChildren<Component>(true)) if (c) Undo.ClearUndo(c);
        Object.DestroyImmediate(root);
    }

    [TestCase(false,false)]
    [TestCase(false,true)]
    [TestCase(true,false)]
    [TestCase(true,true)]
    public void EyeAndPickingLocksRetireReviewsAndLeaveReadableFields(bool picking,bool ancestor)
    {
        var node=ancestor ? subject.transform.parent.parent.gameObject : subject;
        var visibility=SceneVisibilityManager.instance;
        Assert.IsFalse(visibility.IsHidden(node) || visibility.IsPickingDisabled(node));
        var before=State();
        Assert.IsNull(before["selection"]["hierarchyIssue"]);
        var initial=Stamp();
        var requests=new[]{"set","toggle","remove","add"}.Select(Review).ToArray();
        var peerHidden=visibility.IsHidden(peer);
        var peerLocked=visibility.IsPickingDisabled(peer);
        long protectedRevision=0;
        try
        {
            if (picking) visibility.DisablePicking(node,false);
            else visibility.Hide(node,false);
            Selection.objects=new Object[]{subject};
            Assert.AreSame(subject,Selection.activeGameObject);
            var group=Undo.GetCurrentGroup();
            var dirty=subject.scene.isDirty;
            var state=State();
            var issue=(string)state["selection"]["hierarchyIssue"];
            StringAssert.Contains(picking ? "Enable picking" : "Show this object",issue);
            Assert.AreEqual((string)before["selection"]["id"],(string)state["selection"]["id"]);
            protectedRevision=(long)state["revision"];
            Assert.Greater(protectedRevision,(long)before["revision"]);
            Assert.AreEqual(0L,(long)Call("EditorObjects","ProjectionRevision",subject));
            Assert.AreNotEqual(initial,Stamp());
            Assert.AreEqual(issue,Call("EditorInspectorEdit","AddIssue",subject,typeof(SphereCollider)));
            Assert.AreEqual(issue,Call("EditorInspectorEdit","RemoveIssue",box));
            Assert.AreEqual(issue,Call("EditorInspectorEdit","ToggleIssue",box));
            using (var record=new SerializedObject(box))
            using (var field=record.FindProperty("m_IsTrigger"))
            {
                var row=(JObject)Call("EditorInspector","Property",field);
                Assert.IsFalse((bool)row["editable"]);
                Assert.IsFalse((bool)row["value"]);
                Assert.AreEqual(issue,(string)row["reason"]);
            }
            foreach (var request in requests)
            {
                var err=Assert.Throws<TargetInvocationException>(()=>Call("EditorInspectorEdit","Apply",subject,request));
                Assert.AreEqual("CliException",err.InnerException?.GetType().Name,err.ToString());
                Assert.AreEqual(issue,err.InnerException.Message);
            }
            Assert.AreEqual(group,Undo.GetCurrentGroup());
            Assert.AreEqual(dirty,subject.scene.isDirty);
            Assert.IsTrue(box && box.enabled && !box.isTrigger && !subject.GetComponent<SphereCollider>());
            Assert.AreEqual(peerHidden,visibility.IsHidden(peer));
            Assert.AreEqual(peerLocked,visibility.IsPickingDisabled(peer));
            Assert.AreSame(subject,Selection.activeGameObject);
        }
        finally
        {
            if (picking) visibility.EnablePicking(node,false);
            else visibility.Show(node,false);
        }
        Selection.objects=new Object[]{subject};
        var restored=State();
        Assert.Greater((long)restored["revision"],protectedRevision);
        Assert.IsNull(restored["selection"]["hierarchyIssue"]);
        Assert.AreEqual("",Call("EditorInspectorEdit","ToggleIssue",box));
        Assert.AreEqual(peerHidden,visibility.IsHidden(peer));
        Assert.AreEqual(peerLocked,visibility.IsPickingDisabled(peer));
    }

    [Test]
    public void AnAncestorMarkedNotEditableProtectsTheSelectedFields()
    {
        var prior=root.hideFlags;
        try
        {
            root.hideFlags=prior|HideFlags.NotEditable;
            Assert.AreEqual("Unity protects this object or a parent.",Call("EditorInspectorEdit","ComponentIssue",box));
        }
        finally { root.hideFlags=prior; }
    }

    [Test]
    public void IdenticalIntensityDoesNotReuseThePreviousLightsRevision()
    {
        var original=subject.AddComponent<Light>();
        original.intensity=2.25f;
        var before=State();
        Object.DestroyImmediate(original);
        subject.AddComponent<Light>().intensity=2.25f;
        var after=State();
        Assert.AreEqual((string)before["selection"]["id"],(string)after["selection"]["id"]);
        Assert.AreEqual((float)before["selection"]["light"],(float)after["selection"]["light"]);
        Assert.Greater((long)after["revision"],(long)before["revision"]);
    }
}
