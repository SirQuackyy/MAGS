// Opt in by adding this file to the disposable Pier.Tests Editor assembly.
// No active pipeline changes, camera edits, persistent objects or scene saves.
using System;
using System.IO;
using System.Linq;
using System.Reflection;
using NUnit.Framework;
using UnityEditor;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.SceneManagement;

public sealed class LightingRendererTests
{
    static Type Find(string name) => AppDomain.CurrentDomain.GetAssemblies()
        .Select(a => a.GetType(name)).Single(t => t != null);

    [Test]
    public void PostDataUsesCameraRendererOrActualDefaultWithoutEditingEither()
    {
        if (!File.Exists(".mags-disposable") || !File.Exists("Assets/Editor/PierLab.cs"))
            Assert.Ignore("Disposable North Pier fixture only.");
        var original = GraphicsSettings.currentRenderPipeline;
        var scene = SceneManager.GetActiveScene();
        var selection = Selection.objects;
        bool dirty = scene.isDirty;
        int undo = Undo.GetCurrentGroup();
        const string urp = "UnityEngine.Rendering.Universal.";
        var method = Find("Studio.AgentBridge.LightingCommands").GetMethod(
            "ReadRendererPostData", BindingFlags.Static | BindingFlags.NonPublic);
        Assert.NotNull(method);
        var created = new System.Collections.Generic.List<ScriptableObject>();
        ScriptableObject Scratch(string name)
        {
            var obj = ScriptableObject.CreateInstance(Find(urp + name));
            created.Add(obj);
            obj.hideFlags = HideFlags.HideAndDontSave;
            Assert.IsFalse(EditorUtility.IsPersistent(obj));
            return obj;
        }

        try
        {
            var pipeline = Scratch("UniversalRenderPipelineAsset");
            var missing = Scratch("UniversalRendererData");
            var assigned = Scratch("UniversalRendererData");
            var resource = Scratch("PostProcessData");
            var field = assigned.GetType().GetField("postProcessData");
            Assert.NotNull(field);
            field.SetValue(missing, null);
            field.SetValue(assigned, resource);
            // The overrides exist only in this pending SerializedObject. Never
            // apply the modified properties or set an active pipeline.
            using var input = new SerializedObject(pipeline);
            var list = input.FindProperty("m_RendererDataList");
            list.arraySize = 3;
            list.GetArrayElementAtIndex(0).objectReferenceValue = missing;
            list.GetArrayElementAtIndex(1).objectReferenceValue = assigned;
            list.GetArrayElementAtIndex(2).objectReferenceValue = null;
            var main = input.FindProperty("m_DefaultRendererIndex");
            main.intValue = 1;
            string Read(int i) => (string)method.Invoke(null, new object[] { input, i });
            Assert.AreEqual("assigned", Read(-1));
            Assert.AreEqual("missing", Read(0));
            Assert.AreEqual("assigned", Read(1));
            Assert.AreEqual("assigned", Read(2));
            Assert.AreEqual("assigned", Read(100));
            Assert.AreEqual("unknown", Read(-2));
            main.intValue = 0;
            Assert.AreEqual("missing", Read(-1));
            Assert.AreEqual("missing", Read(2));
            main.intValue = 99;
            Assert.AreEqual("unknown", Read(-1));
            var tile = assigned.GetType().GetField("m_TileOnlyMode", BindingFlags.Instance | BindingFlags.NonPublic);
            Assert.NotNull(tile, "Expected the Unity 6000.5 URP 17.5 fixture");
            tile.SetValue(assigned, true);
            Assert.AreEqual("tileOnly", Read(1));
            Assert.IsNull(field.GetValue(missing));
            Assert.AreSame(resource, field.GetValue(assigned));
            Assert.AreEqual(99, main.intValue);
        }
        finally
        {
            foreach (var obj in created) if (obj) UnityEngine.Object.DestroyImmediate(obj);
            Assert.AreEqual(original, GraphicsSettings.currentRenderPipeline);
            Assert.AreEqual(scene, SceneManager.GetActiveScene());
            Assert.AreEqual(dirty, scene.isDirty);
            Assert.AreEqual(undo, Undo.GetCurrentGroup());
            CollectionAssert.AreEqual(selection, Selection.objects);
        }
    }
}
