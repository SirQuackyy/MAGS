using System;
using System.IO;
using System.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

// Optional creation-time variant only. Seed one known Board before its first
// save, so the subsequent attached Inspector replay never writes to the scene.
public static class PierNestedLab
{
    const string North = "Assets/North Pier.unity";
    const string Marker = ".mags-nested-materials";

    static void Check(Scene scene, bool seed)
    {
        var deck = scene.GetRootGameObjects().Single(o => o.name == "Planks").transform;
        if (deck.childCount != 24 || deck.Cast<Transform>().Any(t => t.name != "Board"))
            throw new InvalidOperationException("Expected the original North Pier deck.");
        var renderer = deck.GetChild(0).GetComponents<MeshRenderer>().Single();
        var oak = AssetDatabase.LoadAssetAtPath<Material>("Assets/Oak.mat");
        var iron = AssetDatabase.LoadAssetAtPath<Material>("Assets/Iron.mat");
        if (!oak || !iron || oak == iron) throw new InvalidOperationException("Missing fixture materials.");
        var materials = Enumerable.Repeat(oak, 24).Concat(new[] { iron }).ToArray();
        if (seed)
        {
            if (renderer.sharedMaterials.Single() != oak) throw new InvalidOperationException("Unexpected board.");
            renderer.sharedMaterials = materials;
        }
        if (!renderer.sharedMaterials.SequenceEqual(materials))
            throw new InvalidOperationException("Saved material slot order changed.");
    }

    public static void Create()
    {
        if (Application.isBatchMode || EditorApplication.isPlayingOrWillChangePlaymode ||
            Application.unityVersion != "6000.5.10f1" || new DirectoryInfo(Application.dataPath).Parent?.Name != "Lab" ||
            !File.Exists(".mags-disposable") || !File.Exists(Marker) || File.ReadAllText(Marker) != "board-materials-v1" ||
            !File.Exists("Assets/Editor/PierLab.cs") || !File.Exists("Assets/PierWalk.cs") ||
            Directory.Exists(".git") || File.Exists(".git") ||
            new[] { "Assets", Marker, ".mags-disposable" }.Any(p => (File.GetAttributes(p) & FileAttributes.ReparsePoint) != 0) ||
            new[] { North, "Assets/Harbour.unity", "Assets/Lantern.prefab", "Assets/PierRenderer.asset",
                "Assets/PierPipeline.asset", "Assets/Oak.mat", "Assets/Iron.mat", "Assets/Amber.mat",
                "Assets/Water.mat" }.Any(p => File.Exists(p) || File.Exists(p + ".meta")))
            throw new InvalidOperationException("Use a fresh empty marked Inspector lab.");
        bool seeded = false;
        void Prepare(Scene scene, string path)
        {
            if (seeded || Path.GetFullPath(path) != Path.GetFullPath(North)) return;
            if (scene != SceneManager.GetActiveScene() || File.Exists(North))
                throw new InvalidOperationException("Only the first save may seed the fixture.");
            Check(scene, true);
            seeded = true;
        }
        EditorSceneManager.sceneSaving += Prepare;
        try { PierLab.Create(); }
        finally { EditorSceneManager.sceneSaving -= Prepare; }
        var active = SceneManager.GetActiveScene();
        var other = SceneManager.GetSceneByPath("Assets/Harbour.unity");
        if (!seeded || active.path != North || active.isDirty || !other.isLoaded || other.isDirty ||
            SceneManager.sceneCount != 2) throw new InvalidOperationException("Unconfirmed clean fixture.");
        var reopened = EditorSceneManager.OpenScene(North, OpenSceneMode.Single);
        EditorSceneManager.OpenScene("Assets/Harbour.unity", OpenSceneMode.Additive);
        Check(reopened, false);
        if (reopened.isDirty || SceneManager.GetActiveScene() != reopened)
            throw new InvalidOperationException("Reopened board is not clean and active.");
        Debug.Log("MAGS_NESTED_READY 25");
    }
}
