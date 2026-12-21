#if UNITY_EDITOR
using System;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Security.Cryptography;
using System.Text;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

// This lab-only observer has no InitializeOnLoad hook, menu item, packet
// command, auto-restart or permission to save, modify, play or quit a scene.
public static class MagsFlyObserver
{
    const string Folder = "Library/MagsFly/";
    const string SceneFile = "Assets/North Pier.unity";
    const string Script = "Assets/Editor/MagsFlyObserver.cs";
    const string View = "Packages/com.studio.agentbridge/Editor/Commands/ViewportCommand.cs";
    const int MaxRows = 300000;
    static readonly UTF8Encoding Utf8 = new UTF8Encoding(false);
    static long Now => DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();

    [Serializable]
    sealed class Lease
    {
        public string ticket = null, rootHash = null, sceneHash = null, sceneMeta = null, script = null, view = null;
        public long issuedMs = 0;
    }

    [Serializable]
    sealed class Receipt
    {
        public string ticket, sceneHash, samplesHash = "", reason;
        public long startedUtcMs, endedUtcMs;
        public int pid, count, ticks, sessions;
        public bool initialDirty, dirtySeen, finalDirty;
    }

    [Serializable]
    sealed class Row
    {
        public long utcMs, ack, seq;
        public double elapsedMs;
        public int tick, session;
        public bool dirty, orthographic;
        public float[] p = new float[3], q = new float[4];
    }

    static void Require(bool condition)
    {
        if (!condition) throw new InvalidOperationException("Fly observer refused an unverified lab, camera or scene.");
    }

    static void Local(string path)
    {
        for (string part = path; !string.IsNullOrEmpty(part); part = Path.GetDirectoryName(part))
            Require((File.GetAttributes(part) & FileAttributes.ReparsePoint) == 0);
    }

    static string Hash(Stream source)
    {
        using var sha = SHA256.Create();
        return BitConverter.ToString(sha.ComputeHash(source)).Replace("-", "").ToLowerInvariant();
    }

    static string Digest(string path)
    {
        Local(path);
        using var file = File.OpenRead(path);
        return Hash(file);
    }

    static void Record(string name, string text)
    {
        Local("Library/MagsFly");
        using var file = new FileStream(Folder + name, FileMode.CreateNew, FileAccess.Write, FileShare.None);
        var bytes = Utf8.GetBytes(text);
        file.Write(bytes, 0, bytes.Length);
        file.Flush(true);
    }

    static bool SingleStage() => !EditorApplication.isPlayingOrWillChangePlaymode &&
        StageUtility.GetCurrentStageHandle().Equals(StageUtility.GetMainStageHandle()) &&
        SceneManager.sceneCount == 1;

    public static void Observe()
    {
        var args = Environment.GetCommandLineArgs();
        int flag = Array.IndexOf(args, "-magsFlyTicket");
        string root = new DirectoryInfo(Application.dataPath).Parent.FullName.Replace('\\', '/');
        Require(flag > 0 && flag == Array.LastIndexOf(args, "-magsFlyTicket") &&
            flag + 1 < args.Length && Guid.TryParseExact(args[flag + 1], "N", out _) &&
            !args.Any(a => string.Equals(a, "-quit", StringComparison.OrdinalIgnoreCase)) &&
            Application.unityVersion == "6000.5.10f1" && !Application.isBatchMode &&
            new DirectoryInfo(root).Name == "Lab" && !File.Exists(".git") && !Directory.Exists(".git") &&
            Path.GetFullPath(".").TrimEnd('/', '\\').Replace('\\', '/') == root);
        Local(".mags-disposable");
        Local("Assets/Editor/PierLab.cs");
        Local(Folder + "lease.json");
        Require(new FileInfo(".mags-disposable").Length == 0 &&
            new FileInfo(Folder + "lease.json").Length <= 4096);
        var lease = JsonUtility.FromJson<Lease>(File.ReadAllText(Folder + "lease.json"));
        using var name = new MemoryStream(Utf8.GetBytes(root));
        Require(lease.ticket == args[flag + 1] && lease.rootHash == Hash(name) &&
            Now >= lease.issuedMs && Now - lease.issuedMs <= 1200000 &&
            Digest(Script) == lease.script && Digest(View) == lease.view &&
            Digest(SceneFile) == lease.sceneHash && Digest(SceneFile + ".meta") == lease.sceneMeta &&
            SingleStage() && !File.Exists(Folder + "stop") && !File.Exists(Folder + "samples.jsonl"));
        var scene = SceneManager.GetActiveScene();
        Require(scene.IsValid() && scene.isLoaded && !scene.isDirty && !EditorSceneManager.IsPreviewScene(scene));
        // Never close a loaded user's scene or discard an unsaved one.
        Require(scene.path == SceneFile || string.IsNullOrEmpty(scene.path));
        Record("issued", lease.ticket);
        if (string.IsNullOrEmpty(scene.path))
            scene = EditorSceneManager.OpenScene(SceneFile, OpenSceneMode.Single);
        Require(SingleStage() && scene == SceneManager.GetActiveScene() && scene.isLoaded &&
            scene.path == SceneFile && !scene.isDirty && Digest(SceneFile) == lease.sceneHash);
        new Recorder(scene, lease).Start();
    }

    sealed class Recorder
    {
        readonly Scene scene;
        readonly Lease lease;
        readonly Receipt receipt;
        readonly Row row = new Row();
        readonly FieldInfo active, lens, opened, container, navigation, lost, disposed, acknowledged, sequence;
        readonly System.Diagnostics.Stopwatch clock = new System.Diagnostics.Stopwatch();
        object previous;
        Camera previousCamera;
        StreamWriter output;
        double nextCheck;
        bool done;

        public Recorder(Scene scene, Lease lease)
        {
            this.scene = scene;
            this.lease = lease;
            receipt = new Receipt { ticket = lease.ticket, sceneHash = lease.sceneHash,
                pid = System.Diagnostics.Process.GetCurrentProcess().Id, initialDirty = scene.isDirty,
                startedUtcMs = Now, reason = "ready" };
            var type = Type.GetType("Studio.AgentBridge.ViewportCommand, Studio.AgentBridge.Editor", true);
            FieldInfo Field(string field, bool isStatic = false) =>
                type.GetField(field, BindingFlags.NonPublic | (isStatic ? BindingFlags.Static : BindingFlags.Instance))
                ?? throw new InvalidOperationException("Fly observer requires the matching AgentBridge package.");
            active = Field("active", true);
            lens = Field("camera");
            opened = Field("sceneAtOpen");
            container = Field("cameraContainer");
            navigation = Field("navigation");
            lost = Field("lost");
            disposed = Field("disposed");
            acknowledged = Field("acknowledged");
            sequence = Field("sequence");
        }

        public void Start()
        {
            output = new StreamWriter(new FileStream(Folder + "samples.jsonl", FileMode.CreateNew,
                FileAccess.Write, FileShare.Read, 65536), Utf8, 65536);
            clock.Start();
            try { Record("ready.json", JsonUtility.ToJson(receipt)); }
            catch { output.Dispose(); throw; }
            EditorApplication.update += Tick;
            EditorApplication.quitting += Quitting;
            AssemblyReloadEvents.beforeAssemblyReload += Reload;
            Debug.Log("MAGS_FLY_OBSERVER_READY");
        }

        void Tick()
        {
            try
            {
                row.utcMs = Now;
                row.elapsedMs = clock.Elapsed.TotalMilliseconds;
                row.tick = ++receipt.ticks;
                if (!scene.IsValid() || !scene.isLoaded || scene != SceneManager.GetActiveScene() ||
                    !SingleStage() || scene.path != SceneFile) { Finish("scene-changed"); return; }
                row.dirty = scene.isDirty;
                receipt.dirtySeen |= row.dirty;
                if (row.elapsedMs >= nextCheck)
                {
                    nextCheck = row.elapsedMs + 250;
                    output.Flush();
                    if (File.Exists(Folder + "stop"))
                    {
                        Local(Folder + "stop");
                        Require(new FileInfo(Folder + "stop").Length == 32 &&
                            File.ReadAllText(Folder + "stop") == lease.ticket);
                        Finish("stop");
                        return;
                    }
                }
                if (row.elapsedMs >= 1200000 || receipt.count >= MaxRows)
                {
                    Finish(receipt.count >= MaxRows ? "row-limit" : "timeout");
                    return;
                }

                // The bridge's actual private reference is authoritative. A
                // scene camera with a matching name or flags cannot stand in.
                var instance = active.GetValue(null);
                if (instance == null || (bool)lost.GetValue(instance) || (bool)disposed.GetValue(instance) ||
                    !(bool)navigation.GetValue(instance))
                {
                    previous = null;
                    previousCamera = null;
                    return;
                }
                var camera = (Camera)lens.GetValue(instance);
                Require(camera && !camera.enabled && (Scene)opened.GetValue(instance) == scene);
                var go = camera.gameObject;
                Require(go.name == "MAGS preview" && go.scene == (Scene)container.GetValue(instance) &&
                    (go.hideFlags & HideFlags.HideAndDontSave) == HideFlags.HideAndDontSave &&
                    go.activeInHierarchy && !go.transform.parent);
                if (!ReferenceEquals(instance, previous))
                {
                    previous = instance;
                    previousCamera = camera;
                    receipt.sessions++;
                }
                Require(ReferenceEquals(camera, previousCamera));
                row.session = receipt.sessions;
                row.orthographic = camera.orthographic;
                row.ack = (long)acknowledged.GetValue(instance);
                row.seq = (long)sequence.GetValue(instance);
                var p = camera.transform.position;
                var q = camera.transform.rotation;
                row.p[0] = p.x; row.p[1] = p.y; row.p[2] = p.z;
                row.q[0] = q.x; row.q[1] = q.y; row.q[2] = q.z; row.q[3] = q.w;
                output.WriteLine(JsonUtility.ToJson(row));
                receipt.count++;
            }
            catch (Exception) { Finish("observer-error"); }
        }

        void Quitting() => Finish("quit");
        void Reload() => Finish("reload");

        void Finish(string reason)
        {
            if (done) return;
            done = true;
            EditorApplication.update -= Tick;
            EditorApplication.quitting -= Quitting;
            AssemblyReloadEvents.beforeAssemblyReload -= Reload;
            output.Dispose();
            receipt.reason = reason;
            receipt.endedUtcMs = Now;
            receipt.finalDirty = !scene.IsValid() || !scene.isLoaded || scene.isDirty;
            receipt.dirtySeen |= receipt.finalDirty;
            receipt.sceneHash = Digest(SceneFile);
            receipt.samplesHash = Digest(Folder + "samples.jsonl");
            Record("closed.json", JsonUtility.ToJson(receipt));
            Debug.Log("MAGS_FLY_OBSERVER_CLOSED " + reason);
        }
    }
}
#endif
