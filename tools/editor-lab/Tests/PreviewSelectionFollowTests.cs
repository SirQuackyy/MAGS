#if UNITY_EDITOR_OSX || UNITY_EDITOR_LINUX
using System;
using System.Linq;
using NUnit.Framework;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine.SceneManagement;
using UnityEngine;
using Object = UnityEngine.Object;

// Loaded only in the disposable EditMode lab. No selection, hierarchy or player
// camera from the open scene is used as a target.
public class PreviewSelectionFollowTests
{
    Type type;
    object follow;
    GameObject root, selected, view;
    Scene scene;

    [SetUp]
    public void SetUp()
    {
        type=AppDomain.CurrentDomain.GetAssemblies()
            .Select(a=>a.GetType("Studio.AgentBridge.PreviewSelectionFollow"))
            .FirstOrDefault(t=>t!=null);
        if (type==null) Assert.Ignore("This package lacks selection follow");
        follow=Activator.CreateInstance(type,true);
        // HideInHierarchy/DontSave can remove a GameObject from its loaded
        // scene. Use ordinary objects in a disposable preview scene instead.
        scene=EditorSceneManager.NewPreviewScene();
        root=new GameObject("Follow parent");
        selected=new GameObject("Target without collider");
        SceneManager.MoveGameObjectToScene(root,scene);
        SceneManager.MoveGameObjectToScene(selected,scene);
        selected.transform.SetParent(root.transform,false);
        selected.transform.localPosition=new Vector3(2,3,4);
        view=new GameObject("Disposable preview") { hideFlags=HideFlags.HideAndDontSave };
        view.transform.SetPositionAndRotation(new Vector3(7,5,-1),Quaternion.Euler(10,20,30));
        Call("Start",selected,3L);
        Assert.IsTrue((bool)Call("Matches",selected),Diagnostic());
    }

    [TearDown]
    public void TearDown()
    {
        if (view) Object.DestroyImmediate(view);
        if (selected) Object.DestroyImmediate(selected);
        if (root) Object.DestroyImmediate(root);
        if (scene.IsValid()) EditorSceneManager.ClosePreviewScene(scene);
    }

    string Diagnostic() => $"stream={Stream}, loaded={selected.scene.isLoaded}, valid={selected.scene.IsValid()}, "+
        $"playingOrChanging={EditorApplication.isPlayingOrWillChangePlaymode}, prefab={PrefabStageUtility.GetCurrentPrefabStage()!=null}, "+
        $"objectFlags={selected.hideFlags}, transformFlags={selected.transform.hideFlags}";

    object Call(string method, params object[] args) => type.GetMethod(method).Invoke(follow,args);
    long Stream => (long)type.GetProperty("Stream").GetValue(follow);

    [Test]
    public void TracksParentMovementOnceAndKeepsTheCurrentOrbitAndZoom()
    {
        var selection=Selection.activeObject;
        var undo=Undo.GetCurrentGroup();
        var before=selected.transform.position;
        var relative=view.transform.position-before;
        var angle=view.transform.rotation;
        root.transform.SetPositionAndRotation(Vector3.one,Quaternion.Euler(0,90,0));
        var after=selected.transform.position;
        Assert.Greater((after-before).magnitude,1f);
        Assert.IsTrue((bool)Call("Track",view.transform,selected),Diagnostic());
        Assert.Less((view.transform.position-after-relative).magnitude,.0001f);
        Assert.AreEqual(angle,view.transform.rotation);
        Assert.AreEqual(after,selected.transform.position);
        Assert.IsFalse((bool)Call("Track",view.transform,selected));
        Assert.AreEqual(3L,Stream);
        Assert.AreEqual(selection,Selection.activeObject);
        Assert.AreEqual(undo,Undo.GetCurrentGroup());
    }

    [TestCase(1,true)]
    [TestCase(2,false)]
    [TestCase(3,true)]
    [TestCase(4,false)]
    [TestCase(5,false)]
    public void OnlyOrbitAndDollyKeepTheLock(int gesture,bool keep)
    {
        Call("Navigation",gesture);
        Assert.AreEqual(keep ? 3L : -1L,Stream);
        var before=view.transform.position;
        selected.transform.position+=Vector3.right;
        Assert.AreEqual(keep,(bool)Call("Track",view.transform,selected),Diagnostic());
        Assert.AreEqual(keep ? before+Vector3.right : before,view.transform.position);
    }

    [Test]
    public void UnlockIsBoundToTheOriginalTargetAndCameraEvenAfterParentMotion()
    {
        var session=(string)type.GetField("Session").GetValue(follow);
        var before=view.transform.position;
        root.transform.position+=Vector3.up;
        Assert.IsFalse((bool)Call("Unlock",selected,"replaced",3L));
        Assert.IsFalse((bool)Call("Unlock",selected,session,4L));
        Assert.IsFalse((bool)Call("Unlock",root,session,3L));
        Assert.AreEqual(3L,Stream);
        Assert.IsTrue((bool)Call("Unlock",selected,session,3L));
        Assert.IsFalse((bool)Call("Unlock",selected,session,3L));
        Assert.AreEqual(-1L,Stream);
        Assert.AreEqual(before,view.transform.position);
    }

    [TestCase("changed")]
    [TestCase("lost")]
    [TestCase("destroyed")]
    [TestCase("read-only")]
    [TestCase("unlocked")]
    public void NeverRetargetOrResumeOnReselection(string scenario)
    {
        var before=view.transform.position;
        var target=selected;
        if (scenario=="changed") target=root;
        if (scenario=="lost") target=null;
        if (scenario=="read-only") selected.hideFlags|=HideFlags.NotEditable;
        if (scenario=="destroyed") Object.DestroyImmediate(selected);
        if (scenario=="unlocked") Call("Clear");
        Assert.IsFalse((bool)Call("Track",view.transform,target));
        Assert.AreEqual(-1L,Stream);
        root.transform.position+=Vector3.up;
        Assert.IsFalse((bool)Call("Track",view.transform,selected));
        Assert.AreEqual(before,view.transform.position);
    }
}
#endif
