// Installed only by the M03 operator in a fresh, marked North Pier copy.
// Uses the real EditMode runner's untitled scene. No source asset is created
// or opened here. A reload may resume only the verification section.
using System;
using System.Collections;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Security.Cryptography;
using System.Text;
using Newtonsoft.Json.Linq;
using NUnit.Framework;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;
using UnityEngine.TestTools;
using Object = UnityEngine.Object;

public sealed class PreviewGestureReloadTests
{
    const string Prefix = "Library/m03-reload-";
    const BindingFlags Static = BindingFlags.Static | BindingFlags.NonPublic;
    static readonly string Domain = Guid.NewGuid().ToString("N");
    static Type Api => AppDomain.CurrentDomain.GetAssemblies().Select(a =>
        a.GetType("Studio.AgentBridge.EditorObjects")).Single(t => t != null);
    static int Pid => System.Diagnostics.Process.GetCurrentProcess().Id;
    static string Nonce => File.ReadAllText(".mags-foreground-open");
    static string Key => "Mags.M03.Reload." + Nonce;
    static string Label => "MAGS scratch " + Nonce;
    static JObject Invoke(JObject args) => (JObject)Api.GetMethod("RunReady", Static)
        .Invoke(null, new object[] { args });
    static JObject State() => Invoke(new JObject { ["action"] = "status" });
    static string Epoch => (string)State()["epoch"];
    static string Hash(string text)
    {
        using var sha = SHA256.Create();
        return BitConverter.ToString(sha.ComputeHash(Encoding.UTF8.GetBytes(text)))
            .Replace("-", "").ToLowerInvariant();
    }

    static Scene Guard(bool original)
    {
        Assert.IsTrue(!Application.isBatchMode && Application.unityVersion == "6000.5.10f1" &&
            !EditorApplication.isPlayingOrWillChangePlaymode && !Directory.Exists(".git") &&
            !File.Exists(".git") && Directory.GetParent(Application.dataPath).Name == "Lab");
        Assert.IsTrue(new FileInfo(".mags-disposable").Length == 0 &&
            new FileInfo(".mags-foreground-menu").Length == 0 && Guid.TryParseExact(Nonce, "N", out _) &&
            File.ReadAllText("Library/foreground-open") == Nonce + " " + Pid);
        var ticket = File.ReadAllText(Prefix + "arm").Split(' ');
        Assert.IsTrue(ticket.Length == 3 && ticket[0] == Nonce && ticket[1] == Pid.ToString() &&
            ticket[2].Length == 64 && (original == (ticket[2] == Hash(Epoch))));
        var scene = SceneManager.GetActiveScene();
        Assert.IsTrue(scene.IsValid() && scene.isLoaded && string.IsNullOrEmpty(scene.path) &&
            !EditorSceneManager.IsPreviewScene(scene) && PrefabStageUtility.GetCurrentPrefabStage() == null);
        return scene;
    }

    static void Evidence(string tag, JObject data)
    {
        data["pid"] = Pid;
        data["epochSha"] = Hash(Epoch);
        data["domainSha"] = Hash(Domain);
        data["nonceSha"] = Hash(Nonce);
        using var stream = new FileStream(Prefix + tag + ".json", FileMode.CreateNew, FileAccess.Write);
        using var writer = new StreamWriter(stream);
        writer.Write(data.ToString(Newtonsoft.Json.Formatting.None));
    }

    static GameObject MakeTwins()
    {
        var scene = Guard(true);
        Assert.IsFalse(scene.GetRootGameObjects().Any(x => x.name == Label));
        Assert.IsNull(Api.GetField("gesture", Static).GetValue(null));
        Assert.AreEqual(0, Selection.objects.Length, "Expected the untouched EditMode runner selection.");
        var parent = new GameObject(Label);
        foreach (var x in new[] { 1, -1 })
        {
            var child = new GameObject("Lantern");
            child.transform.SetParent(parent.transform, false);
            child.transform.localPosition = new Vector3(x, 0, 0);
        }
        Selection.activeGameObject = parent.transform.GetChild(0).gameObject;
        return parent;
    }

    static string Entity(GameObject go) => go.GetEntityId().ToString();
    static string Id(GameObject go) => (string)Api.GetMethod("Id", Static).Invoke(null, new object[] { go });

    static JObject Check(GameObject root, float angle)
    {
        var scene = SceneManager.GetActiveScene();
        Assert.AreEqual(scene, root.scene);
        Assert.IsTrue(string.IsNullOrEmpty(scene.path) && scene.isLoaded && root.transform.parent == null);
        Assert.AreEqual(Label, root.name);
        Assert.AreEqual(2, root.transform.childCount);
        var a = root.transform.GetChild(0).gameObject;
        var b = root.transform.GetChild(1).gameObject;
        Assert.AreSame(a, Selection.activeGameObject);
        Assert.AreEqual(1, Selection.count);
        foreach (var go in new[] { a, b })
        {
            Assert.AreEqual("Lantern", go.name);
            Assert.IsNull(go.GetComponent<Collider>());
            Assert.AreEqual(Vector3.one, go.transform.localScale);
            Assert.AreEqual(go == a ? Vector3.right : Vector3.left, go.transform.localPosition);
            Assert.Less(Quaternion.Angle(go.transform.localRotation,
                Quaternion.Euler(0, go == a ? angle : 0, 0)), .01f);
            Assert.IsTrue(Id(go).StartsWith(Epoch + "-", StringComparison.Ordinal) &&
                Guid.TryParseExact(Id(go).Substring(Epoch.Length + 1), "N", out _));
        }
        Assert.AreNotEqual(Id(a), Id(b));
        var state = State();
        Assert.AreEqual(Id(a), (string)state["selection"]["id"]);
        Assert.AreEqual(scene.isDirty, (bool)state["dirty"]);
        return new JObject { ["a"] = Id(a), ["b"] = Id(b),
            ["parent"] = Entity(root), ["first"] = Entity(a), ["second"] = Entity(b),
            ["angle"] = angle, ["otherAngle"] = b.transform.localEulerAngles.y,
            ["dirty"] = scene.isDirty };
    }

    static void Match(JObject expected, JObject current, bool sameSession, bool modified = false)
    {
        Assert.AreEqual(modified || (bool)expected["dirty"], (bool)current["dirty"]);
        foreach (string key in new[] { "parent", "first", "second" })
            Assert.IsTrue(JToken.DeepEquals(expected[key], current[key]), key + " changed");
        foreach (string key in new[] { "a", "b" })
            Assert.AreEqual(sameSession, (string)expected[key] == (string)current[key], key + " handle");
    }

    static JObject Begin()
    {
        var state = State();
        var request = new JObject { ["action"] = "begin", ["id"] = state["selection"]["id"],
                                    ["revision"] = state["revision"] };
        var token = (string)Invoke(request)["gesture"];
        Assert.IsTrue(Guid.TryParseExact(token, "N", out _));
        Assert.AreSame(Selection.activeGameObject, Api.GetField("target", Static).GetValue(null));
        Assert.IsTrue((string)Api.GetField("gesture", Static).GetValue(null) == token);
        return new JObject { ["action"] = "commit", ["field"] = "rotation", ["axis"] = 1,
            ["value"] = 25f, ["id"] = request["id"], ["gesture"] = token, ["revision"] = request["revision"] };
    }

    static void Clear(GameObject root)
    {
        if (!root || root.name != Label || root.scene != SceneManager.GetActiveScene() ||
            !string.IsNullOrEmpty(root.scene.path) || root.transform.childCount != 2) return;
        Api.GetMethod("ClearGesture", Static).Invoke(null, null);
        if (Selection.activeGameObject == root.transform.GetChild(0).gameObject)
            Selection.objects = Array.Empty<Object>();
        Object.DestroyImmediate(root);
    }

    [Test, Order(1)]
    public void UntitledRotationKeepsDistinctHandlesThroughOneUndoAndRedo()
    {
        Guard(true);
        Assert.IsFalse(File.Exists(Prefix + "rotation.json"));
        Undo.FlushUndoRecordObjects();
        Undo.IncrementCurrentGroup();
        int group = Undo.GetCurrentGroup();
        var root = MakeTwins();
        try
        {
            var original = Check(root, 0);
            var pending = Begin();
            Match(original, Check(root, 0), true);
            Invoke(pending);
            Match(original, Check(root, 25), true, true);
            Undo.PerformUndo();
            Match(original, Check(root, 0), true);
            Undo.PerformRedo();
            Match(original, Check(root, 25), true, true);
            Evidence("rotation", new JObject { ["targetSha"] = Hash((string)original["a"]),
                ["siblingSha"] = Hash((string)original["b"]), ["angles"] = new JArray(0, 25, 0, 25),
                ["otherAngle"] = 0, ["dirty"] = original["dirty"] });
        }
        finally
        {
            Undo.RevertAllDownToGroup(group);
            Clear(root);
        }
    }

    static void BeforeReload()
    {
        // Observe the exact in-flight lease immediately before the domain leaves.
        var record = JObject.Parse(SessionState.GetString(Key, ""));
        bool active = (string)Api.GetField("gesture", Static).GetValue(null) == (string)record["token"] &&
            (long)Api.GetField("gestureRevision", Static).GetValue(null) == (long)record["revision"] &&
            (double)Api.GetField("expires", Static).GetValue(null) > EditorApplication.timeSinceStartup &&
            Selection.activeGameObject && Entity(Selection.activeGameObject) == (string)record["first"] &&
            (GameObject)Api.GetField("target", Static).GetValue(null) == Selection.activeGameObject;
        SessionState.SetBool(Key + ".held", active);
    }

    static void ArmOnce()
    {
        Guard(true);
        Assert.IsTrue(File.Exists(Prefix + "rotation.json") && !File.Exists(Prefix + "began.json") &&
            string.IsNullOrEmpty(SessionState.GetString(Key, "")));
        var root = MakeTwins();
        try
        {
            var record = Check(root, 0);
            var pending = Begin();
            Match(record, Check(root, 0), true);
            record["token"] = pending["gesture"];
            record["revision"] = pending["revision"];
            record["epochSha"] = Hash(Epoch);
            record["domainSha"] = Hash(Domain);
            SessionState.SetString(Key, record.ToString(Newtonsoft.Json.Formatting.None));
            SessionState.SetBool(Key + ".held", false);
            Evidence("began", new JObject { ["targetSha"] = Hash((string)record["a"]),
                ["siblingSha"] = Hash((string)record["b"]), ["tokenSha"] = Hash((string)record["token"]),
                ["dirty"] = record["dirty"], ["revision"] = record["revision"] });
            AssemblyReloadEvents.beforeAssemblyReload += BeforeReload;
            EditorUtility.RequestScriptReload();
        }
        catch
        {
            AssemblyReloadEvents.beforeAssemblyReload -= BeforeReload;
            Clear(root);
            throw;
        }
    }

    static void VerifyAfterReload()
    {
        var scene = Guard(false);
        var record = JObject.Parse(SessionState.GetString(Key, ""));
        Assert.IsTrue(SessionState.GetBool(Key + ".held", false));
        Assert.AreNotEqual((string)record["domainSha"], Hash(Domain));
        Assert.AreNotEqual((string)record["epochSha"], Hash(Epoch));
        var root = scene.GetRootGameObjects().Single(x => x.name == Label && Entity(x) == (string)record["parent"]);
        Assert.AreEqual(2, root.transform.childCount);
        Assert.AreEqual((string)record["first"], Entity(root.transform.GetChild(0).gameObject));
        Assert.AreEqual((string)record["second"], Entity(root.transform.GetChild(1).gameObject));
        try
        {
            var current = Check(root, 0);
            Match(record, current, false);
            Assert.IsNull(Api.GetField("gesture", Static).GetValue(null));
            Assert.IsNull(Api.GetField("target", Static).GetValue(null));
            // One deliberately stale release only. Supply the new id and
            // revision to prove that even reassociation cannot revive its token.
            var state = State();
            var denied = Assert.Throws<TargetInvocationException>(() => Invoke(new JObject {
                ["action"] = "commit", ["field"] = "rotation", ["axis"] = 1, ["value"] = 25f,
                ["id"] = current["a"], ["revision"] = state["revision"], ["gesture"] = record["token"]
            }));
            Assert.AreEqual("CliException", denied.InnerException.GetType().Name);
            StringAssert.Contains("Gesture expired or already consumed", denied.InnerException.Message);
            Match(current, Check(root, 0), true);
            Assert.AreEqual((long)state["revision"], (long)State()["revision"]);
            Evidence("rejected", new JObject { ["targetSha"] = Hash((string)current["a"]),
                ["siblingSha"] = Hash((string)current["b"]), ["tokenSha"] = Hash((string)record["token"]),
                ["dirty"] = current["dirty"], ["heldAtReload"] = true, ["rejected"] = true,
                ["angle"] = current["angle"], ["otherAngle"] = current["otherAngle"] });
        }
        finally
        {
            SessionState.EraseString(Key);
            SessionState.EraseBool(Key + ".held");
            Clear(root);
        }
    }

    [UnityTest, Order(2)]
    public IEnumerator RealReloadExpiresHeldRotationAndBothTemporaryHandles()
    {
        ArmOnce();
        yield return new WaitForDomainReload();
        VerifyAfterReload();
    }
}
