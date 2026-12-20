#if UNITY_6000_0_OR_NEWER && (UNITY_EDITOR_OSX || UNITY_EDITOR_LINUX)
using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Threading;
using Newtonsoft.Json.Linq;
using NUnit.Framework;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;
using Object = UnityEngine.Object;

// Component-only proof. No saved fixture, command, scene edit, Undo entry,
// physical collider or rendered frame is used as evidence of a snap.
public sealed class PreviewMeshSnapTests
{
    const int Pixels = 800;
    Type type;
    Scene scene;
    Camera camera;
    GameObject root;
    MeshRenderer source, target;
    Material opaque;
    readonly List<Mesh> meshes = new List<Mesh>();

    GameObject Node(string name)
    {
        var go = new GameObject(name);
        SceneManager.MoveGameObjectToScene(go, scene);
        return go;
    }

    Mesh Triangle()
    {
        var mesh = new Mesh();
        meshes.Add(mesh);
        mesh.vertices = new[] { new Vector3(-.5f,-.5f,0), new Vector3(0,.5f,0), new Vector3(.5f,-.5f,0) };
        mesh.triangles = new[] { 0, 1, 2 };
        return mesh;
    }

    MeshRenderer Face(string name, Vector3 center)
    {
        var go = Node(name);
        go.transform.position = center;
        go.AddComponent<MeshFilter>().sharedMesh = Triangle();
        var renderer = go.AddComponent<MeshRenderer>();
        renderer.sharedMaterial = opaque;
        return renderer;
    }

    [SetUp]
    public void SetUp()
    {
        if (!File.Exists(".mags-disposable")) Assert.Ignore("Disposable projects only");
        type = AppDomain.CurrentDomain.GetAssemblies()
            .Select(a => a.GetType("Studio.AgentBridge.PreviewMeshSnap")).FirstOrDefault(t => t != null);
        Assert.NotNull(type, "The read-only mesh proof is absent. Check the URP bridge.");
        var shader = Shader.Find("Universal Render Pipeline/Lit");
        Assert.NotNull(shader, "Requires URP Lit");
        opaque = new Material(shader);
        opaque.SetFloat("_Cull", 2);
        opaque.SetFloat("_Surface", 0);
        opaque.SetFloat("_AlphaClip", 0);
        scene = EditorSceneManager.NewPreviewScene();
        camera = Node("Synthetic snap lens").AddComponent<Camera>();
        camera.enabled = false;
        camera.orthographic = true;
        camera.orthographicSize = 2;
        camera.aspect = 1;
        camera.nearClipPlane = .1f;
        camera.farClipPlane = 30;
        root = Node("Synthetic source root");
        source = Face("Source", new Vector3(-.8f,0,3));
        source.transform.SetParent(root.transform, true);
        target = Face("Target", new Vector3(.8f,0,5));
    }

    [TearDown]
    public void TearDown()
    {
        if (scene.IsValid() && scene.isLoaded) EditorSceneManager.ClosePreviewScene(scene);
        foreach (var mesh in meshes) if (mesh) Object.DestroyImmediate(mesh);
        meshes.Clear();
        if (opaque) Object.DestroyImmediate(opaque);
    }

    object Capture() => type.GetMethod("Capture").Invoke(null, new object[]{ camera, root, 7L, 9L, Pixels, Pixels });
    object Probe(object captured, string kind, Vector2 uv, long revision = 7, long stamp = 9,
        GameObject selected = null) => type.GetMethod("Query").Invoke(captured,
            new object[] { camera, selected ?? root, revision, stamp, uv, Enum.Parse(type.GetNestedType("Kind"), kind) });
    static T Field<T>(object hit, string key) => (T)hit.GetType().GetField(key).GetValue(hit);
    static void Rejected(object hit, string why)
    {
        Assert.AreEqual(why, Field<string>(hit,"Issue"));
        Assert.IsNull(Field<MeshRenderer>(hit,"Renderer"));
        Assert.AreEqual(-1, Field<int>(hit,"Vertex"));
        Assert.AreEqual(-1, Field<int>(hit,"Triangle"));
    }
    static void Confirmed(object hit, MeshRenderer expected, Vector3 point, int vertex = -1)
    {
        Assert.AreEqual("", Field<string>(hit,"Issue"));
        Assert.AreSame(expected, Field<MeshRenderer>(hit,"Renderer"));
        Assert.Less(Vector3.Distance(point,Field<Vector3>(hit,"Point")), .0002f);
        Assert.AreEqual(vertex, Field<int>(hit,"Vertex"));
        Assert.AreEqual(0, Field<int>(hit,"Triangle"));
    }
    Vector2 UV(Vector3 world)
    {
        var p = camera.WorldToViewportPoint(world);
        return new Vector2(p.x, 1 - p.y);
    }
    static Vector3 Apex(MeshRenderer face) => face.transform.TransformPoint(new Vector3(0,.5f,0));

    [TestCase(true)]
    [TestCase(false)]
    public void ExactTriangleIntersectionsWithoutColliderOrBoundsFallback(bool orthographic)
    {
        camera.orthographic = orthographic;
        Assert.IsNull(target.GetComponent<Collider>());
        var captured = Capture();
        var center = target.transform.position;
        Confirmed(Probe(captured,"Surface",UV(center)),target,center);
        // Inside the local AABB, but clearly outside the triangle.
        Rejected(Probe(captured,"Surface",UV(center + new Vector3(.44f,.4f,0))),"miss");
        Rejected(Probe(captured,"Surface",UV(source.transform.position)),"miss");
        Rejected(Probe(captured,"Surface",new Vector2(float.NaN,0)),"outside");
        Rejected(Probe(captured,"Surface",new Vector2(.25f,1.1f)),"outside");
    }

    [Test]
    public void SourceAndDestinationVerticesUseImagePixelsAndExcludeTheMovedSubtree()
    {
        var from = Apex(source);
        var to = Apex(target);
        var captured = Capture();
        Confirmed(Probe(captured,"SourceVertex",UV(from) + Vector2.right * (9f/Pixels)),source,from,1);
        Confirmed(Probe(captured,"TargetVertex",UV(to) - Vector2.up * (8f/Pixels)),target,to,1);
        Rejected(Probe(captured,"SourceVertex",UV(to)),"miss");
        Rejected(Probe(captured,"TargetVertex",UV(from)),"miss");
        Rejected(Probe(captured,"TargetVertex",UV(to) + Vector2.right * (11f/Pixels)),"miss");
    }

    [Test]
    public void SameMeshAndDepthCannotExposeACoplanarBackFaceVertex()
    {
        var mesh = target.GetComponent<MeshFilter>().sharedMesh;
        var points = mesh.vertices.ToList();
        points.AddRange(new[]{Vector3.zero, new Vector3(.15f,0,0), new Vector3(.15f,.1f,0)});
        mesh.vertices = points.ToArray();
        mesh.triangles = new[]{0,1,2,3,4,5};
        var center = target.transform.position;
        var captured = Capture();
        Confirmed(Probe(captured,"Surface",UV(center)),target,center);
        Rejected(Probe(captured,"TargetVertex",UV(center)),"occluded");
    }

    [Test]
    public void NearestFrontFacingTriangleWinsAndCoincidentTargetsAreAmbiguous()
    {
        var front = Face("Closer",new Vector3(.8f,0,2));
        var uv = UV(target.transform.position);
        Confirmed(Probe(Capture(),"Surface",uv),front,front.transform.position);
        front.transform.position = target.transform.position;
        Rejected(Probe(Capture(),"Surface",uv),"ambiguous");
        front.transform.position = new Vector3(.8f,0,2);
        front.GetComponent<MeshFilter>().sharedMesh.triangles = new[] { 2, 1, 0 };
        Confirmed(Probe(Capture(),"Surface",uv),target,target.transform.position);
    }

    [TestCase(true)]
    [TestCase(false)]
    public void AVisibleInterveningTriangleOccludesAVertex(bool fromSource)
    {
        var face = fromSource ? source : target;
        var top = Apex(face);
        var blocker = Face("Blocker",new Vector3(top.x,top.y,1));
        string kind = fromSource ? "SourceVertex" : "TargetVertex";
        Rejected(Probe(Capture(),kind,UV(top)),"occluded");
        blocker.forceRenderingOff = true;
        Confirmed(Probe(Capture(),kind,UV(top)),face,top,1);
    }

    [Test]
    public void NonpickableForegroundBlocksHiddenSurfacesButCulledLayersDoNot()
    {
        var blocker = Face("Locked",new Vector3(.8f,0,2));
        blocker.gameObject.hideFlags = HideFlags.NotEditable;
        var uv = UV(target.transform.position);
        Rejected(Probe(Capture(),"Surface",uv),"occluded");
        blocker.gameObject.layer = 8;
        camera.cullingMask &= ~(1 << 8);
        Confirmed(Probe(Capture(),"Surface",uv),target,target.transform.position);
    }

    [TestCase("unreadable", "unreadable")]
    [TestCase("animated", "dynamic")]
    [TestCase("line", "unsupported")]
    [TestCase("alpha", "unsupported")]
    [TestCase("slots", "unsupported")]
    [TestCase("singular", "singular")]
    [TestCase("budget", "limit")]
    public void UnsupportedForegroundNeverFallsThroughToTheTarget(string condition, string reason)
    {
        var blocker = Face("Uncertain",new Vector3(.8f,0,2));
        var mesh = blocker.GetComponent<MeshFilter>().sharedMesh;
        switch (condition)
        {
            case "unreadable": mesh.UploadMeshData(true); break;
            case "animated": blocker.gameObject.AddComponent<Animator>(); break;
            case "line": mesh.SetIndices(new[]{0,1},MeshTopology.Lines,0); break;
            case "alpha": opaque.SetFloat("_AlphaClip",1); break;
            case "slots": blocker.sharedMaterials = new[]{opaque,opaque}; break;
            case "singular": blocker.transform.localScale = new Vector3(1,0,1); break;
            case "budget": mesh.vertices = new Vector3[24001]; break;
        }
        var query = Capture();
        Rejected(Probe(query,"Surface",UV(target.transform.position)),reason);
        Rejected(Probe(query,"TargetVertex",UV(Apex(target))),reason);
    }

    [Test]
    public void TooManyNearVerticesReturnALimitInsteadOfAPartialWinner()
    {
        for (int i = 0; i < 16; i++) Face("Dense",new Vector3(.8f,0,6+i));
        Rejected(Probe(Capture(),"TargetVertex",UV(Apex(target))),"limit");
    }

    [TestCase("selection")]
    [TestCase("revision")]
    [TestCase("projection")]
    [TestCase("lens")]
    [TestCase("pose")]
    [TestCase("mesh")]
    [TestCase("vertices")]
    [TestCase("indices")]
    [TestCase("foreground")]
    [TestCase("removed")]
    public void RevalidatesObjectGeometryCameraAndStampBeforeReturningAHit(string changed)
    {
        var uv = UV(target.transform.position);
        var captured = Capture();
        var filter = target.GetComponent<MeshFilter>();
        switch (changed)
        {
            case "lens": camera.orthographicSize = 3; break;
            case "pose": source.transform.localPosition += Vector3.right * .02f; break;
            case "mesh": filter.sharedMesh = Triangle(); break;
            case "vertices":
                var points = filter.sharedMesh.vertices;
                points[0].y -= .25f;
                filter.sharedMesh.vertices = points;
                break;
            case "indices": filter.sharedMesh.triangles = new[]{1,2,0}; break;
            case "foreground": Face("Arrived",new Vector3(.8f,0,2)); break;
            case "removed": Object.DestroyImmediate(target.gameObject); break;
        }
        Rejected(Probe(captured,"Surface",uv,changed=="revision" ? 8 : 7,
            changed=="projection" ? 10 : 9,changed=="selection" ? source.gameObject : root),"stale");
    }

    [TestCase(false)]
    [TestCase(true)]
    public void AForeignCameraCannotClaimAnotherSceneEvenWithTheStreamNameAndFlags(bool disguised)
    {
        var other=EditorSceneManager.NewPreviewScene();
        var foreign=new GameObject("MAGS preview");
        try
        {
            SceneManager.MoveGameObjectToScene(foreign,other);
            if (disguised) foreign.hideFlags=HideFlags.HideAndDontSave;
            var lens=foreign.AddComponent<Camera>();
            lens.CopyFrom(camera);
            lens.enabled=false;
            var captured=type.GetMethod("Capture").Invoke(null,
                new object[]{lens,root,7L,9L,Pixels,Pixels});
            Assert.AreEqual("cameraScene",type.GetProperty("Issue").GetValue(captured));
        }
        finally
        {
            if (foreign) Object.DestroyImmediate(foreign);
            EditorSceneManager.ClosePreviewScene(other);
        }
    }

    [Test]
    public void MovingAnUnownedLensBetweenScenesRetiresThePreviouslyValidProof()
    {
        var captured=Capture();
        var other=EditorSceneManager.NewPreviewScene();
        try
        {
            SceneManager.MoveGameObjectToScene(camera.gameObject,other);
            Assert.IsFalse((bool)type.GetMethod("ObserveCamera").Invoke(captured,new object[]{camera}));
            SceneManager.MoveGameObjectToScene(camera.gameObject,scene);
            Rejected(Probe(captured,"Surface",UV(target.transform.position)),"stale");
        }
        finally { EditorSceneManager.ClosePreviewScene(other); }
    }

    [TestCase("culling")]
    [TestCase("clip")]
    [TestCase("viewport")]
    [TestCase("layer")]
    public void ATransientVisibilityChangeRetiresTheEntireProof(string setting)
    {
        var uv=UV(target.transform.position);
        var captured=Capture();
        var observe=type.GetMethod("ObserveCamera");
        bool Current() => (bool)observe.Invoke(captured,new object[]{camera});
        Assert.IsTrue(Current());
        var near=camera.nearClipPlane;
        var projection=camera.projectionMatrix;
        var culling=camera.cullingMatrix;
        switch (setting)
        {
            case "culling": camera.cullingMatrix=Matrix4x4.Translate(Vector3.right)*culling; break;
            case "clip":
                camera.nearClipPlane=near+.5f;
                camera.projectionMatrix=projection;
                camera.cullingMatrix=culling;
                break;
            case "viewport": camera.rect=new Rect(0,0,.75f,1); break;
            case "layer":
                var distances=new float[32];
                distances[0]=1;
                camera.layerCullDistances=distances;
                break;
        }
        Assert.IsFalse(Current());
        camera.rect=new Rect(0,0,1,1);
        camera.nearClipPlane=near;
        camera.layerCullDistances=new float[32];
        camera.projectionMatrix=projection;
        camera.cullingMatrix=culling;
        Assert.IsFalse(Current());
        Rejected(Probe(captured,"Surface",uv),"stale");
        Confirmed(Probe(Capture(),"Surface",uv),target,target.transform.position);
    }

    [Test]
    public void ARevertedGeometryChangeCannotReviveAnInvalidatedSnapshot()
    {
        var captured=Capture();
        var initial=target.transform.position;
        var uv=UV(initial);
        target.transform.position=initial+Vector3.right*.1f;
        Rejected(Probe(captured,"Surface",uv),"stale");
        target.transform.position=initial;
        Rejected(Probe(captured,"Surface",uv),"stale");
        Confirmed(Probe(Capture(),"Surface",uv),target,initial);
    }

    [Test]
    public void WorkerQueryFailsBeforeAnyUnityAccess()
    {
        var captured = Capture();
        var uv = UV(target.transform.position);
        var args = new object[]{camera,root,7L,9L,uv,Enum.Parse(type.GetNestedType("Kind"),"Surface")};
        var method = type.GetMethod("Query");
        object hit = null;
        Exception error = null;
        var worker = new Thread(() => {
            try { hit = method.Invoke(captured,args); }
            catch (Exception ex) { error = ex; }
        }) { IsBackground = true };
        worker.Start();
        Assert.IsTrue(worker.Join(2000), "The query waited on the Editor thread");
        Assert.IsNull(error);
        Rejected(hit,"thread");
    }

    object Plan(object captured,object from,object to,int axis,bool global=false) =>
        type.GetMethod("PlanMove").Invoke(captured,new object[]{from,to,axis,global});

    static void DenyMove(object result,string why)
    {
        Assert.AreEqual(why,Field<string>(result,"Issue"));
        Assert.IsNull(Field<float?>(result,"Value"));
        Assert.IsNull(Field<Vector3?>(result,"LocalPosition"));
    }

    static void AllowMove(object result,float expected,Vector3 local)
    {
        Assert.AreEqual("",Field<string>(result,"Issue"));
        Assert.AreEqual(expected,Field<float?>(result,"Value").Value,.00001f);
        Assert.Less(Vector3.Distance(local,Field<Vector3?>(result,"LocalPosition").Value),.00001f);
    }

    [TestCase(0,1.6f,false)]
    [TestCase(1,1.25f,false)]
    [TestCase(2,2f,false)]
    [TestCase(0,1.6f,true)]
    public void MoveUsesOnlyAnExactSourceAndDestinationWithoutApplying(int axis,float distance,bool surface)
    {
        var delta=Vector3.zero;
        delta[axis]=distance;
        var start=Apex(source);
        var end=start+delta;
        target.transform.position=end-(surface ? Vector3.zero : Vector3.up*.5f);
        var captured=Capture();
        var from=Probe(captured,"SourceVertex",UV(start));
        var to=Probe(captured,surface ? "Surface" : "TargetVertex",UV(end));
        Confirmed(from,source,start,1);
        Confirmed(to,target,end,surface ? -1 : 1);
        int group=Undo.GetCurrentGroup();
        bool dirty=scene.isDirty;
        var pose=root.transform.localToWorldMatrix;
        AllowMove(Plan(captured,from,to,axis),distance,delta);
        AllowMove(Plan(captured,from,to,axis,true),distance,delta);
        Assert.AreEqual(group,Undo.GetCurrentGroup());
        Assert.AreEqual(dirty,scene.isDirty);
        Assert.AreEqual(pose,root.transform.localToWorldMatrix);
    }

    [TestCase(true)]
    [TestCase(false)]
    public void MoveMatchesGlobalAndLocalUnitsBelowAnUnevenParent(bool global)
    {
        var parent=Node("Nonuniform parent").transform;
        parent.localScale=new Vector3(2,.5f,1);
        root.transform.SetParent(parent,false);
        root.transform.localRotation=Quaternion.Euler(0,0,90);
        var start=Apex(source);
        var end=start+(global ? Vector3.right : Vector3.up)*1.5f;
        target.transform.position=end-Vector3.up*.5f;
        var captured=Capture();
        var from=Probe(captured,"SourceVertex",UV(start));
        var to=Probe(captured,"TargetVertex",UV(end));
        Confirmed(from,source,start,1);
        Confirmed(to,target,end,1);
        AllowMove(Plan(captured,from,to,0,global),global ? 1.5f : 3f,
            global ? Vector3.right*.75f : Vector3.up*3);
        DenyMove(Plan(captured,from,to,0,!global),"offAxis");
    }

    [TestCase(0,"offAxis")]
    [TestCase(1,"offAxis")]
    [TestCase(2,"offAxis")]
    [TestCase(-1,"axis")]
    [TestCase(3,"axis")]
    public void MoveNeverSlidesOntoTheClosestAxisPoint(int axis,string issue)
    {
        var captured=Capture();
        var from=Probe(captured,"SourceVertex",UV(Apex(source)));
        var to=Probe(captured,"TargetVertex",UV(Apex(target)));
        DenyMove(Plan(captured,from,to,axis),issue);
    }

    [TestCase(65536f,"precision")]
    [TestCase(100000f,"range")]
    public void MoveRejectsUnrepresentableFloatAndOutOfRangeHandleValues(float offset,string issue)
    {
        var parent=Node("Offset parent").transform;
        parent.position=Vector3.left*offset;
        root.transform.SetParent(parent,false);
        root.transform.localPosition=Vector3.right*offset;
        target.transform.position=new Vector3(.8123f,0,3);
        var captured=Capture();
        var from=Probe(captured,"SourceVertex",UV(Apex(source)));
        var to=Probe(captured,"TargetVertex",UV(Apex(target)));
        DenyMove(Plan(captured,from,to,0),issue);
    }

    [Test]
    public void MoveDisallowsDifferentProofsMissingHitsAndReorderedPairs()
    {
        target.transform.position=new Vector3(.8f,0,3);
        var a=Capture();
        var b=Capture();
        var start=UV(Apex(source));
        var end=UV(Apex(target));
        var old=Probe(a,"TargetVertex",end);
        var from=Probe(a,"SourceVertex",start);
        DenyMove(Plan(a,from,old,0),"stale");
        var to=Probe(a,"TargetVertex",end);
        var otherFrom=Probe(b,"SourceVertex",start);
        var otherTo=Probe(b,"TargetVertex",end);
        DenyMove(Plan(a,from,otherTo,0),"stale");
        DenyMove(Plan(a,otherFrom,to,0),"stale");
        DenyMove(Plan(a,to,from,0),"stale");
        AllowMove(Plan(a,from,to,0),1.6f,Vector3.right*1.6f);
        var miss=Probe(a,"TargetVertex",Vector2.zero);
        DenyMove(Plan(a,from,to,0),"stale");
        DenyMove(Plan(a,from,miss,0),"stale");
        var current=Probe(a,"TargetVertex",end);
        AllowMove(Plan(a,from,current,0),1.6f,Vector3.right*1.6f);
        Probe(a,"SourceVertex",start);
        DenyMove(Plan(a,from,current,0),"stale");
        camera.orthographicSize=3;
        Assert.IsFalse((bool)type.GetMethod("ObserveCamera").Invoke(b,new object[]{camera}));
        DenyMove(Plan(b,otherFrom,otherTo,0),"stale");
    }

    [Test]
    public void MoveInvalidatesChangedCoordinateSpaceEvenIfTheWorldPoseIsUnchanged()
    {
        var parent=Node("Coordinate frame").transform;
        root.transform.SetParent(parent,false);
        var pose=root.transform.localToWorldMatrix;
        var captured=Capture();
        parent.position=Vector3.right;
        root.transform.localPosition=Vector3.left;
        Assert.AreEqual(pose,root.transform.localToWorldMatrix);
        Rejected(Probe(captured,"SourceVertex",UV(Apex(source))),"stale");
    }

    object Planner(object captured,int axis=0,bool global=false,bool free=false) =>
        Activator.CreateInstance(type.GetNestedType("MovePlanner"),new object[]{captured,axis,global,free ? 1 : 0});

    [TestCase(false)]
    [TestCase(true)]
    public void FreeVertexUsesTheCapturedParentSpaceWithoutWriting(bool parented)
    {
        if (parented)
        {
            var parent = Node("Scaled coordinate frame").transform;
            parent.position = new Vector3(-.25f,.5f,-1);
            parent.rotation = Quaternion.Euler(0,0,30);
            parent.localScale = new Vector3(2,3,4);
            root.transform.SetParent(parent,true);
        }
        target.transform.position = new Vector3(.8f,.35f,5);
        var before = root.transform.localPosition;
        var delta = Apex(target)-Apex(source);
        var expected = before + (root.transform.parent ? root.transform.parent.InverseTransformVector(delta) : delta);
        var captured = Capture();
        var planner = Planner(captured,free:true);
        Assert.IsNull(SamplePlan(planner,captured,"sourceVertex",10,UV(Apex(source))));
        var hit = Probe(captured,"TargetVertex",UV(Apex(target)));
        Assert.AreEqual("",Field<string>(hit,"Issue"));
        var review = (JObject)planner.GetType().GetMethod("Review").Invoke(planner,new[]{hit,"targetVertex",(object)11L});
        Assert.AreEqual("",(string)review["issue"]);
        Assert.IsTrue((bool)review["freeVertex"]);
        Assert.IsNull(review["value"]);
        for (int i=0;i<3;i++) Assert.AreEqual(expected[i],(float)review["position"][i],.00001f);
        var released = Probe(captured,"TargetVertex",UV(Apex(target)));
        var commit = (JObject)planner.GetType().GetMethod("Release").Invoke(planner,new[]{released,"targetVertex",(object)12L});
        Assert.IsTrue(JToken.DeepEquals(review,commit));
        Assert.AreEqual(before,root.transform.localPosition);
    }

    [Test]
    public void FreeSurfacePlacesTheSourceVertexOnTheCapturedTriangle()
    {
        target.transform.position=new Vector3(.8f,.5f,3);
        var before=root.transform.localPosition;
        var captured=Capture();
        var planner=Activator.CreateInstance(type.GetNestedType("MovePlanner"),new object[]{captured,0,false,2});
        Assert.IsNull(SamplePlan(planner,captured,"sourceVertex",10,UV(Apex(source))));
        var end=UV(target.transform.position);
        var hit=Probe(captured,"Surface",end);
        Assert.AreEqual("",Field<string>(hit,"Issue"));
        var expected=before+Field<Vector3>(hit,"Point")-Apex(source);
        var review=(JObject)planner.GetType().GetMethod("Review").Invoke(planner,new[]{hit,"surface",(object)11L});
        Assert.AreEqual("",(string)review["issue"]);
        Assert.IsTrue((bool)review["freeSurface"]);
        Assert.IsNull(review["freeVertex"]);
        Assert.IsNull(review["value"]);
        for (int i=0;i<3;i++) Assert.AreEqual(expected[i],(float)review["position"][i],.00001f);
        var released=Probe(captured,"Surface",end);
        var commit=(JObject)planner.GetType().GetMethod("Release").Invoke(planner,new[]{released,"surface",(object)12L});
        Assert.IsTrue(JToken.DeepEquals(review,commit));
        Assert.AreEqual(before,root.transform.localPosition);
    }

    JObject SamplePlan(object planner,object captured,string kind,long sequence,Vector2 uv,bool request=false,string issue="")
    {
        // Report consumes wire spellings. The mesh query takes the internal Kind enum.
        string query = kind switch {
            "sourceVertex" => "SourceVertex", "targetVertex" => "TargetVertex", "surface" => "Surface",
            _ => throw new ArgumentException("Unexpected probe kind", nameof(kind))
        };
        var hit=Probe(captured,query,uv);
        Assert.AreEqual(issue,Field<string>(hit,"Issue"),kind);
        return (JObject)planner.GetType().GetMethod("Report")
            .Invoke(planner,new object[]{hit,kind,sequence,request});
    }

    static void RefusedPlan(JObject result,string why,long? source=null)
    {
        Assert.AreEqual(why,(string)result["issue"]);
        Assert.AreEqual(source,(long?)result["sourceSequence"]);
        Assert.IsNull(result["value"]);
        Assert.IsNull(result["position"]);
        Assert.AreEqual(source.HasValue ? 4 : 3,result.Count);
    }

    [TestCase(true)]
    [TestCase(false)]
    public void OptInPlanReturnsOneAbsoluteMoveForTheExactPreviousSource(bool surface)
    {
        target.transform.position=new Vector3(.8f,surface ? .5f : 0f,3);
        var captured=Capture();
        var planner=Planner(captured,0,true);
        var start=UV(Apex(source));
        var end=UV(surface ? target.transform.position : Apex(target));
        var origin=root.transform.localToWorldMatrix;
        var before=Undo.GetCurrentGroup();
        var dirty=scene.isDirty;
        Assert.IsNull(SamplePlan(planner,captured,"sourceVertex",10,start));
        Assert.IsNull(SamplePlan(planner,captured,"sourceVertex",12,start));
        string kind=surface ? "surface" : "targetVertex";
        var result=SamplePlan(planner,captured,kind,15,end,true);
        Assert.AreEqual("",(string)result["issue"]);
        Assert.AreEqual(0,(int)result["axis"]);
        Assert.IsTrue((bool)result["global"]);
        Assert.AreEqual(12L,(long)result["sourceSequence"]);
        Assert.AreEqual(1.6f,(float)result["value"],.00001f);
        var position=(JArray)result["position"];
        Assert.AreEqual(3,position.Count);
        Assert.AreEqual(1.6f,(float)position[0],.00001f);
        Assert.AreEqual(0f,(float)position[1]);
        Assert.AreEqual(0f,(float)position[2]);
        Assert.AreEqual(6,result.Count);
        RefusedPlan(SamplePlan(planner,captured,kind,16,end,true),"sourceRequired");
        Assert.AreEqual(origin,root.transform.localToWorldMatrix);
        Assert.AreEqual(before,Undo.GetCurrentGroup());
        Assert.AreEqual(dirty,scene.isDirty);
    }

    [TestCase("legacy")]
    [TestCase("miss")]
    [TestCase("invalid")]
    [TestCase("sourceMiss")]
    [TestCase("replay")]
    [TestCase("otherCapture")]
    public void InterveningRequestsCannotReuseAPlanSource(string condition)
    {
        target.transform.position=new Vector3(.8f,0,3);
        var captured=Capture();
        var planner=Planner(captured);
        var end=UV(Apex(target));
        Assert.IsNull(SamplePlan(planner,captured,"sourceVertex",20,UV(Apex(source))));
        switch (condition)
        {
            case "legacy": Assert.IsNull(SamplePlan(planner,captured,"targetVertex",21,end)); break;
            case "miss":
                RefusedPlan(SamplePlan(planner,captured,"surface",21,Vector2.zero,true,"miss"),"miss",20);
                break;
            case "invalid": planner.GetType().GetMethod("Clear").Invoke(planner,null); break;
            case "sourceMiss":
                Assert.IsNull(SamplePlan(planner,captured,"sourceVertex",21,Vector2.zero,false,"miss"));
                break;
            case "replay": RefusedPlan(SamplePlan(planner,captured,"targetVertex",20,end,true),"stale",20); break;
            case "otherCapture": RefusedPlan(SamplePlan(planner,Capture(),"targetVertex",21,end,true),"stale",20); break;
        }
        RefusedPlan(SamplePlan(planner,captured,"targetVertex",22,end,true),"sourceRequired");
    }

    [Test]
    public void ValidDestinationOffTheMoveAxisGivesAReasonButNoUsableValue()
    {
        var captured=Capture();
        var planner=Planner(captured,1,false);
        Assert.IsNull(SamplePlan(planner,captured,"sourceVertex",5,UV(Apex(source))));
        var result=SamplePlan(planner,captured,"targetVertex",6,UV(Apex(target)),true);
        RefusedPlan(result,"offAxis",5);
        Assert.AreEqual(1,(int)result["axis"]);
        Assert.IsFalse((bool)result["global"]);
    }

    [Test]
    public void SurfaceReviewUsesTheVisibleFaceAndKeepsTheVerifiedSourceUntilRelease()
    {
        target.transform.position=new Vector3(.8f,.5f,3);
        var captured=Capture();
        var planner=Planner(captured);
        var from=UV(Apex(source));
        var at=UV(new Vector3(.86f,.43f,3));
        Assert.IsNull(SamplePlan(planner,captured,"sourceVertex",10,from));
        RefusedPlan(SamplePlan(planner,captured,"surface",11,at,true),"offAxis",10);
        Assert.IsNull(SamplePlan(planner,captured,"sourceVertex",12,from));
        var face=Probe(captured,"Surface",at);
        var review=(JObject)planner.GetType().GetMethod("Review").Invoke(planner,new[]{face,"surface",(object)13L});
        Assert.AreEqual("",(string)review["issue"]);
        Assert.AreEqual(1.66f,(float)review["value"],.00001f);
        Assert.AreEqual(12L,(long)review["sourceSequence"]);
        Assert.AreEqual(UV(new Vector3(.86f,.5f,3)).y,(float)review["contact"][1],.00001f);
        var release=Probe(captured,"Surface",at);
        var committed=(JObject)planner.GetType().GetMethod("Release").Invoke(planner,new[]{release,"surface",(object)14L});
        Assert.IsTrue(JToken.DeepEquals(review,committed));
        Assert.AreEqual(Vector3.zero,root.transform.position,"Planning cannot write a Transform");
        RefusedPlan(SamplePlan(planner,captured,"surface",15,at,true),"sourceRequired");
    }

    [TestCase(false,"offAxis")]
    [TestCase(true,"occluded")]
    public void AxisContactRefusesAnotherPlaneOrAnOccludingRenderer(bool obscured,string issue)
    {
        target.transform.position=new Vector3(.8f,.5f,obscured ? 3 : 5);
        if (obscured) Face("Contact occluder",new Vector3(.8f,.5f,2)).transform.localScale=Vector3.one*.14f;
        var captured=Capture();
        var planner=Planner(captured);
        Assert.IsNull(SamplePlan(planner,captured,"sourceVertex",10,UV(Apex(source))));
        var face=Probe(captured,"Surface",UV(new Vector3(.8f,.35f,target.transform.position.z)));
        Assert.AreEqual("",Field<string>(face,"Issue"));
        var review=(JObject)planner.GetType().GetMethod("Review").Invoke(planner,new[]{face,"surface",(object)11L});
        RefusedPlan(review,issue,10);
    }

    [Test]
    public void RepeatedQueriesPreserveSelectionSceneStateAndTransform()
    {
        var selection = Selection.activeObject;
        var active = SceneManager.GetActiveScene();
        var stageDirty = active.isDirty;
        var dirty = scene.isDirty;
        var matrix = root.transform.localToWorldMatrix;
        var group = Undo.GetCurrentGroup();
        var captured = Capture();
        for (int i = 0; i < 3; i++)
            Confirmed(Probe(captured,"Surface",UV(target.transform.position)),target,target.transform.position);
        Assert.AreEqual(selection,Selection.activeObject);
        Assert.AreEqual(active,SceneManager.GetActiveScene());
        Assert.AreEqual(stageDirty,active.isDirty);
        Assert.AreEqual(dirty,scene.isDirty);
        Assert.AreEqual(matrix,root.transform.localToWorldMatrix);
        Assert.AreEqual(group,Undo.GetCurrentGroup());
    }
}
#endif
