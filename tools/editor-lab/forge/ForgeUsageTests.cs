// Install only in the marked EditMode lab after ForgeUsageLab created its four fixtures.
using System.IO;
using System.Linq;
using NUnit.Framework;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

public class ForgeUsageTests
{
    [Test]
    public void ReferencesStillResolveToTheImportedMesh()
    {
        Assert.IsTrue(File.Exists(".mags-disposable"));
        var path = Directory.GetFiles("Assets/_Project/Art/Models/forge", "00Forgeimpact-*.glb")
            .Single().Replace('\\', '/');
        var model = AssetDatabase.LoadAssetAtPath<GameObject>(path);
        var mesh = model.GetComponentsInChildren<MeshFilter>(true).Single().sharedMesh;
        Assert.IsNotNull(mesh);
        Assert.AreEqual(path, AssetDatabase.GetAssetPath(mesh));
        var original = SceneManager.GetActiveScene();
        bool dirty = original.isDirty;
        foreach (string name in new[] { "Beacon", "Lantern mount", "Pier rail" })
        {
            var prefab = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Usage Lab/" + name + ".prefab");
            Assert.AreEqual(mesh, prefab.GetComponent<MeshFilter>().sharedMesh, name);
        }
        const string scenePath = "Assets/Usage Lab/Harbour display.unity";
        Assert.IsFalse(SceneManager.GetSceneByPath(scenePath).isLoaded);
        var scene = EditorSceneManager.OpenScene(scenePath, OpenSceneMode.Additive);
        try
        {
            var filter = scene.GetRootGameObjects().Single().GetComponent<MeshFilter>();
            Assert.AreEqual(mesh, filter.sharedMesh);
        }
        finally { EditorSceneManager.CloseScene(scene, true); }
        Assert.AreEqual(original, SceneManager.GetActiveScene());
        Assert.AreEqual(dirty, original.isDirty);
    }
}
