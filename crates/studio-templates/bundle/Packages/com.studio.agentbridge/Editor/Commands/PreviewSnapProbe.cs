#if UNITY_6000_0_OR_NEWER && STUDIO_HAS_URP && (UNITY_EDITOR_OSX || UNITY_EDITOR_LINUX)
using System;
using System.Globalization;
using System.Threading;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;

namespace Studio.AgentBridge
{
    // Socket worker writes after a successful Write. The main thread can
    // reject a dropped frame without blocking either end of the stream.
    internal sealed class DeliveredSceneFrames
    {
        readonly long[] frames=new long[32];
        public void Record(long seq)
        {
            if (seq>0) Interlocked.Exchange(ref frames[seq%frames.Length],seq);
        }

        public bool Contains(long seq) => seq>0 && Interlocked.Read(ref frames[seq%frames.Length])==seq;
    }

    // Immutable identity, not a general tool dispatcher. The request contains
    // no caller-supplied ray, transform, renderer, vertex, or fallback hit.
    internal sealed class PreviewSnapTicket
    {
        static readonly string[] Keys={"owner","editorEpoch","id","scene","session","revision","treeRevision","projection","axis"};
        readonly JObject issued;
        readonly string gesture;
        public int Axis => (int)issued["axis"];
        public bool Writable { get; }
        public int FreeMode { get; }
        int remaining=16;
        long last;

        PreviewSnapTicket(JObject args,string token,long floor)
        {
            issued=(JObject)args.DeepClone();
            gesture=token;
            Writable=Number(issued["snapEdit"])==1;
            FreeMode=issued["snapFree"]==null ? 0 : (int)Number(issued["snapFree"]);
            last=floor;
        }

        static bool Text(JToken value,int max) =>
            value?.Type==JTokenType.String && ((string)value).Length>0 && ((string)value).Length<=max;

        static bool Token(JToken value) =>
            Text(value,32) && ((string)value).Length==32 && Guid.TryParseExact((string)value,"N",out _);

        static long Number(JToken value) =>
            value?.Type==JTokenType.Integer &&
            long.TryParse(value.ToString(),NumberStyles.None,CultureInfo.InvariantCulture,out var n) ? n : -1;

        static bool Coordinate(JToken value) =>
            (value?.Type==JTokenType.Integer || value?.Type==JTokenType.Float) &&
            (double)value>=0 && (double)value<=1;

        public static PreviewSnapTicket Create(JObject args,string token,long floor)
        {
            bool free=args?["snapFree"]!=null;
            long mode=Number(args?["snapFree"]);
            if (args==null || args.Count!=Keys.Length+(free ? 4 : 3) || floor<0 ||
                !Guid.TryParseExact(token,"N",out _) ||
                (free && ((mode!=1 && mode!=2) || Number(args["snapEdit"])!=1 ||
                    Number(args["axis"])!=0)) ||
                !Text(args["action"],5) || (string)args["action"]!="begin" ||
                Number(args["tool"])!=1 ||
                !(Number(args["snapProbe"])==1 && args["snapEdit"]==null ||
                  Number(args["snapEdit"])==1 && args["snapProbe"]==null) ||
                !Token(args["owner"]) || !Token(args["editorEpoch"]) || !Token(args["session"]) ||
                !Text(args["id"],192) || !((string)args["id"]).StartsWith("GlobalObjectId_",StringComparison.Ordinal) ||
                !Text(args["scene"],768) || Number(args["revision"])<=0 || Number(args["treeRevision"])<=0 ||
                Number(args["projection"])<=0 || Number(args["axis"])<0 || Number(args["axis"])>2)
                return null;
            return new PreviewSnapTicket(args,token,floor);
        }

        // Burn a well-formed claim before touching geometry, even on a miss
        // or failed freshness check. Never retry a stale sample implicitly.
        public bool Take(JObject args) => TakeSample(args,false);

        public bool TakeRelease(JObject args) => Writable && TakeSample(args,true);

        bool TakeSample(JObject args,bool release)
        {
            bool plan=args?["planMove"]!=null;
            if (remaining<=0 || args==null || args.Count!=Keys.Length+(plan ? 10 : 9)+(FreeMode!=0 ? 1 : 0) ||
                !JToken.DeepEquals(issued["snapFree"],args["snapFree"]) ||
                (plan && Number(args["planMove"])!=1) ||
                !Text(args["action"],10) || (string)args["action"]!=(release ? "snapCommit" : "snapQuery") ||
                (release && !plan) ||
                !Token(args["gesture"]) || (string)args["gesture"]!=gesture ||
                !Text(args["kind"],12) || Number(args["sequence"])<=last ||
                Number(args["capturedMs"])<=0 || Number(args["issuedMs"])<=0 || Number(args["ack"])<0 ||
                !Coordinate(args["x"]) || !Coordinate(args["y"])) return false;
            foreach (string key in Keys) if (!JToken.DeepEquals(issued[key],args[key])) return false;
            switch ((string)args["kind"])
            {
                case "sourceVertex": if (plan) return false; break;
                case "targetVertex": if (FreeMode==2) return false; break;
                case "surface": if (FreeMode==1) return false; break;
                default: return false;
            }
            remaining=release ? 0 : remaining-1;
            last=(long)args["sequence"];
            return true;
        }
    }

    internal sealed partial class ViewportCommand
    {
        readonly DeliveredSceneFrames delivered=new DeliveredSceneFrames();

        // Only EditorObjects holds this lease. A new socket never inherits
        // the lease, its mesh or its authority to accept a release.
        internal sealed class SnapProbe
        {
            readonly ViewportCommand view;
            readonly PreviewHandleEdit handle;
            readonly PreviewSnapTicket ticket;
            readonly PreviewMeshSnap mesh;
            readonly PreviewMeshSnap.MovePlanner planner;
            public long AfterSequence { get; }
            public bool Writable => ticket.Writable;
            public int FreeMode => ticket.FreeMode;
            public bool ObserveCamera(Camera camera) => mesh.ObserveCamera(camera);

            SnapProbe(ViewportCommand view,PreviewHandleEdit handle,PreviewSnapTicket ticket,PreviewMeshSnap mesh)
            {
                this.view=view;
                this.handle=handle;
                this.ticket=ticket;
                this.mesh=mesh;
                planner=new PreviewMeshSnap.MovePlanner(mesh,ticket.Axis,view.handles.Global,ticket.FreeMode);
                AfterSequence=view.sequence;
            }

            static void RequireScope(ViewportCommand v,JObject args,GameObject go,long revision,long tree,bool sample)
            {
                if (v==null || v!=active || v.disposed || !v.axes || !v.navigation || v.alignment==null ||
                    !Bridge.DesktopSnapRequest(args) || (string)args["editorEpoch"]!=Bridge.Epoch ||
                    (string)args["session"]!=v.follow.Session || v.follow.Stream>=0 || v.preview!=null ||
                    EditorApplication.isPlayingOrWillChangePlaymode || EditorApplication.isCompiling ||
                    EditorApplication.isUpdating || !go || !go.activeInHierarchy || go.transform is RectTransform ||
                    !go.scene.isLoaded || EditorSceneManager.IsPreviewScene(go.scene) ||
                    !StageUtility.GetCurrentStageHandle().Equals(StageUtility.GetMainStageHandle()) ||
                    (string)args["scene"]!=go.scene.path || EditorObjects.Id(go)!=(string)args["id"] ||
                    EditorObjects.ProjectionRevision(go)!=revision || (long)args["revision"]!=revision ||
                    (long)args["treeRevision"]!=tree || Selection.activeGameObject!=go || Selection.objects.Length!=1 ||
                    EditorUtility.IsPersistent(go) || PrefabUtility.IsPartOfImmutablePrefab(go) ||
                    ((go.hideFlags|go.transform.hideFlags)&(HideFlags.NotEditable|HideFlags.HideInHierarchy))!=0)
                    throw new CliException("Snap requires the same saved selection and unlocked Scene camera.");
                var handles=RequireHandles(go,revision,args);
                lock (v.motionLock)
                {
                    if (v.lost || v.idle || v.wantGame || v.motion.kind!=0 || v.proposed.token!=null ||
                        (sample && (!v.delivered.Contains((long)args["sequence"]) ||
                            !v.alignment.Matches(args,Bridge.UtcNowMs(),handles.Projection,
                                v.cameraMovedAt,v.acknowledged,v.camera.transform))))
                        throw new CliException("Snap requires a fresh delivered Scene frame.");
                }
            }

            public static SnapProbe Begin(JObject args,GameObject go,long revision,long tree,
                PreviewHandleEdit handle,string token)
            {
                var v=active;
                var ticket=PreviewSnapTicket.Create(args,token,v?.sequence ?? 0);
                if (handle==null || ticket==null) throw new CliException("Expected a projected Move probe.");
                RequireScope(v,args,go,revision,tree,false);
                var mesh=PreviewMeshSnap.CaptureForViewport(v.camera,go,revision,v.handles.Projection,v.Width,v.Height,v);
                if (mesh.Issue!="") throw new CliException("Mesh snap unavailable: "+mesh.Issue);
                RequireScope(v,args,go,revision,tree,false);
                return new SnapProbe(v,handle,ticket,mesh);
            }

            public JObject Query(JObject args,GameObject go,long revision,long tree,PreviewHandleEdit current,double expires)
            {
                try { return VerifiedQuery(args,go,revision,tree,current,expires,false); }
                catch
                {
                    // A failed request between samples also consumes the source.
                    planner.Clear();
                    throw;
                }
            }

            public void Commit(JObject args,GameObject go,long revision,long tree,PreviewHandleEdit current,double expires)
            {
                var reply=VerifiedQuery(args,go,revision,tree,current,expires,true);
                var candidate=reply["moveCandidate"];
                if ((string)candidate?["issue"]!="")
                    throw new CliException("Snap move refused: "+((string)candidate?["issue"] ?? (string)reply["issue"]));
                bool applied;
                if (ticket.FreeMode!=0 && candidate["position"] is JArray position && position.Count==3)
                    applied=handle.ApplySnapPosition(go.transform,new Vector3(
                        (float)position[0],(float)position[1],(float)position[2]));
                else
                    applied=ticket.FreeMode==0 && candidate["value"] is JValue value &&
                        handle.Apply(go.transform,1,ticket.Axis,(float)value,true);
                if (!applied)
                    throw new CliException("The Scene Move handle changed before release.");
            }

            JObject VerifiedQuery(JObject args,GameObject go,long revision,long tree,PreviewHandleEdit current,double expires,bool release)
            {
                if (!ReferenceEquals(handle,current) || EditorApplication.timeSinceStartup>=expires ||
                    !(release ? ticket.TakeRelease(args) : ticket.Take(args)))
                    throw new CliException("Invalid, expired or repeated Move probe.");
                RequireScope(view,args,go,revision,tree,true);
                var kind=(string)args["kind"];
                var mode=kind=="surface" ? PreviewMeshSnap.Kind.Surface :
                    kind=="sourceVertex" ? PreviewMeshSnap.Kind.SourceVertex : PreviewMeshSnap.Kind.TargetVertex;
                var hit=mesh.Query(view.camera,go,revision,view.handles.Projection,
                    new Vector2((float)args["x"],(float)args["y"]),mode);
                RequireScope(view,args,go,revision,tree,true);
                if (EditorApplication.timeSinceStartup>=expires) throw new CliException("Move probe expired.");
                var result=new JObject {["kind"]=kind,["sequence"]=(long)args["sequence"],
                    ["projection"]=view.handles.Projection,["hit"]=hit.Issue=="",["issue"]=hit.Issue};
                if (hit.Issue=="")
                {
                    result["point"]=new JArray(hit.Point.x,hit.Point.y,hit.Point.z);
                    result["triangle"]=hit.Triangle;
                    if (hit.Vertex>=0) result["vertex"]=hit.Vertex;
                }
                long sequence=(long)args["sequence"];
                bool requested=args["planMove"]!=null;
                var candidate=release ? planner.Release(hit,kind,sequence) :
                    Writable && requested ? planner.Review(hit,kind,sequence) : planner.Report(hit,kind,sequence,requested);
                if (candidate!=null) result["moveCandidate"]=candidate;
                return result;
            }
        }
    }
}
#endif
