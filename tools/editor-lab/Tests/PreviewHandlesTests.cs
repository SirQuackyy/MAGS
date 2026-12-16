#if UNITY_EDITOR_OSX || UNITY_EDITOR_LINUX
using System;
using System.IO;
using System.Linq;
using NUnit.Framework;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;
using Object = UnityEngine.Object;

// The fixture uses a dedicated preview scene so Unity's real Undo stack
// can be exercised on ordinary editable Transforms. No loaded assets are used.
public class PreviewHandlesTests
{
    Scene scene;
    Transform parent,source,copy,offset;
    object handles;
    long Stamp => Read<long>("Projection");
    T Read<T>(string name) => (T)handles.GetType().GetProperty(name).GetValue(handles);
    object Call(string method,params object[] args) => handles.GetType().GetMethod(method).Invoke(handles,args);
    bool Mode(string mode,bool value,int tool) => (bool)Call("Configure",Stamp,mode,value,tool);
    object Begin(int tool,int axis) => Call("Begin",source.gameObject,Stamp,tool,axis);
    bool Apply(object edit,Transform destination,int tool,int axis,float value,bool commit) =>
        (bool)edit.GetType().GetMethod("Apply").Invoke(edit,new object[]{destination,tool,axis,value,commit});
    static void Near(Vector3 actual,Vector3 expected) =>
        Assert.Less(Vector3.Distance(actual,expected),.0002f,$"{actual} != {expected}");

    [SetUp]
    public void SetUp()
    {
        if (!File.Exists(".mags-disposable")) Assert.Ignore("Disposable projects only");
        var type=AppDomain.CurrentDomain.GetAssemblies()
            .Select(a=>a.GetType("Studio.AgentBridge.PreviewHandles")).FirstOrDefault(t=>t!=null);
        if (type==null) Assert.Ignore("Requires the handle-mode bridge");
        handles=Activator.CreateInstance(type,true);
        // The Test Runner may already own a dirty, untitled scratch scene.
        // Never change the active scene or save it to make these tests work.
        scene=EditorSceneManager.NewPreviewScene();
        parent=new GameObject("Rotated nonuniform parent").transform;
        SceneManager.MoveGameObjectToScene(parent.gameObject,scene);
        parent.SetPositionAndRotation(new Vector3(1,2,3),Quaternion.Euler(11,42,0));
        parent.localScale=new Vector3(1.25f,1,.85f);
        source=new GameObject("Off-center mesh root").transform;
        SceneManager.MoveGameObjectToScene(source.gameObject,scene);
        copy=new GameObject("Preview surrogate").transform;
        SceneManager.MoveGameObjectToScene(copy.gameObject,scene);
        foreach (var t in new[]{source,copy})
        {
            t.SetParent(parent,false);
            t.localPosition=new Vector3(3,2,1);
            t.localRotation=Quaternion.Euler(10,26,18);
            t.localScale=new Vector3(.7f,1,1.3f);
        }
        offset=GameObject.CreatePrimitive(PrimitiveType.Cube).transform;
        SceneManager.MoveGameObjectToScene(offset.gameObject,scene);
        Object.DestroyImmediate(offset.GetComponent<Collider>());
        offset.SetParent(source,false);
        offset.localPosition=new Vector3(2,.5f,-.2f);
        Call("Sync",source.gameObject,7L);
        Assert.AreEqual("",Read<string>("Blocked"));
        Assert.AreEqual("",Read<string>("CenterIssue"));
    }

    [TearDown]
    public void TearDown()
    {
        if (source) Undo.ClearUndo(source);
        if (scene.IsValid() && scene.isLoaded) EditorSceneManager.ClosePreviewScene(scene);
    }

    void CommitAndUndo(object edit,int tool,int axis,float value)
    {
        var position=source.localPosition;
        var rotation=source.localRotation;
        var scale=source.localScale;
        Assert.IsTrue(Apply(edit,source,tool,axis,value,true));
        Near(source.localPosition,copy.localPosition);
        Assert.Less(Quaternion.Angle(source.localRotation,copy.localRotation),.1f);
        Near(source.localScale,copy.localScale);
        Assert.IsTrue(position!=source.localPosition || rotation!=source.localRotation || scale!=source.localScale);
        Undo.PerformUndo();
        Near(source.localPosition,position);
        Assert.Less(Quaternion.Angle(source.localRotation,rotation),.1f);
        Near(source.localScale,scale);
    }

    [TestCase(true)]
    [TestCase(false)]
    public void MoveFollowsDisplayedAxisAcrossScaledParentAndOneUndo(bool global)
    {
        Assert.IsTrue(Mode("global",global,1));
        var edit=Begin(1,0);
        var before=source.position;
        var value=source.localPosition.x+1.25f;
        var direction=(Vector3)Call("Direction",source,Vector3.right);
        Assert.Less(Vector3.Angle(direction,global ? Vector3.right : source.right),.1f);
        Assert.IsTrue(Apply(edit,copy,1,0,value,false));
        Near(source.position,before);
        Near(copy.position-before,direction*1.25f);
        Assert.IsTrue(Apply(edit,copy,1,0,value,false));
        Near(copy.position-before,direction*1.25f);
        CommitAndUndo(edit,1,0,value);
    }

    [TestCase(2,true)]
    [TestCase(2,false)]
    [TestCase(3,true)]
    [TestCase(3,false)]
    public void PivotOrMeshCenterStaysFixedAcrossPreviewCommitAndUndo(int tool,bool center)
    {
        Assert.IsTrue(Mode("center",center,tool));
        var before=(Vector3)Call("Point",source);
        Near(before,center ? offset.position : source.position);
        int axis=tool==2 ? 1 : 0;
        var edit=Begin(tool,axis);
        var value=tool==2 ? source.localEulerAngles.y+38f : source.localScale.x+.6f;
        Assert.IsTrue(Apply(edit,copy,tool,axis,value,false));
        Near((Vector3)Call("Point",copy),before);
        Assert.AreEqual(center,Vector3.Distance(copy.position,source.position)>.1f);
        CommitAndUndo(edit,tool,axis,value);
    }

    [Test]
    public void WorldRotationUsesWorldAxisAndRejectsShearAndWorldScale()
    {
        Assert.AreEqual("shear",Read<string>("RotationIssue"));
        Assert.IsFalse(Mode("global",true,2));
        Assert.IsFalse(Mode("global",true,3));
        Assert.IsTrue(Mode("global",true,1));
        Assert.IsNull(Begin(2,1));
        parent.localScale=Vector3.one*1.25f;
        Call("Sync",source.gameObject,8L);
        Assert.IsTrue(Mode("global",true,2));
        var edit=Begin(2,1);
        var value=source.localEulerAngles.y+30f;
        Assert.IsTrue(Apply(edit,copy,2,1,value,false));
        Assert.Less(Quaternion.Angle(copy.rotation,Quaternion.AngleAxis(30,Vector3.up)*source.rotation),.1f);
        CommitAndUndo(edit,2,1,value);
    }

    [Test]
    public void StaleProjectionsAndMismatchedFieldsCannotWrite()
    {
        var stamp=Stamp;
        Assert.IsTrue(Mode("center",true,2));
        Assert.IsNull(Call("Begin",source.gameObject,stamp,2,0));
        Assert.IsFalse((bool)Call("Configure",stamp,"global",true,1));
        var edit=Begin(2,1);
        var p=source.position;
        Assert.IsFalse(Apply(edit,source,1,1,10,true));
        Assert.IsFalse(Apply(edit,source,2,0,10,true));
        Assert.IsFalse(Apply(edit,source,2,1,float.NaN,true));
        Assert.IsFalse(Apply(edit,source,2,1,10,false));
        Near(p,source.position);
        Object.DestroyImmediate(offset.gameObject);
        Assert.IsNull(Begin(2,1));
        Call("Sync",source.gameObject,9L);
        Assert.IsFalse(Mode("center",true,2));
        Assert.AreEqual("bounds",Read<string>("CenterIssue"));
        parent.localScale=Vector3.zero;
        Call("Sync",source.gameObject,10L);
        Assert.AreEqual("singular",Read<string>("Blocked"));
        Assert.IsNull(Begin(1,0));
    }
}
#endif
