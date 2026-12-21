#if UNITY_6000_0_OR_NEWER && STUDIO_HAS_URP && (UNITY_EDITOR_OSX || UNITY_EDITOR_LINUX)
using System;
using System.Collections.Concurrent;

using System.Net.Sockets;
using System.Text;
using System.Threading;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.Rendering.Universal;
using UnityEngine.SceneManagement;
using Object = UnityEngine.Object;

namespace Studio.AgentBridge
{
    // Exactly one main-thread producer (GPU readback completions) and one
    // socket consumer. On failure the caller still owns the offered buffer.
    internal sealed class PreviewFrameSlot
    {
        readonly BlockingCollection<byte[]> ready;
        public PreviewFrameSlot() : this(false) { }
        internal PreviewFrameSlot(bool split)
        {
            // Scene and Game readbacks can complete in the same Editor update.
            // Allow a pair without unbounding the shared three-buffer pool.
            ready=new BlockingCollection<byte[]>(split ? 2 : 1);
        }
        long lastQueued;
        public bool IsCompleted => ready.IsCompleted;
        public void CompleteAdding() => ready.CompleteAdding();
        public bool TryTake(out byte[] bytes, int wait=0) => ready.TryTake(out bytes,wait);
        public bool Stale(long id) => id<=lastQueued;

        public bool Offer(long id, byte[] bytes, bool latestOnly, out byte[] displaced)
        {
            displaced=null;
            if (Stale(id) || ready.IsAddingCompleted) return false;
            if (latestOnly) ready.TryTake(out displaced);
            if (!ready.TryAdd(bytes)) return false;
            lastQueued=id;
            return true;
        }
    }

    // Only the main-thread preview pump uses this state. Follow committed
    // world displacement (including parents), retaining orbit, zoom and roll.
    internal sealed class PreviewSelectionFollow
    {
        // Public generation marker, unrelated to the private socket owner.
        public readonly string Session=Guid.NewGuid().ToString("N");
        public long Stream { get; private set; }=-1;
        GameObject target;
        Vector3 previous;

        public void Start(GameObject selected,long stream)
        {
            target=selected;
            previous=selected.transform.position;
            Stream=stream;
        }

        public void Clear() { target=null; Stream=-1; }

        public bool Matches(GameObject selected)
        {
            if (target && target==selected && target.scene.isLoaded &&
                !EditorApplication.isPlayingOrWillChangePlaymode &&
                UnityEditor.SceneManagement.PrefabStageUtility.GetCurrentPrefabStage()==null &&
                ((target.hideFlags|target.transform.hideFlags)&HideFlags.NotEditable)==0) return true;
            Clear();
            return false;
        }

        public bool Unlock(GameObject selected,string session,long stream)
        {
            if (session!=Session || stream<0 || Stream!=stream || target!=selected || !Matches(selected))
                return false;
            Clear();
            return true;
        }

        public bool Track(Transform camera,GameObject selected)
        {
            if (!Matches(selected)) return false;
            var current=target.transform.position;
            if (current.Equals(previous)) return false;
            var next=camera.position+(current-previous);
            if (!float.IsFinite(next.x) || !float.IsFinite(next.y) || !float.IsFinite(next.z))
            {
                Clear();
                return false;
            }
            camera.position=next;
            previous=current;
            return true;
        }

        public void Navigation(int kind)
        {
            // Orbit and dolly preserve the framed point. Pan, reset and fly
            // explicitly take control of the camera away from the selection.
            if (kind==2 || kind==4 || kind==5) Clear();
        }
    }

    // A socket client only. The desktop creates a private directory, listens
    // once, checks the handshake and destroys its endpoint after acceptance.
    internal sealed partial class ViewportCommand
    {
        const int MaxBytes = 1280 * 720 * 4;
        readonly int Width, Height, Bytes;
        static ViewportCommand active;
        readonly string owner;
        readonly Camera camera;
        readonly Scene sceneAtOpen, cameraContainer;
        readonly PreviewSelectionFollow follow=new PreviewSelectionFollow();
        readonly PreviewHandles handles;
        readonly PreviewSelectionOutline outline;
        readonly PreviewAlignment alignment;
        readonly bool navigation, axes, pacedPlay;
        readonly int payloadOffset;
        readonly Vector3 homePosition;
        readonly Quaternion homeRotation;
        readonly float homeSize;
        float distance=8f;
        long acknowledged, ignoreBefore;
        readonly object motionLock=new object();
        struct Motion { public int kind, x, y, fly, speed; public long stamp; }
        Motion motion;
        struct Proposal { public string token; public long revision,stamp; public int field,axis; public float value; }
        Proposal proposed;
        EditorTransformPreview preview;
        string unsupported;
        double lastMotion;
        readonly RenderTexture target;
        // Reconnect must not allocate another 11 MB before Mono collects
        // the previous session. Each buffer belongs to exactly one readback,
        // one queued frame, one writer or this pool. No cross-session pixels
        // are published: both the header and the entire payload are replaced.
        static readonly ConcurrentQueue<byte[]> pool = new ConcurrentQueue<byte[]>();
        static bool allocated;
        readonly PreviewFrameSlot pending;
        readonly Socket socket = new Socket(AddressFamily.Unix, SocketType.Stream, ProtocolType.Unspecified);
        volatile bool lost;
        bool disposed;
        int reading;
        long sequence, drops, cameraMovedAt;
        double next, nextGame;
        bool pumping;
#if UNITY_EDITOR_OSX
        // Poll at most the two owned requests. Unity may also complete either
        // callback during its player loop, which immediately clears the slot.
        long nextPlayerUpdate;
        readonly AsyncGPUReadbackRequest[] reads = new AsyncGPUReadbackRequest[2];
        readonly bool[] inFlight = new bool[2];
        int rendering;
        bool clockFailed;
#endif
        RenderTexture screen;
        readonly EditorKeys keys = new EditorKeys();
        int packet = -1;
        volatile bool wantGame, idle;
        bool wasIdle;
        int pendingGame;

        readonly UniversalRenderPipeline.SingleCameraRequest request;

        [CliCommand("viewport_open", AllowWhilePlaying = true)]
        public static object Open(JObject args)
        {
            string id = CliArgs.RequireStr(args,"owner");
            if (!Guid.TryParseExact(id,"N",out _) || id.Length != 32 ||
                (string)args["editorEpoch"] != Bridge.Epoch || Application.isBatchMode)
                throw new CliException("Invalid interactive session");
            if (active != null) throw new CliException("Preview already in use");
            if (!(GraphicsSettings.currentRenderPipeline is UniversalRenderPipelineAsset) ||
                !SystemInfo.supportsAsyncGPUReadback) throw new CliException("Camera preview unavailable");
            var source = Camera.main;
            if (!source && SceneView.lastActiveSceneView) source = SceneView.lastActiveSceneView.camera;
            if (!source) throw new CliException("No camera available");
            bool navigation=(int?)args["cameraNavigation"]==1 && !EditorApplication.isPlayingOrWillChangePlaymode;
            bool axes=navigation && (int?)args["selectionAxes"]==1;
            active = new ViewportCommand(id,source,navigation,axes,
                (int?)args["cameraNavigation"]==1 && EditorApplication.isPlaying,
                (string)args["previewSize"]=="960x540",axes && (int?)args["handleModes"]==1,
                (int?)args["selectionOutline"]==1);
            return new JObject { ["width"]=active.Width, ["height"]=active.Height, ["mode"]="camera", ["format"]="BGRA8", ["wire"]=navigation ? 3 : 2, ["cameraNavigation"]=navigation ? 1 : 0, ["transformPreview"]=navigation ? 1 : 0, ["selectionAxes"]=axes ? 1 : 0, ["selectionOutline"]=active.outline!=null ? 1 : 0, ["idleThrottle"]=true, ["input"]=EditorKeys.Available };
        }

        internal static JObject HandleState(GameObject go,string id,long revision)
        {
            if (active?.handles==null || active.lost || !active.camera ||
                EditorApplication.isPlayingOrWillChangePlaymode) return null;
            active.handles.Sync(go,revision);
            var status=active.handles.Status(id);
            if (active.alignment!=null)
            {
                status["alignToView"]=1;
                status["alignIssue"]=PreviewAlignment.Issue(go,id);
            }
            return status;
        }

        // HideAndDontSave can place this camera outside the normal scene
        // roots. Bind its original container separately from the Scene it
        // renders. Neither a matching name nor hide flags prove ownership.
        internal bool OwnsSnapCamera(Camera lens,Scene scene)
        {
            if (!ReferenceEquals(this,active) || disposed || lost || !navigation || !axes || handles==null ||
                !ReferenceEquals(lens,camera) || !camera || camera.enabled ||
                scene!=sceneAtOpen || scene!=SceneManager.GetActiveScene() ||
                !scene.IsValid() || !scene.isLoaded || SceneManager.sceneCount!=1 ||
                UnityEditor.SceneManagement.EditorSceneManager.IsPreviewScene(scene)) return false;
            var go=camera.gameObject;
            return go.scene==cameraContainer && !go.transform.parent && go.activeInHierarchy &&
                (go.hideFlags & HideFlags.HideAndDontSave)==HideFlags.HideAndDontSave;
        }

        internal static PreviewHandles RequireHandles(GameObject go,long revision,JObject args)
        {
            if (active?.handles==null || active.lost || !active.camera ||
                active.owner!=(string)args["owner"] || !active.handles.Ready(go,revision) ||
                (long?)args["projection"]!=active.handles.Projection)
                throw new CliException("Handle changed. Wait for a fresh Scene image.");
            return active.handles;
        }

        internal static void AlignToView(GameObject selected,long revision,JObject args)
        {
            var handles=RequireHandles(selected,revision,args);
            var view=active;
            if (view.alignment==null || view.idle || view.wantGame || view.preview!=null ||
                view.follow.Stream>=0 || (string)args["session"]!=view.follow.Session ||
                (string)args["scene"]!=selected.scene.path ||
                PreviewAlignment.Issue(selected,(string)args["id"])!="" ||
                EditorApplication.isCompiling || EditorApplication.isUpdating)
                throw new CliException("Align needs one saved editable object and an unlocked Scene view.");
            lock (view.motionLock)
            {
                if (view.motion.kind!=0 || view.proposed.token!=null || view.lost ||
                    !view.alignment.Claim(args,Bridge.UtcNowMs(),handles.Projection,
                        view.cameraMovedAt,view.acknowledged,view.camera.transform))
                    throw new CliException("Scene camera changed. Check the new image before aligning.");
            }
            if (!PreviewAlignment.Apply(selected.transform,view.camera.transform))
                throw new CliException("Already aligned or unsupported transform. No edit made.");
        }

        internal static JObject FollowState(GameObject selected,string id)
        {
            if (active==null || !active.navigation || active.lost || !active.camera ||
                EditorApplication.isPlayingOrWillChangePlaymode) return null;
            var follow=active.follow;
            bool locked=follow.Matches(selected);
            return new JObject { ["version"]=1, ["session"]=follow.Session,
                ["target"]=locked ? id : "", ["stream"]=follow.Stream,
                ["ack"]=active.acknowledged, ["checkedMs"]=Bridge.UtcNowMs() };
        }

        internal static void Unlock(GameObject selected,JObject args)
        {
            if (active==null || !active.navigation || active.lost || !active.camera ||
                active.owner!=(string)args["owner"] || args["stream"]?.Type!=JTokenType.Integer ||
                !active.follow.Unlock(selected,(string)args["followSession"],(long)args["stream"]))
                throw new CliException("Camera or selection changed. Refresh the preview.");
        }

        // Move only the hidden preview camera. Include every descendant
        // renderer so framing also works without colliders and on prefab roots.
        internal static void Frame(GameObject go,string owner,JObject args)
        {
            if (active==null || active.owner!=owner || !active.camera)
                throw new CliException("Connect the camera preview first");
            bool change=args.TryGetValue("follow",out var enabled);
            if (change)
            {
                if (!active.navigation || active.lost || enabled.Type!=JTokenType.Boolean ||
                    (string)args["followSession"]!=active.follow.Session ||
                    args["stream"]?.Type!=JTokenType.Integer || (long)args["stream"]<0)
                    throw new CliException("Camera changed. Check the preview before following.");
                if (!(bool)enabled) throw new CliException("Invalid follow request");
            }
            var cam=active.camera;
            var parts=go.GetComponentsInChildren<Renderer>(true);
            var bounds=parts.Length>0 ? parts[0].bounds : new Bounds(go.transform.position,Vector3.one);
            foreach (var part in parts) bounds.Encapsulate(part.bounds);
            float radius=Mathf.Max(.1f,bounds.extents.magnitude);
            float distance=radius/Mathf.Sin(Mathf.Clamp(cam.fieldOfView,1f,175f)*Mathf.Deg2Rad*.5f);
            if (cam.orthographic) cam.orthographicSize=radius*1.2f;
            cam.transform.position=bounds.center-cam.transform.forward*(distance*1.2f+cam.nearClipPlane);
            active.distance=Vector3.Distance(bounds.center,cam.transform.position);
            if (change) active.follow.Start(go,(long)args["stream"]);
            else active.follow.Clear();
            active.ignoreBefore=Bridge.UtcNowMs();
            active.cameraMovedAt=active.sequence;
            active.next=0;
        }

        // Refine bounds hits for readable triangle meshes. Keep the fallback
        // bounded for inaccessible, dynamic and large imported geometry.
        static bool Hit(Renderer renderer,Ray ray,ref int budget,out float distance)
        {
            if (!renderer.localBounds.IntersectRay(ray,out distance)) return false;
            if (!(renderer is MeshRenderer) || !renderer.TryGetComponent<MeshFilter>(out var filter)) return true;
            var mesh=filter.sharedMesh;
            if (!mesh || !mesh.isReadable || mesh.vertexCount>budget || mesh.subMeshCount>64) return true;
            long count=mesh.vertexCount;
            for (int i=0;i<mesh.subMeshCount;i++)
            {
                if (mesh.GetTopology(i)!=MeshTopology.Triangles) return true;
                count+=mesh.GetIndexCount(i);
                if (count>budget) return true;
            }
            budget-=(int)count;
            var vertices=mesh.vertices;
            var triangles=mesh.triangles;
            distance=float.PositiveInfinity;
            for (int i=0;i+2<triangles.Length;i+=3)
            {
                Vector3 a=vertices[triangles[i]];
                Vector3 edge1=vertices[triangles[i+1]]-a,edge2=vertices[triangles[i+2]]-a;
                Vector3 p=Vector3.Cross(ray.direction,edge2);
                float det=Vector3.Dot(edge1,p);
                if (Mathf.Abs(det)<1e-8f) continue;
                Vector3 t=ray.origin-a;
                float u=Vector3.Dot(t,p)/det;
                if (u<0 || u>1) continue;
                Vector3 q=Vector3.Cross(t,edge1);
                float v=Vector3.Dot(ray.direction,q)/det;
                if (v<0 || u+v>1) continue;
                float d=Vector3.Dot(edge2,q)/det;
                if (d>=0 && d<distance) distance=d;
            }
            return !float.IsInfinity(distance);
        }

        // No physics scene or collider required. Reject old images when
        // the preview camera has moved.
        internal static GameObject Pick(JObject args, System.Collections.Generic.IEnumerable<GameObject> candidates)
        {
            long seq=(long?)args["sequence"] ?? -1;
            if (active==null || active.owner!=(string)args["owner"] || !active.camera ||
                seq<=active.cameraMovedAt || seq>active.sequence || active.sequence-seq>60)
                throw new CliException("Preview changed. Pick again on a fresh camera frame.");
            float x=CliArgs.Float(args,"x",-1), y=CliArgs.Float(args,"y",-1);
            if (!(x>=0 && x<=1 && y>=0 && y<=1)) throw new CliException("Outside camera image");
            var camera=active.camera;
            Ray ray=camera.ViewportPointToRay(new Vector3(x,1-y,0));
            float nearest=camera.farClipPlane;
            GameObject hit=null;
            int budget=150000;
            foreach (var go in candidates)
            {
                if (!go || !go.activeInHierarchy || !go.scene.isLoaded ||
                    (camera.cullingMask & (1<<go.layer))==0 || !EditorHierarchyView.Pickable(go)) continue;
                var renderer=go.GetComponent<Renderer>();
                if (!renderer || !renderer.enabled || renderer.forceRenderingOff) continue;
                var inv=renderer.worldToLocalMatrix;
                var direction=inv.MultiplyVector(ray.direction);
                if (direction.sqrMagnitude<1e-12f) continue;
                var local=new Ray(inv.MultiplyPoint3x4(ray.origin),direction.normalized);
                if (!Hit(renderer,local,ref budget,out float distance)) continue;
                var point=renderer.localToWorldMatrix.MultiplyPoint3x4(local.GetPoint(distance));
                float depth=Vector3.Dot(point-ray.origin,ray.direction);
                if (!(depth>=0 && depth<nearest)) continue;
                nearest=depth;
                hit=go;
            }
            if (!hit) throw new CliException("No pickable renderer bounds at this point");
            return EditorHierarchyView.PickTarget(hit) ??
                throw new CliException("This selection is hidden or picking is disabled. Use the Hierarchy.");
        }

        [CliCommand("viewport_close", AllowWhilePlaying = true)]
        public static object Close(JObject args)
        {
            if (active != null && active.owner == (string)args["owner"]) active.Dispose();
            return new JObject { ["closed"]=active==null };
        }

        ViewportCommand(string id, Camera seed, bool navigation, bool axes, bool playClient, bool compact, bool handleModes, bool selectionOutline)
        {
            // The only optional size keeps the original camera aspect.
            // A legacy viewer always receives its fixed 1280 x 720 stream.
            Width=compact ? 960 : 1280;
            Height=compact ? 540 : 720;
            Bytes=Width*Height*4;
            owner=id;
            this.navigation=navigation;
            this.axes=axes;
            if (handleModes)
            {
                handles=new PreviewHandles();
                if (selectionOutline) outline=new PreviewSelectionOutline();
                alignment=new PreviewAlignment();
            }
#if UNITY_EDITOR_OSX
            // Limit the extra work to an attached preview client in Play Mode.
            // Wire 2 stays unchanged. Older clients keep their original cadence.
            pacedPlay=playClient && Environment.GetEnvironmentVariable("MAGS_LEGACY_SPLIT_RATE")!="1";
#else
            pacedPlay=false;
#endif
            pending=new PreviewFrameSlot(pacedPlay);
            payloadOffset=axes ? 140+(outline!=null ? PreviewSelectionOutline.Bytes : 0) : navigation ? 64 : 56;
            homePosition=seed.transform.position;
            homeRotation=seed.transform.rotation;
            homeSize=seed.orthographicSize;
            sceneAtOpen=SceneManager.GetActiveScene();
            var go = new GameObject("MAGS preview") { hideFlags=HideFlags.HideAndDontSave };
            camera=go.AddComponent<Camera>();
            camera.CopyFrom(seed);
            camera.enabled=false;
            camera.targetTexture=null;
            camera.transform.SetPositionAndRotation(seed.transform.position,seed.transform.rotation);
            camera.aspect=(float)Width/Height;
            camera.GetUniversalAdditionalCameraData().renderType=CameraRenderType.Base;
            cameraContainer=go.scene;
            target=new RenderTexture(Width,Height,24,RenderTextureFormat.ARGB32,RenderTextureReadWrite.sRGB)
                { hideFlags=HideFlags.HideAndDontSave };
            request=new UniversalRenderPipeline.SingleCameraRequest { destination=target };
            try
            {
                if (!target.Create() || !RenderPipeline.SupportsRenderRequest(camera,request))
                    throw new CliException("URP rejected camera request");
                if (!allocated)
                {
                    for (int i=0;i<3;i++) pool.Enqueue(new byte[MaxBytes+140+PreviewSelectionOutline.Bytes]);
                    allocated=true;
                }
                if (EditorApplication.isPlaying) CaptureAtEndOfFrame();
#if UNITY_EDITOR_OSX
                RenderPipelineManager.beginContextRendering+=BeginRender;
                RenderPipelineManager.endContextRendering+=EndRender;
#endif
                EditorApplication.update+=Tick;
                EditorApplication.quitting+=Dispose;
                AssemblyReloadEvents.beforeAssemblyReload+=Dispose;
                EditorApplication.playModeStateChanged+=OnPlayChange;
                Selection.selectionChanged+=OnSelectionChange;
                new Thread(Publish) { Name="MAGS frame writer", IsBackground=true }.Start();
            }
            catch { Dispose(); throw; }
        }

        void OnPlayChange(PlayModeStateChange _) => Dispose();
        void OnSelectionChange()
        {
            alignment?.Clear();
            if (follow.Stream>=0) follow.Matches(Selection.activeGameObject);
        }

        void Publish()
        {
            // No Unity objects or APIs on this worker. Bounded send timeout,
            // bounded pending queue and no retry of a disconnected session.
            try
            {
                var delta=new byte[15];
                var edit=new byte[54];
                socket.ReceiveTimeout=500;
                socket.SendTimeout=1500;
#if UNITY_EDITOR_OSX
                // The default 8 KiB Unix socket can need hundreds of reads
                // per 720p image. Keep the sender below a single frame.
                // A rejected advisory option must not disable the old path.
                if ((navigation || pacedPlay) && Environment.GetEnvironmentVariable("MAGS_DEFAULT_SCENE_BUFFER")!="1")
                {
                    try { socket.SendBufferSize=512*1024; }
                    catch (SocketException) { }
                    catch (NotSupportedException) { }
                    catch (ArgumentException) { }
                }
#endif
                socket.Connect(new UnixDomainSocketEndPoint("/tmp/mags-"+owner+"/frames"));
                using var output=new NetworkStream(socket,false);
                output.Write(Encoding.ASCII.GetBytes(owner),0,32);
                while (!pending.IsCompleted)
                {
                    while (output.DataAvailable)
                    {
                        int state=output.ReadByte();
                        if (state<0) { lost=true; return; }
                        if ((state==16 || state==17) && navigation)
                        {
                            var data=state==16 ? delta : edit;
                            int offset=0;
                            while (offset<data.Length)
                            {
                                int n=output.Read(data,offset,data.Length-offset);
                                if (n==0) { lost=true; return; }
                                offset+=n;
                            }
                            if (state==16) QueueMotion(delta);
                            else
                            {
                                var sample=new Proposal {token=Encoding.ASCII.GetString(edit,0,32),
                                    revision=BitConverter.ToInt64(edit,32),stamp=BitConverter.ToInt64(edit,40),
                                    field=edit[48],axis=edit[49],value=BitConverter.ToSingle(edit,50)};
                                lock (motionLock) proposed=sample;
                            }
                            continue;
                        }
                        idle=(state&32)!=0;
                        wantGame=!idle && (state&64)!=0;
                        Interlocked.Exchange(ref packet,wantGame ? state&143 : 0);
                    }
                    if (!pending.TryTake(out var bytes,navigation && !idle ? 4 : 15)) continue;
                    try
                    {
                        output.Write(bytes,0,Bytes+payloadOffset);
                        // A queued capture may be superseded, dropped or never
                        // sent. Only a delivered Scene projection can be queried.
                        if (handles!=null && BitConverter.ToInt64(bytes,48)==0 && BitConverter.ToInt64(bytes,64)>0)
                            delivered.Record(BitConverter.ToInt64(bytes,0));
                    }
                    finally { pool.Enqueue(bytes); }
                }
            }
            catch (Exception) { lost=true; }
        }

        // Worker only. A single coalesced delta belongs to this authenticated
        // connection. No editor work or Unity types are used on the socket.
        void QueueMotion(byte[] bytes)
        {
            int kind=bytes[0];
            if (kind<1 || kind>5) { lost=true; return; }
            int x=BitConverter.ToInt16(bytes,1), y=BitConverter.ToInt16(bytes,3);
            long stamp=BitConverter.ToInt64(bytes,5);
            if (stamp<=0 || Math.Abs(x)>16384 || Math.Abs(y)>16384) return;
            lock (motionLock)
            {
                if (motion.stamp>=stamp) return;
                bool combine=kind==motion.kind && stamp-motion.stamp<200;
                motion=new Motion {kind=kind,stamp=stamp,fly=bytes[13]&127,speed=bytes[14],
                    x=Math.Clamp(x+(combine ? motion.x : 0),-16384,16384),
                    y=Math.Clamp(y+(combine ? motion.y : 0),-16384,16384)};
            }
        }

        // Only the HideAndDontSave camera changes. The gameplay camera,
        // Selection, Undo and the scene's dirty state are untouched.
        void Navigate()
        {
            Motion move;
            lock (motionLock) { move=motion; motion=default; }
            if (move.kind==0 || move.stamp<=acknowledged || move.stamp<=ignoreBefore ||
                idle || wantGame || EditorApplication.isPlayingOrWillChangePlaymode) return;
            long age=Bridge.UtcNowMs()-move.stamp;
            if (age<0 || age>250) return;
            follow.Navigation(move.kind);
            var tr=camera.transform;
            float x=move.x/16384f, y=move.y/16384f;
            Vector3 pivot=tr.position+tr.forward*distance;
            switch (move.kind)
            {
                case 1:
                    var angles=tr.eulerAngles;
                    float pitch=Mathf.Clamp(Mathf.DeltaAngle(0f,angles.x)-y*140f,-89f,89f);
                    var rotation=Quaternion.Euler(pitch,angles.y+x*240f,0f);
                    tr.SetPositionAndRotation(pivot-rotation*Vector3.forward*distance,rotation);
                    break;
                case 2:
                    float span=2f*(camera.orthographic ? camera.orthographicSize :
                        distance*Mathf.Tan(camera.fieldOfView*Mathf.Deg2Rad*.5f));
                    tr.position+=span*(tr.up*y-tr.right*(x*camera.aspect));
                    break;
                case 3:
                    float factor=Mathf.Exp(-y*2f);
                    if (camera.orthographic) camera.orthographicSize=Mathf.Clamp(camera.orthographicSize*factor,.01f,10000f);
                    else
                    {
                        distance=Mathf.Clamp(distance*factor,Mathf.Max(.02f,camera.nearClipPlane*1.05f),100000f);
                        tr.position=pivot-tr.forward*distance;
                    }
                    break;
                case 5:
                    Fly(camera,x,y,move.fly,move.speed,move.stamp-acknowledged);
                    break;
                case 4:
                    tr.SetPositionAndRotation(homePosition,homeRotation);
                    if (camera.orthographic) camera.orthographicSize=homeSize;
                    distance=8f;
                    break;
            }
            acknowledged=move.stamp;
            cameraMovedAt=sequence;
        }

        // Use the newly turned camera basis for this same input sample. An
        // orthographic preview can also fly without moving a framed pivot or
        // changing its lens. No key state survives a missing packet.
        static void Fly(Camera view, float x, float y, int keys, int speed, long elapsedMs)
        {
            var tr=view.transform;
            var angles=tr.eulerAngles;
            float tilt=Mathf.Clamp(Mathf.DeltaAngle(0f,angles.x)-y*140f,-89f,89f);
            tr.rotation=Quaternion.Euler(tilt,angles.y+x*240f,0f);
            int Bit(int mask) => (keys&mask)!=0 ? 1 : 0;
            var direction=tr.forward*(Bit(1)-Bit(4))+tr.right*(Bit(8)-Bit(2))+Vector3.up*(Bit(32)-Bit(16));
            float elapsed=Mathf.Clamp(elapsedMs*.001f,0f,.05f);
            tr.position+=direction.normalized*(elapsed*Mathf.Clamp(speed,10,240)*.04f*(Bit(64)==1 ? 3f : 1f));
        }

        void ClearPreview()
        {
            preview?.Dispose();
            preview=null;
        }

        void UpdatePreview()
        {
            Proposal p;
            lock (motionLock) { p=proposed; proposed=default; }
            if (idle || !EditorObjects.PreviewOwnedBy(owner)) { ClearPreview(); return; }
            var current=preview==null ? null : EditorObjects.PreviewTarget(preview.token,preview.revision);
            if (!current) ClearPreview();
            if (p.token==null || unsupported==p.token) return;
            long age=Bridge.UtcNowMs()-p.stamp;
            if (age<0 || age>250 || p.stamp<=acknowledged) return;
            if (preview!=null && (preview.token!=p.token || preview.revision!=p.revision)) return;
            var selected=current ? current : EditorObjects.PreviewTarget(p.token,p.revision);
            if (!selected) return;
            try
            {
                if (preview==null) preview=new EditorTransformPreview(selected,p.token,p.revision);
                if (preview.Set(selected,p.field,p.axis,p.value,p.stamp))
                {
                    EditorObjects.RenewPreview(p.token,p.revision);
                    acknowledged=p.stamp;
                }
            }
            catch (NotSupportedException) { unsupported=p.token; ClearPreview(); }
            catch (Exception) { ClearPreview(); throw; }
        }

        static void Field(byte[] bytes,int offset,long value) =>
            Buffer.BlockCopy(BitConverter.GetBytes(value),0,bytes,offset,8);

#if UNITY_EDITOR_OSX
        void BeginRender(ScriptableRenderContext _, System.Collections.Generic.List<Camera> cameras) => rendering++;
        void EndRender(ScriptableRenderContext _, System.Collections.Generic.List<Camera> cameras) => rendering=Math.Max(0,rendering-1);

        void PreviewTick()
        {
            if (active!=this || disposed || pumping || idle || lost || rendering!=0 ||
                EditorApplication.isPlayingOrWillChangePlaymode) return;
            try { Pump(); }
            catch (Exception)
            {
                clockFailed=true;
                EditorPreviewClock.Stop();
                if (reading>0) EditorApplication.QueuePlayerLoopUpdate();
            }
        }
#endif

        void Tick()
        {
            if (disposed || pumping) return;
            if (lost || !camera) { Dispose(); return; }
            keys.Pump(Interlocked.Exchange(ref packet,-1));
#if UNITY_EDITOR_OSX
            if (idle || EditorApplication.isPlayingOrWillChangePlaymode)
                EditorPreviewClock.Stop();
            else if (!clockFailed && !EditorPreviewClock.Running)
            {
                EditorPreviewClock.Start(PreviewTick);
                clockFailed=!EditorPreviewClock.Running;
            }
#endif
            Pump();
        }

        void Pump()
        {
            if (EditorApplication.isCompiling || EditorApplication.isUpdating ||
                JobStore.ExclusiveJob!=null || !camera) return;
            pumping=true;
            try
            {
                double now=(double)System.Diagnostics.Stopwatch.GetTimestamp()/System.Diagnostics.Stopwatch.Frequency;
                bool slow=idle;
                int rate=slow ? 1 : wantGame ? (pacedPlay ? 36 : 15) : 30;
#if UNITY_EDITOR_OSX
                if ((EditorPreviewClock.Running || (pacedPlay && wantGame)) && !slow)
                {
                    // Camera.current can remain assigned between render passes.
                    // Track real render contexts instead of inferring activity from it.
                    if (rendering!=0) return;
                    for (int i=0;i<reads.Length;i++)
                        if (inFlight[i]) reads[i].Update();
                    if (disposed || lost) return;
                    if (!wantGame) rate=EditorPreviewClock.SceneRate(now-lastMotion<.35,now);
                }
#endif
                if (wasIdle!=slow) { next=0; wasIdle=slow; }
                if (now<next)
                {
                    if (!navigation || slow) return;
                    // First motion after a pause can start a new cadence. A
                    // held key or a continuous drag keeps the normal frame cap.
                    lock (motionLock)
                        if (Math.Max(motion.stamp,proposed.stamp)-acknowledged<100) return;
                    next=now;
                }
                // Preserve phase across jitter, never replay a backlog after a stall.
                double period=1.0/rate;
                next=(next<now-period ? now : next)+period;
#if UNITY_EDITOR_OSX
                if (axes && !slow && EditorPreviewClock.Running && preview==null)
                    Bridge.PollPreviewControl(owner);
#endif
                if (navigation)
                {
                    long previousAck=acknowledged;
                    if (follow.Stream>=0 && follow.Track(camera.transform,Selection.activeGameObject))
                    {
                        cameraMovedAt=sequence;
                        lastMotion=now;
                    }
                    Navigate();
                    UpdatePreview();
                    if (previousAck!=acknowledged) lastMotion=now;
                }
                Capture(false);
            }
            finally { pumping=false; }
        }

        async void CaptureAtEndOfFrame()
        {
            try
            {
                while (!disposed && EditorApplication.isPlaying)
                {
                    await Awaitable.EndOfFrameAsync();
                    if (!disposed) Game();
                }
            }
            catch (OperationCanceledException) { }
            catch (Exception e)
            {
                if (!disposed) Debug.LogWarning("MAGS Game preview stopped: "+e.Message);
            }
        }

        void Game()
        {
            if (disposed || !wantGame || EditorApplication.isPaused || !EditorApplication.isPlaying ||
                EditorApplication.timeSinceStartup<nextGame || pendingGame>0) return;
            double now=EditorApplication.timeSinceStartup;
            const double period=1.0/30;
            // Preserve sub-frame time across Editor updates. Do not catch up
            // after a pause, a hidden view or a slow GPU.
            Capture(true);
            if (!pacedPlay || pendingGame>0)
                nextGame=(pacedPlay && nextGame>=now-period ? nextGame : now)+period;
        }

        // Negotiated frame extension: revision, pivot, three position
        // derivatives with perspective and three projected object axes.
        // No scene traversal or IDs in this block. The optional silhouette
        // uses a separate fixed block after the original axes data.
        void Project(byte[] bytes)
        {
            Array.Clear(bytes,64,76);
            var go=Selection.activeGameObject;
            long rev=EditorObjects.ProjectionRevision(go);
            if (rev==0) return;
            var t=preview!=null ? preview.Handle : go.transform;
            if (!t) return;
            if (handles!=null && !handles.Ready(go,rev)) return;
            var p=handles!=null ? handles.Point(t) : t.position;
            Vector3 c=camera.WorldToViewportPoint(p);
            if (!(c.z>camera.nearClipPlane && c.z<camera.farClipPlane && c.x>=0 && c.x<=1 && c.y>=0 && c.y<=1))
                return;
            Field(bytes,64,handles!=null ? handles.Projection : rev);
            Float(bytes,72,c.x);
            Float(bytes,76,1-c.y);
            var center=camera.WorldToViewportPoint(camera.transform.position+camera.transform.forward*c.z);
            Vector3 Delta(Vector3 direction)
            {
                // Evaluate at constant depth, then account for perspective.
                float dz=Vector3.Dot(camera.transform.forward,direction);
                var offset=camera.WorldToViewportPoint(p+direction-dz*camera.transform.forward)-c;
                float r=camera.orthographic ? 0 : dz/c.z;
                return new Vector3(offset.x-(c.x-center.x)*r,-offset.y+(c.y-center.y)*r,r);
            }
            for (int i=0;i<3;i++)
            {
                var axis=i==0 ? Vector3.right : i==1 ? Vector3.up : Vector3.forward;
                var step=Delta(handles!=null ? handles.Direction(t,axis) :
                    t.parent ? t.parent.TransformVector(axis) : axis);
                Float(bytes,80+i*12,step.x);
                Float(bytes,84+i*12,step.y);
                Float(bytes,88+i*12,step.z);
                var unit=Delta(t.rotation*axis);
                Float(bytes,116+i*8,unit.x);
                Float(bytes,120+i*8,unit.y);
            }
        }
        static void Float(byte[] bytes,int offset,float value) =>
            Buffer.BlockCopy(BitConverter.GetBytes(value),0,bytes,offset,4);

        void Capture(bool game)
        {
            // Keep one GPU slot available for the final Game image.
            bool sceneBusy=pacedPlay && wantGame && !game && reading>pendingGame;
            if (sceneBusy || reading>=2 || !pool.TryDequeue(out var buffer)) { drops++; return; }
            bool submitted=false;
            try
            {
                Field(buffer,0,++sequence);
                long captured=Bridge.UtcNowMs();
                Field(buffer,8,captured);
                Field(buffer,16,drops);
                Field(buffer,24,Width);
                Field(buffer,32,Height);
                Field(buffer,40,Bytes);
                Field(buffer,48,game ? 1 : 0);
                if (navigation) Field(buffer,56,acknowledged);
                if (axes) Project(buffer);
                if (outline!=null) Array.Clear(buffer,140,PreviewSelectionOutline.Bytes);
                // Never align to a Game frame, surrogate drag or follow frame.
                if (alignment!=null && !game && preview==null && follow.Stream<0 && EditorObjects.SnapCameraCurrent(camera))
                    alignment.Record(sequence,captured,acknowledged,handles.Projection,camera.transform);
                if (game)
                {
                    int width=Screen.width, height=Screen.height;
                    if (width<1 || height<1 || width>4096 || height>4096)
                    { pool.Enqueue(buffer); return; }
                    if (!screen || width!=screen.width || height!=screen.height)
                    {
                        if (screen) { screen.Release(); Object.DestroyImmediate(screen); }
                        screen=new RenderTexture(width,height,0,RenderTextureFormat.ARGB32)
                            { hideFlags=HideFlags.HideAndDontSave };
                        screen.Create();
                    }
                    ScreenCapture.CaptureScreenshotIntoRenderTexture(screen);
                    var before=RenderTexture.active;
                    try { Graphics.Blit(screen,target); }
                    finally { RenderTexture.active=before; }
                }
                else
                {
                    var edit=preview;
                    try
                    {
                        if (edit!=null && !edit.Show())
                        {
                            ClearPreview();
                            Field(buffer,56,0);
                            if (axes) Array.Clear(buffer,64,76);
                        }
                        if (outline!=null && BitConverter.ToInt64(buffer,64)==handles.Projection &&
                            handles.Projection>0 && Selection.count==1)
                        {
                            var source=Selection.activeGameObject;
                            if (source && handles.Ready(source,EditorObjects.ProjectionRevision(source)))
                                outline.Capture(camera,source,edit?.Handle,handles.Projection,buffer,140);
                        }
                        RenderPipeline.SubmitRenderRequest(camera,request);
                    }
                    finally { edit?.Hide(); }
                }
#if UNITY_EDITOR_OSX
                int slot=inFlight[0] ? 1 : 0;
#endif
                long submittedSequence=sequence;
                var read=AsyncGPUReadback.Request(target,0,TextureFormat.BGRA32,r =>
                {
#if UNITY_EDITOR_OSX
                    inFlight[slot]=false;
#endif
                    reading--;
                    if (game) pendingGame--;
                    if (disposed) { pool.Enqueue(buffer); ReleaseIfIdle(); return; }
                    if (r.hasError || r.GetData<byte>().Length != Bytes) { pool.Enqueue(buffer); lost=true; return; }
                    // Either slot may complete first. Never rewind the receiver
                    // or waste a full-frame copy on an obsolete readback.
                    if (pending.Stale(submittedSequence)) { drops++; pool.Enqueue(buffer); return; }
                    Unity.Collections.NativeArray<byte>.Copy(r.GetData<byte>(),0,buffer,payloadOffset,Bytes);
                    // Only supersede a waiting frame in single-surface Scene.
                    // A split Game frame must not be evicted by Scene.
                    bool queued=pending.Offer(submittedSequence,buffer,
                        navigation && !wantGame && !game,out var stale);
                    if (stale!=null) { drops++; pool.Enqueue(stale); }
                    if (!queued) { drops++; pool.Enqueue(buffer); }
                });
#if UNITY_EDITOR_OSX
                // The macOS clock is on Unity's main thread and polls both
                // readbacks directly. Avoid waking every Editor view for each
                // capture, but leave a regular opportunity for mailbox writes.
                bool manual=navigation && !idle && EditorPreviewClock.Running;
                if (manual) read.forcePlayerLoopUpdate=false;
                reads[slot]=read;
                inFlight[slot]=true;
#endif
                submitted=true;
                reading++;
                if (game) pendingGame++;
#if UNITY_EDITOR_OSX
                if (manual)
                {
                    long time=System.Diagnostics.Stopwatch.GetTimestamp();
                    if (time<nextPlayerUpdate) return;
                    nextPlayerUpdate=time+System.Diagnostics.Stopwatch.Frequency/20;
                }
#endif
                EditorApplication.QueuePlayerLoopUpdate();
            }
            catch (Exception e)
            {
                if (!submitted) pool.Enqueue(buffer);
                Debug.LogWarning("MAGS preview stopped: "+e.Message);
                Dispose();
            }
        }

        void Dispose()
        {
            if (disposed) return;
            disposed=true;
            active=null;
#if UNITY_EDITOR_OSX
            EditorPreviewClock.Stop();
            if (reading>0) EditorApplication.QueuePlayerLoopUpdate();
            RenderPipelineManager.beginContextRendering-=BeginRender;
            RenderPipelineManager.endContextRendering-=EndRender;
#endif
            EditorApplication.update-=Tick;
            EditorApplication.quitting-=Dispose;
            AssemblyReloadEvents.beforeAssemblyReload-=Dispose;
            EditorApplication.playModeStateChanged-=OnPlayChange;
            Selection.selectionChanged-=OnSelectionChange;
            follow.Clear();
            ClearPreview();
            EditorObjects.ReleasePreview(owner);
            keys.Release();
            pending.CompleteAdding();
            while (pending.TryTake(out var frame)) pool.Enqueue(frame);
            socket.Dispose();
            if (camera) Object.DestroyImmediate(camera.gameObject);
            ReleaseIfIdle();
        }

        void ReleaseIfIdle()
        {
            if (reading==0 && screen) { screen.Release(); Object.DestroyImmediate(screen); }
            if (reading==0 && target) { target.Release(); Object.DestroyImmediate(target); }
        }
    }
}
#endif
