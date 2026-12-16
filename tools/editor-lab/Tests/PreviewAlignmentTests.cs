#if UNITY_EDITOR_OSX || UNITY_EDITOR_LINUX
using System;
using System.IO;
using System.Linq;
using NUnit.Framework;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

// No saved game is opened. The camera history and pose use actual Unity
// transforms in a preview scene, discarded after each case.
public class PreviewAlignmentTests
{
    Scene scene;
    Transform source,view,parent;
    object alignment;
    Type type;
    const string Payload="{\"sequence\":8,\"capturedMs\":1000,\"issuedMs\":1100,\"ack\":20,\"projection\":7}";

    [SetUp]
    public void SetUp()
    {
        if (!File.Exists(".mags-disposable")) Assert.Ignore("Disposable projects only");
        type=AppDomain.CurrentDomain.GetAssemblies()
            .Select(a=>a.GetType("Studio.AgentBridge.PreviewAlignment")).FirstOrDefault(t=>t!=null);
        if (type==null) Assert.Ignore("Requires the alignment bridge");
        alignment=Activator.CreateInstance(type,true);
        scene=EditorSceneManager.NewPreviewScene();
        parent=new GameObject("Rotated parent").transform;
        SceneManager.MoveGameObjectToScene(parent.gameObject,scene);
        parent.SetPositionAndRotation(new Vector3(2,4,6),Quaternion.Euler(17,26,39));
        parent.localScale=new Vector3(2,2,2);
        source=new GameObject("Align target").transform;
        SceneManager.MoveGameObjectToScene(source.gameObject,scene);
        source.SetParent(parent,false);
        source.localPosition=new Vector3(1,3,5);
        source.localScale=new Vector3(.75f,.85f,1.25f);
        source.localRotation=Quaternion.Euler(30,23,5);
        view=new GameObject("View").transform;
        SceneManager.MoveGameObjectToScene(view.gameObject,scene);
        view.SetPositionAndRotation(new Vector3(4,3,-7),Quaternion.Euler(11,27,4));
        Record(8);
    }

    [TearDown]
    public void TearDown()
    {
        if (source) Undo.ClearUndo(source);
        if (scene.IsValid()) EditorSceneManager.ClosePreviewScene(scene);
    }

    void Record(long id) => type.GetMethod("Record").Invoke(alignment,new object[]{id,1000L,20L,7L,view});
    bool Claim(string json=Payload,long now=1150,long projection=7,long moved=0,long ack=20)
    {
        var claim=type.GetMethod("Claim");
        var payloadType=claim.GetParameters()[0].ParameterType;
        var payload=payloadType.GetMethod("Parse",new[]{typeof(string)}).Invoke(null,new object[]{json});
        return (bool)claim.Invoke(alignment,new object[]{payload,now,projection,moved,ack,view});
    }
    bool Align() => (bool)type.GetMethod("Apply").Invoke(null,new object[]{source,view});

    [Test]
    public void OnlyTheRecordedPoseCanBeClaimedOnce()
    {
        Assert.IsFalse(Claim(now:1099));
        Assert.IsFalse(Claim(now:1451));
        Assert.IsFalse(Claim(projection:8));
        Assert.IsFalse(Claim(moved:8));
        Assert.IsFalse(Claim(ack:21));
        Assert.IsFalse(Claim(Payload.Replace("1000","1001")));
        Assert.IsFalse(Claim(Payload.Replace("1100","1251"),now:1251));
        Assert.IsFalse(Claim(Payload.Replace("1000","null")));
        Assert.IsTrue(Claim());
        Assert.IsFalse(Claim());
    }

    [TestCase("camera")]
    [TestCase("rotation")]
    [TestCase("reselect")]
    [TestCase("evicted")]
    public void CameraAndSelectionChangesInvalidateTheOldImage(string change)
    {
        if (change=="camera") view.position+=Vector3.right;
        if (change=="rotation") view.Rotate(Vector3.up,1f);
        if (change=="reselect") type.GetMethod("Clear").Invoke(alignment,null);
        if (change=="evicted") Record(8+32);
        Assert.IsFalse(Claim());
    }

    [Test]
    public void WorldPoseUnderRotatedParentKeepsScaleAndUndoesOnce()
    {
        var before=source.localPosition;
        var orientation=source.localRotation;
        var scale=source.localScale;
        Assert.IsTrue(Claim());
        Assert.IsTrue(Align());
        Assert.Less(Vector3.Distance(source.position,view.position),.0001f);
        Assert.Less(Quaternion.Angle(source.rotation,view.rotation),.1f);
        Assert.AreEqual(scale,source.localScale);
        var group=Undo.GetCurrentGroup();
        Assert.IsFalse(Align());
        Assert.AreEqual(group,Undo.GetCurrentGroup());
        Undo.PerformUndo();
        Assert.Less(Vector3.Distance(source.localPosition,before),.0001f);
        Assert.Less(Quaternion.Angle(source.localRotation,orientation),.1f);
        Assert.AreEqual(scale,source.localScale);
    }

    [Test]
    public void AmbiguousParentsAndUnsavedSelectionCannotAlign()
    {
        var before=source.localPosition;
        var group=Undo.GetCurrentGroup();
        foreach (var scale in new[]{Vector3.zero, new Vector3(1,2,1), new Vector3(-1,-1,-1)})
        {
            parent.localScale=scale;
            Assert.IsFalse(Align());
        }
        Assert.AreEqual(before,source.localPosition);
        Assert.AreEqual(group,Undo.GetCurrentGroup());
        Assert.AreEqual("unsaved",type.GetMethod("Issue").Invoke(null,new object[]{source.gameObject,"tmp"}));
    }
}
#endif
