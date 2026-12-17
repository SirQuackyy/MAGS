using System;
using System.Collections;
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
using UnityEngine.TestTools;
using Object=UnityEngine.Object;

// Only instantiate the lab's known Light prefab in the runner's own scratch
// scene. No scene saves, asset modification, Editor launch or mailbox calls.
public sealed class PreviewGroupLightTests
{
    const BindingFlags Static=BindingFlags.Static|BindingFlags.NonPublic|BindingFlags.Public;
    const string Prefab="Assets/Lantern.prefab";
    Type editor, commands;
    Scene scene;
    GameObject first, second, third;
    Object[] prior;
    Light a,b;
    Dictionary<string,GameObject> map;
    byte[] original;
    JObject armed;
    bool beforeReview;
    static Type Find(string name) => AppDomain.CurrentDomain.GetAssemblies()
        .Select(assembly=>assembly.GetType("Studio.AgentBridge."+name)).Single(type=>type!=null);
    JObject State() => (JObject)editor.GetMethod("State",Static).Invoke(null,null);
    string Id(GameObject go) => (string)editor.GetMethod("Id",Static).Invoke(null,new object[]{go});

    [UnitySetUp]
    public IEnumerator SetUp()
    {
        if (!File.Exists(".mags-disposable") || !File.Exists("Assets/Editor/PierLab.cs") ||
            !File.Exists(Prefab) || EditorApplication.isPlayingOrWillChangePlaymode)
            Assert.Ignore("Disposable North Pier EditMode only.");
        scene=SceneManager.GetActiveScene();
        Assert.IsTrue(scene.IsValid() && scene.isLoaded && string.IsNullOrEmpty(scene.path)
            && !EditorSceneManager.IsPreviewScene(scene),"Expected the runner's scratch scene");
        prior=Selection.objects;
        original=File.ReadAllBytes(Prefab);
        editor=Find("EditorObjects");
        commands=Find("EditorSelectionLights");
        var asset=AssetDatabase.LoadAssetAtPath<GameObject>(Prefab);
        // Subscribe before creating anything. Unity may defer hierarchyChanged
        // past several rapid updates. The test must observe its own creation
        // event before requesting the one and only review for this setup.
        void CreateTwins()
        {
            first=(GameObject)PrefabUtility.InstantiatePrefab(asset,scene);
            second=(GameObject)PrefabUtility.InstantiatePrefab(asset,scene);
            third=new GameObject("Pier Lantern");
            a=first.GetComponent<Light>();
            b=second.GetComponent<Light>();
            Assert.IsTrue(a && b && a.enabled && b.enabled && first.name==second.name);
            Selection.objects=new Object[]{first,second};
            State();
            map=new[]{first,second,third}.ToDictionary(Id);
        }
        foreach (var step in Refresh("fixture setup",create:CreateTwins)) yield return step;
        beforeReview=scene.isDirty;
        armed=Review();
        foreach (var step in Refresh("review",armed)) yield return step;
    }

    [TearDown]
    public void TearDown()
    {
        if (!first && !second && !third) return;
        Selection.objects=prior;
        foreach (var go in new[]{first,second,third})
        {
            if (!go) continue;
            if (go.TryGetComponent<Light>(out var light)) Undo.ClearUndo(light);
            Object.DestroyImmediate(go);
        }
        CollectionAssert.AreEqual(original,File.ReadAllBytes(Prefab));
    }

    JObject Request(bool enabled=false)
    {
        var state=State();
        var members=state["selectionGroup"]["members"];
        return new JObject {
            ["stage"]="review",["revision"]=state["revision"],["treeRevision"]=state["treeRevision"],
            ["expectedEpoch"]=state["epoch"],["value"]=enabled,
            ["expected"]=new JArray(members.Select(m=>new JObject {
                ["id"]=m["id"],["key"]=m["lightKey"],["enabled"]=m["lightEnabled"]
            }))
        };
    }

    JObject Run(JObject request) => (JObject)commands.GetMethod("Run",Static)
        .Invoke(null,new object[]{request,(Func<JObject>)State,map,(long)State()["treeRevision"]});
    JObject Review(int changes=2)
    {
        var request=Request();
        var response=Run(request);
        Assert.AreEqual(changes,(int)response["changed"]);
        Assert.AreEqual(32,((string)response["token"]).Length);
        request["token"]=response["token"];
        request["stage"]="apply";
        return request;
    }
    bool Ready(JObject request) => (bool)commands.GetMethod("Ready",Static)
        .Invoke(null,new object[]{(string)request["token"]});

    // A runner yield or a read-only status request is not an Editor update.
    // Our listener is registered after the offer and observes the real guard
    // before, between and after its two independent main-thread callbacks.
    IEnumerable Refresh(string phase,JObject request=null,Action create=null)
    {
        int selection=0,hierarchy=0,undo=0,updates=0,quiet=0;
        bool early=false,settled=false;
        void Selected() { selection++; quiet=0; }
        void Changed() { hierarchy++; quiet=0; }
        void Undone() { undo++; quiet=0; }
        void Updated()
        {
            updates++;
            quiet++;
            if (request!=null && updates==1) early=Ready(request);
            if (request!=null && updates==2) settled=Ready(request);
        }
        if (request!=null) Assert.IsFalse(Ready(request),"An offer was armed in the review callback");
        Selection.selectionChanged+=Selected;
        EditorApplication.hierarchyChanged+=Changed;
        Undo.undoRedoPerformed+=Undone;
        EditorApplication.update+=Updated;
        double start=EditorApplication.timeSinceStartup;
        string Diagnostic() =>
            $"{phase}: updates={updates}, quiet={quiet}, selection events={selection}, hierarchy events={hierarchy}, "+
            $"Undo events={undo}, selected={Selection.count}, active twin={Selection.activeObject==first || Selection.activeObject==second}, "+
            $"pending={commands.GetField("pending",Static).GetValue(null)!=null}, "+
            $"elapsed={EditorApplication.timeSinceStartup-start:F3}s";
        try
        {
            create?.Invoke();
            do
            {
                int before=updates;
                while (updates==before)
                {
                    if (EditorApplication.timeSinceStartup-start>5) Assert.Fail(Diagnostic());
                    yield return null;
                }
                if (EditorApplication.timeSinceStartup-start>5) Assert.Fail(Diagnostic());
            } while (request!=null ? updates<2 : quiet<2 || (create!=null && hierarchy==0));
            if (request!=null)
            {
                Assert.IsFalse(early,"Armed after only one update. "+Diagnostic());
                Assert.IsTrue(settled && Ready(request),Diagnostic());
            }
        }
        finally
        {
            EditorApplication.update-=Updated;
            Selection.selectionChanged-=Selected;
            EditorApplication.hierarchyChanged-=Changed;
            Undo.undoRedoPerformed-=Undone;
        }
    }
    void Reject(JObject request)
    {
        var ex=Assert.Throws<TargetInvocationException>(()=>Run(request));
        Assert.AreEqual("CliException",ex.InnerException?.GetType().Name,ex.ToString());
    }
    static bool Overridden(Light light)
    {
        using var obj=new SerializedObject(light);
        return obj.FindProperty("m_Enabled").prefabOverride;
    }

    [Test]
    public void OneUndoRestoresBothPrefabLightsAndTheirInheritedValues()
    {
        Assert.IsFalse(Overridden(a) || Overridden(b));
        var request=armed;
        Assert.AreEqual(beforeReview,scene.isDirty);
        Assert.IsTrue(a.enabled && b.enabled);
        var response=Run(request);
        Assert.AreEqual(2,(int)response["changed"]);
        Assert.IsTrue((bool)response["applied"] && !a.enabled && !b.enabled && scene.isDirty);
        Assert.IsTrue(Overridden(a) && Overridden(b));
        Assert.IsTrue(AssetDatabase.LoadAssetAtPath<GameObject>(Prefab).GetComponent<Light>().enabled);
        Reject(request);
        Undo.PerformUndo();
        Assert.IsTrue(a.enabled && b.enabled);
        Assert.IsFalse(Overridden(a) || Overridden(b));
        CollectionAssert.AreEquivalent(new Object[]{first,second},Selection.objects);
    }

    [UnityTest]
    public IEnumerator MixedStatesOnlyAffectTheMemberThatNeedsAChange()
    {
        Undo.IncrementCurrentGroup();
        Undo.RecordObject(b,"Fixture Light");
        b.enabled=false;
        PrefabUtility.RecordPrefabInstancePropertyModifications(b);
        Undo.FlushUndoRecordObjects();
        Undo.IncrementCurrentGroup();
        Assert.IsTrue(Overridden(b));
        foreach (var step in Refresh("mixed setup")) yield return step;
        var request=Review(1);
        foreach (var step in Refresh("mixed review",request)) yield return step;
        Assert.AreEqual(1,(int)Run(request)["changed"]);
        Assert.IsTrue(!a.enabled && !b.enabled);
        Undo.PerformUndo();
        Assert.IsTrue(a.enabled && !b.enabled && !Overridden(a) && Overridden(b));
        Undo.PerformUndo(); // undo only the preceding, separately recorded fixture setup
        Assert.IsTrue(a.enabled && b.enabled && !Overridden(a) && !Overridden(b));
    }

    [UnityTest]
    public IEnumerator SettledOfferCannotSurviveExternalSelectionAwayAndBack()
    {
        Selection.objects=new Object[]{first,third};
        foreach (var step in Refresh("competing selection")) yield return step;
        Selection.objects=new Object[]{first,second};
        foreach (var step in Refresh("restored selection")) yield return step;
        Reject(armed);
        Assert.IsTrue(a.enabled && b.enabled && !Overridden(a) && !Overridden(b));
    }

    [Test]
    public void ObservedCompetingSelectionInvalidatesEvenBeforeDeferredNotification()
    {
        Selection.objects=new Object[]{first,third};
        State();
        Selection.objects=new Object[]{first,second};
        Reject(armed);
        Assert.IsTrue(a.enabled && b.enabled);
    }

    [Test]
    public void PollingTheSameSelectionCannotAdvanceAPendingReview()
    {
        var request=Review();
        for (int i=0;i<4;i++) State();
        Assert.IsFalse(Ready(request));
        Reject(request);
        Assert.IsTrue(a.enabled && b.enabled && !Overridden(a) && !Overridden(b));
    }

    [Test]
    public void CannotConfirmDuringTheReviewCallback()
    {
        Reject(Review());
        Assert.IsTrue(a.enabled && b.enabled);
    }

    [TestCase("cancel")]
    [TestCase("lost-token")]
    [TestCase("competing-offer")]
    [TestCase("competing-selection")]
    [TestCase("member-order")]
    [TestCase("replacement")]
    [TestCase("direction")]
    [TestCase("field")]
    [TestCase("protected")]
    [TestCase("revision")]
    public void GuardedFailuresNeverEditEitherTwin(string reason)
    {
        var request=armed;
        switch(reason)
        {
            case "cancel":
                request["stage"]="cancel";
                Assert.IsTrue((bool)Run(request)["cancelled"]);
                request["stage"]="apply";
                break;
            case "lost-token": request.Remove("token"); break;
            case "competing-offer": Review(); break;
            case "competing-selection":
                // Reproduce the original same-callback race exactly.
                request=Review();
                Selection.objects=new Object[]{first,third};
                Selection.objects=new Object[]{first,second};
                break;
            case "member-order": request["expected"]=new JArray(request["expected"].Reverse()); break;
            case "replacement": map[Id(second)]=first; break;
            case "direction": request["value"]=true; break;
            case "field": b.range+=2; break;
            case "protected": second.hideFlags=HideFlags.NotEditable; break;
            case "revision": request["revision"]=0; break;
        }
        Reject(request);
        Assert.IsTrue(a.enabled && b.enabled && !Overridden(a) && !Overridden(b));
    }

    [Test]
    public void OnlyEligibleCommonLightsCanBeReviewed()
    {
        Reject(Request(true));
        Selection.objects=new Object[]{first,third};
        Reject(Request());
        Assert.IsTrue(a.enabled && b.enabled);
    }
}
