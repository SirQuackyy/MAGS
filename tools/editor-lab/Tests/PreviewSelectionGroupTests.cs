using System;
using System.Collections.Generic;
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

// Test the same group request code as the interactive command. Do not call
// editor_objects during an exclusive test run or open/save any scene.
public sealed class PreviewSelectionGroupTests
{
    const BindingFlags Static=BindingFlags.Static|BindingFlags.NonPublic|BindingFlags.Public;
    Type api, groups;
    Object[] prior;
    GameObject root, a, b;
    string first, second;
    Dictionary<string,GameObject> map;
    static Type Find(string name) => AppDomain.CurrentDomain.GetAssemblies()
        .Select(assembly=>assembly.GetType("Studio.AgentBridge."+name)).Single(type=>type!=null);
    string Id(GameObject go) => (string)api.GetMethod("Id",Static).Invoke(null,new object[]{go});
    JObject State() => (JObject)api.GetMethod("State",Static).Invoke(null,null);
    JObject Request(params string[] ids)
    {
        var state=State();
        return new JObject {
            ["revision"]=state["revision"], ["expectedEpoch"]=state["epoch"],
            ["treeRevision"]=state["treeRevision"], ["ids"]=new JArray(ids),
            ["expected"]=state["selectionGroup"] is JObject group
                ? new JArray(group["members"].Select(m=>(string)m["id"])) : new JArray(first)
        };
    }
    void Select(JObject args)
    {
        var state=State();
        groups.GetMethod("Select",Static).Invoke(null,new object[]{args,state,map,(long)state["treeRevision"]});
    }

    [SetUp]
    public void SetUp()
    {
        if (!File.Exists(".mags-disposable") || !File.Exists("Assets/Editor/PierLab.cs") ||
            EditorApplication.isPlayingOrWillChangePlaymode) Assert.Ignore("Disposable North Pier EditMode only.");
        var scene=SceneManager.GetActiveScene();
        Assert.IsTrue(scene.IsValid() && scene.isLoaded && string.IsNullOrEmpty(scene.path)
            && !EditorSceneManager.IsPreviewScene(scene),"Expected the runner's scratch scene");
        api=Find("EditorObjects");
        groups=Find("EditorSelectionGroup");
        prior=Selection.objects;
        root=new GameObject("Group inspection fixture");
        a=new GameObject("Twin");
        b=new GameObject("Twin");
        a.transform.SetParent(root.transform,false);
        b.transform.SetParent(root.transform,false);
        b.transform.localPosition=new Vector3(3,0,0);
        b.SetActive(false);
        Selection.objects=new Object[]{a};
        first=(string)State()["selection"]["id"];
        second=Id(b);
        Assert.AreNotEqual(first,second);
        map=new Dictionary<string,GameObject>{{first,a},{second,b}};
    }

    [TearDown]
    public void TearDown()
    {
        if (!root) return;
        Selection.objects=prior;
        Object.DestroyImmediate(root);
    }

    [Test]
    public void SameNamedSiblingsCompareWithoutEditTargetAndCollapseToExactMember()
    {
        var dirty=a.scene.isDirty;
        var before=State();
        Select(Request(first,second));
        var state=State();
        Assert.AreEqual(1,(int)state["groupSelection"]);
        Assert.Greater((long)state["revision"],(long)before["revision"]);
        Assert.AreEqual(JTokenType.Null,state["selection"].Type);
        var group=state["selectionGroup"];
        Assert.AreEqual(2,(int)group["count"]);
        Assert.AreEqual(Id(Selection.activeGameObject),(string)group["primary"]);
        Assert.AreEqual((string)group["primary"],(string)group["members"][0]["id"]);
        var members=group["members"].ToDictionary(m=>(string)m["id"]);
        Assert.AreEqual(0,(float)members[first]["position"][0]);
        Assert.AreEqual(3,(float)members[second]["position"][0]);
        Assert.IsFalse((bool)members[second]["activeSelf"]);
        Assert.AreEqual(0L,api.GetMethod("ProjectionRevision",Static).Invoke(null,new object[]{Selection.activeGameObject}));
        Assert.AreEqual((long)state["revision"],(long)State()["revision"]);
        Select(Request(second));
        Assert.AreSame(b,Selection.activeGameObject);
        Assert.AreEqual(1,Selection.count);
        Assert.AreEqual(second,(string)State()["selection"]["id"]);
        Assert.AreEqual(dirty,b.scene.isDirty);
    }

    [Test]
    public void NonPrimaryTransformChangeInvalidatesGroupRevision()
    {
        Select(Request(first,second));
        var request=Request(second);
        (Selection.activeGameObject==a ? b : a).transform.localPosition=Vector3.up;
        Assert.Greater((long)State()["revision"],(long)request["revision"]);
        Reject(request);
    }

    void Reject(JObject request)
    {
        var before=Selection.objects;
        var error=Assert.Throws<TargetInvocationException>(()=>Select(request));
        Assert.AreEqual("CliException",error.InnerException?.GetType().Name,error.ToString());
        CollectionAssert.AreEquivalent(before,Selection.objects);
    }

    [TestCase("revision")]
    [TestCase("epoch")]
    [TestCase("hierarchy")]
    [TestCase("duplicate")]
    [TestCase("expected")]
    [TestCase("missing")]
    [TestCase("hidden")]
    [TestCase("rebound")]
    [TestCase("oversize")]
    public void BadRequestsNeverPartiallySelect(string issue)
    {
        var args=Request(first,second);
        switch (issue)
        {
            case "revision": args["revision"]=0; break;
            case "epoch": args["expectedEpoch"]="foreign"; break;
            case "hierarchy": args["treeRevision"]=0; break;
            case "duplicate": args["ids"]=new JArray(first,first); break;
            case "expected": args["expected"]=new JArray(second); break;
            case "missing": map.Remove(second); break;
            case "hidden": b.hideFlags=HideFlags.HideInHierarchy; break;
            case "rebound": map[second]=a; break;
            case "oversize": args["ids"]=new JArray(Enumerable.Range(0,17).Select(n=>n.ToString())); break;
        }
        Reject(args);
    }

    [Test]
    public void LargeAndMixedExternalSelectionNeverExposeOneEditableObject()
    {
        var all=Enumerable.Range(0,17).Select(n=>{
            var item=new GameObject("Element "+n);
            item.transform.SetParent(root.transform,false);
            return (Object)item;
        }).ToArray();
        Selection.objects=all;
        Assert.AreEqual(17,(int)State()["selectionGroup"]["count"]);
        Assert.AreEqual(0,State()["selectionGroup"]["members"].Count());
        Assert.AreEqual(JTokenType.Null,State()["selection"].Type);
        var mesh=new Mesh();
        try
        {
            Selection.objects=new Object[]{a,mesh};
            Assert.AreEqual(2,(int)State()["selectionGroup"]["count"]);
            Assert.IsNotEmpty((string)State()["selectionGroup"]["reason"]);
            Assert.AreEqual(JTokenType.Null,State()["selection"].Type);
        }
        finally
        {
            Selection.objects=new Object[]{a};
            Object.DestroyImmediate(mesh);
        }
    }
}
