using System;
using System.Linq;
using System.Reflection;
using Newtonsoft.Json.Linq;
using NUnit.Framework;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

public sealed class PreviewGroupComponentsTests
{
    static JObject Compare(params GameObject[] selected)
    {
        var type = AppDomain.CurrentDomain.GetAssemblies()
            .Select(a => a.GetType("Studio.AgentBridge.EditorSelectionGroup"))
            .First(t => t != null);
        var method = type.GetMethod("CompareComponents", BindingFlags.Static | BindingFlags.NonPublic);
        Assert.NotNull(method);
        return (JObject)method.Invoke(null, new object[] { selected });
    }

    static GameObject In(Scene scene, string name)
    {
        var go = new GameObject(name);
        SceneManager.MoveGameObjectToScene(go, scene);
        return go;
    }

    [Test]
    public void GroupComparisonPreservesMultiplicityPartialTypesVisibilityAndEnabledState()
    {
        var active = SceneManager.GetActiveScene();
        bool dirty = active.isDirty;
        var selection = Selection.objects;
        var preview = EditorSceneManager.NewPreviewScene();
        try
        {
            var first = In(preview, "Twin");
            var second = In(preview, "Twin");
            var a = first.AddComponent<BoxCollider>();
            var b = first.AddComponent<BoxCollider>();
            var c = second.AddComponent<BoxCollider>();
            b.enabled = false;
            var hidden = second.AddComponent<BoxCollider>();
            hidden.hideFlags = HideFlags.HideInInspector;
            first.AddComponent<Light>();

            var result = Compare(first, second);
            Assert.AreEqual(false, (bool)result["limited"]);
            Assert.AreEqual(0, (int)result["missingSlots"]);
            var colliders = result["types"].Single(row => (string)row["type"] == typeof(BoxCollider).FullName);
            Assert.AreEqual(2, (int)colliders["objects"]);
            Assert.AreEqual(1, (int)colliders["min"]);
            Assert.AreEqual(2, (int)colliders["max"]);
            Assert.AreEqual(3, (int)colliders["total"]);
            Assert.AreEqual(2, (int)colliders["enabled"]);
            Assert.AreEqual(1, (int)colliders["disabled"]);
            var light = result["types"].Single(row => (string)row["type"] == typeof(Light).FullName);
            Assert.AreEqual(1, (int)light["objects"]);
            Assert.AreEqual(0, (int)light["min"]);
            Assert.AreEqual(1, (int)light["max"]);

            c.enabled = false;
            var refreshed = Compare(first, second)["types"]
                .Single(row => (string)row["type"] == typeof(BoxCollider).FullName);
            Assert.AreEqual(1, (int)refreshed["enabled"]);
            Assert.AreEqual(2, (int)refreshed["disabled"]);
            Assert.IsTrue(a.enabled && !b.enabled && !c.enabled && hidden.enabled);
            Assert.AreEqual(HideFlags.HideInInspector, hidden.hideFlags);
            CollectionAssert.AreEqual(selection, Selection.objects);
            Assert.AreEqual(dirty, active.isDirty);
        }
        finally
        {
            EditorSceneManager.ClosePreviewScene(preview);
        }
    }

    [Test]
    public void ComponentBudgetRefusesPartialResults()
    {
        var preview = EditorSceneManager.NewPreviewScene();
        try
        {
            var first = In(preview, "First");
            var second = In(preview, "Second");
            for (int i = 0; i < 384; i++) first.AddComponent<BoxCollider>();
            var result = Compare(first, second);
            Assert.AreEqual(true, (bool)result["limited"]);
            Assert.IsNull(result["types"]);
        }
        finally
        {
            EditorSceneManager.ClosePreviewScene(preview);
        }
    }
}
