using System;
using System.Linq;
using System.Reflection;
using NUnit.Framework;
using UnityEngine;

// Pure parser and consent tests. No scene replacement, save or native dialog.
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
}
