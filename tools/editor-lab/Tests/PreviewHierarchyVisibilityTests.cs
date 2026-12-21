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

// Exercise the installed native visibility manager only in the test runner's
// untitled scratch scene. The public writer requires a separate saved scene.
public sealed class PreviewHierarchyVisibilityTests
{
    const BindingFlags Static=BindingFlags.NonPublic|BindingFlags.Static;
    GameObject root, selected, child, twin;
    Object[] prior;
    int firstGroup;
    static SceneVisibilityManager View => SceneVisibilityManager.instance;

    static object Call(string method,params object[] args)
    {
        var type=AppDomain.CurrentDomain.GetAssemblies()
            .Select(a=>a.GetType("Studio.AgentBridge.EditorHierarchyView")).Single(t=>t!=null);
        return type.GetMethod(method,Static).Invoke(null,args);
    }

    static JObject Read(GameObject go) => (JObject)Call("Describe",go);
    static JObject Request(GameObject go,string field,bool value) => new JObject {
        ["field"]=field,["value"]=value,["expected"]=Read(go)
    };
    static void Refuse(GameObject go,JObject request)
    {
        var error=Assert.Throws<TargetInvocationException>(()=>Call("ApplyCurrent",go,request));
        Assert.AreEqual("CliException",error.InnerException.GetType().Name);
    }

    GameObject Add(string name,GameObject parent)
    {
        var go=new GameObject(name);
        go.transform.SetParent(parent.transform,false);
        return go;
    }

    [SetUp]
    public void SetUp()
    {
        if (!File.Exists(".mags-disposable") || !File.Exists("Assets/Editor/PierLab.cs") ||
            EditorApplication.isPlayingOrWillChangePlaymode) Assert.Ignore("Disposable North Pier only.");
        var scene=SceneManager.GetActiveScene();
        Assert.IsTrue(scene.IsValid() && scene.isLoaded && string.IsNullOrEmpty(scene.path) &&
            !EditorSceneManager.IsPreviewScene(scene) && !View.IsCurrentStageIsolated());
        prior=Selection.objects;
        Undo.FlushUndoRecordObjects();
        Undo.IncrementCurrentGroup();
        firstGroup=Undo.GetCurrentGroup();
        root=new GameObject("Hierarchy flags");
        selected=Add("Lantern",root);
        twin=Add("Lantern",root);
        child=Add("Child",selected);
        Selection.objects=new Object[] {selected};
    }

    [TearDown]
    public void TearDown()
    {
        if (!root) return;
        Undo.FlushUndoRecordObjects();
        Undo.RevertAllDownToGroup(firstGroup);
        foreach (var transform in root.GetComponentsInChildren<Transform>(true))
        {
            var go=transform.gameObject;
            if (View.IsHidden(go,false)) View.Show(go,false);
            if (View.IsPickingDisabled(go,false)) View.EnablePicking(go,false);
        }
        Selection.objects=prior;
        Object.DestroyImmediate(root);
    }

    [TestCase("hidden")]
    [TestCase("pickingDisabled")]
    public void OneNativeFlagHasItsOwnUndoAndExplicitInverse(string field)
    {
        Undo.RecordObject(twin.transform,"Unrelated transform");
        twin.transform.localPosition=Vector3.up;
        Undo.FlushUndoRecordObjects();
        var before=Request(selected,field,true);
        bool dirty=selected.scene.isDirty;
        Call("ApplyCurrent",selected,before);
        Assert.IsTrue((bool)Read(selected)[field]);
        Assert.IsFalse((bool)Read(selected)[field=="hidden" ? "pickingDisabled" : "hidden"]);
        Assert.IsNull(Call("PickTarget",selected));
        Assert.IsTrue(selected.activeSelf && child.activeSelf && twin.activeSelf);
        foreach (var other in new[] {child,twin,root})
        {
            Assert.IsFalse(View.IsHidden(other,false));
            Assert.IsFalse(View.IsPickingDisabled(other,false));
        }
        Assert.AreEqual(dirty,selected.scene.isDirty);
        Undo.PerformUndo();
        Assert.IsFalse((bool)Read(selected)[field]);
        Assert.AreEqual(Vector3.up,twin.transform.localPosition);
        Undo.PerformRedo();
        Assert.IsTrue((bool)Read(selected)[field]);
        Call("ApplyCurrent",selected,Request(selected,field,false));
        Assert.AreSame(selected,Call("PickTarget",selected));
        Assert.AreSame(child,Call("PickTarget",child));
        Refuse(selected,before); // same values, different native generation
        Assert.AreSame(selected,Selection.activeGameObject);
        Assert.AreEqual(dirty,selected.scene.isDirty);
        Assert.AreEqual(Vector3.up,twin.transform.localPosition);
    }

    [TestCase(true)]
    [TestCase(false)]
    public void ProtectedParentDoesNotAllowAChildToBypassIt(bool picking)
    {
        var before=Request(selected,"hidden",true);
        if (picking) View.DisablePicking(root,false); else View.Hide(root,false);
        Selection.activeGameObject=selected;
        StringAssert.Contains("parent",(string)Read(selected)["reason"]);
        Refuse(selected,before);
        Refuse(selected,Request(selected,"hidden",true));
        Assert.AreEqual(!picking,View.IsHidden(root,false));
        Assert.AreEqual(picking,View.IsPickingDisabled(root,false));
        Assert.IsFalse(View.IsHidden(selected,false));
    }

    [Test]
    public void DuplicateNamesMalformedFlagsAndUnsavedPublicWritesFailClosed()
    {
        Refuse(selected,Request(twin,"hidden",true));
        Refuse(selected,Request(selected,"activeSelf",false));
        Refuse(selected,Request(selected,"pickingDisabled",false));
        var wrong=Request(selected,"pickingDisabled",true);
        wrong["value"]="true";
        Refuse(selected,wrong);
        StringAssert.Contains("Save the scene",(string)((JObject)Call("Read",selected,"scope"))["reason"]);
        Assert.IsTrue(selected.activeSelf && twin.activeSelf);
        Assert.AreSame(selected,Call("PickTarget",selected));
        Assert.AreSame(twin,Call("PickTarget",twin));
    }

    [TestCase(true)]
    [TestCase(false)]
    public void VisiblePrefabMeshCannotSelectAProtectedOuterRoot(bool picking)
    {
        var asset=AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Lantern.prefab");
        Assert.IsNotNull(asset);
        var instance=(GameObject)PrefabUtility.InstantiatePrefab(asset,root.scene);
        instance.transform.SetParent(root.transform,false);
        var mesh=instance.GetComponentsInChildren<MeshRenderer>(true).First(r=>r.gameObject!=instance).gameObject;
        Assert.AreSame(instance,Call("PickTarget",mesh));
        if (picking) View.DisablePicking(instance,false); else View.Hide(instance,false);
        Assert.IsNull(Call("PickTarget",mesh));
        Assert.IsTrue(instance.activeSelf);
        if (picking) View.EnablePicking(instance,false); else View.Show(instance,false);
        Assert.AreSame(instance,Call("PickTarget",mesh));
        View.Hide(mesh,false);
        Assert.IsNull(Call("PickTarget",mesh));
    }
}
