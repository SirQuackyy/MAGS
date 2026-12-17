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
        // Subscribe before creation. A foreground Editor may defer its
        // notification past several updates. A background runner can omit
        // the notification altogether, even with both twins selected.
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

    // Only used before Review. Never advance or replace an existing offer
    // by polling. Validate the actual prefab Lights, not a same-name sibling.
    JToken FixtureIdentity(out long tree)
    {
        Assert.IsTrue(scene.IsValid() && scene.isLoaded && scene==SceneManager.GetActiveScene()
            && string.IsNullOrEmpty(scene.path) && !EditorSceneManager.IsPreviewScene(scene));
        var roots=scene.GetRootGameObjects();
        Assert.IsTrue(map.Count==3 && map.All(pair=>pair.Value && roots.Contains(pair.Value)
            && pair.Value.scene==scene && Id(pair.Value)==pair.Key),"Fixture roots changed");
        Assert.IsTrue(a && b && a==first.GetComponent<Light>() && b==second.GetComponent<Light>()
            && a.enabled && b.enabled && !Overridden(a) && !Overridden(b),"Fixture Lights changed");
        var state=State();
        tree=(long)state["treeRevision"];
        var group=(JObject)state["selectionGroup"];
        Assert.IsNotNull(group,"Missing exact twin group");
        var members=(JArray)group["members"];
        Assert.AreEqual(2,members.Count);
        CollectionAssert.AreEquivalent(new Object[]{first,second},Selection.objects);
        var primary=Selection.activeGameObject;
        Assert.IsTrue(primary==first || primary==second);
        Assert.AreEqual(Id(primary),(string)group["primary"]);
        var key=Find("EditorInspector").GetMethod("Key",Static);
        var signature=commands.GetMethod("Signature",Static);
        var signatures=new JArray();
        foreach (var light in new[]{a,b})
        {
            var row=members.Single(member=>(string)member["id"]==Id(light.gameObject));
            Assert.AreEqual((string)key.Invoke(null,new object[]{light}),(string)row["lightKey"]);
            Assert.IsTrue((bool)row["lightEnabled"]);
            signatures.Add((string)signature.Invoke(null,new object[]{light}));
        }
        return new JArray(state["epoch"],state["revision"],state["dirty"],group,
            new JArray(roots.Select(Id)),signatures);
    }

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
            LightFixtureProof proof=null;
            if (create!=null)
            {
                var identity=FixtureIdentity(out long tree);
                proof=new LightFixtureProof(identity,tree);
            }
            bool ready=false;
            do
            {
                int before=updates;
                while (updates==before)
                {
                    if (EditorApplication.timeSinceStartup-start>5) Assert.Fail(Diagnostic());
                    yield return null;
                }
                if (EditorApplication.timeSinceStartup-start>5) Assert.Fail(Diagnostic());
                if (proof!=null)
                {
                    var identity=FixtureIdentity(out long tree);
                    ready=proof.Observe(identity,tree,updates,quiet,hierarchy,undo,
                        EditorApplication.timeSinceStartup-start);
                }
                else ready=request!=null ? updates>=2 : quiet>=2;
            } while (!ready);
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
    public void SameNameLightDetailsStayOnTheirComponentsAndInvalidateAnEarlierReview()
    {
        JToken Read(JObject state,Light light)
        {
            var row=state["selectionGroup"]["members"].Single(m=>(string)m["id"]==Id(light.gameObject));
            var info=row["lightInfo"];
            Assert.AreEqual(1,(int)info["version"]);
            Assert.AreEqual((string)row["lightKey"],(string)info["key"]);
            Assert.AreEqual(light.type.ToString(),(string)info["type"]);
            Assert.AreEqual(light.range,(float)info["range"]);
            var c=light.color;
            CollectionAssert.AreEqual(new[]{c.r,c.g,c.b,c.a},info["rgba"].Values<float>().ToArray());
            return info;
        }
        var before=State();
        var left=Read(before,a);
        var right=Read(before,b);
        Assert.AreNotEqual((string)left["key"],(string)right["key"]);
        Assert.AreEqual(beforeReview,scene.isDirty);
        Undo.IncrementCurrentGroup();
        Undo.RecordObject(b,"Fixture mixed Light values");
        b.color=new Color(.25f,.75f,.125f,1f);
        b.range+=2.5f;
        PrefabUtility.RecordPrefabInstancePropertyModifications(b);
        Undo.FlushUndoRecordObjects();
        Undo.IncrementCurrentGroup();
        var mixed=State();
        Assert.Greater((long)mixed["revision"],(long)before["revision"]);
        Assert.IsTrue(JToken.DeepEquals(left,Read(mixed,a)));
        Assert.IsFalse(JToken.DeepEquals(right,Read(mixed,b)));
        Reject(armed);
        Assert.IsTrue(a.enabled && b.enabled);
        Undo.PerformUndo();
        var restored=State();
        Assert.IsTrue(JToken.DeepEquals(left,Read(restored,a)));
        Assert.IsTrue(JToken.DeepEquals(right,Read(restored,b)));
        CollectionAssert.AreEquivalent(new Object[]{first,second},Selection.objects);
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


// Fixture setup only. The live review retains its independent zero, one and
// two-update assertions. A delayed hierarchy callback restarts the quiet
// window. Neither a second offer nor an edit is used to force a notification.
internal sealed class LightFixtureProof
{
    readonly JToken expected;
    long tree;
    int updates, stable, notifications;

    internal LightFixtureProof(JToken identity,long initialTree)
    {
        expected=identity.DeepClone();
        tree=initialTree;
    }

    internal bool Observe(JToken identity,long currentTree,int callbacks,int quiet,int hierarchy,
        int undo,double elapsed)
    {
        if (undo!=0 || !JToken.DeepEquals(expected,identity))
            throw new InvalidOperationException("Fixture objects, selection or edits changed before review.");
        if (currentTree<tree || (currentTree!=tree && hierarchy==notifications))
            throw new InvalidOperationException("Unexplained hierarchy change before Light review.");
        if (callbacks<=updates) return false;
        if (notifications!=hierarchy || currentTree!=tree) stable=0;
        updates=callbacks;
        notifications=hierarchy;
        tree=currentTree;
        stable=Math.Min(quiet,stable+1);
        return hierarchy>0 ? stable>=2 : stable>=4 && elapsed>=0.75;
    }
}

public sealed class PreviewGroupLightSetupTests
{
    [Test]
    public void DelayedCreationNotificationRequiresTwoNewQuietUpdates()
    {
        var identity=new JArray("twins",3);
        var proof=new LightFixtureProof(identity,9);
        for (int i=1;i<=3;i++)
            Assert.IsFalse(proof.Observe(identity,9,i,i,0,0,i*0.1));
        Assert.IsFalse(proof.Observe(identity,10,4,0,1,0,0.8));
        Assert.IsFalse(proof.Observe(identity,10,5,1,1,0,0.9));
        Assert.IsFalse(proof.Observe(identity,11,6,1,2,0,1.0));
        Assert.IsTrue(proof.Observe(identity,11,7,2,2,0,1.1));
    }

    [Test]
    public void SilentRunnerRequiresDistinctExactSamplesWithoutEdits()
    {
        var identity=new JArray("twins",3);
        var proof=new LightFixtureProof(identity,9);
        for (int i=1;i<=4;i++)
            Assert.IsFalse(proof.Observe(identity,9,i,i,0,0,i*0.1));
        Assert.IsFalse(proof.Observe(identity,9,4,4,0,0,1.0),"Repeated read is not an update");
        Assert.IsFalse(proof.Observe(identity,9,5,1,0,0,1.1),"Selection event restarted quiet window");
        Assert.IsFalse(proof.Observe(identity,9,6,2,0,0,1.2));
        Assert.IsFalse(proof.Observe(identity,9,7,3,0,0,1.3));
        Assert.IsTrue(proof.Observe(identity,9,8,4,0,0,1.4));
        Assert.Throws<InvalidOperationException>(()=>proof.Observe(new JArray("twins",4),9,9,5,0,0,1.5));
        Assert.Throws<InvalidOperationException>(()=>proof.Observe(identity,10,9,5,0,0,1.5));
        Assert.Throws<InvalidOperationException>(()=>proof.Observe(identity,9,9,5,0,1,1.5));
    }
}
