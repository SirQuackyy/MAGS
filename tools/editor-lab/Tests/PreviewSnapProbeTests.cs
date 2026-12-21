#if UNITY_6000_0_OR_NEWER && (UNITY_EDITOR_OSX || UNITY_EDITOR_LINUX)
using System;
using System.IO;
using System.Linq;
using System.Reflection;
using Newtonsoft.Json.Linq;
using NUnit.Framework;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

// Request/receipt boundaries only. No active project gesture, socket, scene
// save or synthetic transform commit is needed to exercise these checks.
public sealed class PreviewSnapProbeTests
{
    const string Gesture="00000000000000000000000000000004";
    Type ticket;
    JObject begin, sample;

    static Type Find(string name)
    {
        var result=AppDomain.CurrentDomain.GetAssemblies()
            .Select(a=>a.GetType("Studio.AgentBridge."+name)).FirstOrDefault(t=>t!=null);
        Assert.NotNull(result,"Missing attached bridge type: "+name);
        return result;
    }

    [SetUp]
    public void SetUp()
    {
        if (!File.Exists(".mags-disposable")) Assert.Ignore("Disposable projects only");
        ticket=Find("PreviewSnapTicket");
        begin=new JObject {
            ["action"]="begin",["tool"]=1,["snapProbe"]=1,["axis"]=0,["id"]="GlobalObjectId_Example",
            ["owner"]="00000000000000000000000000000001",
            ["editorEpoch"]="00000000000000000000000000000002",
            ["session"]="00000000000000000000000000000003",
            ["scene"]="Assets/Example.unity",["revision"]=3,["treeRevision"]=2,["projection"]=7
        };
        sample=(JObject)begin.DeepClone();
        sample.Remove("tool");
        sample.Remove("snapProbe");
        sample["action"]="snapQuery";
        sample["gesture"]=Gesture;
        sample["kind"]="sourceVertex";
        sample["x"]=.25;
        sample["y"]=.75;
        sample["sequence"]=8;
        sample["capturedMs"]=1000;
        sample["issuedMs"]=1100;
        sample["ack"]=0;
    }

    object Create() => ticket.GetMethod("Create").Invoke(null,new object[]{begin,Gesture,7L});
    bool Take(object t) => (bool)ticket.GetMethod("Take").Invoke(t,new object[]{sample});
    bool Release(object t) => (bool)ticket.GetMethod("TakeRelease").Invoke(t,new object[]{sample});

    [Test]
    public void FreeLeaseCannotBecomeAnAxisOrSurfaceMove()
    {
        begin["snapFree"]=1;
        Assert.IsNull(Create(),"A read-only probe cannot negotiate a free move");
        begin.Remove("snapProbe");
        begin["snapEdit"]=1;
        begin["axis"]=1;
        Assert.IsNull(Create());
        begin["axis"]=0;
        var edit=Create();
        Assert.NotNull(edit);
        Assert.IsFalse(Take(edit),"A free lease rejects an unmarked sample");
        sample["snapFree"]=0;
        Assert.IsFalse(Take(edit),"The mode cannot change mid-gesture");
        sample["snapFree"]=1;
        Assert.IsTrue(Take(edit));
        sample["action"]="snapCommit";
        sample["kind"]="surface";
        sample["sequence"]=9;
        sample["planMove"]=1;
        Assert.IsFalse(Release(edit));
        sample["kind"]="targetVertex";
        sample["position"]=new JArray(1,2,3);
        Assert.IsFalse(Release(edit));
        sample.Remove("position");
        Assert.IsTrue(Release(edit));
        Assert.IsFalse(Release(edit));
    }

    [Test]
    public void FreeSurfaceLeaseAcceptsOnlyItsNegotiatedTarget()
    {
        begin.Remove("snapProbe");
        begin["snapEdit"]=1;
        begin["snapFree"]=2;
        var edit=Create();
        Assert.NotNull(edit);
        sample["snapFree"]=2;
        Assert.IsTrue(Take(edit));
        sample["action"]="snapCommit";
        sample["sequence"]=9;
        sample["planMove"]=1;
        sample["kind"]="targetVertex";
        Assert.IsFalse(Release(edit));
        sample["kind"]="surface";
        sample["snapFree"]=1;
        Assert.IsFalse(Release(edit));
        sample["snapFree"]=2;
        Assert.IsTrue(Release(edit));
        Assert.IsFalse(Release(edit));
    }

    [TestCase("surface")]
    [TestCase("targetVertex")]
    public void ReleaseRequiresWritableBeginAndASeparateFrame(string kind)
    {
        var probe=Create();
        begin.Remove("snapProbe");
        begin["snapEdit"]=1;
        var edit=Create();
        Assert.NotNull(edit);
        Assert.IsTrue(Take(edit));
        sample["action"]="snapCommit";
        sample["kind"]=kind;
        sample["planMove"]=1;
        Assert.IsFalse(Take(edit));
        Assert.IsFalse(Release(edit),"The source frame cannot also be the release");
        sample["sequence"]=9;
        Assert.IsFalse(Release(probe),"Read-only probes never commit");
        Assert.IsTrue(Release(edit));
        Assert.IsFalse(Release(edit),"The release frame cannot be replayed");
        sample["sequence"]=10;
        Assert.IsFalse(Release(edit),"A new frame cannot revive the consumed gesture");
    }

    [Test]
    public void ReleaseRefusesAClientPoseOrChangedBinding()
    {
        begin.Remove("snapProbe");
        begin["snapEdit"]=1;
        var edit=Create();
        Assert.IsTrue(Take(edit));
        sample["action"]="snapCommit";
        sample["sequence"]=9;
        sample["kind"]="surface";
        Assert.IsFalse(Release(edit),"A release must request a new verified move calculation");
        sample["planMove"]=1;
        sample["position"]=new JArray(1,2,3);
        Assert.IsFalse(Release(edit));
        sample.Remove("position");
        sample["treeRevision"]=3;
        Assert.IsFalse(Release(edit));
        sample["treeRevision"]=2;
        Assert.IsTrue(Release(edit));
        begin["snapProbe"]=1;
        Assert.IsNull(Create(),"One begin cannot request both modes");
    }

    [TestCase("snapProbe","0")]
    [TestCase("snapProbe","true")]
    [TestCase("tool","2")]
    [TestCase("tool","3")]
    [TestCase("axis","-1")]
    [TestCase("axis","3")]
    [TestCase("id","\"temporary-session-handle\"")]
    [TestCase("scene","null")]
    [TestCase("projection","0")]
    [TestCase("editorEpoch","\"no-session\"")]
    [TestCase("owner","null")]
    [TestCase("stream","1")]
    public void OnlyAProjectedMoveCanBegin(string key,string value)
    {
        Assert.NotNull(Create());
        begin[key]=JToken.Parse(value);
        Assert.IsNull(Create());
    }

    [TestCase("owner")]
    [TestCase("session")]
    [TestCase("editorEpoch")]
    [TestCase("gesture")]
    [TestCase("scene")]
    [TestCase("id")]
    [TestCase("axis")]
    [TestCase("projection")]
    [TestCase("revision")]
    [TestCase("treeRevision")]
    public void ReplacingTheRequestCannotRetargetTheIssuedMove(string key)
    {
        var t=Create();
        // Mutate the original as well. The ticket must own a snapshot.
        if (sample[key].Type==JTokenType.Integer) sample[key]=(long)sample[key]+1;
        else if (key=="scene") sample[key]="Assets/Other.unity";
        else if (key=="id") sample[key]="GlobalObjectId_Other";
        else sample[key]="aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        begin[key]=sample[key];
        Assert.IsFalse(Take(t));
    }

    [TestCase("x","-0.001")]
    [TestCase("y","1.01")]
    [TestCase("x","\"0.25\"")]
    [TestCase("y","null")]
    [TestCase("sequence","7")]
    [TestCase("sequence","6")]
    [TestCase("capturedMs","1.25")]
    [TestCase("issuedMs","0")]
    [TestCase("ack","-1")]
    [TestCase("projection","7.0")]
    [TestCase("kind","\"fallback\"")]
    [TestCase("action","\"commit\"")]
    [TestCase("point","[0,0,0]")]
    [TestCase("stream","3")]
    [TestCase("tool","1")]
    public void RejectMalformedAndPreBeginSamples(string key,string value)
    {
        sample[key]=JToken.Parse(value);
        Assert.IsFalse(Take(Create()));
    }

    [TestCase("sourceVertex","1",false)]
    [TestCase("targetVertex","true",false)]
    [TestCase("targetVertex","1.0",false)]
    [TestCase("targetVertex","\"1\"",false)]
    [TestCase("targetVertex","null",false)]
    [TestCase("targetVertex","0",false)]
    [TestCase("surface","2",false)]
    [TestCase("surface","1",true)]
    [TestCase("targetVertex","1",true)]
    public void MovePlanOptionIsTargetOnlyAndRequiresExactVersion(string kind,string version,bool allowed)
    {
        sample["kind"]=kind;
        sample["planMove"]=JToken.Parse(version);
        var t=Create();
        Assert.AreEqual(allowed,Take(t));
        sample["sequence"]=9;
        sample["global"]=true;
        Assert.IsFalse(Take(t),"Client may not replace the verified handle space");
        sample.Remove("global");
        sample.Remove("planMove");
        Assert.IsTrue(Take(t),"Legacy unplanned sample shape must still work");
    }

    [Test]
    public void RejectNonFiniteCoordinates()
    {
        var t=Create();
        foreach (var n in new[]{double.NaN,double.PositiveInfinity,double.NegativeInfinity})
        {
            sample["x"]=n;
            Assert.IsFalse(Take(t));
        }
    }

    [Test]
    public void OneClaimPerNewFrameAndSixteenTotal()
    {
        var t=Create();
        sample["x"]=0;
        sample["y"]=1;
        for (int i=0;i<16;i++)
        {
            sample["sequence"]=8+i;
            sample["kind"]=new[]{"sourceVertex","targetVertex","surface"}[i%3];
            Assert.IsTrue(Take(t));
            Assert.IsFalse(Take(t));
        }
        sample["sequence"]=24;
        Assert.IsFalse(Take(t));
    }

    [Test]
    public void CaptureAloneCannotAuthorizeADroppedOrExpiredFrame()
    {
        var type=Find("DeliveredSceneFrames");
        var history=Activator.CreateInstance(type,true);
        void Send(long n) => type.GetMethod("Record").Invoke(history,new object[]{n});
        bool Sent(long n) => (bool)type.GetMethod("Contains").Invoke(history,new object[]{n});
        Assert.IsFalse(Sent(0));
        Assert.IsFalse(Sent(-1));
        Send(7);
        Send(9);
        Assert.IsTrue(Sent(7));
        Assert.IsFalse(Sent(8));
        Assert.IsTrue(Sent(9));
        Send(7+32);
        Assert.IsFalse(Sent(7));
        Assert.IsTrue(Sent(39));
    }

    [Test]
    public void IndependentFrameReadDoesNotConsumeAlignmentAndRejectsStalePose()
    {
        var type=Find("PreviewAlignment");
        var history=Activator.CreateInstance(type,true);
        var scene=EditorSceneManager.NewPreviewScene();
        try
        {
            var lens=new GameObject("Snap test view");
            SceneManager.MoveGameObjectToScene(lens,scene);
            var view=lens.transform;
            type.GetMethod("Record").Invoke(history,new object[]{8L,1000L,0L,7L,view});
            bool Check(string method="Matches",long now=1150,long moved=0,long ack=0) =>
                (bool)type.GetMethod(method).Invoke(history,new object[]{sample,now,7L,moved,ack,view});
            Assert.IsFalse(Check(now:1451));
            Assert.IsFalse(Check(moved:8));
            Assert.IsFalse(Check(ack:1));
            Assert.IsTrue(Check());
            Assert.IsTrue(Check());
            Assert.IsTrue(Check("Claim"));
            Assert.IsFalse(Check("Claim"));
            view.position=Vector3.right;
            Assert.IsFalse(Check());
        }
        finally { EditorSceneManager.ClosePreviewScene(scene); }
    }

    [TestCase("snapQuery",null,"Editor changed or busy")]
    [TestCase("snapCommit",null,"Editor changed or busy")]
    [TestCase("snapQuery","snapEdit","Invalid desktop snap request.")]
    [TestCase("snapCommit","snapProbe","Invalid desktop snap request.")]
    [TestCase("update",null,"Invalid desktop snap request.")]
    public void DesktopFreeVertexSamplesPassOnlyTheExpectedCommandGate(
        string action,string beginMarker,string expected)
    {
        sample["editorEpoch"]="obsolete-fixture-epoch";
        sample["action"]=action;
        sample["snapFree"]=1;
        if (beginMarker!=null) sample[beginMarker]=1;
        var pending=Find("Bridge").GetField("s_snapRequest",BindingFlags.Static|BindingFlags.NonPublic);
        Assert.NotNull(pending);
        var previous=pending.GetValue(null);
        try
        {
            pending.SetValue(null,sample);
            var run=Find("EditorObjects").GetMethod("Run");
            var error=Assert.Throws<TargetInvocationException>(()=>run.Invoke(null,new object[]{sample}));
            Assert.AreEqual(expected,error.InnerException.Message);
        }
        finally { pending.SetValue(null,previous); }
    }

    [TestCase(true)]
    [TestCase(false)]
    public void DirectCommandInvocationHasNoDesktopAuthority(bool issuing)
    {
        var run=Find("EditorObjects").GetMethod("Run");
        var error=Assert.Throws<TargetInvocationException>(()=>run.Invoke(null,new object[]{issuing ? begin : sample}));
        Assert.AreEqual("Invalid desktop snap request.",error.InnerException.Message);
    }
}
#endif
