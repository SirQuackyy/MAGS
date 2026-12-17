using System;
using System.IO;
using System.Linq;
using System.Reflection;
using NUnit.Framework;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;
using Object=UnityEngine.Object;

// Only in a newly created, unsaved additive scene in the marked lab.
// The real editor_objects route separately checks epoch, role and hierarchy.
public class PreviewObjectDeleteTests
{
    const BindingFlags Static=BindingFlags.Public|BindingFlags.NonPublic|BindingFlags.Static;
    Type api;
    Scene previous, scene;
    Object[] priorSelection;
    GameObject lamp, twin;

    object Call(string name,params object[] args) => api.GetMethod(name,Static).Invoke(null,args);
    string Review()
    {
        var reply=Call("Review",lamp,7L,9L);
        var token=reply.GetType().GetProperty("Item",new[]{typeof(string)}).GetValue(reply,new object[]{"token"});
        return token.ToString();
    }
    void Confirm(string token,long revision=7,long tree=9) => Call("Confirm",lamp,revision,tree,token);
    static void Reject(Action write)
    {
        var error=Assert.Throws<TargetInvocationException>(()=>write());
        Assert.AreEqual("CliException",error.InnerException?.GetType().Name,error.ToString());
    }

    [SetUp]
    public void SetUp()
    {
        if (!File.Exists(".mags-disposable") || !File.Exists("Assets/Editor/PierLab.cs") ||
            EditorApplication.isPlayingOrWillChangePlaymode)
            Assert.Ignore("Only the disposable EditMode lab is supported.");
        api=AppDomain.CurrentDomain.GetAssemblies()
            .Select(a=>a.GetType("Studio.AgentBridge.EditorObjectDelete")).FirstOrDefault(t=>t!=null);
        Assert.IsNotNull(api,"Expected the reviewed deletion bridge");
        previous=SceneManager.GetActiveScene();
        priorSelection=Selection.objects;
        scene=EditorSceneManager.NewScene(NewSceneSetup.EmptyScene,NewSceneMode.Additive);
        Assert.IsTrue(SceneManager.SetActiveScene(scene));
        lamp=new GameObject("Lantern");
        twin=new GameObject("Lantern");
        Assert.IsTrue(lamp.scene==scene && twin.scene==scene && scene.path=="");
        lamp.AddComponent<BoxCollider>();
        Selection.activeGameObject=lamp;
    }

    [TearDown]
    public void TearDown()
    {
        if (!scene.IsValid()) return;
        Selection.objects=priorSelection;
        if (previous.IsValid() && previous.isLoaded) SceneManager.SetActiveScene(previous);
        foreach (var obj in scene.GetRootGameObjects()) Undo.ClearUndo(obj);
        EditorSceneManager.CloseScene(scene,true);
    }

    [Test]
    public void DeleteOnlyTheReviewedLeafAndUndoOnce()
    {
        var token=Review();
        Assert.AreEqual(2,scene.rootCount);
        Confirm(token);
        Assert.IsTrue(!lamp && twin && scene.isDirty);
        Assert.AreEqual(1,scene.rootCount);
        Reject(()=>Confirm(token));
        Undo.PerformUndo();
        Assert.AreEqual(2,scene.rootCount);
        Assert.IsTrue(twin);
        Assert.AreEqual(1,scene.GetRootGameObjects().Count(o=>o.GetComponent<BoxCollider>()!=null));
    }

    [Test]
    public void SupersededAndStaleOffersCannotRemoveEitherTwin()
    {
        var first=Review();
        var fresh=Review();
        Reject(()=>Confirm(first));
        Reject(()=>Confirm(fresh,8,9));
        Reject(()=>Confirm(fresh));
        Reject(()=>Confirm(Review(),7,10));
        var switched=Review();
        Selection.activeGameObject=twin;
        Reject(()=>Confirm(switched));
        Selection.activeGameObject=lamp;
        var modified=Review();
        lamp.GetComponent<BoxCollider>().size=Vector3.one*2f;
        Reject(()=>Confirm(modified));
        Assert.IsTrue(lamp && twin);
        Assert.AreEqual(2,scene.rootCount);
    }

    [Test]
    public void HiddenChildrenMultiSelectionAndProtectedObjectsAreRefused()
    {
        var token=Review();
        twin.transform.SetParent(lamp.transform);
        twin.hideFlags=HideFlags.HideInHierarchy;
        Reject(()=>Confirm(token));
        Reject(()=>Review());
        twin.hideFlags=HideFlags.None;
        twin.transform.SetParent(null);
        Selection.objects=new Object[]{lamp,twin};
        Reject(()=>Review());
        Selection.activeGameObject=lamp;
        lamp.hideFlags=HideFlags.NotEditable;
        Reject(()=>Review());
        lamp.hideFlags=HideFlags.None;
        Assert.IsTrue(lamp && twin);
    }
}
