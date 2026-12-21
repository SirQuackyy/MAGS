using System;
using System.IO;
using System.Linq;
using System.Reflection;
using Newtonsoft.Json.Linq;
using NUnit.Framework;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

// Parser, consent and isolated scene-scope tests. No native dialog is opened.
public sealed class PreviewSceneDocumentTests
{
    const BindingFlags Internal = BindingFlags.Static | BindingFlags.NonPublic;
    Type documents;

    [SetUp]
    public void Load()
    {
        documents = AppDomain.CurrentDomain.GetAssemblies()
            .Select(a => a.GetType("Studio.AgentBridge.EditorSceneDocuments")).First(t => t != null);
    }

    string ProjectAsset(string path) =>
        (string)documents.GetMethod("ProjectAsset", Internal).Invoke(null, new object[] { path });

    [Test]
    public void ExactProjectSceneKeepsDirectoriesAndSpaces()
    {
        Assert.AreEqual("Assets/Piers/North Pier.unity", ProjectAsset(Application.dataPath + "/Piers/North Pier.unity"));
    }

    [TestCase("-other/File.unity")]
    [TestCase("/../Packages/File.unity")]
    [TestCase("/Folder/../File.unity")]
    [TestCase("/File.unity.meta")]
    [TestCase("/.hidden/File.unity")]
    [TestCase("/File.prefab")]
    [TestCase("/.unity")]
    [TestCase("//File.unity")]
    [TestCase("/Folder/ File.unity")]
    public void RejectsOutsideOrAmbiguousPickerResults(string suffix)
    {
        Assert.IsNull(ProjectAsset(Application.dataPath + suffix));
    }

    [Test]
    public void RefusesCallerRelativePathsAndForeignProjects()
    {
        Assert.IsNull(ProjectAsset("Assets/North Pier.unity"));
        Assert.IsNull(ProjectAsset(Application.dataPath + "-other/Assets/North Pier.unity"));
        Assert.IsNull(ProjectAsset(""));
        Assert.IsNull(ProjectAsset(null));
    }

    [TestCase(false, true, "cancelled", 0)]
    [TestCase(true, false, "stale", 0)]
    [TestCase(true, true, "opened", 1)]
    public void PromptsOnceAndRequiresFreshConsent(bool consent, bool same, string expected, int writes)
    {
        int prompts = 0, validations = 0, replacements = 0;
        Func<bool> ask = () => { prompts++; return consent; };
        Func<bool> valid = () => { validations++; return same; };
        Func<string> replace = () => { replacements++; return "opened"; };
        var result = documents.GetMethod("WithConsent", Internal).Invoke(null, new object[] { ask, valid, replace });
        Assert.AreEqual(expected, result);
        Assert.AreEqual(1, prompts);
        Assert.AreEqual(consent ? 1 : 0, validations);
        Assert.AreEqual(writes, replacements);
    }
    [Test]
    public void SaveAsKeepsAnotherLoadedSceneDirtyAndRejectsChangedSelectionAndExistingPath()
    {
        if (!File.Exists(".mags-disposable") || !File.Exists("Assets/Editor/PierLab.cs"))
            Assert.Ignore("Disposable North Pier only.");
        var active = SceneManager.GetActiveScene();
        Assert.IsTrue(active.IsValid() && active.isLoaded && string.IsNullOrEmpty(active.path) &&
            !EditorSceneManager.IsPreviewScene(active) && SceneManager.sceneCount == 1 &&
            !EditorApplication.isPlayingOrWillChangePlaymode && PrefabStageUtility.GetCurrentPrefabStage() == null);
        var suffix = Guid.NewGuid().ToString("N");
        var activePath = $"Assets/Active-{suffix}.unity";
        var selectedPath = $"Assets/Selected-{suffix}.unity";
        var destination = $"Assets/Saved As-{suffix}.unity";
        var selection = Selection.objects;
        Scene secondary = default;
        try
        {
            Assert.IsTrue(EditorSceneManager.SaveScene(active, activePath));
            secondary = EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Additive);
            var lantern = new GameObject("Lantern");
            if (lantern.scene != secondary) SceneManager.MoveGameObjectToScene(lantern, secondary);
            Assert.IsTrue(EditorSceneManager.SaveScene(secondary, selectedPath));
            if (SceneManager.GetActiveScene() != active)
                Assert.IsTrue(EditorSceneManager.SetActiveScene(active));
            var activeFile = File.ReadAllBytes(activePath);
            var selectedFile = File.ReadAllBytes(selectedPath);
            Assert.IsTrue(EditorSceneManager.MarkSceneDirty(active));
            Assert.IsTrue(EditorSceneManager.MarkSceneDirty(secondary));
            Selection.activeGameObject = lantern;

            var bridge = documents.Assembly.GetType("Studio.AgentBridge.Bridge");
            var epoch = (string)bridge.GetProperty("Epoch", Internal).GetValue(null);
            JObject Request() => new JObject {
                ["action"]="saveAs", ["sceneDocuments"]=1, ["saveAsScope"]=1,
                ["expectedEpoch"]=epoch, ["editorEpoch"]=epoch,
                ["documentScene"]=selectedPath, ["activeScene"]=activePath, ["revision"]=2, ["treeRevision"]=3,
                ["sceneSet"]=(string)documents.GetMethod("Scope", Internal).Invoke(null, null),
                ["issuedMs"]=DateTimeOffset.UtcNow.ToUnixTimeMilliseconds(),
            };
            object Submit(JObject args, Func<string, string> choose) =>
                documents.GetMethod("SaveAs", Internal)
                    .Invoke(null, new object[] {args, (Func<long>)(() => 2), (Func<long>)(() => 3), choose});
            void Refuse(string reason, Func<string, string> choose)
            {
                var error = Assert.Throws<TargetInvocationException>(() => Submit(Request(), choose));
                Assert.AreEqual(reason, error.InnerException?.Message);
                Assert.IsFalse(File.Exists(destination));
                Assert.AreEqual(selectedPath, secondary.path);
            }

            var stale = Request();
            stale["sceneSet"] = new string('0', 32);
            Assert.Throws<TargetInvocationException>(() => Submit(stale,
                _ => throw new Exception("Stale scope opened the chooser")));
            Refuse("Save cancelled", _ => "");
            Refuse("Choose an unused path in Assets for Save As", _ => activePath);
            Refuse("Scene changed before Save As", _ => {
                Selection.activeGameObject = null;
                return destination;
            });
            Selection.activeGameObject = lantern;
            Assert.AreEqual(destination, Submit(Request(), _ => destination));
            Assert.AreEqual(destination, secondary.path);
            Assert.AreEqual(active, SceneManager.GetActiveScene());
            Assert.IsTrue(active.isDirty);
            Assert.IsFalse(secondary.isDirty);
            Assert.AreSame(lantern, Selection.activeGameObject);
            CollectionAssert.AreEqual(activeFile, File.ReadAllBytes(activePath));
            CollectionAssert.AreEqual(selectedFile, File.ReadAllBytes(selectedPath));
            Assert.IsTrue(File.Exists(destination));
        }
        finally
        {
            Selection.objects = selection;
            if (secondary.IsValid() && secondary.isLoaded) EditorSceneManager.CloseScene(secondary, true);
            if (active.IsValid() && active.path == activePath)
            {
                EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Additive);
                EditorSceneManager.CloseScene(active, true);
            }
            foreach (var fixture in new[] {destination, selectedPath, activePath})
                if (File.Exists(fixture)) Assert.IsTrue(AssetDatabase.DeleteAsset(fixture));
        }
    }

}
