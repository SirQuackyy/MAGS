#if UNITY_EDITOR
using System;
using System.IO;
using System.Linq;
using System.Reflection;
using NUnit.Framework;
using UnityEditor;
using UnityEditor.Events;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.Events;
using UnityEngine.Playables;
using UnityEngine.SceneManagement;
using UnityEngine.Timeline;

// Structural checks run on a preview scene. Rebuild checks use only a
// unique asset folder and a disposable runner scene in a marked lab.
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

    string[] Files() => Directory.GetFiles(folder, "*", SearchOption.AllDirectories).OrderBy(f => f, StringComparer.Ordinal).ToArray();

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
    public void LegacyTimelineWithoutOwnershipProofCannotBeReplacedEvenWithTheExactRigShape()
    {
        var root = Node(RootName);
        AddDirector(root, Asset<TimelineAsset>(path));
        root.AddComponent<SignalReceiver>();
        Node("Cameras", root).SetActive(false);
        Node("Audio", root);
        Node("Overlay", root);
        Node("Developer object");
        Check(reject: true);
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

    static readonly string Plan = new string('a', 64);

    object Command(string method, string input)
    {
        var command = ownedRoot.DeclaringType.Assembly.GetType("Studio.AgentBridge.CutsceneCommands");
        var invoke = command.GetMethod(method, BindingFlags.Public | BindingFlags.Static);
        Assert.NotNull(invoke);
        var json = invoke.GetParameters().Single().ParameterType;
        var parsed = json.GetMethod("Parse", new[] { typeof(string) }).Invoke(null, new object[] { input });
        return invoke.Invoke(null, new[] { parsed });
    }

    static string Field(object value, string name) =>
        value.GetType().GetProperty("Item", new[] { typeof(string) }).GetValue(value, new object[] { name }).ToString();

    object Build(bool save = false, string scenePath = "", string extraSignals = "", bool middle = false, string actor = null, bool sourceLength = false)
    {
        const string input = @"{'save':@SAVE@,'scenePath':'@SCENE@','planSha256':'@PLAN@','plan':{
          'version':1,'name':'Ownership','rootName':'Cutscene_Ownership','assetDir':'@DIR@',
          'timelinePath':'@DIR@/Ownership.playable','signalsDir':'@DIR@/Signals','duration':2,
          'shots':[{'id':'opening','start':0,'clipStart':0,'end':2,'camera':{'space':'world',
            'keys':[{'t':0,'offset':[0,1,-4]},{'t':2,'offset':[1,2,-3]}]}}],
          @CUES@'signals':[{'name':'Light','kind':'signal','time':0.5}@EXTRA@]}}";
        string media = "";
        if (actor != null)
        {
            media = "'audio':[" + VoiceCue + "],'animations':[" + MotionCue(actor, sourceLength) + "],";
            extraSignals = LineCue;
        }
        return Command("BuildVerified", WithMiddle(input, middle).Replace("@CUES@", media).Replace("@DIR@", folder).Replace("@PLAN@", Plan)
            .Replace("@SCENE@", scenePath).Replace("@SAVE@", save ? "true" : "false")
            .Replace("@EXTRA@", string.IsNullOrEmpty(extraSignals) ? "" : "," + extraSignals));
    }

    static string Hash(string input)
    {
        using var sha = System.Security.Cryptography.SHA256.Create();
        using var stream = File.OpenRead(input);
        return BitConverter.ToString(sha.ComputeHash(stream)).Replace("-", "").ToLowerInvariant();
    }

    void WithBuild(Action<GameObject, TimelineAsset, GameObject> inspect, bool middle = false, bool cues = false, bool sourceLength = false)
    {
        var preview = scene;
        var previous = SceneManager.GetActiveScene();
        Assert.IsTrue(previous.IsValid() && previous.isLoaded && !EditorSceneManager.IsPreviewScene(previous) &&
            !Directory.Exists(".git") && !File.Exists(".git") && File.Exists(".mags-timeline-issued") &&
            (string.IsNullOrEmpty(previous.path) || (previous.path == "Assets/North Pier.unity" && !previous.isDirty)));
        var selected = Selection.objects;
        var roots = previous.GetRootGameObjects();
        var cameraName = "MagsOwner_" + owner;
        GameObject camera = null;
        var scratch = previous;
        bool issued = false;
        try
        {
            if (!string.IsNullOrEmpty(previous.path))
            {
                scratch = EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Additive);
                Assert.IsTrue(SceneManager.SetActiveScene(scratch));
            }
            scene = scratch;
            Assert.IsTrue(string.IsNullOrEmpty(scene.path));
            Assert.IsFalse(scene.GetRootGameObjects().Any(r => r.name == RootName || r.name == cameraName));
            camera = Node(cameraName);
            camera.tag = "MainCamera";
            camera.AddComponent<Camera>().enabled = false;
            camera.transform.SetAsFirstSibling();
            Assert.AreSame(camera, scene.GetRootGameObjects().First());
            Undo.IncrementCurrentGroup();
            issued = true;
            if (cues)
            {
                camera.AddComponent<Animator>();
                var nod = new AnimationClip { name = "Nod" };
                nod.SetCurve("", typeof(Transform), "m_LocalPosition.y", AnimationCurve.Linear(0, 0, 1, 1));
                AssetDatabase.CreateAsset(nod, folder + "/Nod.anim");
            }
            var result = Build(middle: middle, actor: cues ? cameraName : null, sourceLength: sourceLength);
            Assert.IsFalse(bool.Parse(Field(result, "saved")));
            Assert.IsTrue(bool.Parse(Field(result, "planVerified")), Field(result, "warnings"));
            Assert.AreEqual(Plan, Field(result, "planSha256"));
            var root = scene.GetRootGameObjects().Single(g => g.name == RootName);
            var timeline = AssetDatabase.LoadAssetAtPath<TimelineAsset>(path);
            Assert.AreSame(timeline, root.GetComponent<PlayableDirector>().playableAsset);
            string mark = AssetImporter.GetAtPath(path).userData;
            StringAssert.Contains(AssetDatabase.AssetPathToGUID(path), mark);
            StringAssert.Contains(":" + Hash(path) + ":" + Plan + ":", mark);
            Check(root);
            inspect(root, timeline, camera);
        }
        finally
        {
            scene = preview;
            if (issued && scratch.IsValid() && scratch.isLoaded)
            {
                foreach (var generated in scratch.GetRootGameObjects().Where(g => g.name == RootName))
                {
                    Undo.ClearUndo(generated);
                    UnityEngine.Object.DestroyImmediate(generated);
                }
                Undo.IncrementCurrentGroup();
            }
            if (camera) UnityEngine.Object.DestroyImmediate(camera);
            if (scratch != previous && scratch.IsValid() && scratch.isLoaded)
            {
                Assert.IsTrue(SceneManager.SetActiveScene(previous));
                Assert.IsTrue(EditorSceneManager.CloseScene(scratch, true));
            }
            Selection.objects = selected;
            Assert.AreEqual(previous, SceneManager.GetActiveScene());
            CollectionAssert.AreEqual(roots, previous.GetRootGameObjects());
        }
    }

    [TestCase("prefab")]
    [TestCase("closed scene")]
    public void ExternalPlayableReferencesBlockReplacementButNotReadback(string kind)
    {
        WithBuild((root, timeline, camera) => {
            string consumer = folder + (kind == "prefab" ? "/External.prefab" : "/Closed.unity");
            if (kind == "prefab")
            {
                var other = Node("External");
                try
                {
                    AddDirector(other, timeline);
                    Assert.IsNotNull(PrefabUtility.SaveAsPrefabAsset(other, consumer));
                }
                finally { UnityEngine.Object.DestroyImmediate(other); }
            }
            else
            {
                // The runner can already own an untitled scene. Unity refuses
                // another additive NewScene in that state. A saved copy retains
                // the actual generated director without binding the runner to it.
                Assert.IsTrue(scene == SceneManager.GetActiveScene() && string.IsNullOrEmpty(scene.path));
                Assert.AreEqual(folder, AssetDatabase.GUIDToAssetPath(owner));
                Assert.IsFalse(File.Exists(consumer) || File.Exists(consumer + ".meta"));
                Assert.AreSame(timeline, root.GetComponent<PlayableDirector>().playableAsset);
                bool wasDirty = scene.isDirty;
                Assert.IsTrue(EditorSceneManager.SaveScene(scene, consumer, saveAsCopy: true));
                Assert.IsTrue(scene == SceneManager.GetActiveScene() && string.IsNullOrEmpty(scene.path));
                Assert.AreEqual(wasDirty, scene.isDirty);
                AssetDatabase.ImportAsset(consumer, ImportAssetOptions.ForceSynchronousImport);
                Assert.IsNotNull(AssetDatabase.LoadAssetAtPath<SceneAsset>(consumer));
                var closed = SceneManager.GetSceneByPath(consumer);
                Assert.IsTrue(!closed.IsValid() || !closed.isLoaded);
            }
            CollectionAssert.Contains(AssetDatabase.GetDependencies(consumer, false), path);
            var guid = AssetDatabase.AssetPathToGUID(path);
            string revision = Field(ReadOpening(), "revision");
            RefusedWithoutChanges(root, () => Build(), "Another imported asset references this Timeline");
            Assert.AreEqual(guid, AssetDatabase.AssetPathToGUID(path));
            Assert.AreSame(timeline, AssetDatabase.LoadMainAssetAtPath(path));
            Assert.AreEqual(revision, Field(ReadOpening(), "revision"));
            CollectionAssert.Contains(AssetDatabase.GetDependencies(consumer, false), path);
        });
    }

    [TestCase("playable")]
    [TestCase("track")]
    [TestCase("rig")]
    public void HiddenSceneFieldCanKeepAnEditedTimelineDependency(string kind)
    {
        WithBuild((root, timeline, camera) => {
            var holder = Node("Artist");
            try
            {
                var receiver = holder.AddComponent<SignalReceiver>();
                var director = holder.AddComponent<PlayableDirector>();
                var signal = AssetDatabase.LoadAssetAtPath<SignalAsset>(folder + "/Signals/Light.signal");
                UnityEngine.Object dependency = timeline;
                if (kind == "track") dependency = AssetDatabase.LoadAllAssetsAtPath(path).OfType<TrackAsset>().First();
                if (kind == "rig") dependency = root.transform.Find("Cameras");
                Assert.IsTrue(dependency);
                var reaction = new UnityEvent();
                UnityEventTools.AddObjectPersistentListener<UnityEngine.Object>(reaction, director.ClearGenericBinding, dependency);
                receiver.AddReaction(signal, reaction);
                holder.SetActive(false);
                string revision = Field(ReadOpening(), "revision");
                RefusedWithoutChanges(root, () => Build(), "Another scene component references");
                Assert.IsTrue(dependency);
                Assert.AreEqual(revision, Field(ReadOpening(), "revision"));
                Assert.AreSame(reaction, receiver.GetReaction(signal));
            }
            finally { UnityEngine.Object.DestroyImmediate(holder); }
        });
    }

    [Test]
    public void CannotUseTheCurrentRigAsAnInputForItsOwnReplacement()
    {
        WithBuild((root, timeline, camera) => {
            var extra = "{'name':'Open','kind':'trigger','target':'" + RootName +
                "/Cameras','trigger':'Open','time':1.25}";
            RefusedWithoutChanges(root, () => Build(extraSignals: extra), "targets the rig being replaced");
            Check(root);
        });
    }

    [TestCase(false)]
    [TestCase(true)]
    public void InterruptedExchangeRestoresOriginalPathGuidAndReadableRig(bool afterRetirement)
    {
        WithBuild((root, timeline, camera) => {
            const BindingFlags flags = BindingFlags.Instance | BindingFlags.NonPublic;
            var assembly = ownedRoot.DeclaringType.Assembly;
            var type = assembly.GetType("Studio.AgentBridge.CutsceneReplacement", true);
            var provenance = assembly.GetType("Studio.AgentBridge.CutsceneProvenance", true);
            string guid = AssetDatabase.AssetPathToGUID(path), bytes = Hash(path);
            string record = AssetImporter.GetAtPath(path).userData;
            string keys = Field(ReadOpening(), "keys");
            string draft, draftGuid;
            using (var swap = (IDisposable)Activator.CreateInstance(type, flags, null,
                       new object[] { root, timeline, path }, null))
            {
                string Value(string field) => (string)type.GetField(field, flags).GetValue(swap);
                draft = Value("StagingPath");
                var candidate = Asset<TimelineAsset>(draft);
                draftGuid = AssetDatabase.AssetPathToGUID(draft);
                var staged = Node(Value("StagingName"));
                Undo.RegisterCreatedObjectUndo(staged, Value("GroupName"));
                AddDirector(staged, candidate);
                staged.AddComponent<SignalReceiver>();
                Node("Cameras", staged);
                AssetDatabase.SaveAssetIfDirty(candidate);
                type.GetMethod("Publish", flags).Invoke(swap, new object[] { staged, candidate });
                Assert.AreEqual(draftGuid, AssetDatabase.AssetPathToGUID(path));
                Assert.AreEqual(guid, AssetDatabase.AssetPathToGUID(Value("RecoveryPath")));
                if (afterRetirement)
                {
                    var verified = provenance.GetMethod("Record", BindingFlags.Static | BindingFlags.NonPublic)
                        .Invoke(null, new object[] { candidate, path, staged, Plan });
                    Assert.AreEqual(true, verified);
                    type.GetMethod("Retire", flags).Invoke(swap, new object[] { true });
                    Assert.IsFalse(root);
                }
                // Simulate a failed acknowledgement or scene save. No Commit.
            }
            Assert.AreEqual(guid, AssetDatabase.AssetPathToGUID(path));
            Assert.AreEqual(draftGuid, AssetDatabase.AssetPathToGUID(draft));
            Assert.AreEqual(bytes, Hash(path));
            Assert.AreEqual(record, AssetImporter.GetAtPath(path).userData);
            var original = scene.GetRootGameObjects().Single(go => go.name == RootName);
            Assert.AreSame(timeline, original.GetComponent<PlayableDirector>().playableAsset);
            Check(original);
            Assert.AreEqual(keys, Field(ReadOpening(), "keys"));
        });
    }

    [Test]
    public void UntouchedGeneratedTimelineCanRebuildAndKeepManualReactionAndUnrelatedDirtyAsset()
    {
        WithBuild((root, timeline, camera) => {
            root.transform.Find("Cameras").gameObject.SetActive(false);
            var receiver = root.GetComponent<SignalReceiver>();
            var signal = AssetDatabase.LoadAssetAtPath<SignalAsset>(folder + "/Signals/Light.signal");
            var react = new UnityEvent();
            UnityEventTools.AddBoolPersistentListener(react, camera.SetActive, false);
            receiver.AddReaction(signal, react);
            var other = Asset<AnimationPlayableAsset>(folder + "/Other.playable");
            string otherHash = Hash(folder + "/Other.playable");
            other.name = "Artist draft";
            EditorUtility.SetDirty(other);
            Assert.IsTrue(EditorUtility.IsDirty(other));
            Check(root);
            var oldGuid = AssetDatabase.AssetPathToGUID(path);
            var oldHash = Hash(path);
            var result = Build();
            string recovery = AssetDatabase.GUIDToAssetPath(oldGuid);
            StringAssert.StartsWith(folder + "/MagsPrevious_", recovery);
            Assert.AreEqual(oldHash, Hash(recovery));
            Assert.AreNotEqual(oldGuid, AssetDatabase.AssetPathToGUID(path));
            Assert.AreSame(timeline, AssetDatabase.LoadMainAssetAtPath(recovery));
            Assert.IsTrue(bool.Parse(Field(result, "planVerified")), Field(result, "warnings"));
            Assert.AreEqual("1", Field(result, "keptReactions"));
            Assert.IsFalse(root);
            var rebuilt = scene.GetRootGameObjects().Single(n => n.name == RootName);
            Check(rebuilt);
            var retained = rebuilt.GetComponent<SignalReceiver>().GetReaction(signal);
            Assert.AreEqual(1, retained.GetPersistentEventCount());
            Assert.AreSame(camera, retained.GetPersistentTarget(0));
            Assert.AreEqual("SetActive", retained.GetPersistentMethodName(0));
            CheckRetainedTriggerRebuild(camera, signal);
            Assert.IsTrue(EditorUtility.IsDirty(other));
            Assert.AreEqual("Artist draft", other.name);
            Assert.AreEqual(otherHash, Hash(folder + "/Other.playable"));
        });
    }

    void CheckRetainedTriggerRebuild(GameObject camera, SignalAsset manual)
    {
        var controller = UnityEditor.Animations.AnimatorController.CreateAnimatorControllerAtPath(folder + "/Gate.controller");
        controller.AddParameter("Open", AnimatorControllerParameterType.Trigger);
        controller.AddParameter("Close", AnimatorControllerParameterType.Trigger);
        AssetDatabase.SaveAssetIfDirty(controller);
        Animator Actor(string side)
        {
            var actor = Node("Gate", Node(side, camera)).AddComponent<Animator>();
            actor.runtimeAnimatorController = controller;
            return actor;
        }
        var left = Actor("Left");
        var right = Actor("Right");
        string Cue(string side, string parameter = "Open", string key = "Gate.Open", string time = "0.75") =>
            "{'name':'" + key + "','kind':'trigger','target':'" + camera.name + "/" + side +
            "/Gate','trigger':'" + parameter + "','time':" + time + "}";
        var cue = Cue("Left");
        var linked = Build(extraSignals: cue);
        Assert.AreEqual("1", Field(linked, "triggersWired"), Field(linked, "warnings"));
        var root = scene.GetRootGameObjects().Single(n => n.name == RootName);
        var signal = AssetDatabase.LoadAssetAtPath<SignalAsset>(folder + "/Signals/Gate.Open.signal");
        var receiver = root.GetComponent<SignalReceiver>();
        var first = receiver.GetReaction(signal);
        Assert.AreSame(left, first.GetPersistentTarget(0));
        Assert.AreEqual("SetTrigger", first.GetPersistentMethodName(0));

        // A retarget to a same-named sibling, a new string argument, a
        // differently cased path, or an ordinary cue claiming the prior key
        // must not remove the working director and its playable first.
        foreach (var conflict in new[] {
            Cue("Right"), Cue("Left", "Close"), Cue("Missing"),
            Cue("Left", key: "GATE.OPEN"), cue + "," + Cue("Left", key: ".Gate.Open."),
            "{'name':'Gate.Open','kind':'signal','time':0.75}"
        })
        {
            RefusedWithoutChanges(root, () => Build(extraSignals: conflict), "incompatible Animator link");
            Assert.AreSame(first, receiver.GetReaction(signal));
            Assert.AreSame(left, first.GetPersistentTarget(0));
            Assert.AreNotSame(right, first.GetPersistentTarget(0));
            Assert.AreSame(camera, receiver.GetReaction(manual).GetPersistentTarget(0));
        }

        var reused = Build(extraSignals: cue + "," + Cue("Left", time: "1.25"));
        Assert.AreEqual("1", Field(reused, "triggersWired"), Field(reused, "warnings"));
        Assert.AreEqual("2", Field(reused, "keptReactions"));
        Assert.AreEqual("3", Field(reused, "signals"));
        Assert.IsFalse(root);
        var rebuilt = scene.GetRootGameObjects().Single(n => n.name == RootName);
        Check(rebuilt);
        var kept = rebuilt.GetComponent<SignalReceiver>();
        Assert.AreEqual(2, kept.Count());
        Assert.AreEqual(1, kept.GetReaction(signal).GetPersistentEventCount());
        Assert.AreSame(left, kept.GetReaction(signal).GetPersistentTarget(0));
        Assert.AreSame(camera, kept.GetReaction(manual).GetPersistentTarget(0));
        Assert.AreEqual("SetActive", kept.GetReaction(manual).GetPersistentMethodName(0));
    }

    void RefusedWithoutChanges(GameObject original, Action action, string issue)
    {
        int undo = Undo.GetCurrentGroup();
        var files = Files();
        var hashes = files.Select(Hash).ToArray();
        var roots = scene.GetRootGameObjects();
        var originalAsset = original.GetComponent<PlayableDirector>().playableAsset;
        var wasDirty = scene.isDirty;
        var error = Assert.Throws<TargetInvocationException>(() => action());
        Assert.AreEqual("Studio.AgentBridge.CliException", error.InnerException?.GetType().FullName);
        StringAssert.Contains(issue, error.InnerException.Message);
        Assert.IsTrue(original);
        Assert.AreSame(originalAsset, original.GetComponent<PlayableDirector>().playableAsset);
        Assert.AreEqual(undo, Undo.GetCurrentGroup());
        Assert.AreEqual(wasDirty, scene.isDirty);
        CollectionAssert.AreEqual(roots, scene.GetRootGameObjects());
        CollectionAssert.AreEqual(files, Files());
        CollectionAssert.AreEqual(hashes, files.Select(Hash).ToArray());
    }

    // Exercise the same reader as the active-scene command, scoped to our
    // unsaved runner scene. Never save the runner's own scene or change its
    // active selection just to meet the desktop command's saved-scene guard.
    static string WithMiddle(string text, bool middle) => middle
        ? text.Replace("{'t':2,'offset':[1,2,-3]}", "{'t':1,'offset':[0,2,-4]},{'t':2,'offset':[1,2,-3]}")
        : text;

    object ReadOpening(string digest = null, string subject = null, bool middle = false, bool readTimes = false, bool curve = false)
    {
        string body = @"{'root':'Cutscene_Ownership','timelinePath':'@PATH@','planSha256':'@PLAN@',
          'shot':{'id':'opening','clipStart':0,'end':2,'camera':{@SPACE@,
          'keys':[{'t':0,'offset':[0,1,-4]},{'t':2,'offset':[1,2,-3]}]}}}";
        var type = ownedRoot.DeclaringType.Assembly.GetType("Studio.AgentBridge.CutsceneCameraRead");
        var inspect = type.GetMethod("Inspect", BindingFlags.Static | BindingFlags.NonPublic);
        var parse = inspect.GetParameters()[1].ParameterType.GetMethod("Parse", new[] { typeof(string) });
        var text = WithMiddle(body, middle).Replace("@PATH@", path).Replace("@PLAN@", digest ?? Plan)
            .Replace("'root':", readTimes ? "'readKeyTimes':true,'root':" : "'root':")
            .Replace("'root':", curve ? "'readInterpolation':true,'root':" : "'root':")
            .Replace("@SPACE@", subject == null ? "'space':'world'" : "'space':'subject','subject':'" + subject + "'");
        return inspect.Invoke(null, new object[] { scene, parse.Invoke(null, new object[] { text }) });
    }

    static double ReadAxis(object snapshot, int key, int axis)
    {
        object At(object value, object index) =>
            value.GetType().GetProperty("Item", new[] { index.GetType() }).GetValue(value, new[] { index });
        return double.Parse(At(At(At(At(snapshot, "keys"), key), "offset"), axis).ToString(),
            System.Globalization.CultureInfo.InvariantCulture);
    }

    const string VoiceCue = "{'time':0.3,'path':'Assets/MagsPierCues/Reply.wav','line':'reply','shot':'opening'}";
    const string LineCue = "{'time':0.3,'name':'Line.reply','kind':'line','shot':'opening'}";
    string MotionCue(string actor, bool sourceLength = false) => "{'time':0.4,'target':'" + actor + "','clip':'" + folder +
        "/Nod.anim'," + (sourceLength ? "" : "'duration':0.6,") + "'shot':'opening'}";

    object ReadCue(string actor = null, bool duration = false, bool sourceLength = false, bool readSource = false)
    {
        var type = ownedRoot.DeclaringType.Assembly.GetType("Studio.AgentBridge.CutsceneCueRead");
        var inspect = type.GetMethod("Inspect", BindingFlags.Static | BindingFlags.NonPublic);
        var parse = inspect.GetParameters()[1].ParameterType.GetMethod("Parse", new[] { typeof(string) });
        var cue = actor == null ? "'signal':" + LineCue + ",'audio':" + VoiceCue : "'animation':" + MotionCue(actor, sourceLength);
        var text = "{'root':'" + RootName + "','timelinePath':'" + path +
            "','planSha256':'" + Plan + "','duration':2," +
            (duration ? "'readDuration':true," : "") + (readSource ? "'readSourceDuration':true," : "") +
            "'cue':{" + cue + "}}";
        return inspect.Invoke(null, new object[] { scene, parse.Invoke(null, new object[] { text }) });
    }

    [TestCase(false)]
    [TestCase(true)]
    public void SavedCueStartDoesNotTouchArtistTracksOrAuthorizeReplacement(bool animation)
    {
        WithBuild((root, timeline, camera) => {
            var actor = animation ? camera.name : null;
            var original = ReadCue(actor);
            var lane = timeline.GetOutputTracks().Single(t => t.name == (animation ? camera.name : "Dialogue 1"));
            lane.GetClips().Single().start = .825;
            var extra = timeline.CreateTrack<ActivationTrack>(null, "Artist lane");
            EditorUtility.SetDirty(lane);
            EditorUtility.SetDirty(timeline);
            AssetDatabase.SaveAssetIfDirty(timeline);
            var hashes = Files().Select(Hash).ToArray();
            int undo = Undo.GetCurrentGroup();
            var saved = ReadCue(actor);
            Assert.AreNotEqual(Field(original, "revision"), Field(saved, "revision"));
            Assert.AreEqual(Field(saved, "revision"), Field(ReadCue(actor), "revision"));
            Assert.AreEqual(.825, double.Parse(Field(saved, "clip"), System.Globalization.CultureInfo.InvariantCulture));
            if (!animation) Assert.AreEqual(.3, double.Parse(Field(saved, "marker"), System.Globalization.CultureInfo.InvariantCulture));
            Assert.IsTrue(timeline.GetRootTracks().Contains(extra));
            Assert.AreEqual(undo, Undo.GetCurrentGroup());
            CollectionAssert.AreEqual(hashes, Files().Select(Hash).ToArray());
            RefusedWithoutChanges(root, () => Build(), "Timeline conflict");
        }, cues: true);
    }

    [TestCase("right")]
    [TestCase("both")]
    [TestCase("speed")]
    [TestCase("trim-in")]
    [TestCase("ease")]
    [TestCase("subframe")]
    [TestCase("past-source")]
    public void ReadAnimationEndOnlyFromSupportedSavedTrims(string change)
    {
        WithBuild((root, timeline, camera) => {
            var lane = timeline.GetOutputTracks().OfType<AnimationTrack>().Single(t => t.name == camera.name);
            var clip = lane.GetClips().Single();
            var original = ReadCue(camera.name, true);
            clip.duration = change == "subframe" ? .7505 : change == "past-source" ? 1.125 : .75;
            if (change == "both") clip.start = .625;
            if (change == "speed") clip.timeScale = 1.2;
            if (change == "trim-in") clip.clipIn = .1;
            if (change == "ease") clip.easeInDuration = .1;
            var other = timeline.CreateTrack<ActivationTrack>(null, "Artist lane");
            EditorUtility.SetDirty(lane);
            EditorUtility.SetDirty(timeline);
            AssetDatabase.SaveAssetIfDirty(timeline);
            var hashes = Files().Select(Hash).ToArray();
            var undo = Undo.GetCurrentGroup();
            RefusedWithoutChanges(root, () => ReadCue(camera.name), "Only unique cue starts");
            if (change == "right" || change == "both")
            {
                var read = ReadCue(camera.name, true);
                Assert.AreEqual(.75, double.Parse(Field(read, "clipDuration"), System.Globalization.CultureInfo.InvariantCulture));
                Assert.AreEqual(change == "right" ? .4 : .625,
                    double.Parse(Field(read, "clip"), System.Globalization.CultureInfo.InvariantCulture));
                Assert.AreNotEqual(Field(original, "revision"), Field(read, "revision"));
                Assert.AreEqual(Field(read, "revision"), Field(ReadCue(camera.name, true), "revision"));
            }
            else
            {
                string issue = change == "subframe" ? "whole millisecond" :
                    change == "past-source" || change == "ease" ? "plain animation trim" : "Only unique cue starts";
                RefusedWithoutChanges(root, () => ReadCue(camera.name, true), issue);
            }
            Assert.IsTrue(timeline.GetRootTracks().Contains(other));
            Assert.AreEqual(undo, Undo.GetCurrentGroup());
            CollectionAssert.AreEqual(hashes, Files().Select(Hash).ToArray());
            RefusedWithoutChanges(root, () => Build(), "Timeline conflict");
        }, cues: true);
    }

    [TestCase("first")]
    [TestCase("both")]
    [TestCase("past-source")]
    [TestCase("ease")]
    public void FirstTrimNeedsSourceLengthOptInAndKeepsAllArtistTracks(string change)
    {
        WithBuild((root, timeline, camera) => {
            var lane = timeline.GetOutputTracks().OfType<AnimationTrack>().Single(t => t.name == camera.name);
            var clip = lane.GetClips().Single();
            Assert.AreEqual(1, clip.duration, 1e-6);
            var original = ReadCue(camera.name, true, true, true);
            clip.duration = change == "past-source" ? 1.125 : .75;
            if (change == "both") clip.start = .625;
            if (change == "ease") clip.easeOutDuration = .1;
            var other = timeline.CreateTrack<ActivationTrack>(null, "Artist lane");
            EditorUtility.SetDirty(lane);
            EditorUtility.SetDirty(timeline);
            AssetDatabase.SaveAssetIfDirty(timeline);
            var hashes = Files().Select(Hash).ToArray();
            var undo = Undo.GetCurrentGroup();
            // Reusing only the original duration flag must retain the old contract.
            RefusedWithoutChanges(root, () => ReadCue(camera.name, true, true), "Only unique cue starts");
            RefusedWithoutChanges(root, () => ReadCue(camera.name, false, true, true), "Only unique cue starts");
            if (change == "first" || change == "both")
            {
                var read = ReadCue(camera.name, true, true, true);
                var invariant = System.Globalization.CultureInfo.InvariantCulture;
                Assert.AreEqual(1.0, double.Parse(Field(read, "sourceDuration"), invariant));
                Assert.AreEqual(.75, double.Parse(Field(read, "clipDuration"), invariant));
                Assert.AreEqual(change == "first" ? .4 : .625, double.Parse(Field(read, "clip"), invariant));
                Assert.AreNotEqual(Field(original, "revision"), Field(read, "revision"));
                Assert.AreEqual(Field(read, "revision"), Field(ReadCue(camera.name, true, true, true), "revision"));
            }
            else RefusedWithoutChanges(root, () => ReadCue(camera.name, true, true, true), "plain animation trim");
            Assert.IsTrue(timeline.GetRootTracks().Contains(other));
            Assert.AreEqual(undo, Undo.GetCurrentGroup());
            CollectionAssert.AreEqual(hashes, Files().Select(Hash).ToArray());
            RefusedWithoutChanges(root, () => Build(), "Timeline conflict");
        }, cues: true, sourceLength: true);
    }

    [TestCase("ambiguous")]
    [TestCase("binding")]
    [TestCase("speed")]
    [TestCase("dirty")]
    public void CueReadbackRefusesUnsafeOrUnsavedTiming(string problem)
    {
        WithBuild((root, timeline, camera) => {
            var track = timeline.GetOutputTracks().OfType<AudioTrack>().Single();
            var clip = track.GetClips().Single();
            if (problem == "binding") root.GetComponent<PlayableDirector>().ClearGenericBinding(track);
            if (problem == "speed") clip.timeScale = 2;
            if (problem == "ambiguous")
            {
                var other = track.CreateClip(((AudioPlayableAsset)clip.asset).clip);
                other.displayName = clip.displayName;
            }
            EditorUtility.SetDirty(track);
            if (problem != "dirty") AssetDatabase.SaveAssetIfDirty(track);
            RefusedWithoutChanges(root, () => ReadCue(), problem == "dirty" ? "Timeline conflict" :
                problem == "ambiguous" ? "unique named voice" : "Only unique cue starts");
        }, cues: true);
    }

    [Test]
    public void ReadSavedCameraKeysPreservesArtistTracksAndCannotAuthorizeRebuild()
    {
        WithBuild((root, timeline, camera) => {
            var initial = ReadOpening();
            Assert.AreEqual(1, ReadAxis(initial, 0, 1));
            var move = timeline.GetOutputTracks().OfType<AnimationTrack>().Single();
            var clip = ((AnimationPlayableAsset)move.GetClips().Single().asset).clip;
            var extra = timeline.CreateTrack<ActivationTrack>(null, "Artist lane");
            AnimationUtility.SetEditorCurve(clip, EditorCurveBinding.FloatCurve("Rig", typeof(Transform),
                "m_LocalPosition.y"), AnimationCurve.Linear(0, 7, 2, 3));
            EditorUtility.SetDirty(clip);
            EditorUtility.SetDirty(timeline);
            AssetDatabase.SaveAssetIfDirty(timeline);
            var files = Files();
            var hashes = files.Select(Hash).ToArray();
            var selection = Selection.objects;
            int undo = Undo.GetCurrentGroup();
            var director = root.GetComponent<PlayableDirector>();
            double time = director.time;
            var snapshot = ReadOpening();
            Assert.AreNotEqual(Field(initial, "revision"), Field(snapshot, "revision"));
            Assert.AreEqual(Field(snapshot, "revision"), Field(ReadOpening(), "revision"));
            Assert.AreEqual(7, ReadAxis(snapshot, 0, 1));
            Assert.AreEqual(3, ReadAxis(snapshot, 1, 1));
            Assert.AreEqual(-3, ReadAxis(snapshot, 1, 2));
            Assert.AreEqual("opening", Field(snapshot, "shot"));
            Assert.AreEqual(Plan, Field(snapshot, "planSha256"));
            Assert.IsTrue(timeline.GetRootTracks().Contains(extra));
            Assert.AreEqual(time, director.time);
            Assert.AreEqual(undo, Undo.GetCurrentGroup());
            CollectionAssert.AreEqual(selection, Selection.objects);
            CollectionAssert.AreEqual(hashes, files.Select(Hash).ToArray());
            RefusedWithoutChanges(root, () => Build(), "Timeline conflict");
            RefusedWithoutChanges(root, () => Command("PreviewVerified", PreviewRequest()), "Timeline conflict");
        });
    }

    [TestCase("linear", false)]
    [TestCase("hold", true)]
    [TestCase("mixed", false)]
    [TestCase("weighted", true)]
    public void ReadCameraTransitionRequiresEveryPositionChannelAndPreservesArtistData(string edit, bool middle)
    {
        WithBuild((root, timeline, camera) => {
            var original = ReadOpening(middle: middle, curve: true);
            Assert.AreEqual("auto", Field(original, "positionCurve"), "Unmodified verified build");
            Assert.AreEqual(Field(original, "revision"), Field(ReadOpening(middle: middle), "revision"));
            var track = timeline.GetOutputTracks().OfType<AnimationTrack>().Single();
            var clip = ((AnimationPlayableAsset)track.GetClips().Single().asset).clip;
            var bindings = "xyz".Select(axis => EditorCurveBinding.FloatCurve("Rig", typeof(Transform),
                "m_LocalPosition." + axis)).ToArray();
            var curves = bindings.Select((binding, index) => {
                var curve = AnimationUtility.GetEditorCurve(clip, binding);
                var mode = edit == "hold" || (edit == "mixed" && index == 1) ?
                    AnimationUtility.TangentMode.Constant : AnimationUtility.TangentMode.Linear;
                for (int i = 0; i < curve.length; i++)
                {
                    AnimationUtility.SetKeyBroken(curve, i, true);
                    AnimationUtility.SetKeyLeftTangentMode(curve, i, mode);
                    AnimationUtility.SetKeyRightTangentMode(curve, i, mode);
                }
                if (edit == "weighted" && index == 0)
                {
                    var key = curve[0];
                    key.weightedMode = WeightedMode.Out;
                    key.outWeight = .27f;
                    curve.MoveKey(0, key);
                }
                return curve;
            }).ToArray();
            AnimationUtility.SetEditorCurves(clip, bindings, curves);
            var extra = timeline.CreateTrack<ActivationTrack>(null, "Artist-only lane");
            EditorUtility.SetDirty(clip);
            EditorUtility.SetDirty(timeline);
            AssetDatabase.SaveAssetIfDirty(timeline);
            var hashes = Files().Select(Hash).ToArray();
            int group = Undo.GetCurrentGroup();
            var director = root.GetComponent<PlayableDirector>();
            double time = director.time;
            var old = ReadOpening(middle: middle, readTimes: true);
            Assert.IsNull(old.GetType().GetProperty("Item", new[] { typeof(string) })
                .GetValue(old, new object[] { "positionCurve" }), "Do not extend a legacy reply");
            var receipt = ReadOpening(middle: middle, readTimes: true, curve: true);
            Assert.AreEqual(edit == "mixed" || edit == "weighted" ? "custom" : edit, Field(receipt, "positionCurve"),
                "Edited playable must be classified from all saved curves, never the original Auto mode");
            Assert.AreEqual(Field(original, "keys"), Field(receipt, "keys"));
            Assert.AreNotEqual(Field(original, "revision"), Field(receipt, "revision"));
            Assert.AreEqual(Field(old, "revision"), Field(receipt, "revision"));
            Assert.IsTrue(timeline.GetRootTracks().Contains(extra));
            Assert.AreEqual(group, Undo.GetCurrentGroup());
            Assert.AreEqual(time, director.time);
            CollectionAssert.AreEqual(hashes, Files().Select(Hash).ToArray());
            RefusedWithoutChanges(root, () => Build(), "Timeline conflict");
        }, middle: middle);
    }

    [TestCase(1.375f, true)]
    [TestCase(1.37525f, false)]
    public void SynchronizedCameraKeyRetimeIsOptInAndExact(float time, bool supported)
    {
        WithBuild((root, timeline, camera) => {
            var initial = ReadOpening(middle: true, readTimes: true);
            var track = timeline.GetOutputTracks().OfType<AnimationTrack>().Single();
            var clip = ((AnimationPlayableAsset)track.GetClips().Single().asset).clip;
            var bindings = "xyz".Select(axis => EditorCurveBinding.FloatCurve("Rig", typeof(Transform),
                "m_LocalPosition." + axis)).ToArray();
            var curves = bindings.Select(binding => {
                var curve = AnimationUtility.GetEditorCurve(clip, binding);
                Assert.AreEqual(3, curve.length);
                var key = curve[1];
                key.time = time;
                Assert.AreEqual(1, curve.MoveKey(1, key));
                return curve;
            }).ToArray();
            AnimationUtility.SetEditorCurves(clip, bindings, curves);
            var extra = timeline.CreateTrack<ActivationTrack>(null, "Artist lighting");
            EditorUtility.SetDirty(clip);
            EditorUtility.SetDirty(timeline);
            AssetDatabase.SaveAssetIfDirty(timeline);
            RefusedWithoutChanges(root, () => ReadOpening(middle: true), "XYZ");
            if (!supported)
            {
                RefusedWithoutChanges(root, () => ReadOpening(middle: true, readTimes: true), "XYZ");
                return;
            }
            var before = Files().Select(Hash).ToArray();
            var group = Undo.GetCurrentGroup();
            var snapshot = ReadOpening(middle: true, readTimes: true);
            Assert.AreNotEqual(Field(initial, "revision"), Field(snapshot, "revision"));
            Assert.AreEqual(2, ReadAxis(snapshot, 1, 1));
            object At(object value, object index) =>
                value.GetType().GetProperty("Item", new[] { index.GetType() }).GetValue(value, new[] { index });
            Assert.AreEqual(time, float.Parse(Field(At(At(snapshot, "keys"), 1), "t"),
                System.Globalization.CultureInfo.InvariantCulture));
            Assert.AreEqual(group, Undo.GetCurrentGroup());
            CollectionAssert.AreEqual(before, Files().Select(Hash).ToArray());
            Assert.IsTrue(timeline.GetRootTracks().Contains(extra));
            RefusedWithoutChanges(root, () => Build(), "Timeline conflict");
        }, middle: true);
    }

    [TestCase("wrong plan")]
    [TestCase("dirty move")]
    [TestCase("retimed key")]
    [TestCase("retimed clip")]
    [TestCase("wrong binding")]
    public void CameraImportRejectsDriftWithoutTouchingOriginals(string problem)
    {
        WithBuild((root, timeline, camera) => {
            var track = timeline.GetOutputTracks().OfType<AnimationTrack>().Single();
            var move = track.GetClips().Single();
            var clip = ((AnimationPlayableAsset)move.asset).clip;
            if (problem == "dirty move") EditorUtility.SetDirty(clip);
            if (problem == "retimed key")
            {
                AnimationUtility.SetEditorCurve(clip, EditorCurveBinding.FloatCurve("Rig", typeof(Transform),
                    "m_LocalPosition.y"), AnimationCurve.Linear(0, 7, 1.75f, 3));
                EditorUtility.SetDirty(clip);
                AssetDatabase.SaveAssetIfDirty(clip);
            }
            if (problem == "retimed clip")
            {
                move.start = .1;
                EditorUtility.SetDirty(track);
                AssetDatabase.SaveAssetIfDirty(track);
            }
            if (problem == "wrong binding") root.GetComponent<PlayableDirector>().ClearGenericBinding(track);
            RefusedWithoutChanges(root, () => ReadOpening(problem == "wrong plan" ? new string('b', 64) : Plan),
                problem == "wrong plan" || problem == "dirty move" ? "Timeline conflict" :
                problem == "retimed key" ? "XYZ" : "generated camera");
        });
    }

    [TestCase("dirty track")]
    [TestCase("dirty curve")]
    [TestCase("dirty marker")]
    [TestCase("saved added track")]
    [TestCase("saved curve")]
    [TestCase("saved marker")]
    [TestCase("foreign metadata")]
    [TestCase("missing proof")]
    [TestCase("wrong guid")]
    [TestCase("shared director")]
    public void GeneratedOwnershipCannotEraseDrift(string problem)
    {
        WithBuild((root, timeline, camera) => {
            string original = Hash(path);
            UnityEngine.Object changed = null;
            var track = timeline.GetOutputTracks().OfType<AnimationTrack>().Single();
            if (problem == "dirty track")
            {
                track.name = "Artist move";
                changed = track;
            }
            else if (problem.EndsWith("curve"))
            {
                var clip = ((AnimationPlayableAsset)track.GetClips().Single().asset).clip;
                AnimationUtility.SetEditorCurve(clip,
                    EditorCurveBinding.FloatCurve("Rig", typeof(Transform), "m_LocalPosition.y"),
                    AnimationCurve.Constant(0, 2, 98));
                changed = clip;
            }
            else if (problem.EndsWith("marker"))
            {
                var marker = timeline.GetOutputTracks().OfType<SignalTrack>().Single().GetMarkers().OfType<SignalEmitter>().Single();
                marker.time = 1.75;
                changed = marker;
            }
            else if (problem == "saved added track")
            {
                timeline.CreateTrack<ActivationTrack>(null, "Artist lane");
                changed = timeline;
            }
            else if (problem == "shared director")
            {
                AddDirector(camera, timeline);
                camera.SetActive(false);
            }
            else
            {
                var importer = AssetImporter.GetAtPath(path);
                importer.userData = problem == "wrong guid"
                    ? importer.userData.Replace(AssetDatabase.AssetPathToGUID(path), Guid.NewGuid().ToString("N"))
                    : problem == "missing proof" ? "" : "artist metadata";
                Assert.IsTrue(AssetDatabase.WriteImportSettingsIfDirty(path));
            }
            if (changed) EditorUtility.SetDirty(changed);
            if (problem.StartsWith("saved"))
            {
                AssetDatabase.SaveAssetIfDirty(changed);
                Assert.AreNotEqual(original, Hash(path));
                Assert.IsFalse(EditorUtility.IsDirty(changed));
            }
            else if (changed)
            {
                Assert.AreEqual(original, Hash(path));
                Assert.IsTrue(EditorUtility.IsDirty(changed));
            }
            Check(reject: true);
            RefusedWithoutChanges(root, () => Build(), problem == "shared director" ? "Another loaded director" : "Timeline conflict");
            if (changed && problem.StartsWith("dirty")) Assert.IsTrue(EditorUtility.IsDirty(changed));
        });
    }

    [Test]
    public void UnopenedSceneCannotTurnAnUnsavedBuildIntoASave()
    {
        Assert.IsTrue(File.Exists(".mags-timeline-issued") && !Directory.Exists(".git") && !File.Exists(".git"));
        string copy = folder + "/Closed.unity";
        Assert.IsTrue(AssetDatabase.CopyAsset("Assets/North Pier.unity", copy));
        var original = Hash(copy);
        var before = SceneManager.GetActiveScene();
        int count = SceneManager.sceneCount;
        int opens = 0;
        void Opened(Scene s, OpenSceneMode mode) { if (s.path == copy) opens++; }
        EditorSceneManager.sceneOpened += Opened;
        try
        {
            var error = Assert.Throws<TargetInvocationException>(() => Build(false, copy));
            Assert.AreEqual("Studio.AgentBridge.CliException", error.InnerException?.GetType().FullName);
            StringAssert.Contains("Open the target scene", error.InnerException.Message);
            Assert.AreEqual(0, opens);
            Assert.AreEqual(count, SceneManager.sceneCount);
            Assert.AreEqual(before, SceneManager.GetActiveScene());
            Assert.AreEqual(original, Hash(copy));
            Assert.IsFalse(File.Exists(path));
        }
        finally
        {
            EditorSceneManager.sceneOpened -= Opened;
            var test = SceneManager.GetSceneByPath(copy);
            if (test.IsValid() && test.isLoaded) EditorSceneManager.CloseScene(test, true);
        }
    }

    [Test]
    public void OnlyAConfirmedCleanSaveCanReleaseAnAdditivelyOpenedBuild()
    {
        // A failed SaveScene must not be simulated by writing a real read-only
        // or locked asset. Exercise the exact disposition used by Build's finally.
        var method = ownedRoot.DeclaringType.GetMethod("CanReleaseBuiltScene", BindingFlags.NonPublic | BindingFlags.Static);
        Assert.NotNull(method);
        bool Release(bool saved, bool dirty) => (bool)method.Invoke(null, new object[] { saved, dirty });
        Assert.IsFalse(Release(false, true));
        Assert.IsFalse(Release(false, false));
        Assert.IsFalse(Release(true, true));
        Assert.IsTrue(Release(true, false));
        var guard = ownedRoot.DeclaringType.GetMethod("RequireCleanSave", BindingFlags.NonPublic | BindingFlags.Static);
        Assert.NotNull(guard);
        Assert.IsTrue(string.IsNullOrEmpty(scene.path) && !scene.isDirty);
        var error = Assert.Throws<TargetInvocationException>(() => guard.Invoke(null, new object[] { scene, true, true }));
        StringAssert.Contains("untitled scene", error.InnerException.Message);
        guard.Invoke(null, new object[] { scene, false, true });
    }

    string PreviewRequest() => "{'root':'" + RootName + "','timelinePath':'" + path +
        "','times':[{'t':0.75,'shot':'opening'}],'planSha256':'" + Plan + "'}";

    [Test]
    public void FailedEvaluationRestoresPlayheadRigAndOutputCamera()
    {
        WithBuild((root, timeline, camera) => {
            var director = root.GetComponent<PlayableDirector>();
            var output = camera.GetComponent<Camera>();
            output.enabled = true;
            var rig = root.transform.Find("Cameras/Shot_opening/Rig");
            var group = rig.parent.parent;
            // The binding and component are enabled. Only evaluation can reveal
            // that the holder's activation did not make this rig live.
            rig.gameObject.SetActive(false);
            director.time = 0.375;
            var position = rig.localPosition;
            var rotation = rig.localRotation;
            var outputPosition = output.transform.localPosition;
            var outputRotation = output.transform.localRotation;
            var fov = output.fieldOfView;
            bool holderActive = rig.parent.gameObject.activeSelf;
            bool groupActive = group.gameObject.activeSelf;
            RefusedWithoutChanges(root, () => Command("PreviewVerified", PreviewRequest()), "evaluated camera");
            Assert.That(director.time, Is.EqualTo(0.375).Within(1e-6));
            Assert.IsFalse(rig.gameObject.activeSelf);
            Assert.AreEqual(holderActive, rig.parent.gameObject.activeSelf);
            Assert.AreEqual(groupActive, group.gameObject.activeSelf);
            Assert.AreEqual(position, rig.localPosition);
            Assert.That(Quaternion.Angle(rotation, rig.localRotation), Is.LessThan(0.01f));
            Assert.AreEqual(outputPosition, output.transform.localPosition);
            Assert.That(Quaternion.Angle(outputRotation, output.transform.localRotation), Is.LessThan(0.01f));
            Assert.AreEqual(fov, output.fieldOfView);
        });
    }

    [Test]
    public void PreviewDoesNotInterruptExistingDirectorPlayback()
    {
        WithBuild((root, timeline, camera) => {
            var director = root.GetComponent<PlayableDirector>();
            camera.GetComponent<Camera>().enabled = true;
            director.timeUpdateMode = DirectorUpdateMode.Manual;
            try
            {
                director.Play();
                Assert.AreEqual(PlayState.Playing, director.state);
                var graph = director.playableGraph;
                double previous = director.time;
                RefusedWithoutChanges(root, () => Command("PreviewVerified", PreviewRequest()), "Stop playback");
                Assert.AreEqual(PlayState.Playing, director.state);
                Assert.IsTrue(graph.IsValid());
                Assert.AreEqual(previous, director.time);
            }
            finally { director.Stop(); }
        });
    }

    [Test]
    public void ExplicitSaveNeverFlushesTheUnrelatedDirtyScene()
    {
        WithBuild((root, timeline, camera) => {
            if (!scene.isDirty) Assert.IsTrue(EditorSceneManager.MarkSceneDirty(scene));
            RefusedWithoutChanges(root, () => Build(true), "unsaved changes");
            Assert.IsTrue(scene.isDirty);
        });
    }

    [TestCase(false)]
    [TestCase(true)]
    public void VerifiedPreviewRejectsChangedPlanOrEditedPlayableBeforeOpeningAScene(bool edit)
    {
        WithBuild((root, timeline, camera) => {
            if (edit)
            {
                timeline.CreateTrack<ActivationTrack>(null, "Artist lane");
                EditorUtility.SetDirty(timeline);
                AssetDatabase.SaveAssetIfDirty(timeline);
            }
            string request = "{'root':'" + RootName + "','scenePath':'" + folder + "/Missing.unity'," +
                "'timelinePath':'" + path + "','times':[{'t':0}],'planSha256':'" + (edit ? Plan : new string('b', 64)) + "'}";
            RefusedWithoutChanges(root, () => Command("PreviewVerified", request),
                edit ? "Timeline conflict" : "different or unverified script");
        });
    }

    [TestCase("child")]
    [TestCase("component")]
    public void AddedRigObjectsBlockReplacementAndVerifiedRendering(string change)
    {
        WithBuild((root, timeline, camera) => {
            var holder = root.transform.Find("Cameras").gameObject;
            if (change == "child")
                Node("Artist attachment", holder).SetActive(false);
            else
                holder.AddComponent<BoxCollider>();
            var prior = Hierarchy();
            Check(reject: true);
            RefusedWithoutChanges(root, () => Build(), "rig hierarchy");
            string request = "{'root':'" + RootName + "','timelinePath':'" + path +
                "','times':[{'t':0.5,'shot':'opening'}],'planSha256':'" + Plan + "'}";
            RefusedWithoutChanges(root, () => Command("PreviewVerified", request), "rig hierarchy");
            CollectionAssert.AreEqual(prior, Hierarchy());
            if (change == "component") Assert.NotNull(holder.GetComponent<BoxCollider>());
        });
    }

    [TestCase(false)]
    [TestCase(true)]
    public void RebuildCannotLeaveAListenerPointingAtTheDestroyedRig(bool argument)
    {
        WithBuild((root, timeline, camera) => {
            var receiver = root.GetComponent<SignalReceiver>();
            var signal = AssetDatabase.LoadAssetAtPath<SignalAsset>(folder + "/Signals/Light.signal");
            var child = root.transform.Find("Cameras");
            var reaction = new UnityEvent();
            if (argument)
                UnityEventTools.AddObjectPersistentListener<Transform>(reaction, camera.transform.SetParent, child);
            else
                UnityEventTools.AddBoolPersistentListener(reaction, child.gameObject.SetActive, false);
            receiver.AddReaction(signal, reaction);
            // Only a rebuild destroys these targets. Reading an intact
            // Timeline remains possible after the developer wires an event.
            Check(root);
            RefusedWithoutChanges(root, () => Build(), "signal listener");
            Assert.IsTrue(child);
            Assert.AreSame(reaction, receiver.GetReaction(signal));
            Assert.AreSame(argument ? (UnityEngine.Object)camera.transform : child.gameObject,
                reaction.GetPersistentTarget(0));
        });
    }

    [Test]
    public void ReimportedProofAllowsTheOriginalSceneGuidButNeverItsCopy()
    {
        // Open only private preview copies, never the source. The same rig
        // shape and asset binding in a different scene must not establish ownership.
        Assert.IsTrue(File.Exists(".mags-timeline-issued") && !Directory.Exists(".git") && !File.Exists(".git"));
        string source = folder + "/Owner.unity", copy = folder + "/Copy.unity";
        Assert.IsTrue(AssetDatabase.CopyAsset("Assets/North Pier.unity", source));
        Assert.IsTrue(AssetDatabase.CopyAsset(source, copy));
        Assert.AreNotEqual(AssetDatabase.AssetPathToGUID(source), AssetDatabase.AssetPathToGUID(copy));
        var initial = Asset<TimelineAsset>(path);
        EditorUtility.SetDirty(initial);
        AssetDatabase.SaveAssetIfDirty(initial);
        var helper = ownedRoot.DeclaringType.Assembly.GetType("Studio.AgentBridge.CutsceneProvenance");
        var record = helper.GetMethod("Record", BindingFlags.NonPublic | BindingFlags.Static);
        var previous = scene;
        void Inspect(string scenePath, bool stamp, bool reject)
        {
            var test = EditorSceneManager.OpenPreviewScene(scenePath);
            try
            {
                scene = test;
                Assert.AreEqual(scenePath, scene.path);
                var root = Node(RootName);
                var asset = AssetDatabase.LoadAssetAtPath<TimelineAsset>(path);
                AddDirector(root, asset);
                root.AddComponent<SignalReceiver>();
                Node("Cameras", root).SetActive(false);
                if (stamp)
                    Assert.IsTrue((bool)record.Invoke(null, new object[] { asset, path, root, Plan }));
                Check(root, reject);
            }
            finally
            {
                scene = previous;
                if (test.IsValid() && test.isLoaded) EditorSceneManager.ClosePreviewScene(test);
            }
        }
        Inspect(source, true, false);
        string metadata = AssetImporter.GetAtPath(path).userData;
        AssetDatabase.ImportAsset(path, ImportAssetOptions.ForceSynchronousImport | ImportAssetOptions.ForceUpdate);
        Assert.AreEqual(metadata, AssetImporter.GetAtPath(path).userData);
        Inspect(source, false, false);
        Inspect(copy, false, true);
    }
}
#endif
