using System;
using System.Globalization;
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

// The bridge assembly is deliberately not auto-referenced. Exercise its real
// edit and read contracts without linking the disposable editor tests to it.
public class PreviewInspectorEditTests
{
    const BindingFlags Static=BindingFlags.Public|BindingFlags.NonPublic|BindingFlags.Static;
    Type edit,read,json;
    Scene scene;
    GameObject go;
    BoxCollider box;
    object Call(Type type,string name,params object[] args) => type.GetMethod(name,Static).Invoke(null,args);
    object Parse(string text) => json.GetMethod("Parse",new[]{typeof(string)}).Invoke(null,new object[]{text});
    object Value(string raw) => json.GetProperty("Item",new[]{typeof(string)}).GetValue(
        Parse("{\"value\":"+raw+"}"),new object[]{"value"});
    static string Quote(string value) => "\""+value.Replace("\\","\\\\").Replace("\"","\\\"")+"\"";
    string Key(Component c) => c ? (string)Call(read,"Key",c) : "";
    string Signature(GameObject target,string key) => (string)Call(read,"Signature",target,key);
    object Request(Component c,string op,string extra="")
    {
        var key=Key(c);
        return Parse("{\"op\":"+Quote(op)+",\"key\":"+Quote(key)+",\"signature\":"+
            Quote(Signature(c ? c.gameObject : go,key))+extra+"}");
    }
    void Apply(object request,GameObject target=null) => Call(edit,"Apply",target ? target : go,request);
    object Set(Component c,string path,string raw) => Request(c,"set",",\"path\":"+Quote(path)+",\"value\":"+raw);

    static void Rejected(Action attempt)
    {
        var error=Assert.Throws<TargetInvocationException>(()=>attempt());
        Assert.AreEqual("CliException",error.InnerException?.GetType().Name,error.ToString());
    }

    [SetUp]
    public void SetUp()
    {
        if (!File.Exists(".mags-disposable")) Assert.Ignore("Disposable projects only");
        Type Find(string name) => AppDomain.CurrentDomain.GetAssemblies()
            .Select(a=>a.GetType("Studio.AgentBridge."+name)).FirstOrDefault(t=>t!=null);
        edit=Find("EditorInspectorEdit");
        read=Find("EditorInspector");
        if (edit==null || read==null) Assert.Ignore("Requires the editable Inspector bridge.");
        json=edit.GetMethod("Apply",Static).GetParameters()[1].ParameterType;
        scene=EditorSceneManager.NewPreviewScene();
        go=new GameObject("Editable inspector fixture");
        SceneManager.MoveGameObjectToScene(go,scene);
        box=go.AddComponent<BoxCollider>();
    }

    [TearDown]
    public void TearDown()
    {
        if (go)
        {
            foreach (var component in go.GetComponents<Component>()) if (component) Undo.ClearUndo(component);
            Undo.ClearUndo(go);
        }
        if (scene.IsValid()) EditorSceneManager.ClosePreviewScene(scene);
    }

    [Test]
    public void TypedValueIsVisibleThroughUnityAndOneUndoRestoresIt()
    {
        var before=box.center;
        var request=Set(box,"m_Center","[2.5,-1,3]");
        Apply(request);
        Assert.AreEqual(new Vector3(2.5f,-1,3),box.center);
        Rejected(()=>Apply(request));
        Undo.PerformUndo();
        Assert.AreEqual(before,box.center);
    }

#if UNITY_6000_0_OR_NEWER
    [Test]
    public void RendererLayerReviewKeepsUnsignedBitsAndRejectsChangedTablesBeforeOneUndo()
    {
        var renderer=go.AddComponent<MeshRenderer>();
        const string path="m_RenderingLayerMask";
        renderer.renderingLayerMask=0x80000001u;
        uint original=renderer.renderingLayerMask;
        Assert.AreEqual(0x80000001u,original);
        JObject patch=null;
        for (int n=0;;n++)
        {
            var panel=(JObject)Call(read,"Read",go,new JObject {
                ["page"]=0,["key"]=Key(renderer),["propertyPage"]=n
            });
            var detail=panel["detail"];
            var row=detail["properties"].SingleOrDefault(p=>(string)p["path"]==path);
            if (row!=null)
            {
                Assert.AreEqual(1,(int?)row["renderingMaskEdit"]);
                Assert.IsFalse((bool)row["editable"]);
                Assert.IsNull(row["layerTable"]);
                Assert.IsNull(row["layerMaskEdit"]);
                var preview=row["renderingMaskPreview"];
                Assert.AreEqual(original,(uint)preview["mask"]);
                Assert.IsNotEmpty((string)preview["slots"][0]);
                patch=(JObject)Request(renderer,"set");
                patch["path"]=path;
                patch["kind"]="RenderingLayerMask";
                patch["page"]=0;
                patch["propertyPage"]=n;
                patch["renderingReview"]=preview.DeepClone();
                patch["value"]=original^1u;
                break;
            }
            Assert.Less(n+1,(int)detail["pages"],"Missing Renderer mask");
        }
        int group=Undo.GetCurrentGroup();
        void Refuse(string key,JToken value)
        {
            var stale=(JObject)patch.DeepClone();
            if (value==null) stale.Remove(key); else stale[key]=value;
            Rejected(()=>Apply(stale));
        }
        Refuse("renderingReview",null);
        Refuse("page",null);
        Refuse("propertyPage",null);
        Refuse("propertyPage",99);
        Refuse("kind","LayerMask");
        Refuse("previousMask",unchecked((int)original));
        Refuse("layerTable",patch["renderingReview"]["slots"].DeepClone());
        Refuse("value",-2147483648L);
        Refuse("value",4294967296L);
        Refuse("value",0.5);
        Refuse("value",original);
        var wrong=(JObject)patch["renderingReview"].DeepClone();
        wrong["slots"][0]="Replaced";
        Refuse("renderingReview",wrong);
        wrong=(JObject)patch["renderingReview"].DeepClone();
        wrong["mask"]=1u;
        Refuse("renderingReview",wrong);
        for (int bit=1;bit<32;bit++)
            if (string.IsNullOrWhiteSpace((string)patch["renderingReview"]["slots"][bit]))
            {
                Refuse("value",original^(1u<<bit));
                break;
            }
        Assert.AreEqual(group,Undo.GetCurrentGroup());
        Assert.AreEqual(original,renderer.renderingLayerMask);
        Apply(patch);
        Assert.AreEqual(0x80000000u,renderer.renderingLayerMask);
        Rejected(()=>Apply(patch));
        Undo.PerformUndo();
        Assert.AreEqual(original,renderer.renderingLayerMask);
        Assert.IsTrue(box.enabled);
    }
#endif

    JObject ColorRequest(SpriteRenderer renderer,Color next)
    {
        int page=Array.IndexOf(go.GetComponents<Component>(),renderer)/8;
        for (int n=0;;n++)
        {
            var panel=(JObject)Call(read,"Read",go,new JObject {
                ["page"]=page, ["key"]=Key(renderer), ["propertyPage"]=n
            });
            var detail=panel["detail"];
            var row=detail["properties"].SingleOrDefault(p=>(string)p["path"]=="m_Color");
            if (row!=null)
            {
                Assert.AreEqual("color",(string)row["kind"]);
                Assert.IsTrue((bool)row["editable"]);
                var request=(JObject)Request(renderer,"set");
                request["path"]="m_Color";
                request["kind"]="color";
                request["previousColor"]=row["value"].DeepClone();
                request["value"]=new JArray(next.r,next.g,next.b,next.a);
                request["page"]=page;
                request["propertyPage"]=n;
                return request;
            }
            if (n+1>=(int)detail["pages"]) throw new AssertionException("Missing SpriteRenderer color.");
        }
    }

    [Test]
    public void ColorKeepsReviewedAlphaAndOneUndoRestoresTheExactRenderer()
    {
        var renderer=go.AddComponent<SpriteRenderer>();
        renderer.color=new Color(.5f,.25f,.75f,.31234568f);
        var before=renderer.color;
        Undo.RecordObject(box,"Unrelated collider change");
        box.center=Vector3.down;
        Undo.FlushUndoRecordObjects();
        var next=new Color(32f/255,160f/255,1f,before.a);
        var reviewed=ColorRequest(renderer,next);
        // Model the real JSON boundary. Compare Unity floats at their own
        // precision after Json.NET parses the decimal channels as doubles.
        var request=JObject.Parse(reviewed.ToString());
        Apply(request);
        Assert.AreEqual(next,renderer.color);
        CollectionAssert.AreEqual(new []{next.r,next.g,next.b,next.a},
            ColorRequest(renderer,before)["previousColor"].Values<float>().ToArray());
        Rejected(()=>Apply(request));
        Undo.PerformUndo();
        Assert.AreEqual(before,renderer.color);
        Assert.AreEqual(Vector3.down,box.center);
        Undo.PerformRedo();
        Assert.AreEqual(next,renderer.color);
        Undo.PerformUndo();
        Assert.AreEqual(before,renderer.color);
    }

    [Test]
    public void ColorRejectsRetypedStaleOrMalformedRequestsBeforeUndo()
    {
        var renderer=go.AddComponent<SpriteRenderer>();
        renderer.color=new Color(.25f,.5f,1f,.75f);
        var before=renderer.color;
        var valid=ColorRequest(renderer,new Color(.75f,.25f,.5f,0f));
        int group=Undo.GetCurrentGroup();
        bool dirty=scene.isDirty;
        void Reject(string key,JToken replacement)
        {
            var args=(JObject)valid.DeepClone();
            if (replacement==null) args.Remove(key); else args[key]=replacement;
            Rejected(()=>Apply(args));
            Assert.AreEqual(before,renderer.color);
            Assert.AreEqual(group,Undo.GetCurrentGroup());
            Assert.AreEqual(dirty,scene.isDirty);
        }
        Reject("previousColor",new JArray(before.r,before.g,before.b,1f));
        Reject("previousColor",new JArray(before.r,before.g,before.b));
        Reject("previousColor",new JArray(before.r,before.g,before.b,"0.75"));
        Reject("kind","vector4");
        Reject("propertyPage",9999);
        Reject("page",null);
        Reject("propertyPage",null);
        Reject("kind",null);
        Reject("value",new JArray(1f,1f,1f,"0.5"));
        Reject("value",valid["previousColor"].DeepClone());
        var other=(JObject)Set(box,"m_IsTrigger","true");
        other["previousColor"]=valid["previousColor"].DeepClone();
        Rejected(()=>Apply(other));
        Assert.IsFalse(box.isTrigger);
        Assert.AreEqual(group,Undo.GetCurrentGroup());
        renderer.color=Color.blue;
        Rejected(()=>Apply(valid));
        Assert.AreEqual(Color.blue,renderer.color);
        Assert.AreEqual(group,Undo.GetCurrentGroup());
    }

    JObject MaskRequest(Component component,int requested)
    {
        const string path="m_CullingMask";
        var request=(JObject)Request(component,"set");
        var target=component.gameObject;
        int slot=Array.IndexOf(target.GetComponents<Component>(),component);
        int page=slot/8;
        for (int n=0;;n++)
        {
            var panel=(JObject)Call(read,"Read",target,new JObject {
                ["page"]=page, ["key"]=Key(component), ["propertyPage"]=n
            });
            var detail=panel["detail"];
            var row=detail["properties"].SingleOrDefault(p=>(string)p["path"]==path);
            if (row!=null)
            {
                Assert.AreEqual("summary",(string)row["kind"]);
                Assert.AreEqual("LayerMask",(string)row["value"]);
                Assert.AreEqual(false,(bool)row["editable"]);
                Assert.AreEqual(1,(int)row["layerMaskEdit"]);
                CollectionAssert.AreEqual(Enumerable.Range(0,32).Select(i=>LayerMask.LayerToName(i)??"").ToArray(),
                    row["layerTable"].Values<string>().ToArray());
                request["layerTable"]=row["layerTable"].DeepClone();
                request["kind"]="LayerMask";
                request["previousMask"]=row["displayValues"][0].DeepClone();
                request["value"]=requested;
                request["path"]=path;
                request["page"]=page;
                request["propertyPage"]=n;
                return request;
            }
            if (n+1>=(int)detail["pages"]) throw new AssertionException("Missing culling mask.");
        }
    }

#if UNITY_6000_0_OR_NEWER
    JObject ColliderMaskRequest(string path,int requested,Component source=null)
    {
        if (!source) source=box;
        int page=Array.IndexOf(go.GetComponents<Component>(),source)/8;
        for (int n=0;;n++)
        {
            var panel=(JObject)Call(read,"Read",go,new JObject {
                ["page"]=page,["key"]=Key(source),["propertyPage"]=n
            });
            var detail=panel["detail"];
            var rows=detail["properties"];
            var row=rows.SingleOrDefault(p=>(string)p["path"]==path);
            if (row!=null)
            {
                Assert.AreEqual(2,(int?)row["layerMaskEdit"]);
                Assert.AreEqual("LayerMask",(string)row["value"]);
                Assert.AreEqual(false,(bool)row["editable"]);
                Assert.IsNull(row["renderingMaskPreview"]);
                Assert.IsNull(row["renderingMaskEdit"]);
                var pair=row["physicsOverride"];
                Assert.AreEqual(path,(string)pair["path"]);
                if (source is BoxCollider)
                {
                    Assert.AreEqual(1,(int)pair["version"]);
                    Assert.IsNull(pair["key"]);
                    Assert.IsNull(pair["owner"]);
                }
                else
                {
                    Assert.AreEqual(2,(int)pair["version"]);
                    Assert.AreEqual(Key(source),(string)pair["key"]);
                    Assert.AreEqual(source.GetType().FullName,(string)pair["owner"]);
                }
                Assert.AreEqual(2,rows.Count(p=>(int?)p["layerMaskEdit"]==2));
                if (source is Rigidbody body)
                {
                    Assert.AreEqual(body.includeLayers.value,(int)pair["include"]);
                    Assert.AreEqual(body.excludeLayers.value,(int)pair["exclude"]);
                    Assert.IsNull(pair["priority"]);
                    Assert.IsFalse(rows.Any(p=>(string)p["path"]=="m_LayerOverridePriority"));
                }
                else
                {
                    var collider=(Collider)source;
                    Assert.AreEqual(collider.includeLayers.value,(int)pair["include"]);
                    Assert.AreEqual(collider.excludeLayers.value,(int)pair["exclude"]);
                    Assert.AreEqual(collider.layerOverridePriority,(int)pair["priority"]);
                    Assert.IsTrue(rows.Any(p=>(string)p["path"]=="m_LayerOverridePriority" &&
                        (int)p["value"]==collider.layerOverridePriority));
                }
                var request=(JObject)Request(source,"set");
                request["path"]=path;
                request["kind"]="LayerMask";
                request["previousMask"]=row["displayValues"][0].DeepClone();
                request["value"]=requested;
                request["page"]=page;
                request["propertyPage"]=n;
                request["layerTable"]=row["layerTable"].DeepClone();
                request["physicsOverride"]=pair.DeepClone();
                return request;
            }
            Assert.Less(n+1,(int)detail["pages"],"Missing collider override");
        }
    }

    [TestCase("m_IncludeLayers")]
    [TestCase("m_ExcludeLayers")]
    public void RigidbodyOverrideHasNoColliderPriorityAndUndoLeavesItsAttachedShapesAlone(string path)
    {
        var capsule=go.AddComponent<CapsuleCollider>();
        var body=go.AddComponent<Rigidbody>();
        body.isKinematic=true;
        body.includeLayers=body.excludeLayers=1;
        box.includeLayers=box.excludeLayers=1;
        capsule.includeLayers=capsule.excludeLayers=1;
        capsule.layerOverridePriority=3;
        bool include=path=="m_IncludeLayers";
        const int wanted=int.MinValue|1;
        int Read() => include ? body.includeLayers.value : body.excludeLayers.value;
        int Other() => include ? body.excludeLayers.value : body.includeLayers.value;
        void CheckAttached()
        {
            Assert.AreEqual(body,capsule.attachedRigidbody);
            Assert.AreEqual(body,box.attachedRigidbody);
            Assert.AreEqual(1,capsule.includeLayers.value);
            Assert.AreEqual(1,capsule.excludeLayers.value);
            Assert.AreEqual(3,capsule.layerOverridePriority);
            Assert.AreEqual(1,box.includeLayers.value);
            Assert.AreEqual(1,box.excludeLayers.value);
        }
        var request=ColliderMaskRequest(path,wanted,body);
        int group=Undo.GetCurrentGroup();
        var change=(JObject)request.DeepClone();
        change["physicsOverride"]["priority"]=0;
        Rejected(()=>Apply(change));
        change["physicsOverride"]=ColliderMaskRequest(path,wanted,capsule)["physicsOverride"].DeepClone();
        Rejected(()=>Apply(change));
        if (include) body.excludeLayers=33; else body.includeLayers=33;
        change=(JObject)request.DeepClone();
        change["signature"]=Signature(go,Key(body));
        Rejected(()=>Apply(change));
        Assert.AreEqual(1,Read());
        Assert.AreEqual(33,Other());
        CheckAttached();
        Assert.AreEqual(group,Undo.GetCurrentGroup());
        request=ColliderMaskRequest(path,wanted,body);
        Apply(JObject.Parse(request.ToString()));
        Assert.AreEqual(wanted,Read());
        Assert.AreEqual(33,Other());
        Assert.AreEqual(wanted,(int)ColliderMaskRequest(path,0,body)["previousMask"]);
        CheckAttached();
        Undo.PerformUndo();
        Assert.AreEqual(1,Read());
        Assert.AreEqual(33,Other());
        CheckAttached();
    }

    [TestCase(typeof(CapsuleCollider),"m_IncludeLayers")]
    [TestCase(typeof(CapsuleCollider),"m_ExcludeLayers")]
    [TestCase(typeof(SphereCollider),"m_IncludeLayers")]
    [TestCase(typeof(SphereCollider),"m_ExcludeLayers")]
    [TestCase(typeof(MeshCollider),"m_IncludeLayers")]
    [TestCase(typeof(MeshCollider),"m_ExcludeLayers")]
    public void TypedColliderMaskRequiresBothTheReviewedShapeAndInstance(Type type,string path)
    {
        var source=(Collider)go.AddComponent(type);
        var twin=(Collider)go.AddComponent(type);
        const int initial=int.MinValue;
        const int wanted=initial|33;
        foreach (var collider in new[]{source,twin,box})
        {
            collider.includeLayers=collider.excludeLayers=initial;
            collider.layerOverridePriority=3;
        }
        bool include=path=="m_IncludeLayers";
        int Read(Collider c) => include ? c.includeLayers.value : c.excludeLayers.value;
        int Other(Collider c) => include ? c.excludeLayers.value : c.includeLayers.value;
        var patch=ColliderMaskRequest(path,wanted,source);
        int group=Undo.GetCurrentGroup();
        foreach (var replacement in new Collider[]{twin,box})
        {
            var retyped=ColliderMaskRequest(path,wanted,replacement);
            retyped["physicsOverride"]=patch["physicsOverride"].DeepClone();
            Rejected(()=>Apply(retyped));
        }
        foreach (var field in new[]{"owner","key","priority","path","version"})
        {
            var stale=(JObject)patch.DeepClone();
            stale["physicsOverride"][field]=field=="key" ? Key(twin) : "other";
            Rejected(()=>Apply(stale));
        }
        Assert.AreEqual(group,Undo.GetCurrentGroup());
        Assert.AreEqual(initial,Read(source));
        Apply(JObject.Parse(patch.ToString()));
        Assert.AreEqual(wanted,Read(source));
        Assert.AreEqual(initial,Other(source));
        Assert.AreEqual(initial,Read(twin));
        Assert.AreEqual(initial,Read(box));
        Assert.AreEqual(wanted,(int)ColliderMaskRequest(path,0,source)["previousMask"]);
        Rejected(()=>Apply(patch));
        Undo.PerformUndo();
        foreach (var collider in new[]{source,twin,box})
        {
            Assert.AreEqual(initial,Read(collider));
            Assert.AreEqual(initial,Other(collider));
            Assert.AreEqual(3,collider.layerOverridePriority);
        }
    }

    [TestCase("m_IncludeLayers")]
    [TestCase("m_ExcludeLayers")]
    public void ColliderOverridesNeverSwapEqualSidesAndUndoOnlyTheReviewedMask(string path)
    {
        box.layerOverridePriority=7;
        box.includeLayers=box.excludeLayers=0;
        box.isTrigger=true;
        int layer=go.layer;
        const int wanted=int.MinValue|33;
        bool include=path=="m_IncludeLayers";
        int Read() => include ? box.includeLayers.value : box.excludeLayers.value;
        int Other() => include ? box.excludeLayers.value : box.includeLayers.value;
        var patch=ColliderMaskRequest(path,wanted);
        int group=Undo.GetCurrentGroup();
        void Refuse(string key,JToken value)
        {
            var stale=(JObject)patch.DeepClone();
            if (value==null) stale.Remove(key); else stale[key]=value;
            Rejected(()=>Apply(stale));
        }
        Refuse("path",include ? "m_ExcludeLayers" : "m_IncludeLayers");
        Refuse("physicsOverride",null);
        Refuse("kind","RenderingLayerMask");
        Refuse("renderingReview",patch["physicsOverride"]);
        Refuse("previousMask",1);
        Refuse("propertyPage",null);
        Refuse("propertyPage",999);
        foreach (var k in new[]{"path","version","include","exclude","priority"})
        {
            var wrong=(JObject)patch["physicsOverride"].DeepClone();
            wrong[k]=19;
            Refuse("physicsOverride",wrong);
        }
        Assert.AreEqual(group,Undo.GetCurrentGroup());
        Assert.AreEqual(0,Read()|Other());
        Apply(JObject.Parse(patch.ToString()));
        Assert.AreEqual(wanted,Read());
        Assert.AreEqual(0,Other());
        Assert.AreEqual(wanted,(int)ColliderMaskRequest(path,0)["previousMask"]);
        Rejected(()=>Apply(patch));
        Undo.PerformUndo();
        Assert.AreEqual(0,Read()|Other());
        Assert.AreEqual(7,box.layerOverridePriority);
        Assert.AreEqual(layer,go.layer);
        Assert.IsTrue(box.isTrigger);
    }

    [Test]
    public void ChangedColliderPeerOrPriorityCannotBeBlessedByANewerComponentSignature()
    {
        box.includeLayers=0;
        box.excludeLayers=1;
        box.layerOverridePriority=4;
        var stale=ColliderMaskRequest("m_IncludeLayers",32);
        int group=Undo.GetCurrentGroup();
        box.excludeLayers=2;
        stale["signature"]=Signature(go,Key(box));
        Rejected(()=>Apply(stale));
        Assert.AreEqual(2,box.excludeLayers.value);
        box.excludeLayers=1;
        box.layerOverridePriority=5;
        stale["signature"]=Signature(go,Key(box));
        Rejected(()=>Apply(stale));
        Assert.AreEqual(5,box.layerOverridePriority);
        Assert.AreEqual(0,box.includeLayers.value);
        Assert.AreEqual(group,Undo.GetCurrentGroup());
    }
#endif

    [TestCase(false)]
    [TestCase(true)]
    public void CullingMaskKeepsTheHighBitAndOneNativeUndoRestoresOnlyThatField(bool light)
    {
        var c=light ? (Behaviour)go.AddComponent<Light>() : go.AddComponent<Camera>();
        c.enabled=false;
        int Current() => light ? ((Light)c).cullingMask : ((Camera)c).cullingMask;
        int before=Current(), layer=go.layer;
        Undo.RecordObject(box,"Unrelated collider change");
        box.center=Vector3.left;
        Undo.FlushUndoRecordObjects();
        const int wanted=int.MinValue|1;
        var request=MaskRequest(c,wanted);
        Apply(request);
        Assert.AreEqual(wanted,Current());
        Assert.AreEqual(wanted,(int)MaskRequest(c,0)["previousMask"]);
        Rejected(()=>Apply(request));
        Undo.PerformUndo();
        Assert.AreEqual(before,Current());
        Assert.AreEqual(Vector3.left,box.center);
        Assert.AreEqual(layer,go.layer);
        Assert.IsFalse(c.enabled);
        Undo.PerformRedo();
        Assert.AreEqual(wanted,Current());
        Undo.PerformUndo();
        Assert.AreEqual(before,Current());
    }

    [Test]
    public void CullingMaskRejectsStaleLayerNamesWrongPagesAndMalformedValuesBeforeUndo()
    {
        var camera=go.AddComponent<Camera>();
        camera.enabled=false;
        int before=camera.cullingMask;
        var valid=MaskRequest(camera,0);
        int group=Undo.GetCurrentGroup();
        bool dirty=scene.isDirty;
        void Reject(string key,JToken replacement)
        {
            var args=(JObject)valid.DeepClone();
            if (replacement==null) args.Remove(key); else args[key]=replacement;
            Rejected(()=>Apply(args));
            Assert.AreEqual(before,camera.cullingMask);
            Assert.AreEqual(group,Undo.GetCurrentGroup());
            Assert.AreEqual(dirty,scene.isDirty);
        }
        var wrong=(JArray)valid["layerTable"].DeepClone();
        wrong[31]="Replaced name";
        Reject("layerTable",wrong);
        Reject("layerTable",new JArray());
        Reject("previousMask",before^1);
        Reject("kind","int");
        foreach (string missing in new[]{"kind","page","propertyPage","previousMask","layerTable"}) Reject(missing,null);
        Reject("propertyPage",9999);
        Reject("value",true);
        Reject("value",0.5);
        Reject("value",2147483648L);
        Reject("value",before);
    }

    [Test]
    public void CullingMaskChecksLayerTableAgainAfterOpeningUndoAndCannotOverrideAnotherFieldType()
    {
        var camera=go.AddComponent<Camera>();
        camera.enabled=false;
        int before=camera.cullingMask;
        var request=MaskRequest(camera,0);
        int calls=0;
        void Rebind()
        {
            calls++;
            request["layerTable"][0]="Different layer";
        }
        Rejected(()=>Call(edit,"ApplyGuarded",go,request,(Action)Rebind));
        Assert.AreEqual(1,calls);
        Assert.AreEqual(before,camera.cullingMask);
        var other=(JObject)Set(box,"m_IsTrigger","true");
        other["kind"]="LayerMask";
        other["previousMask"]=0;
        other["layerTable"]=request["layerTable"].DeepClone();
        Rejected(()=>Apply(other));
        Assert.IsFalse(box.isTrigger);
        Assert.AreEqual(before,camera.cullingMask);
    }

    [Test]
    public void PropertyAndSlotPagesMustMatchBeforeUndoAndNativeReadback()
    {
        for (int i=0;i<6;i++) go.AddComponent<BoxCollider>();
        var camera=go.AddComponent<Camera>();
        camera.enabled=false;
        string key=Key(camera);
        int page=Array.IndexOf(go.GetComponents<Component>(),camera)/8;
        Assert.Greater(page,0);
        const string path="m_NormalizedViewPortRect";
        JObject Detail(int n) => (JObject)((JObject)Call(read,"Read",go,new JObject {
            ["page"]=page, ["key"]=key, ["propertyPage"]=n
        }))["detail"];
        int pages=(int)Detail(0)["pages"];
        Assert.Greater(pages,1);
        int fieldPage=Enumerable.Range(0,pages).Single(n=>
            Detail(n)["properties"].Any(p=>(string)p["path"]==path));
        var initial=camera.rect;
        var valid=(JObject)Request(camera,"set");
        valid["path"]=path; valid["kind"]="Rect";
        valid["value"]=new JArray(.125,.25,.75,.5);
        valid["page"]=page; valid["propertyPage"]=fieldPage;
        int group=Undo.GetCurrentGroup();
        bool dirty=scene.isDirty;
        void Wrong(string field,JToken value)
        {
            var request=(JObject)valid.DeepClone();
            request[field]=value;
            Rejected(()=>Apply(request));
            Assert.AreEqual(group,Undo.GetCurrentGroup());
            Assert.AreEqual(dirty,scene.isDirty);
            Assert.AreEqual(initial,camera.rect);
        }
        Wrong("page",0); // valid page, different slot
        Wrong("propertyPage",(fieldPage+1)%pages);
        Wrong("propertyPage",9999);
        Wrong("propertyPage",-1);
        Wrong("propertyPage",fieldPage.ToString(CultureInfo.InvariantCulture));
        Wrong("page",JValue.CreateNull());
        Wrong("nested",new JObject());
        var toggle=(JObject)Request(camera,"toggle");
        toggle["page"]=0; toggle["propertyPage"]=fieldPage; toggle["value"]=true;
        Rejected(()=>Apply(toggle));
        Assert.IsFalse(camera.enabled);
        Assert.AreEqual(group,Undo.GetCurrentGroup());
        Apply(valid);
        Assert.AreEqual(new Rect(.125f,.25f,.75f,.5f),camera.rect);
        var current=Detail(fieldPage)["properties"].Single(p=>(string)p["path"]==path);
        CollectionAssert.AreEqual(new[]{.125f,.25f,.75f,.5f},current["displayValues"].Values<float>());
        Undo.PerformUndo();
        Assert.AreEqual(initial,camera.rect);
        Assert.AreEqual(key,Key(camera));
    }

    [Test]
    public void ViewportEditRequiresTheAdvertisedTypeAndOneUndoRestoresTheWholeRect()
    {
        var camera=go.AddComponent<Camera>();
        camera.enabled=false;
        var original=camera.rect;
        const string path="m_NormalizedViewPortRect", raw="[0.125,0.25,0.75,0.5]";
        using var so=new SerializedObject(camera);
        using var viewport=so.FindProperty(path);
        Assert.IsNotNull(viewport);
        var row=(JObject)Call(read,"Property",viewport);
        Assert.AreEqual("Rect",(string)row["coordinateEdit"]);
        Assert.AreEqual("summary",(string)row["kind"]);
        Assert.IsFalse((bool)row["editable"],"Legacy summary stays read-only.");
        object Edit(string kind,string text) =>
            Request(camera,"set",",\"kind\":"+Quote(kind)+",\"path\":"+Quote(path)+",\"value\":"+text);
        var request=Edit("Rect",raw);
        int group=Undo.GetCurrentGroup();
        Rejected(()=>Apply(Set(camera,path,raw)));
        Rejected(()=>Apply(Edit("RectInt",raw)));
        Rejected(()=>Apply(Edit("Rect","[0,0,1,-0.25]")));
        Assert.AreEqual(group,Undo.GetCurrentGroup());
        Assert.AreEqual(original,camera.rect);
        Apply(request);
        Assert.AreEqual(new Rect(.125f,.25f,.75f,.5f),camera.rect);
        Rejected(()=>Apply(request));
        Undo.PerformUndo();
        Assert.AreEqual(original,camera.rect);
        camera.hideFlags|=HideFlags.NotEditable;
        using var locked=new SerializedObject(camera);
        using var field=locked.FindProperty(path);
        Assert.IsNull(((JObject)Call(read,"Property",field))["coordinateEdit"]);
        Rejected(()=>Apply(Edit("Rect",raw)));
        Assert.AreEqual(original,camera.rect);
    }

    [TestCase("m_Enabled","false")]
    [TestCase("m_GameObject","null")]
    [TestCase("m_Center.x","5")]
    [TestCase("m_Center","[1,2]")]
    [TestCase("m_Center","[1,2,3,4]")]
    [TestCase("m_Center","[1,2,\"3\"]")]
    [TestCase("m_Center","[1,2,1e99]")]
    [TestCase("m_Center","[0,0,0]")]
    [TestCase("m_IsTrigger","1")]
    [TestCase("m_Size.Array.size","0")]
    [TestCase("doesNotExist","false")]
    public void MalformedHiddenAndNoOpFieldsDoNotRecordUndo(string path,string value)
    {
        var request=Set(box,path,value);
        var before=Undo.GetCurrentGroup();
        Rejected(()=>Apply(request));
        Assert.AreEqual(before,Undo.GetCurrentGroup());
        Assert.AreEqual(Vector3.zero,box.center);
        Assert.IsTrue(box.enabled);
        Assert.IsFalse(box.isTrigger);
    }

    [Test]
    public void FieldChangesAndComponentListChangesInvalidateTheReview()
    {
        var field=Set(box,"m_Center","[1,2,3]");
        var toggle=Request(box,"toggle",",\"value\":false");
        var add=Request(null,"add",",\"type\":"+Quote(typeof(SphereCollider).AssemblyQualifiedName));
        box.size=Vector3.one*2f;
        Rejected(()=>Apply(field));
        Rejected(()=>Apply(toggle));
        go.AddComponent<AudioSource>();
        Rejected(()=>Apply(add));
        Assert.IsFalse(go.GetComponent<SphereCollider>());
        Assert.AreEqual(Vector3.one*2f,box.size);
        Assert.IsTrue(box.enabled);
    }

    [Test]
    public void ToggleIsAnExplicitBooleanWithOneUndo()
    {
        Rejected(()=>Apply(Request(box,"toggle")));
        Rejected(()=>Apply(Request(box,"toggle",",\"value\":0")));
        Rejected(()=>Apply(Request(box,"toggle",",\"value\":true")));
        var request=Request(box,"toggle",",\"value\":false");
        Apply(request);
        Assert.IsFalse(box.enabled);
        Rejected(()=>Apply(request));
        Undo.PerformUndo();
        Assert.IsTrue(box.enabled);
    }

    [TestCase(false)]
    [TestCase(true)]
    public void ComponentCallbackKeepsItsOwnUndoGroupEvenWhenTheEditFails(bool reject)
    {
        var other=new GameObject("Unrelated callback target");
        SceneManager.MoveGameObjectToScene(other,scene);
        try
        {
            int callbackGroup=-1;
            void Callback()
            {
                Undo.IncrementCurrentGroup();
                callbackGroup=Undo.GetCurrentGroup();
                Undo.RegisterCompleteObjectUndo(other.transform,"Unrelated callback");
                other.transform.position=Vector3.right;
            }
            void Write()
            {
                Undo.RegisterCompleteObjectUndo(box,"Inspector edit");
                box.enabled=false;
                Callback();
                if (reject) throw new InvalidOperationException("Validation failed after callback");
            }
            var error=Assert.Throws<TargetInvocationException>(()=>
                Call(edit,"Change",go,"Inspector edit",(Action)Write));
            Assert.AreEqual("CliException",error.InnerException?.GetType().Name);
            StringAssert.Contains("may have applied",error.InnerException.Message);
            Assert.AreEqual(callbackGroup,Undo.GetCurrentGroup());
            Assert.AreEqual(Vector3.right,other.transform.position);
            Assert.IsFalse(box.enabled);
            Undo.PerformUndo();
            Assert.AreEqual(Vector3.zero,other.transform.position);
            Assert.IsFalse(box.enabled,"Undoing the callback must leave the Inspector edit intact.");
            Undo.PerformUndo();
            Assert.IsTrue(box.enabled);
        }
        finally
        {
            Undo.ClearUndo(other.transform);
            Object.DestroyImmediate(other);
        }
    }

    [Test]
    public void RejectedEditRevertsOnlyItsOwnGroupAndLeavesInspectorUsable()
    {
        Apply(Set(box,"m_Center","[3,0,0]"));
        void Write()
        {
            Undo.RegisterCompleteObjectUndo(box,"Rejected Inspector edit");
            box.enabled=false;
            throw new InvalidOperationException("Validation failed");
        }
        var error=Assert.Throws<TargetInvocationException>(()=>
            Call(edit,"Change",go,"Rejected Inspector edit",(Action)Write));
        Assert.IsInstanceOf<InvalidOperationException>(error.InnerException);
        Assert.IsTrue(box.enabled);
        Assert.AreEqual(Vector3.right*3,box.center);
        Undo.PerformUndo();
        Assert.AreEqual(Vector3.zero,box.center);
        Apply(Request(box,"toggle",",\"value\":false"));
        Assert.IsFalse(box.enabled);
    }

    [TestCase("set")]
    [TestCase("toggle")]
    [TestCase("remove")]
    [TestCase("add")]
    public void CaptureChangesDuringUndoSetupAreNeverWrittenOverOrRolledBack(string op)
    {
        object request=op=="set" ? Set(box,"m_Center","[2,3,4]") :
            op=="toggle" ? Request(box,"toggle",",\"value\":false") :
            op=="add" ? Request(null,"add",",\"type\":"+Quote(typeof(SphereCollider).AssemblyQualifiedName)) :
            Request(box,"remove");
        int checkedCount=0;
        void DuringSetup()
        {
            checkedCount++;
            // Model a pending callback flushed while opening the Undo group.
            // Its own record must survive the failed Inspector preflight.
            Undo.RegisterCompleteObjectUndo(box,"Independent change during preflight");
            if (op=="add") box.enabled=false;
            else box.center=new Vector3(7,8,9);
        }
        Rejected(()=>Call(edit,"ApplyGuarded",go,request,(Action)DuringSetup));
        Assert.AreEqual(1,checkedCount);
        Assert.IsTrue(box && !go.GetComponent<SphereCollider>());
        Assert.AreEqual(op!="add",box.enabled);
        Assert.AreEqual(op=="add" ? Vector3.zero : new Vector3(7,8,9),box.center);
        Undo.PerformUndo();
        Assert.IsTrue(box.enabled);
        Assert.AreEqual(Vector3.zero,box.center);
    }

    [Test]
    public void ANewUndoOwnerBetweenPreflightAndWriteNeverReceivesTheInspectorEdit()
    {
        int group=-1;
        void DuringSetup()
        {
            Undo.IncrementCurrentGroup();
            group=Undo.GetCurrentGroup();
            Undo.RegisterCompleteObjectUndo(go.transform,"Independent change");
            go.transform.position=Vector3.right;
        }
        Rejected(()=>Call(edit,"ApplyGuarded",go,Set(box,"m_Center","[1,2,3]"),(Action)DuringSetup));
        Assert.AreEqual(group,Undo.GetCurrentGroup());
        Assert.AreEqual(Vector3.zero,box.center);
        Assert.AreEqual(Vector3.right,go.transform.position);
        Undo.PerformUndo();
        Assert.AreEqual(Vector3.zero,go.transform.position);
    }

    [Test]
    public void FailedPostFlushCheckRollsBackOnlyTheOwnedWrite()
    {
        Apply(Set(box,"m_Center","[5,0,0]"));
        bool readback=false;
        void Write()
        {
            Undo.RecordObject(box,"Rejected toggle");
            box.enabled=false;
        }
        void Verify()
        {
            readback=true;
            throw new InvalidOperationException("Late rejection");
        }
        var error=Assert.Throws<TargetInvocationException>(()=>
            Call(edit,"GroupChange",go,"Readback rejection",(Action)Write,(Action)Verify,null));
        Assert.IsInstanceOf<InvalidOperationException>(error.InnerException);
        Assert.IsTrue(readback && box.enabled);
        Assert.AreEqual(Vector3.right*5,box.center);
        Undo.PerformUndo();
        Assert.AreEqual(Vector3.zero,box.center);
    }

    [Test]
    public void AddThenRemoveUseDistinctUndoStepsAndNoImplicitDependencies()
    {
        var original=go.GetComponents<Component>().Length;
        var add=Request(null,"add",",\"type\":"+Quote(typeof(SphereCollider).AssemblyQualifiedName));
        Apply(add);
        var sphere=go.GetComponent<SphereCollider>();
        Assert.IsTrue(sphere);
        Assert.AreEqual(original+1,go.GetComponents<Component>().Length);
        Rejected(()=>Apply(add));
        Apply(Request(sphere,"remove"));
        Assert.IsFalse(go.GetComponent<SphereCollider>());
        Undo.PerformUndo();
        Assert.IsTrue(go.GetComponent<SphereCollider>());
        Undo.PerformUndo();
        Assert.IsFalse(go.GetComponent<SphereCollider>());
        Assert.AreEqual(original,go.GetComponents<Component>().Length);
    }

    [Test]
    public void AddedDuplicateOpensItsActualSecondPageAndUndoRestoresTheOrderedOriginals()
    {
        for (int i=0;i<6;i++) go.AddComponent<BoxCollider>();
        var slots=go.GetComponents<Component>();
        Assert.AreEqual(8,slots.Length);
        var add=Request(null,"add",",\"type\":"+Quote(typeof(BoxCollider).AssemblyQualifiedName));
        var added=(Component)Call(edit,"ApplyGuarded",go,add,null);
        Assert.IsTrue(added && !slots.Contains(added));
        var page=(JObject)Call(read,"ReadAdded",go,added);
        Assert.AreEqual(9,(int)page["count"]);
        Assert.AreEqual(2,(int)page["pages"]);
        Assert.AreEqual(1,(int)page["page"]);
        Assert.AreEqual(9,(int)page["focusSlot"]);
        Assert.AreEqual(9,(int)page["added"]["slot"]);
        Assert.AreEqual(typeof(BoxCollider).AssemblyQualifiedName,(string)page["added"]["type"]);
        Assert.AreEqual(Key(added),(string)page["added"]["key"]);
        Assert.AreEqual(Key(added),(string)page["components"][0]["key"]);
        Assert.AreEqual(Key(added),(string)page["detail"]["key"]);
        Assert.AreEqual(Signature(go,Key(added)),(string)page["signature"]);
        Undo.PerformUndo();
        Assert.IsFalse(added);
        CollectionAssert.AreEqual(slots,go.GetComponents<Component>());
        Rejected(()=>Call(read,"ReadAdded",go,added));
    }

    [Test]
    public void AddedReadRefusesAnotherOwnerAndDoesNotExposeAHiddenComponent()
    {
        var other=new GameObject("Other fixture owner");
        SceneManager.MoveGameObjectToScene(other,scene);
        try
        {
            var foreign=other.AddComponent<BoxCollider>();
            Rejected(()=>Call(read,"ReadAdded",go,foreign));
            box.hideFlags=HideFlags.HideInInspector;
            var page=(JObject)Call(read,"ReadAdded",go,box);
            Assert.AreEqual(2,(int)page["focusSlot"]);
            Assert.IsTrue((bool)page["components"][1]["hidden"]);
            Assert.IsNull(page["detail"]);
        }
        finally { Object.DestroyImmediate(other); }
    }

    [Test]
    public void CatalogPrerequisiteNeverImplicitlyAddsTheJointOrReusesAnOldApproval()
    {
        var catalog=edit.Assembly.GetType("Studio.AgentBridge.InspectorCatalog",true);
        JObject Entry(Type type)
        {
            var page=(JObject)Call(catalog,"Page",go,new JObject { ["query"]=type.FullName, ["page"]=0 });
            var row=(JObject)page["items"][0];
            Assert.AreEqual(type.AssemblyQualifiedName,(string)row["type"]);
            Assert.AreEqual(Signature(go,""),(string)page["signature"]);
            return row;
        }
        JObject Add(Type type)
        {
            var request=(JObject)Request(null,"add");
            request["type"]=type.AssemblyQualifiedName;
            return request;
        }

        var previous=Add(typeof(FixedJoint));
        int baseline=Undo.GetCurrentGroup();
        var blocked=Entry(typeof(FixedJoint));
        Assert.IsNotEmpty((string)blocked["reason"]);
        Assert.AreEqual(typeof(Rigidbody).AssemblyQualifiedName,(string)blocked["prerequisite"]);
        Assert.AreEqual(typeof(Rigidbody2D).AssemblyQualifiedName,(string)Entry(typeof(FixedJoint2D))["prerequisite"]);
        Assert.AreEqual(typeof(MeshFilter).AssemblyQualifiedName,(string)Entry(typeof(MeshRenderer))["prerequisite"]);
        Assert.IsEmpty((string)Entry(typeof(Rigidbody))["reason"]);
        Assert.AreEqual(baseline,Undo.GetCurrentGroup());
        Rejected(()=>Apply(previous));
        Assert.IsFalse(go.GetComponent<Rigidbody>());
        Assert.IsFalse(go.GetComponent<FixedJoint>());

        Apply(Add(typeof(Rigidbody)));
        Assert.IsTrue(go.GetComponent<Rigidbody>());
        Assert.IsFalse(go.GetComponent<FixedJoint>());
        Rejected(()=>Apply(previous));
        Assert.IsEmpty((string)Entry(typeof(FixedJoint))["reason"]);
        Assert.IsNull(Entry(typeof(FixedJoint))["prerequisite"]);
        // A conflicting 3D body prevents the 2D prerequisite from being offered.
        Assert.IsNull(Entry(typeof(FixedJoint2D))["prerequisite"]);
        Apply(Add(typeof(FixedJoint)));
        Assert.IsTrue(go.GetComponent<FixedJoint>());
        Undo.PerformUndo();
        Assert.IsFalse(go.GetComponent<FixedJoint>());
        Assert.IsTrue(go.GetComponent<Rigidbody>());
        Undo.PerformUndo();
        Assert.IsFalse(go.GetComponent<Rigidbody>());
        Assert.IsTrue(box);
    }

    Type Picker => edit.Assembly.GetType("Studio.AgentBridge.InspectorCatalog",true);
    JObject ParticleRequest(Type primary)
    {
        var page=(JObject)Call(Picker,"Page",go,new JObject { ["query"]=primary.FullName,["page"]=0 });
        var row=page["items"][0];
        Assert.AreEqual(primary.AssemblyQualifiedName,(string)row["type"]);
        Assert.IsNotEmpty((string)row["reason"],"Older clients must never issue a plain add.");
        Assert.IsNull(row["prerequisite"]);
        Assert.IsNull(row["audioPair"]);
        var offer=row["particlePair"];
        Assert.IsNotNull(offer);
        Assert.AreEqual(1,(int)offer["version"]);
        Assert.AreEqual(row["type"],offer["primary"]);
        Assert.AreEqual((primary==typeof(ParticleSystem)?typeof(ParticleSystemRenderer):
                         typeof(ParticleSystem)).AssemblyQualifiedName,(string)offer["extra"]);
        Assert.IsFalse((bool)offer["playOnAwake"]);
        Assert.IsFalse((bool)offer["loop"]);
        return new JObject { ["op"]="addParticles",["type"]=row["type"],["label"]=row["name"],
            ["particlePair"]=offer,["signature"]=page["signature"],["query"]=page["query"],["page"]=0 };
    }

    [TestCase(typeof(ParticleSystem))]
    [TestCase(typeof(ParticleSystemRenderer))]
    public void NativeParticlePairOpensRequestedSlotAndUndoesBothTogether(Type primary)
    {
        bool renderer=primary==typeof(ParticleSystemRenderer);
        // One native pair straddling the page boundary, whichever row was chosen.
        for (int i=0;i<5;i++) go.AddComponent<BoxCollider>();
        var before=go.GetComponents<Component>();
        var request=ParticleRequest(primary);
        var plain=(JObject)Request(null,"add");
        plain["type"]=primary.AssemblyQualifiedName;
        Rejected(()=>Apply(plain));
        var pair=(Component[])Call(Picker,"AddParticles",go,JObject.Parse(request.ToString()),null);
        CollectionAssert.AreEqual(before.Concat(pair),go.GetComponents<Component>());
        var emitter=pair[0] as ParticleSystem;
        Assert.IsTrue(emitter);
        Assert.IsInstanceOf<ParticleSystemRenderer>(pair[1]);
        Assert.IsFalse(emitter.main.playOnAwake);
        Assert.IsFalse(emitter.main.loop);
        Assert.IsFalse(emitter.isPlaying);
        foreach (var c in pair) Assert.IsNotEmpty((string)Call(edit,"RemoveIssue",c));
        var page=(JObject)Call(Picker,"ReadParticles",go,pair,primary.AssemblyQualifiedName);
        Assert.AreEqual(renderer ? 1 : 0,(int)page["page"]);
        Assert.AreEqual(renderer ? 9 : 8,(int)page["focusSlot"]);
        Assert.AreEqual(Key(pair[renderer ? 1 : 0]),(string)page["detail"]["key"]);
        Assert.AreEqual(Key(pair[renderer ? 0 : 1]),(string)page["added"]["companion"]["key"]);
        Assert.AreEqual(renderer ? 8 : 9,(int)page["added"]["companion"]["slot"]);
        Assert.IsFalse((bool)page["added"]["particleDefaults"]["loop"]);
        Assert.IsFalse((bool)page["added"]["particleDefaults"]["playOnAwake"]);
        Rejected(()=>Call(Picker,"AddParticles",go,request,null));
        Rejected(()=>Call(Picker,"ReadParticles",go,pair.Reverse().ToArray(),primary.AssemblyQualifiedName));
        Rejected(()=>Call(Picker,"ReadParticles",go,pair,typeof(SpriteRenderer).AssemblyQualifiedName));
        Undo.PerformUndo();
        CollectionAssert.AreEqual(before,go.GetComponents<Component>());
        Assert.IsFalse(pair[0]);
        Assert.IsFalse(pair[1]);
        Assert.IsTrue(box);
    }

    [Test]
    public void ParticlePairRejectsConflictingRendererAndStaleOfferBeforeAdd()
    {
        var request=ParticleRequest(typeof(ParticleSystem));
        var oldGroup=Undo.GetCurrentGroup();
        var before=go.GetComponents<Component>();
        foreach (string key in new[]{"playOnAwake","loop","owner","scene","count","extra","primary","version"})
        {
            var bad=(JObject)request.DeepClone();
            bad["particlePair"][key]=true;
            Rejected(()=>Call(Picker,"AddParticles",go,bad,null));
        }
        foreach (string key in new[]{"type","label","op","signature","query","page","uiChild","audioPair","urpPair"})
        {
            var bad=(JObject)request.DeepClone();
            bad[key]="changed";
            Rejected(()=>Call(Picker,"AddParticles",go,bad,null));
        }
        var plain=(JObject)Request(null,"add");
        plain["type"]=typeof(MeshFilter).AssemblyQualifiedName;
        plain["particlePair"]=request["particlePair"];
        Rejected(()=>Apply(plain));
        Rejected(()=>Call(Picker,"AddAudioPair",go,request,null));
        Assert.AreEqual(oldGroup,Undo.GetCurrentGroup());
        CollectionAssert.AreEqual(before,go.GetComponents<Component>());
        int calls=0;
        SpriteRenderer other=null;
        Action late=()=>{if (++calls==2) other=go.AddComponent<SpriteRenderer>();};
        Rejected(()=>Call(Picker,"AddParticles",go,request,late));
        Assert.AreEqual(2,calls);
        Assert.IsTrue(other);
        CollectionAssert.AreEqual(before.Concat(new Component[]{other}),go.GetComponents<Component>());
        foreach (var k in new[]{typeof(ParticleSystem),typeof(ParticleSystemRenderer)})
        {
            var page=(JObject)Call(Picker,"Page",go,new JObject { ["query"]=k.FullName });
            Assert.IsNull(page["items"][0]["particlePair"]);
            Assert.IsNotEmpty((string)page["items"][0]["reason"]);
        }
        Assert.IsFalse(go.GetComponent<ParticleSystem>());
        Assert.IsFalse(go.GetComponent<ParticleSystemRenderer>());
    }

    JObject AudioRequest(Type filter)
    {
        var page=(JObject)Call(Picker,"Page",go,new JObject { ["query"]=filter.FullName,["page"]=0 });
        var item=page["items"][0];
        Assert.AreEqual(filter.AssemblyQualifiedName,(string)item["type"]);
        Assert.IsNotEmpty((string)item["reason"]);
        Assert.IsNull(item["prerequisite"]);
        Assert.IsNull(item["urpPair"]);
        var offer=item["audioPair"];
        Assert.IsNotNull(offer);
        Assert.AreEqual(1,(int)offer["version"]);
        Assert.AreEqual(filter.AssemblyQualifiedName,(string)offer["primary"]);
        Assert.AreEqual(typeof(AudioSource).AssemblyQualifiedName,(string)offer["extra"]);
        Assert.IsFalse((bool)offer["playOnAwake"]);
        Assert.IsFalse((bool)offer["clipAssigned"]);
        return new JObject { ["op"]="addAudioFilter",["query"]=page["query"],["page"]=page["page"],
            ["type"]=item["type"],["label"]=item["name"],["audioPair"]=offer,["signature"]=page["signature"] };
    }

    [TestCase(typeof(AudioChorusFilter))]
    [TestCase(typeof(AudioDistortionFilter))]
    [TestCase(typeof(AudioEchoFilter))]
    [TestCase(typeof(AudioHighPassFilter))]
    [TestCase(typeof(AudioLowPassFilter))]
    [TestCase(typeof(AudioReverbFilter))]
    public void ReviewedAudioFilterAddsOnlyOneSilentSourceAndUndoesBothSlotsOnce(Type filter)
    {
        bool nextPage=filter==typeof(AudioEchoFilter);
        if (nextPage) for (int n=0;n<5;n++) go.AddComponent<BoxCollider>();
        var before=go.GetComponents<Component>();
        var request=AudioRequest(filter);
        var plain=(JObject)Request(null,"add");
        plain["type"]=filter.AssemblyQualifiedName;
        Rejected(()=>Apply(plain));
        var pair=(Component[])Call(Picker,"AddAudioPair",go,request,null);
        var source=(AudioSource)pair[0];
        Assert.AreEqual(filter,pair[1].GetType());
        CollectionAssert.AreEqual(before.Concat(pair),go.GetComponents<Component>());
        Assert.IsFalse(source.playOnAwake);
        Assert.IsFalse(source.clip);
        Assert.IsFalse(source.isPlaying);
        Assert.IsFalse(go.GetComponent<AudioListener>());
        Assert.IsNotEmpty((string)Call(edit,"RemoveIssue",source));
        var page=(JObject)Call(Picker,"ReadAudioPair",go,pair);
        Assert.AreEqual(nextPage ? 1 : 0,(int)page["page"]);
        Assert.AreEqual(before.Length+2,(int)page["focusSlot"]);
        Assert.AreEqual(Key(pair[1]),(string)page["detail"]["key"]);
        Assert.AreEqual(Key(pair[1]),(string)page["added"]["key"]);
        var companion=page["added"]["companion"];
        Assert.AreEqual(Key(source),(string)companion["key"]);
        Assert.AreEqual(before.Length+1,(int)companion["slot"]);
        Assert.IsFalse((bool)companion["playOnAwake"]);
        Assert.IsFalse((bool)companion["clipAssigned"]);
        Rejected(()=>Call(Picker,"AddAudioPair",go,request,null));
        Rejected(()=>Call(Picker,"ReadAudioPair",go,pair.Reverse().ToArray()));
        Rejected(()=>Call(Picker,"ReadUrpPair",go,pair));
        Undo.PerformUndo();
        CollectionAssert.AreEqual(before,go.GetComponents<Component>());
        Assert.IsFalse(pair[0]);
        Assert.IsFalse(pair[1]);
        Assert.IsTrue(box);
    }

    [Test]
    public void AudioOfferRejectsBaseTypeRedirectAndNewEndpointBeforeUndoWrites()
    {
        var item=(JObject)Call(Picker,"Page",go,new JObject { ["query"]=typeof(AudioBehaviour).FullName });
        Assert.IsNotEmpty((string)item["items"][0]["reason"]);
        var plain=(JObject)Request(null,"add");
        plain["type"]=typeof(AudioBehaviour).AssemblyQualifiedName;
        Rejected(()=>Apply(plain));
        var filter=typeof(AudioEchoFilter);
        var request=AudioRequest(filter);
        plain["type"]=typeof(AudioSource).AssemblyQualifiedName;
        plain["audioPair"]=request["audioPair"];
        Rejected(()=>Apply(plain));
        var original=go.GetComponents<Component>();
        var group=Undo.GetCurrentGroup();
        foreach (var key in new[] {"owner","ownerName","scene","count","version","extra","primary","playOnAwake","clipAssigned"})
        {
            var changed=(JObject)request.DeepClone();
            changed["audioPair"][key]=key=="extra" ? typeof(AudioListener).AssemblyQualifiedName : "other";
            Rejected(()=>Call(Picker,"AddAudioPair",go,changed,null));
        }
        foreach (var key in new[] {"op","query","type","page","signature","label","uiChild","urpPair","key"})
        {
            var changed=(JObject)request.DeepClone();
            changed[key]="other";
            Rejected(()=>Call(Picker,"AddAudioPair",go,changed,null));
        }
        Rejected(()=>Call(Picker,"AddUrpPair",go,request,null));
        Assert.AreEqual(group,Undo.GetCurrentGroup());
        CollectionAssert.AreEqual(original,go.GetComponents<Component>());
        int passes=0;
        AudioSource other=null;
        Action changedDuringFlush=()=>{if (++passes==2) other=go.AddComponent<AudioSource>();};
        Rejected(()=>Call(Picker,"AddAudioPair",go,request,changedDuringFlush));
        Assert.AreEqual(2,passes);
        Assert.IsTrue(other);
        CollectionAssert.AreEqual(original.Concat(new Component[]{other}),go.GetComponents<Component>());
        Assert.IsFalse(go.GetComponent(filter));
    }

    [TestCase(typeof(AudioSource))]
    [TestCase(typeof(AudioListener))]
    public void ExistingAudioEndpointUsesOnlyOneFilterAddAndRetainsItsOwnSettings(Type endpoint)
    {
        go.SetActive(false);
        var old=AudioRequest(typeof(AudioLowPassFilter));
        var existing=go.AddComponent(endpoint);
        var before=go.GetComponents<Component>();
        Rejected(()=>Call(Picker,"AddAudioPair",go,old,null));
        var page=(JObject)Call(Picker,"Page",go,new JObject { ["query"]=typeof(AudioLowPassFilter).FullName });
        Assert.AreEqual("",(string)page["items"][0]["reason"]);
        Assert.IsNull(page["items"][0]["audioPair"]);
        var ordinary=(JObject)Request(null,"add");
        ordinary["type"]=typeof(AudioLowPassFilter).AssemblyQualifiedName;
        Apply(ordinary);
        Assert.IsTrue(go.GetComponent<AudioLowPassFilter>());
        CollectionAssert.AreEqual(new[]{existing},go.GetComponents<AudioBehaviour>());
        Undo.PerformUndo();
        CollectionAssert.AreEqual(before,go.GetComponents<Component>());
        Assert.IsTrue(existing);
    }

    JObject UrpRequest(Type primary)
    {
        var page=(JObject)Call(Picker,"Page",go,new JObject { ["query"]=primary.FullName,["page"]=0 });
        var item=page["items"][0];
        Assert.AreEqual(primary.AssemblyQualifiedName,(string)item["type"]);
        Assert.IsNotEmpty((string)item["reason"]);
        Assert.IsNull(item["prerequisite"]);
        Assert.IsNull(item["uiChild"]);
        var pair=item["urpPair"];
        Assert.IsNotNull(pair,"The marked Inspector fixture requires the active, saved URP asset.");
        Assert.AreEqual(1,(int)pair["version"]);
        Assert.AreEqual(primary.AssemblyQualifiedName,(string)pair["primary"]);
        StringAssert.StartsWith("UnityEngine.Rendering.Universal.UniversalAdditional"+primary.Name+"Data, ",
            (string)pair["extra"]);
        Assert.AreEqual(go.GetComponents<Component>().Length,(int)pair["count"]);
        Assert.AreEqual(32,((string)pair["pipeline"]).Length);
        Assert.IsNotEmpty((string)pair["pipelineName"]);
        return new JObject { ["op"]="addUrp",["query"]=page["query"],["page"]=page["page"],
            ["type"]=item["type"],["label"]=item["name"],["urpPair"]=pair,["signature"]=page["signature"] };
    }

    [TestCase(typeof(Camera),false)]
    [TestCase(typeof(Light),true)]
    public void ReviewedUrpPairRevealsThePrimaryAndUndoesBothSlotsOnce(Type primary,bool pageBreak)
    {
        if (pageBreak)
            for (int n=0;n<5;n++) go.AddComponent<BoxCollider>();
        var before=go.GetComponents<Component>();
        var request=UrpRequest(primary);
        var dependency=((string)request["urpPair"]["extra"]).Split(',')[0];
        var link=(JObject)Call(Picker,"Page",go,new JObject { ["query"]=dependency });
        Assert.AreEqual(primary.AssemblyQualifiedName,(string)link["items"][0]["prerequisite"]);
        Assert.IsNull(link["items"][0]["urpPair"]);
        CollectionAssert.AreEqual(before,go.GetComponents<Component>());
        var plain=(JObject)Request(null,"add");
        plain["type"]=primary.AssemblyQualifiedName;
        Rejected(()=>Apply(plain));
        var pair=(Component[])Call(Picker,"AddUrpPair",go,request,null);
        Assert.AreEqual(2,pair.Length);
        Assert.AreEqual(primary,pair[0].GetType());
        Assert.AreEqual((string)request["urpPair"]["extra"],pair[1].GetType().AssemblyQualifiedName);
        CollectionAssert.AreEqual(before.Concat(pair),go.GetComponents<Component>());
        Assert.IsFalse(go.GetComponent<AudioListener>());
        foreach (var c in pair) Assert.IsNotEmpty((string)Call(edit,"RemoveIssue",c));
        var page=(JObject)Call(Picker,"ReadUrpPair",go,pair);
        Assert.AreEqual(before.Length+2,(int)page["count"]);
        Assert.AreEqual(before.Length+1,(int)page["focusSlot"]);
        Assert.AreEqual(Key(pair[0]),(string)page["detail"]["key"]);
        Assert.AreEqual(Key(pair[0]),(string)page["added"]["key"]);
        Assert.AreEqual(Key(pair[1]),(string)page["added"]["companion"]["key"]);
        Assert.AreEqual(before.Length+2,(int)page["added"]["companion"]["slot"]);
        Assert.AreEqual(pageBreak ? 2 : 1,(int)page["pages"]);
        Assert.AreEqual(0,(int)page["page"]);
        Rejected(()=>Call(Picker,"ReadUrpPair",go,pair.Reverse().ToArray()));
        Rejected(()=>Call(Picker,"AddUrpPair",go,request,null));
        var newer=(JObject)Call(Picker,"Page",go,new JObject { ["query"]=primary.FullName });
        Assert.IsNull(newer["items"][0]["urpPair"]);
        Undo.PerformUndo();
        CollectionAssert.AreEqual(before,go.GetComponents<Component>());
        Assert.IsFalse(pair[0]);
        Assert.IsFalse(pair[1]);
        Assert.IsTrue(box);
    }

    [TestCase(typeof(Camera))]
    [TestCase(typeof(Light))]
    public void UrpPairCannotRetargetAChangedPipelineSourceOrSecondComponent(Type primary)
    {
        var request=UrpRequest(primary);
        var before=go.GetComponents<Component>();
        foreach (var key in new[] {"pipeline","pipelineName","owner","scene","extra","primary","count","version"})
        {
            var changed=(JObject)request.DeepClone();
            changed["urpPair"][key]="other";
            Rejected(()=>Call(Picker,"AddUrpPair",go,changed,null));
        }
        foreach (var key in new[] {"signature","label","query","type","op","uiChild","key","value"})
        {
            var changed=(JObject)request.DeepClone();
            changed[key]="other";
            Rejected(()=>Call(Picker,"AddUrpPair",go,changed,null));
        }
        var disguised=(JObject)Request(null,"add");
        disguised["type"]=typeof(SphereCollider).AssemblyQualifiedName;
        disguised["urpPair"]=request["urpPair"];
        Rejected(()=>Apply(disguised));
        var twin=new GameObject(go.name);
        SceneManager.MoveGameObjectToScene(twin,scene);
        twin.AddComponent<BoxCollider>();
        Rejected(()=>Call(Picker,"AddUrpPair",twin,request,null));
        int passes=0;
        Action afterFlush=()=>{if (++passes==2) go.name="Rebound during Undo preflight";};
        Rejected(()=>Call(Picker,"AddUrpPair",go,request,afterFlush));
        Assert.AreEqual(2,passes);
        Assert.AreEqual(2,twin.GetComponents<Component>().Length);
        CollectionAssert.AreEqual(before,go.GetComponents<Component>());
    }

    JObject ChildRequest(Type purpose)
    {
        var page=(JObject)Call(Picker,"Page",go,new JObject { ["query"]=purpose.FullName,["page"]=0 });
        var item=page["items"][0];
        Assert.AreEqual(purpose.AssemblyQualifiedName,(string)item["type"]);
        Assert.IsNotEmpty((string)item["reason"]);
        Assert.IsNull(item["prerequisite"]);
        Assert.AreEqual(1,(int?)item["uiChild"]?["version"]);
        return new JObject { ["op"]="createUiChild",["query"]=page["query"],["page"]=page["page"],
            ["type"]=item["type"],["label"]=item["name"],["uiChild"]=item["uiChild"],
            ["signature"]=page["signature"] };
    }

    [TestCase(false)]
    [TestCase(true)]
    public void UiChildCreatesOnlyAnEmptyRectTransformAndNeedsOneUndo(bool direct)
    {
        var target=direct ? typeof(RectTransform) : typeof(Canvas);
        var original=go.transform;
        go.layer=5;
        original.localPosition=new Vector3(7,2,0);
        original.localScale=new Vector3(1.25f,2,.5f);
        var sibling=new GameObject("UI Element");
        SceneManager.MoveGameObjectToScene(sibling,scene);
        sibling.transform.SetParent(original,false);
        var components=go.GetComponents<Component>();
        var request=ChildRequest(target);
        Assert.AreNotEqual(sibling.name,(string)request["uiChild"]["name"]);
        Assert.AreEqual(1,original.childCount);
        var child=(GameObject)Call(Picker,"CreateUiChild",go,request,null);
        Assert.AreSame(original,go.transform);
        Assert.AreEqual(2,original.childCount);
        Assert.AreSame(sibling.transform,original.GetChild(0));
        Assert.AreEqual((string)request["uiChild"]["name"],child.name);
        CollectionAssert.AreEqual(components,go.GetComponents<Component>());
        var rect=child.GetComponent<RectTransform>();
        Assert.IsTrue(rect);
        Assert.AreEqual(scene,child.scene);
        Assert.AreSame(original,rect.parent);
        Assert.AreEqual(go.layer,child.layer);
        Assert.AreEqual(1,child.GetComponents<Component>().Length);
        Assert.AreEqual(Vector2.one*100,rect.sizeDelta);
        Assert.AreEqual(Vector2.one*.5f,rect.pivot);
        Assert.AreEqual(Vector3.zero,rect.localPosition);
        Assert.AreEqual(Vector3.one,rect.localScale);
        Assert.IsFalse(child.GetComponent<Canvas>());
        var page=(JObject)Call(Picker,"Page",child,new JObject { ["query"]=typeof(Canvas).FullName });
        Assert.AreEqual(typeof(Canvas).AssemblyQualifiedName,(string)page["items"][0]["type"]);
        Assert.IsEmpty((string)page["items"][0]["reason"]);
        Assert.IsNull(page["items"][0]["uiChild"]);
        Rejected(()=>Call(Picker,"CreateUiChild",go,request,null));
        Assert.AreEqual(2,original.childCount);
        Undo.PerformUndo();
        Assert.IsFalse(child);
        Assert.AreEqual(1,original.childCount);
        Assert.AreSame(sibling.transform,original.GetChild(0));
        Assert.AreEqual(new Vector3(7,2,0),original.localPosition);
        Assert.AreEqual(new Vector3(1.25f,2,.5f),original.localScale);
        CollectionAssert.AreEqual(components,go.GetComponents<Component>());
        Assert.IsTrue(box);
    }

    [TestCase("review")]
    [TestCase("parent")]
    [TestCase("layout")]
    [TestCase("late")]
    public void UiChildRejectsStaleOrRedirectedReviewBeforeCreatingAnything(string cause)
    {
        var request=ChildRequest(typeof(Canvas));
        var before=go.GetComponents<Component>();
        int checks=0;
        Action preflight=()=>
        {
            if (++checks==2 && cause=="late") go.name="Changed during Undo flush";
        };
        if (cause=="review")
        {
            // Each command still names the same parent and session.
            foreach (var key in new[] { "type", "query", "label", "signature", "uiChild", "page" })
            {
                var changed=(JObject)request.DeepClone();
                changed[key]=key=="page" ? new JValue(1) : new JValue("other");
                Rejected(()=>Call(Picker,"CreateUiChild",go,changed,null));
            }
            request["uiChild"]["name"]="Unreviewed";
        }
        if (cause=="parent")
        {
            var twin=new GameObject(go.name);
            SceneManager.MoveGameObjectToScene(twin,scene);
            twin.AddComponent<BoxCollider>();
            Rejected(()=>Call(Picker,"CreateUiChild",twin,request,null));
            Assert.AreEqual(0,twin.transform.childCount);
            go.hideFlags=HideFlags.NotEditable;
        }
        if (cause=="layout") go.transform.localPosition=Vector3.one;
        Rejected(()=>Call(Picker,"CreateUiChild",go,request,preflight));
        if (cause=="late") Assert.AreEqual(2,checks);
        Assert.AreEqual(0,go.transform.childCount);
        CollectionAssert.AreEqual(before,go.GetComponents<Component>());
    }

    [Test]
    public void DependenciesTransformAndWrongTypesFailBeforeMutation()
    {
        Rejected(()=>Apply(Request(go.transform,"remove")));
        Rejected(()=>Apply(Set(go.transform,"m_LocalPosition","[1,2,3]")));
        Rejected(()=>Apply(Request(null,"add",",\"type\":\"UnityEngine.BoxCollider\"")));
        Rejected(()=>Apply(Request(null,"add",",\"type\":"+Quote(typeof(Transform).AssemblyQualifiedName))));
        Rejected(()=>Apply(Request(null,"add",",\"type\":"+Quote(typeof(FixedJoint).AssemblyQualifiedName))));
        Assert.IsFalse(go.GetComponent<Rigidbody>());
        var body=go.AddComponent<Rigidbody>();
        var joint=go.AddComponent<FixedJoint>();
        Assert.IsNotEmpty((string)Call(edit,"RemoveIssue",body));
        Rejected(()=>Apply(Request(body,"remove")));
        Assert.IsTrue(joint && body && go.transform);
    }

    [TestCase(false)]
    [TestCase(true)]
    public void PrefabCullingMaskReviewRequiresExactLayerTableAndOneUndo(bool highBit)
    {
        if (!File.Exists("Assets/Editor/PierLab.cs") || !File.Exists("Assets/North Pier.unity"))
            Assert.Ignore("North Pier lab required.");
        const string prefab="Assets/Lantern.prefab";
        var bytes=File.ReadAllBytes(prefab);
        var asset=AssetDatabase.LoadAssetAtPath<GameObject>(prefab);
        Assert.IsTrue(asset);
        var instance=(GameObject)PrefabUtility.InstantiatePrefab(asset,scene);
        var light=instance.GetComponent<Light>();
        var original=asset.GetComponent<Light>().cullingMask;
        int modified=highBit ? unchecked((int)0x80000001u) : 0;
        if (modified==original) modified^=1;
        var intensity=light.intensity;
        try
        {
            // An independently edited sibling must survive the revert and
            // its Undo. Neither operation may touch the saved prefab.
            Apply(Set(light,"m_Intensity",(intensity+.75f).ToString("R",CultureInfo.InvariantCulture)),instance);
            var change=MaskRequest(light,modified);
            Apply(change,instance);
            Assert.AreEqual(modified,light.cullingMask);
            JObject Mask()
            {
                var panel=(JObject)Call(read,"Read",instance,new JObject {
                    ["key"]=Key(light), ["page"]=change["page"].DeepClone(),
                    ["propertyPage"]=change["propertyPage"].DeepClone()
                });
                return panel["detail"]["properties"].OfType<JObject>()
                    .Single(x=>(string)x["path"]=="m_CullingMask");
            }
            var row=Mask();
            Assert.AreEqual("override",(string)row["prefabOrigin"]);
            var preview=row["revert"];
            Assert.IsNotNull(preview);
            Assert.AreEqual("Lantern.prefab",(string)preview["source"]);
            Assert.AreEqual(original,(int)preview["value"][0]);
            var pair=preview["layerReview"];
            Assert.AreEqual(1,(int)pair["version"]);
            Assert.AreEqual(modified,(int)pair["previousMask"]);
            Assert.AreEqual(original,(int)pair["sourceMask"]);
            Assert.IsTrue(JToken.DeepEquals(change["layerTable"],pair["layerTable"]));
            var request=(JObject)Request(light,"revert");
            foreach (var name in new[]{"page","propertyPage","path"}) request[name]=change[name].DeepClone();
            request["proof"]=preview["proof"].DeepClone();
            request["layerReview"]=pair.DeepClone();
            int group=Undo.GetCurrentGroup();
            void Reject(Action<JObject> alter)
            {
                var wrong=(JObject)request.DeepClone();
                alter(wrong);
                Rejected(()=>Apply(wrong,instance));
                Assert.AreEqual(group,Undo.GetCurrentGroup());
                Assert.AreEqual(modified,light.cullingMask);
                Assert.AreEqual(intensity+.75f,light.intensity);
            }
            Reject(x=>x.Remove("layerReview"));
            Reject(x=>x.Remove("propertyPage"));
            Reject(x=>x["layerReview"]["sourceMask"]=modified);
            Reject(x=>x["layerReview"]["previousMask"]=original);
            Reject(x=>x["layerReview"]["layerTable"][12]="Renamed "+(string)pair["layerTable"][12]);
            Reject(x=>x["renderingReview"]=new JObject());
            Reject(x=>x["value"]=original);
            Reject(x=>x["proof"]=new string('x',64));
            // A validation callback can run after the first check, as
            // Unity opens the Undo group. Recheck the reviewed slots then.
            var changed=(JObject)request.DeepClone();
            int callbacks=0;
            void Invalidate()
            {
                callbacks++;
                changed["layerReview"]["layerTable"][12]="Late "+(string)pair["layerTable"][12];
            }
            Rejected(()=>Call(edit,"ApplyGuarded",instance,changed,(Action)Invalidate));
            Assert.AreEqual(1,callbacks);
            Assert.AreEqual(modified,light.cullingMask);
            Assert.AreEqual(intensity+.75f,light.intensity);
            Apply(request,instance);
            Assert.AreEqual(original,light.cullingMask);
            Assert.AreEqual(intensity+.75f,light.intensity);
            Assert.AreEqual("inherited",(string)Mask()["prefabOrigin"]);
            Assert.IsNull(Mask()["revert"]);
            Rejected(()=>Apply(request,instance));
            Undo.PerformUndo();
            Assert.AreEqual(modified,light.cullingMask);
            Assert.AreEqual(intensity+.75f,light.intensity);
            Assert.AreEqual("override",(string)Mask()["prefabOrigin"]);
            Undo.PerformUndo();
            Assert.AreEqual(original,light.cullingMask);
            Assert.AreEqual(intensity+.75f,light.intensity);
            Undo.PerformUndo();
            Assert.AreEqual(intensity,light.intensity);
            Assert.AreEqual(original,asset.GetComponent<Light>().cullingMask);
            CollectionAssert.AreEqual(bytes,File.ReadAllBytes(prefab));
        }
        finally { Undo.ClearUndo(light); }
    }

    [Test]
    public void PrefabPropertyEditStaysAnOverrideAndNeverChangesItsSource()
    {
        if (!File.Exists("Assets/Editor/PierLab.cs") || !File.Exists("Assets/North Pier.unity"))
            Assert.Ignore("North Pier lab required.");
        var asset=AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Lantern.prefab");
        Assert.IsTrue(asset);
        var original=asset.GetComponent<Light>().intensity;
        var instance=(GameObject)PrefabUtility.InstantiatePrefab(asset,scene);
        var light=instance.GetComponent<Light>();
        var value=(original+.75f).ToString("R",CultureInfo.InvariantCulture);
        Assert.IsNotEmpty((string)Call(edit,"RemoveIssue",light));
        Apply(Set(light,"m_Intensity",value),instance);
        Assert.AreEqual(original+.75f,light.intensity);
        Assert.AreEqual(original,asset.GetComponent<Light>().intensity);
        int intensityPage=-1;
        JObject Intensity()
        {
            // Inspect the real paged response. Revert must never depend on
            // the client guessing a field name or constructing a proof.
            for (int page=0;;page++)
            {
                var panel=(JObject)Call(read,"Read",instance,new JObject {
                    ["key"]=Key(light), ["propertyPage"]=page
                });
                var detail=panel["detail"];
                var found=detail["properties"].OfType<JObject>()
                    .SingleOrDefault(x=>(string)x["path"]=="m_Intensity");
                if (found!=null) { intensityPage=page; return found; }
                Assert.Less(page+1,(int)detail["pages"],"Expected Light intensity on a visible page.");
            }
        }
        var row=Intensity();
        Assert.AreEqual("override",(string)row["prefabOrigin"]);
        Assert.AreEqual("Lantern.prefab",(string)row["revert"]?["source"]);
        Assert.AreEqual(original,(float)row["revert"]["value"]);
        var proof=(string)row["revert"]["proof"];
        Assert.AreEqual(64,proof.Length);
        object Revert(string path,string token) =>
            Request(light,"revert",",\"path\":"+Quote(path)+",\"proof\":"+Quote(token));
        var earlier=Revert("m_Intensity",proof);
        Rejected(()=>Apply(Revert("m_Intensity",new string('x',64)),instance));
        Rejected(()=>Apply(Revert("m_Enabled",proof),instance));
        Assert.AreEqual(original+.75f,light.intensity);
        var range=light.range;
        Apply(Set(light,"m_Range",(range+1).ToString("R",CultureInfo.InvariantCulture)),instance);
        Rejected(()=>Apply(earlier,instance)); // sibling changed since review
        Rejected(()=>Apply(Revert("m_Range",proof),instance)); // correct signature, wrong field
        var request=(JObject)Revert("m_Intensity",(string)Intensity()["revert"]["proof"]);
        request["page"]=Array.IndexOf(instance.GetComponents<Component>(),light)/8;
        request["propertyPage"]=intensityPage+1;
        int group=Undo.GetCurrentGroup();
        Rejected(()=>Apply(request,instance));
        Assert.AreEqual(group,Undo.GetCurrentGroup());
        Assert.AreEqual(original+.75f,light.intensity);
        request["propertyPage"]=intensityPage;
        Apply(request,instance);
        Assert.AreEqual(original,light.intensity);
        Assert.AreEqual(range+1,light.range);
        Assert.AreEqual("inherited",(string)Intensity()["prefabOrigin"]);
        Assert.IsNull(Intensity()["revert"]);
        Assert.AreEqual(original,asset.GetComponent<Light>().intensity);
        Assert.AreEqual(range,asset.GetComponent<Light>().range);
        Rejected(()=>Apply(request,instance)); // no replay
        Rejected(()=>Apply(Revert("m_Intensity",proof),instance)); // refreshed signature, no override
        Undo.PerformUndo();
        Assert.AreEqual(original+.75f,light.intensity);
        Assert.AreEqual(range+1,light.range);
        Assert.AreEqual("override",(string)Intensity()["prefabOrigin"]);
        Undo.PerformUndo();
        Assert.AreEqual(range,light.range);
        Assert.AreEqual(original+.75f,light.intensity);
        Undo.PerformUndo();
        Assert.AreEqual(original,light.intensity);
        Assert.AreEqual(original,asset.GetComponent<Light>().intensity);
        Undo.ClearUndo(light);
    }

    [Test]
    public void InstalledInputControlDrawerCannotBeBypassedWithPlainText()
    {
        // Resolve the installed Input System by its real type without making
        // either the bridge or this test assembly depend on that package.
        var type=TypeCache.GetTypesDerivedFrom<MonoBehaviour>()
            .Single(t=>t.FullName=="UnityEngine.InputSystem.OnScreen.OnScreenButton");
        go.SetActive(false);
        var button=go.AddComponent(type);
        using var record=new SerializedObject(button);
        const string path="m_ControlPath";
        using var field=record.FindProperty(path);
        Assert.IsNotNull(field);
        string before=field.stringValue;
        int group=Undo.GetCurrentGroup();
        var row=(JObject)Call(read,"Property",field);
        Assert.AreEqual("string",(string)row["kind"]);
        Assert.IsTrue((bool)row["unityDrawer"]);
        Assert.IsFalse((bool)row["editable"]);
        StringAssert.Contains("drawer",(string)row["reason"]);
        Assert.IsNull(Call(read,"EditKind",row));
        var err=Assert.Throws<TargetInvocationException>(()=>Apply(Set(button,path,Quote("not a Button path"))));
        Assert.AreEqual("CliException",err.InnerException?.GetType().Name);
        StringAssert.Contains("read-only",err.InnerException.Message);
        record.Update();
        Assert.AreEqual(before,field.stringValue);
        Assert.AreEqual(group,Undo.GetCurrentGroup());
    }

    public class SelectorAttribute : UnityEngine.PropertyAttribute
    {
        public static int Created;
        public SelectorAttribute() { Created++; }
    }

    [Serializable] public class BaseSettings { public int amount=7; }
    [Serializable] public class ChildSettings : BaseSettings { public int quantity=1; }
    [CustomPropertyDrawer(typeof(BaseSettings),true)]
    [CustomPropertyDrawer(typeof(SelectorAttribute))]
    public class SelectorDrawer : PropertyDrawer
    {
        public static int Created;
        public SelectorDrawer() { Created++; }
    }
    public class BaseSelections : ScriptableObject
    {
        [SerializeField,Selector] string binding="preserved";
        public string Binding => binding;
    }
    public class Selections : BaseSelections
    {
        public ChildSettings settings=new ChildSettings();
        [Selector] public Vector2Int coordinate=Vector2Int.one;
        [Selector] public Quaternion customFacing=Quaternion.identity;
        [Min(1)] public int minimum=2;
        [UnityEngine.Range(1,4)] public float gain=2;
        [Header("Settings"),Tooltip("Shown")] public int ordinary=42;
    }

    [Test]
    public void DrawerProtectionIncludesInheritedAndNestedFieldsWithoutInvokingProjectCode()
    {
        var fields=ScriptableObject.CreateInstance<Selections>();
        try
        {
            using var record=new SerializedObject(fields);
            int drawers=SelectorDrawer.Created, attributes=SelectorAttribute.Created;
            var registry=read.Assembly.GetType("Studio.AgentBridge.EditorInspectorDrawers",true);
            Assert.IsFalse((bool)Call(registry,"KnownCoreRotationDrawer",typeof(SelectorDrawer)));
            JObject Read(string path)
            {
                using var field=record.FindProperty(path);
                Assert.IsNotNull(field,path);
                return (JObject)Call(read,"Property",field);
            }
            foreach (string path in new[]{"binding","coordinate","customFacing","settings.amount","settings.quantity"})
            {
                var row=Read(path);
                Assert.AreEqual(true,(bool?)row["unityDrawer"],path);
                Assert.IsFalse((bool)row["editable"],path);
                Assert.IsNull(Call(read,"EditKind",row),path);
            }
            foreach (string path in new[]{"minimum","gain","ordinary"})
            {
                var row=Read(path);
                Assert.IsNull(row["unityDrawer"],path);
                Assert.IsTrue((bool)row["editable"],path);
            }
            Assert.AreEqual("preserved",fields.Binding);
            Assert.IsFalse(record.hasModifiedProperties);
            Assert.AreEqual(drawers,SelectorDrawer.Created);
            Assert.AreEqual(attributes,SelectorAttribute.Created);
        }
        finally { Object.DestroyImmediate(fields); }
    }

    public enum Choice { First=5, Second=19 }
    [Serializable]
    public struct BoundsSettings
    {
        [UnityEngine.Range(-.25f,1.25f)] public float weight;
        [Min(-1)] public Vector3 offsets;
    }

    public class BaseValues : ScriptableObject
    {
        [SerializeField,Min(2)] int count=3;
        public int Count => count;
    }

    public class Values : BaseValues
    {
        [UnityEngine.Range(-2.5f,3.5f)] public int steps;
        public BoundsSettings settings;
        public int number;
        public float scalar;
        public bool flag;
        public Choice choice;
        public string text;
        public Vector2 pair;
        public Vector3 triple;
        public Vector4 quad;
        public Color tint;
        public Vector2Int tile;
        [Min(-2)] public Vector3Int cell;
        public Rect viewport;
        public RectInt pixels;
        public Bounds volume;
        public BoundsInt grid;
        public Vector2Int[] offsets = { Vector2Int.one };
        public Quaternion rotation;
        public LayerMask mask;
    }

    [Test]
    public void CoordinatesPreserveSignedIntegersAndTheDifferentBoundsOrigins()
    {
        var values=ScriptableObject.CreateInstance<Values>();
        try
        {
            using var so=new SerializedObject(values);
            void Assign(string path,string kind,string raw)
            {
                using var p=so.FindProperty(path);
                Assert.IsNotNull(p,path);
                Call(edit,"Assign",p,kind,Value(raw));
            }
            foreach (string path in new[] { "offsets.Array.data[0]", "rotation", "mask" })
            {
                using var p=so.FindProperty(path);
                Assert.IsNotNull(p,path);
                Assert.IsNull(((JObject)Call(read,"Property",p))["coordinateEdit"],path);
            }
            Rejected(()=>Assign("tile","Vector2Int","[0,1.25]"));
            Rejected(()=>Assign("tile","Vector2Int","[0,2147483648]"));
            Rejected(()=>Assign("cell","Vector3Int","[-3,0,1]"));
            Rejected(()=>Assign("viewport","RectInt","[1,2,3,4]"));
            Rejected(()=>Assign("viewport","Rect","[3e38,0,3e38,1]"));
            Rejected(()=>Assign("pixels","RectInt","[2147483647,1,1,1]"));
            Rejected(()=>Assign("volume","Bounds","[0,0,0,1,2]"));
            Rejected(()=>Assign("volume","Bounds","[0,0,0,1,-1,2]"));
            Rejected(()=>Assign("volume","Bounds","[0,0,0,1,1e-48,2]"));
            Rejected(()=>Assign("grid","BoundsInt","[1,2,3,4,5,2147483647]"));
            Assert.IsFalse(so.hasModifiedProperties);
            Assign("tile","Vector2Int","[-2147483648,2147483647]");
            Assign("cell","Vector3Int","[-2,0,4]");
            Assign("viewport","Rect","[-0.25,0.5,0.75,1]");
            Assign("pixels","RectInt","[-16,8,1920,1080]");
            Assign("volume","Bounds","[-1,2,3,4,6,8]");
            Assign("grid","BoundsInt","[-5,6,7,1,3,5]");
            Assert.IsTrue(so.ApplyModifiedPropertiesWithoutUndo());
            Assert.AreEqual(new Vector2Int(int.MinValue,int.MaxValue),values.tile);
            Assert.AreEqual(new Vector3Int(-2,0,4),values.cell);
            Assert.AreEqual(new Rect(-.25f,.5f,.75f,1f),values.viewport);
            Assert.AreEqual(new RectInt(-16,8,1920,1080),values.pixels);
            Assert.AreEqual(new Bounds(new Vector3(-1,2,3),new Vector3(4,6,8)),values.volume);
            Assert.AreEqual(new BoundsInt(-5,6,7,1,3,5),values.grid);
        }
        finally { Object.DestroyImmediate(values); }
    }

    [Test]
    public void ScriptLimitsAreCheckedBeforeChangingInheritedOrNestedFields()
    {
        var values=ScriptableObject.CreateInstance<Values>();
        try
        {
            using var so=new SerializedObject(values);
            void Assign(string path,string kind,string raw)
            {
                using var p=so.FindProperty(path);
                Assert.IsNotNull(p,path);
                Call(edit,"Assign",p,kind,Value(raw));
            }
            Rejected(()=>Assign("count","int","1"));
            Rejected(()=>Assign("steps","int","4"));
            Rejected(()=>Assign("steps","int","-3"));
            Rejected(()=>Assign("settings.weight","float","-0.26"));
            Rejected(()=>Assign("settings.weight","float","1.26"));
            Rejected(()=>Assign("settings.offsets","vector3","[2,-1.25,0]"));
            Assert.IsFalse(so.hasModifiedProperties);
            Assign("count","int","2");
            Assign("steps","int","3");
            Assign("settings.weight","float","1.25");
            Assign("settings.offsets","vector3","[-1,0,2]");
            so.ApplyModifiedPropertiesWithoutUndo();
            Assert.AreEqual(2,values.Count);
            Assert.AreEqual(3,values.steps);
            Assert.AreEqual(1.25f,values.settings.weight);
            Assert.AreEqual(new Vector3(-1,0,2),values.settings.offsets);
        }
        finally { Object.DestroyImmediate(values); }
    }

    [Test]
    public void EverySupportedKindDecodesWithoutCoercingTypesOrEnumOrdinals()
    {
        var values=ScriptableObject.CreateInstance<Values>();
        try
        {
            using var so=new SerializedObject(values);
            void Assign(string path,string kind,string raw) =>
                Call(edit,"Assign",so.FindProperty(path),kind,Value(raw));
            Assign("number","int","-2147483648");
            Assign("scalar","float","3.25");
            Assign("flag","bool","true");
            Assign("choice","enum","1");
            Assign("text","string",Quote("Lamp"));
            Assign("pair","vector2","[1,2]");
            Assign("triple","vector3","[3,4,5]");
            Assign("quad","vector4","[6,7,8,9]");
            Assign("tint","color","[0.5,0.25,1.5,1]");
            so.ApplyModifiedPropertiesWithoutUndo();
            Assert.AreEqual(int.MinValue,values.number);
            Assert.AreEqual(3.25f,values.scalar);
            Assert.IsTrue(values.flag);
            Assert.AreEqual(Choice.Second,values.choice);
            Assert.AreEqual("Lamp",values.text);
            Assert.AreEqual(new Vector2(1,2),values.pair);
            Assert.AreEqual(new Vector3(3,4,5),values.triple);
            Assert.AreEqual(new Vector4(6,7,8,9),values.quad);
            Assert.AreEqual(new Color(.5f,.25f,1.5f,1),values.tint);
            Rejected(()=>Assign("number","int","2147483648"));
            Rejected(()=>Assign("number","int","1.25"));
            Rejected(()=>Assign("choice","enum","19"));
            Rejected(()=>Assign("flag","bool","1"));
            Rejected(()=>Assign("text","string",Quote(new string('a',257))));
            Rejected(()=>Assign("scalar","float","1e99"));
            Rejected(()=>Assign("tint","color","[1,2,3]"));
        }
        finally { Object.DestroyImmediate(values); }
    }
}
