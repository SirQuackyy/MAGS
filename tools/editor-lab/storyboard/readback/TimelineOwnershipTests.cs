#if UNITY_EDITOR
using System;
using System.IO;
using System.Linq;
using System.Reflection;
using NUnit.Framework;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.Playables;
using UnityEngine.SceneManagement;
using UnityEngine.Timeline;

// Exercise only the preflight. Build would create tracks, register Undo and save
// assets. None of those operations belongs in an ownership check.
public sealed class TimelineOwnershipTests
{
    const string RootName = "Cutscene_Ownership";
    string folder, owner, path;
    Scene scene;
    MethodInfo ownedRoot;

    [SetUp]
    public void SetUp()
    {
        if (!File.Exists(".mags-disposable") || !File.Exists("Assets/Editor/PierLab.cs") ||
            EditorApplication.isPlayingOrWillChangePlaymode ||
            (File.GetAttributes("Assets") & FileAttributes.ReparsePoint) != 0)
            Assert.Ignore("Use an isolated, marked North Pier Timeline lab.");

        var builder = AppDomain.CurrentDomain.GetAssemblies()
            .Select(a => a.GetType("Studio.AgentBridge.CutsceneBuilder")).SingleOrDefault(t => t != null);
        Assert.NotNull(builder, "Timeline-enabled bridge required.");
        ownedRoot = builder.GetMethod("OwnedRoot", BindingFlags.NonPublic | BindingFlags.Static,
            null, new[] { typeof(Scene), typeof(string), typeof(string) }, null);
        Assert.NotNull(ownedRoot, "The Timeline ownership preflight is missing.");
        Assert.AreEqual(typeof(GameObject), ownedRoot.ReturnType);

        var suffix = "MagsOwnershipTests_" + Guid.NewGuid().ToString("N");
        folder = "Assets/" + suffix;
        path = folder + "/Ownership.playable";
        Assert.IsFalse(Directory.Exists(folder) || File.Exists(folder) || File.Exists(folder + ".meta"));
        owner = AssetDatabase.CreateFolder("Assets", suffix);
        try
        {
            Assert.IsNotEmpty(owner);
            Assert.AreEqual(folder, AssetDatabase.GUIDToAssetPath(owner));
            scene = EditorSceneManager.NewPreviewScene();
            Assert.IsTrue(scene.IsValid() && scene.isLoaded && EditorSceneManager.IsPreviewScene(scene));
        }
        catch
        {
            TearDown();
            throw;
        }
    }

    [TearDown]
    public void TearDown()
    {
        try
        {
            if (scene.IsValid() && scene.isLoaded) EditorSceneManager.ClosePreviewScene(scene);
        }
        finally
        {
            if (!string.IsNullOrEmpty(owner) && AssetDatabase.GUIDToAssetPath(owner) == folder &&
                AssetDatabase.IsValidFolder(folder) && (File.GetAttributes(folder) & FileAttributes.ReparsePoint) == 0)
                Assert.IsTrue(AssetDatabase.DeleteAsset(folder), "Could not remove the fixture-owned folder.");
            owner = null;
        }
    }

    GameObject Node(string name, GameObject parent = null)
    {
        var node = new GameObject(name);
        SceneManager.MoveGameObjectToScene(node, scene);
        if (parent) node.transform.SetParent(parent.transform, false);
        return node;
    }

    T Asset<T>(string assetPath) where T : PlayableAsset
    {
        var asset = ScriptableObject.CreateInstance<T>();
        AssetDatabase.CreateAsset(asset, assetPath);
        Assert.AreSame(asset, AssetDatabase.LoadMainAssetAtPath(assetPath));
        return asset;
    }

    static PlayableDirector AddDirector(GameObject root, PlayableAsset asset)
    {
        var director = root.AddComponent<PlayableDirector>();
        director.playOnAwake = false;
        director.playableAsset = asset;
        return director;
    }

    GameObject[] Hierarchy() => scene.GetRootGameObjects()
        .SelectMany(r => r.GetComponentsInChildren<Transform>(true)).Select(t => t.gameObject).ToArray();

    string[] Files() => Directory.GetFiles(folder).OrderBy(f => f, StringComparer.Ordinal).ToArray();

    void Check(GameObject expected = null, bool reject = false)
    {
        var active = SceneManager.GetActiveScene();
        var dirty = scene.isDirty;
        var undo = Undo.GetCurrentGroup();
        var nodes = Hierarchy();
        var parents = nodes.Select(n => n.transform.parent).ToArray();
        var names = nodes.Select(n => n.name).ToArray();
        var components = nodes.SelectMany(n => n.GetComponents<Component>()).ToArray();
        var directors = components.OfType<PlayableDirector>().ToArray();
        var bindings = directors.Select(d => d.playableAsset).ToArray();
        var mainAsset = AssetDatabase.LoadMainAssetAtPath(path);
        string guid = AssetDatabase.AssetPathToGUID(path);
        var files = Files();
        var bytes = files.Select(File.ReadAllBytes).ToArray();
        var args = new object[] { scene, RootName, path };
        try
        {
            if (!reject)
            {
                // AreSame also rejects a destroyed Unity object pretending to be null.
                Assert.AreSame(expected, ownedRoot.Invoke(null, args));
            }
            else
            {
                var error = Assert.Throws<TargetInvocationException>(() => ownedRoot.Invoke(null, args));
                Assert.AreEqual("Studio.AgentBridge.CliException", error.InnerException?.GetType().FullName,
                    error.ToString());
                Assert.IsNotEmpty(error.InnerException.Message);
            }
        }
        finally
        {
            Assert.AreEqual(active, SceneManager.GetActiveScene());
            Assert.AreEqual(dirty, scene.isDirty);
            Assert.AreEqual(undo, Undo.GetCurrentGroup());
            var after = Hierarchy();
            CollectionAssert.AreEqual(nodes, after);
            CollectionAssert.AreEqual(parents, after.Select(n => n.transform.parent).ToArray());
            CollectionAssert.AreEqual(names, after.Select(n => n.name).ToArray());
            CollectionAssert.AreEqual(components, after.SelectMany(n => n.GetComponents<Component>()).ToArray());
            for (int i = 0; i < directors.Length; i++)
                Assert.AreSame(bindings[i], directors[i].playableAsset, "A director was rebound.");
            Assert.AreSame(mainAsset, AssetDatabase.LoadMainAssetAtPath(path));
            Assert.AreEqual(guid, AssetDatabase.AssetPathToGUID(path));
            CollectionAssert.AreEqual(files, Files());
            for (int i = 0; i < files.Length; i++)
                CollectionAssert.AreEqual(bytes[i], File.ReadAllBytes(files[i]), "Preflight changed a fixture file.");
        }
    }

    [Test]
    public void NewBuildLeavesUnrelatedRootsAndOtherTimelinesAlone()
    {
        AddDirector(Node("Cutscene_Other"), Asset<TimelineAsset>(folder + "/Other.playable"));
        Check();
    }

    [Test]
    public void RebuildReturnsTheExactDirectorRootWithItsInactiveCameraGroup()
    {
        var root = Node(RootName);
        AddDirector(root, Asset<TimelineAsset>(path));
        root.AddComponent<SignalReceiver>();
        Node("Cameras", root).SetActive(false);
        Node("Audio", root);
        Node("Overlay", root);
        Node("Developer object");
        Check(root);
    }

    [Test]
    public void OrphanTimelineCannotBeClaimedByANewBuild()
    {
        Asset<TimelineAsset>(path);
        Check(reject: true);
    }

    [Test]
    public void FileWaitingForImportIsNotAnEmptyDestination()
    {
        var donor = folder + "/Donor.playable";
        Asset<TimelineAsset>(donor);
        // Synchronous copy without a .meta file. Do not refresh the AssetDatabase.
        File.Copy(donor, path);
        Assert.IsNull(AssetDatabase.LoadMainAssetAtPath(path));
        Check(reject: true);
    }

    [Test]
    public void MatchingPlayableOfAnotherTypeIsNotAnOwnedTimeline()
    {
        var root = Node(RootName);
        AddDirector(root, Asset<AnimationPlayableAsset>(path));
        root.AddComponent<SignalReceiver>();
        Node("Cameras", root);
        Check(reject: true);
    }

    [TestCase("name alone")]
    [TestCase("missing asset")]
    [TestCase("renamed root")]
    [TestCase("nested root")]
    [TestCase("duplicate inactive root")]
    [TestCase("no director")]
    [TestCase("unbound director")]
    [TestCase("director points elsewhere")]
    [TestCase("case alias")]
    [TestCase("shared timeline")]
    [TestCase("no receiver")]
    [TestCase("extra receiver")]
    [TestCase("no rig")]
    [TestCase("nested rig")]
    [TestCase("prefab instance")]
    public void AConflictingHierarchyIsNeverAdoptedOrDestroyed(string problem)
    {
        if (problem == "name alone")
        {
            Node(RootName);
            Check(reject: true);
            return;
        }

        GameObject root;
        if (problem == "prefab instance")
        {
            var prefab = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Lantern.prefab");
            Assert.NotNull(prefab, "Missing North Pier prefab fixture.");
            root = (GameObject)PrefabUtility.InstantiatePrefab(prefab, scene);
            root.name = RootName;
            Assert.IsTrue(PrefabUtility.IsPartOfPrefabInstance(root));
        }
        else
        {
            root = Node(problem == "renamed root" ? "Cutscene_Other" : RootName,
                problem == "nested root" ? Node("Container") : null);
        }

        // Unity's asset database can resolve a differently cased path to the
        // same object. Reference equality by itself cannot prove exact ownership.
        string actual = problem == "case alias" ? folder + "/ownership.playable" : path;
        var timeline = problem == "missing asset" ? null : Asset<TimelineAsset>(actual);
        if (timeline) Assert.AreEqual(actual, AssetDatabase.GetAssetPath(timeline));
        if (problem == "duplicate inactive root") Node(RootName).SetActive(false);
        if (problem != "no director")
        {
            var binding = problem == "director points elsewhere" ? Asset<TimelineAsset>(folder + "/Other.playable")
                : problem == "unbound director" ? null : timeline;
            AddDirector(root, binding);
        }
        // Unity only permits one PlayableDirector per GameObject. A second
        // object may share the same asset, even when the object is inactive.
        if (problem == "shared timeline")
        {
            var other = Node("Shared director");
            AddDirector(other, timeline);
            other.SetActive(false);
        }
        if (problem != "no receiver") root.AddComponent<SignalReceiver>();
        if (problem == "extra receiver") root.AddComponent<SignalReceiver>();
        if (problem != "no rig") Node("Cameras", problem == "nested rig" ? Node("Container", root) : root);
        Check(reject: true);
    }
}
#endif
