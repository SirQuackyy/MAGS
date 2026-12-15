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
using Object = UnityEngine.Object;

namespace Studio.AgentBridge
{
    // A socket client only. The desktop creates a private directory, listens
    // once, checks the handshake and destroys its endpoint after acceptance.
    internal sealed class ViewportCommand
    {
        const int Width = 1280, Height = 720, Bytes = Width * Height * 4;
        static ViewportCommand active;
        readonly string owner;
        readonly Camera camera;
        readonly RenderTexture target;
        // Reconnect must not allocate another 11 MB before Mono collects
        // the previous session. Each buffer belongs to exactly one readback,
        // one queued frame, one writer or this pool. No cross-session pixels
        // are published: both the header and the entire payload are replaced.
        static readonly ConcurrentQueue<byte[]> pool = new ConcurrentQueue<byte[]>();
        static bool allocated;
        readonly BlockingCollection<byte[]> pending = new BlockingCollection<byte[]>(1);
        readonly Socket socket = new Socket(AddressFamily.Unix, SocketType.Stream, ProtocolType.Unspecified);
        volatile bool lost;
        bool disposed;
        int reading;
        long sequence, drops;
        double next, nextGame;
        RenderTexture screen;
        readonly EditorKeys keys = new EditorKeys();
        int packet = -1;
        volatile bool wantGame;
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
            active = new ViewportCommand(id,source);
            return new JObject { ["width"]=Width, ["height"]=Height, ["mode"]="camera", ["format"]="BGRA8", ["wire"]=2, ["input"]=EditorKeys.Available };
        }

        // Move only the hidden preview camera. Include every descendant
        // renderer so framing also works without colliders and on prefab roots.
        internal static void Frame(GameObject go,string owner)
        {
            if (active==null || active.owner!=owner || !active.camera)
                throw new CliException("Connect the camera preview first");
            var cam=active.camera;
            var parts=go.GetComponentsInChildren<Renderer>(true);
            var bounds=parts.Length>0 ? parts[0].bounds : new Bounds(go.transform.position,Vector3.one);
            foreach (var part in parts) bounds.Encapsulate(part.bounds);
            float radius=Mathf.Max(.1f,bounds.extents.magnitude);
            float distance=radius/Mathf.Sin(Mathf.Clamp(cam.fieldOfView,1f,175f)*Mathf.Deg2Rad*.5f);
            if (cam.orthographic) cam.orthographicSize=radius*1.2f;
            cam.transform.position=bounds.center-cam.transform.forward*(distance*1.2f+cam.nearClipPlane);
            active.next=0;
        }

        [CliCommand("viewport_close", AllowWhilePlaying = true)]
        public static object Close(JObject args)
        {
            if (active != null && active.owner == (string)args["owner"]) active.Dispose();
            return new JObject { ["closed"]=active==null };
        }

        ViewportCommand(string id, Camera seed)
        {
            owner=id;
            var go = new GameObject("MAGS preview") { hideFlags=HideFlags.HideAndDontSave };
            camera=go.AddComponent<Camera>();
            camera.CopyFrom(seed);
            camera.enabled=false;
            camera.targetTexture=null;
            camera.transform.SetPositionAndRotation(seed.transform.position,seed.transform.rotation);
            camera.aspect=(float)Width/Height;
            camera.GetUniversalAdditionalCameraData().renderType=CameraRenderType.Base;
            target=new RenderTexture(Width,Height,24,RenderTextureFormat.ARGB32,RenderTextureReadWrite.sRGB)
                { hideFlags=HideFlags.HideAndDontSave };
            request=new UniversalRenderPipeline.SingleCameraRequest { destination=target };
            try
            {
                if (!target.Create() || !RenderPipeline.SupportsRenderRequest(camera,request))
                    throw new CliException("URP rejected camera request");
                if (!allocated)
                {
                    for (int i=0;i<3;i++) pool.Enqueue(new byte[Bytes+56]);
                    allocated=true;
                }
                if (EditorApplication.isPlaying) CaptureAtEndOfFrame();
                EditorApplication.update+=Tick;
                EditorApplication.quitting+=Dispose;
                AssemblyReloadEvents.beforeAssemblyReload+=Dispose;
                EditorApplication.playModeStateChanged+=OnPlayChange;
                new Thread(Publish) { Name="MAGS frame writer", IsBackground=true }.Start();
            }
            catch { Dispose(); throw; }
        }

        void OnPlayChange(PlayModeStateChange _) => Dispose();

        void Publish()
        {
            // No Unity objects or APIs on this worker. Bounded send timeout,
            // bounded pending queue and no retry of a disconnected session.
            try
            {
                socket.SendTimeout=1500;
                socket.Connect(new UnixDomainSocketEndPoint("/tmp/mags-"+owner+"/frames"));
                using var output=new NetworkStream(socket,false);
                output.Write(Encoding.ASCII.GetBytes(owner),0,32);
                while (!pending.IsCompleted)
                {
                    while (output.DataAvailable)
                    {
                        int state=output.ReadByte();
                        if (state<0) { lost=true; return; }
                        wantGame=(state&64)!=0;
                        Interlocked.Exchange(ref packet,state&191);
                    }
                    if (!pending.TryTake(out var bytes,15)) continue;
                    try { output.Write(bytes,0,bytes.Length); }
                    finally { pool.Enqueue(bytes); }
                }
            }
            catch (Exception) { lost=true; }
        }

        static void Field(byte[] bytes,int offset,long value) =>
            Buffer.BlockCopy(BitConverter.GetBytes(value),0,bytes,offset,8);

        void Tick()
        {
            if (lost || !camera) { Dispose(); return; }
            keys.Pump(Interlocked.Exchange(ref packet,-1));
            double now=EditorApplication.timeSinceStartup;
            if (now<next || EditorApplication.isCompiling || EditorApplication.isUpdating ||
                JobStore.ExclusiveJob != null) return;
            next=now+1.0/(wantGame ? 15 : 30);
            Capture(false);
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
            nextGame=EditorApplication.timeSinceStartup+1.0/30;
            Capture(true);
        }

        void Capture(bool game)
        {
            if (reading>=2 || !pool.TryDequeue(out var buffer)) { drops++; return; }
            bool submitted=false;
            try
            {
                Field(buffer,0,++sequence);
                Field(buffer,8,Bridge.UtcNowMs());
                Field(buffer,16,drops);
                Field(buffer,24,Width);
                Field(buffer,32,Height);
                Field(buffer,40,Bytes);
                Field(buffer,48,game ? 1 : 0);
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
                else RenderPipeline.SubmitRenderRequest(camera,request);
                AsyncGPUReadback.Request(target,0,TextureFormat.BGRA32,r =>
                {
                    reading--;
                    if (game) pendingGame--;
                    if (disposed) { pool.Enqueue(buffer); ReleaseIfIdle(); return; }
                    if (r.hasError || r.GetData<byte>().Length != Bytes) { pool.Enqueue(buffer); lost=true; return; }
                    Unity.Collections.NativeArray<byte>.Copy(r.GetData<byte>(),0,buffer,56,Bytes);
                    if (!pending.TryAdd(buffer)) { drops++; pool.Enqueue(buffer); }
                });
                submitted=true;
                reading++;
                if (game) pendingGame++;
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
            EditorApplication.update-=Tick;
            EditorApplication.quitting-=Dispose;
            AssemblyReloadEvents.beforeAssemblyReload-=Dispose;
            EditorApplication.playModeStateChanged-=OnPlayChange;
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
