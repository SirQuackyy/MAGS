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

// Only in an isolated, newly created subtree of the test runner's untitled
// active scene. A preview scene would bypass the production main-stage guard.
// The real editor_objects route separately checks epoch, role and hierarchy.
public class PreviewObjectDeleteTests
{
    const BindingFlags Static=BindingFlags.Public|BindingFlags.NonPublic|BindingFlags.Static;
    Type api;
    Scene scene;
    Object[] priorSelection;
    GameObject fixture, lamp, twin;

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
        scene=SceneManager.GetActiveScene();
        Assert.IsTrue(scene.IsValid() && scene.isLoaded && string.IsNullOrEmpty(scene.path)
            && !EditorSceneManager.IsPreviewScene(scene),"Expected the test runner's unsaved scratch scene");
        priorSelection=Selection.objects;
        fixture=new GameObject("Disposable delete fixture");
        lamp=new GameObject("Lantern");
        lamp.transform.SetParent(fixture.transform);
        twin=new GameObject("Lantern");
        twin.transform.SetParent(fixture.transform);
        Assert.IsTrue(lamp.scene==scene && twin.scene==scene && scene.path=="");
        lamp.AddComponent<BoxCollider>();
        Selection.activeGameObject=lamp;
    }

    [TearDown]
    public void TearDown()
    {
        if (!fixture) return;
        Selection.objects=priorSelection;
        foreach (var child in fixture.GetComponentsInChildren<Transform>(true)) Undo.ClearUndo(child.gameObject);
        Object.DestroyImmediate(fixture);
    }

    [Test]
    public void DeleteOnlyTheReviewedLeafAndUndoOnce()
    {
        var token=Review();
        Assert.AreEqual(2,fixture.transform.childCount);
        Confirm(token);
        Assert.IsTrue(!lamp && twin && scene.isDirty);
        Assert.AreEqual(1,fixture.transform.childCount);
        Reject(()=>Confirm(token));
        Undo.PerformUndo();
        Assert.AreEqual(2,fixture.transform.childCount);
        Assert.IsTrue(twin);
        Assert.AreEqual(1,fixture.GetComponentsInChildren<BoxCollider>(true).Length);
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
        Assert.AreEqual(2,fixture.transform.childCount);
    }

    [Test]
    public void OwnerAndHierarchyChangesInvalidateTheReviewedTwin()
    {
        var layer=Review();
        lamp.layer=lamp.layer==0 ? 2 : 0;
        Reject(()=>Confirm(layer));
        var activity=Review();
        lamp.SetActive(false);
        Reject(()=>Confirm(activity));
        lamp.SetActive(true);
        var parent=Review();
        fixture.name+=" changed";
        Reject(()=>Confirm(parent));
        var order=Review();
        twin.transform.SetAsFirstSibling();
        Reject(()=>Confirm(order));
        var protectedParent=Review();
        fixture.hideFlags=HideFlags.NotEditable;
        Reject(()=>Confirm(protectedParent));
        Reject(()=>Review());
        fixture.hideFlags=HideFlags.None;
        Assert.IsTrue(lamp && twin);
        Assert.AreEqual(2,fixture.transform.childCount);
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
        twin.transform.SetParent(fixture.transform);
        Selection.objects=new Object[]{lamp,twin};
        Reject(()=>Review());
        Selection.activeGameObject=lamp;
        lamp.hideFlags=HideFlags.NotEditable;
        Reject(()=>Review());
        lamp.hideFlags=HideFlags.None;
        Assert.IsTrue(lamp && twin);
    }
}
