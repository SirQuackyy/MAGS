using System;
using System.Linq;
using System.Reflection;
using NUnit.Framework;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

public class PreviewInspectorTests
{
    [TestCase(typeof(Light), "UniversalAdditionalLightData")]
    [TestCase(typeof(Camera), "UniversalAdditionalCameraData")]
    public void UnpreparedUrpSelectionDoesNotInstallComponents(Type component, string dataName)
    {
        var assemblies = AppDomain.CurrentDomain.GetAssemblies();
        var type = assemblies.Select(a => a.GetType("Studio.AgentBridge.EditorObjects")).First(t => t != null);
        var data = assemblies.Select(a => a.GetType("UnityEngine.Rendering.Universal." + dataName)).First(t => t != null);
        var inspect = type.GetMethod("Inspectable", BindingFlags.Static | BindingFlags.NonPublic);
        Assert.That(inspect, Is.Not.Null);
        var active = SceneManager.GetActiveScene();
        var dirty = active.isDirty;
        var selected = Selection.activeObject;
        var preview = EditorSceneManager.NewPreviewScene();
        try
        {
            var go = new GameObject("Unprepared fixture", component);
            SceneManager.MoveGameObjectToScene(go, preview);
            var undo = Undo.GetCurrentGroup();
            var exception = Assert.Throws<TargetInvocationException>(() => inspect.Invoke(null, new object[] { go }));
            StringAssert.Contains("in Unity first", exception.InnerException.Message);
            Assert.That(go.GetComponent(data), Is.Null);
            Assert.That(Selection.activeObject, Is.EqualTo(selected));
            Assert.That(Undo.GetCurrentGroup(), Is.EqualTo(undo));
            go.AddComponent(data);
            Assert.That(inspect.Invoke(null, new object[] { go }), Is.EqualTo(go));
        }
        finally
        {
            EditorSceneManager.ClosePreviewScene(preview);
        }
        Assert.That(active.isDirty, Is.EqualTo(dirty));
    }
}
