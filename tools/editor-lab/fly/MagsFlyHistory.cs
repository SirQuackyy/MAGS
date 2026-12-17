#if UNITY_EDITOR
using System;
using System.IO;
using System.Reflection;
using System.Security.Cryptography;
using System.Text;
using UnityEditor;
using UnityEngine;
using UnityEngine.SceneManagement;

// Optional second channel for the high-rate macOS preview clock. Each camera
// submission records its own pose, sequence and precise capture time immediately
// before URP rendering. Copy that bounded ring, never invoke Claim or mutate it.
public static class MagsFlyHistory
{
    const string Folder = "Library/MagsFly/";
    const string Script = "Assets/Editor/MagsFlyHistory.cs";
    const string Alignment = "Packages/com.studio.agentbridge/Editor/Commands/EditorTransformPreview.cs";
    static readonly UTF8Encoding Utf8 = new UTF8Encoding(false);

    [Serializable]
    sealed class Receipt
    {
        public string ticket = null, history = null, alignment = null, samplesHash = "", reason = "";
        public int pid, count, sessions;
        public long startedUtcMs, endedUtcMs;
        public bool dirtySeen;
    }

    [Serializable]
    sealed class Sample
    {
        public long utcMs, observedMs, elapsedMs, seq, ack;
        public int tick, session;
        public bool dirty, orthographic;
        public float[] p = new float[3], q = new float[4];
    }

    static void Require(bool condition)
    {
        if (!condition) throw new InvalidOperationException("Unverified camera history");
    }
    static string Digest(string path)
    {
        for (var s = path; !string.IsNullOrEmpty(s); s = Path.GetDirectoryName(s))
            Require((File.GetAttributes(s) & FileAttributes.ReparsePoint) == 0);
        using var input = File.OpenRead(path);
        using var sha = SHA256.Create();
        return BitConverter.ToString(sha.ComputeHash(input)).Replace("-", "").ToLowerInvariant();
    }
    static long Now => DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();

    public static void Observe()
    {
        // The base observer validates root, ticket, Editor, scene, marker,
        // exclusive lease and bridge source before arming this extension.
        MagsFlyObserver.Observe();
        var receipt = JsonUtility.FromJson<Receipt>(File.ReadAllText(Folder + "lease.json"));
        Require(receipt.history == Digest(Script) && receipt.alignment == Digest(Alignment) &&
            receipt.ticket == File.ReadAllText(Folder + "issued"));
        receipt.pid = System.Diagnostics.Process.GetCurrentProcess().Id;
        receipt.startedUtcMs = Now;
        new Reader(receipt).Start();
    }

    sealed class Reader
    {
        readonly Receipt result;
        readonly Scene scene;
        readonly FieldInfo active, lens, alignment, opened, navigation, index, views, number, timestamp, ack, position, rotation;
        readonly Sample row = new Sample();
        object owner;
        Camera camera;
        Array ring;
        long last;
        bool done;
        StreamWriter output;
        double nextPoll;

        public Reader(Receipt receipt)
        {
            result = receipt;
            scene = SceneManager.GetActiveScene();
            var type = Type.GetType("Studio.AgentBridge.ViewportCommand, Studio.AgentBridge.Editor", true);
            FieldInfo Field(Type t, string name, bool stat = false) =>
                t.GetField(name, BindingFlags.Public | BindingFlags.NonPublic |
                    (stat ? BindingFlags.Static : BindingFlags.Instance))
                ?? throw new InvalidOperationException("Missing camera history field.");
            active = Field(type, "active", true);
            lens = Field(type, "camera");
            opened = Field(type, "sceneAtOpen");
            navigation = Field(type, "navigation");
            index = Field(type, "sequence");
            alignment = Field(type, "alignment");
            views = Field(alignment.FieldType, "views");
            var view = views.FieldType.GetElementType();
            number = Field(view, "seq");
            timestamp = Field(view, "ms");
            ack = Field(view, "ack");
            position = Field(view, "position");
            rotation = Field(view, "rotation");
        }

        public void Start()
        {
            output = new StreamWriter(new FileStream(Folder + "history.jsonl", FileMode.CreateNew,
                FileAccess.Write, FileShare.Read, 65536), Utf8, 65536);
            EditorApplication.update += Tick;
            EditorApplication.quitting += Quit;
            AssemblyReloadEvents.beforeAssemblyReload += Reload;
            Debug.Log("MAGS_FLY_HISTORY_READY");
        }

        void Tick()
        {
            try
            {
                if (EditorApplication.timeSinceStartup >= nextPoll)
                {
                    nextPoll = EditorApplication.timeSinceStartup + .2;
                    output.Flush();
                    if (File.Exists(Folder + "closed.json")) { Finish("closed"); return; }
                }
                Require(scene.IsValid() && scene.isLoaded && scene == SceneManager.GetActiveScene() &&
                    SceneManager.sceneCount == 1 && !EditorApplication.isPlayingOrWillChangePlaymode);
                result.dirtySeen |= scene.isDirty;
                var stream = active.GetValue(null);
                if (!ReferenceEquals(stream, owner))
                {
                    // Disposal destroys the camera but does not mutate the
                    // already recorded value structs. Include those last poses.
                    Drain();
                    owner = stream;
                    last = 0;
                    if (stream == null) { ring = null; camera = null; return; }
                    camera = (Camera)lens.GetValue(stream);
                    Require(camera && !camera.enabled && !camera.orthographic &&
                        (bool)navigation.GetValue(stream) && (Scene)opened.GetValue(stream) == scene &&
                        (camera.gameObject.hideFlags & HideFlags.HideAndDontSave) == HideFlags.HideAndDontSave);
                    ring = (Array)views.GetValue(alignment.GetValue(stream));
                    Require(ring != null && ring.Length == 32);
                    result.sessions++;
                }
                if (owner == null) return;
                Require(camera && !camera.orthographic && ReferenceEquals(lens.GetValue(owner), camera));
                Drain();
            }
            catch (Exception) { Finish("history-error"); }
        }

        void Drain()
        {
            if (owner == null) return;
            long current = (long)index.GetValue(owner);
            Require(current >= last && current - last <= ring.Length);
            while (last < current)
            {
                long seq = ++last;
                object frame = ring.GetValue((int)(seq % ring.Length));
                Require((long)number.GetValue(frame) == seq && result.count < 300000);
                row.utcMs = (long)timestamp.GetValue(frame);
                row.observedMs = Now;
                row.elapsedMs = row.utcMs - result.startedUtcMs;
                row.seq = seq;
                row.ack = (long)ack.GetValue(frame);
                row.session = result.sessions;
                row.tick = ++result.count;
                row.dirty = scene.isDirty;
                row.orthographic = false;
                result.dirtySeen |= row.dirty;
                var p = (Vector3)position.GetValue(frame);
                var q = (Quaternion)rotation.GetValue(frame);
                row.p[0] = p.x; row.p[1] = p.y; row.p[2] = p.z;
                row.q[0] = q.x; row.q[1] = q.y; row.q[2] = q.z; row.q[3] = q.w;
                output.WriteLine(JsonUtility.ToJson(row));
            }
        }

        void Quit() => Finish("quit");
        void Reload() => Finish("reload");
        void Finish(string reason)
        {
            if (done) return;
            done = true;
            EditorApplication.update -= Tick;
            EditorApplication.quitting -= Quit;
            AssemblyReloadEvents.beforeAssemblyReload -= Reload;
            try { if (reason == "closed" || reason == "quit") Drain(); }
            catch (Exception) { reason = "history-error"; }
            output.Dispose();
            result.reason = reason;
            result.endedUtcMs = Now;
            result.samplesHash = Digest(Folder + "history.jsonl");
            using var file = new FileStream(Folder + "history-closed.json", FileMode.CreateNew, FileAccess.Write, FileShare.None);
            byte[] bytes = Utf8.GetBytes(JsonUtility.ToJson(result));
            file.Write(bytes, 0, bytes.Length);
            file.Flush(true);
            Debug.Log("MAGS_FLY_HISTORY_CLOSED " + reason);
        }
    }
}
#endif
