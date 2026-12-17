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

// Only the disposable runner's unsaved scratch scene. Exercise the admitted
// command body synchronously, including pending Undo callbacks in this turn.
public sealed class PreviewDragIsolationTests
{
    const BindingFlags Static=BindingFlags.NonPublic|BindingFlags.Static;
    Type api;
    GameObject root, subject, peer;
    Object[] prior;
    int firstGroup;
    JObject Invoke(JObject args) => (JObject)api.GetMethod("RunReady",Static).Invoke(null,new object[]{args});
    JObject Status() => Invoke(new JObject {["action"]="status"});
    JObject Begin()
    {
        var state=Status();
        var args=new JObject {["action"]="begin",["id"]=state["selection"]["id"],["revision"]=state["revision"]};
        args["gesture"]=Invoke(args)["gesture"];
        args["action"]="commit"; args["axis"]=0; args["value"]=6f; args["field"]="position";
        return args;
    }
    void Denied(JObject args,string reason)
    {
        var e=Assert.Throws<TargetInvocationException>(()=>Invoke(args));
        Assert.AreEqual("CliException",e.InnerException.GetType().Name);
        StringAssert.Contains(reason,e.InnerException.Message);
        Assert.AreEqual(Vector3.zero,subject.transform.localPosition);
    }
    void PeerEdit(bool flush)
    {
        Undo.IncrementCurrentGroup();
        Undo.RecordObject(peer.transform,"Foreign Inspector edit");
        peer.transform.localPosition=Vector3.up;
        if (flush) Undo.FlushUndoRecordObjects();
    }

    [SetUp]
    public void SetUp()
    {
        if (!File.Exists(".mags-disposable") || !File.Exists("Assets/Editor/PierLab.cs") ||
            EditorApplication.isPlayingOrWillChangePlaymode) Assert.Ignore("Disposable North Pier EditMode only.");
        var scene=SceneManager.GetActiveScene();
        Assert.IsTrue(scene.IsValid() && scene.isLoaded && string.IsNullOrEmpty(scene.path) &&
            !EditorSceneManager.IsPreviewScene(scene));
        api=AppDomain.CurrentDomain.GetAssemblies().Select(a=>a.GetType("Studio.AgentBridge.EditorObjects"))
            .Single(t=>t!=null);
        prior=Selection.objects;
        Undo.FlushUndoRecordObjects();
        Undo.IncrementCurrentGroup();
        firstGroup=Undo.GetCurrentGroup();
        root=new GameObject("Isolated drag");
        subject=new GameObject("Lantern");
        peer=new GameObject("Lantern");
        subject.transform.SetParent(root.transform,false);
        peer.transform.SetParent(root.transform,false);
        Selection.activeGameObject=subject;
    }

    [TearDown]
    public void TearDown()
    {
        if (!root) return;
        api.GetMethod("ClearGesture",Static).Invoke(null,null);
        Undo.FlushUndoRecordObjects();
        Undo.RevertAllDownToGroup(firstGroup);
        Selection.objects=prior;
        Object.DestroyImmediate(root);
    }

    [TestCase(false,false)]
    [TestCase(true,false)]
    [TestCase(true,true)]
    public void ForeignRecordSurvivesRefusalAndHasItsOwnUndo(bool flush,bool substituteNewRevision)
    {
        var request=Begin();
        PeerEdit(flush);
        if (substituteNewRevision) request["revision"]=Status()["revision"];
        Denied(request,"Stale revision");
        Assert.AreEqual(Vector3.up,peer.transform.localPosition);
        var fresh=Begin();
        Invoke(fresh);
        Assert.AreEqual(6f,subject.transform.localPosition.x);
        Undo.PerformUndo();
        Assert.AreEqual(Vector3.zero,subject.transform.localPosition);
        Assert.AreEqual(Vector3.up,peer.transform.localPosition);
        Undo.PerformUndo();
        Assert.AreEqual(Vector3.zero,peer.transform.localPosition);
        Undo.PerformRedo();
        Assert.AreEqual(Vector3.up,peer.transform.localPosition);
        Assert.AreEqual(Vector3.zero,subject.transform.localPosition);
        Undo.PerformRedo();
        Assert.AreEqual(6f,subject.transform.localPosition.x);
    }

    [TestCase("reparent")]
    [TestCase("changed-selection")]
    [TestCase("ancestor-transform")]
    public void RefreshedRevisionCannotRetargetAnOldGesture(string cause)
    {
        var request=Begin();
        if (cause=="reparent") subject.transform.SetParent(peer.transform,false);
        else if (cause=="ancestor-transform") root.transform.localScale=Vector3.one*1.7f;
        else { Selection.activeGameObject=peer; Status(); Selection.activeGameObject=subject; }
        request["revision"]=Status()["revision"];
        Denied(request,"Stale revision");
        request["revision"]=Status()["revision"];
        Denied(request,"expired");
    }

    [Test]
    public void CancelNeverRevertsAnIndependentEdit()
    {
        var request=Begin();
        PeerEdit(true);
        Invoke(new JObject {["action"]="cancel",["gesture"]=request["gesture"]});
        request["revision"]=Status()["revision"];
        Denied(request,"expired");
        Assert.AreEqual(Vector3.up,peer.transform.localPosition);
        Undo.PerformUndo();
        Assert.AreEqual(Vector3.zero,peer.transform.localPosition);
    }
}
