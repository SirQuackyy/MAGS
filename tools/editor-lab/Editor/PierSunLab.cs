using System;
using System.IO;
using System.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

// Only installed by tools/editor-lab/create.py, never part of the bridge.
// Seed a fresh sealed North Pier fixture, reopen it and check both instances.
public static class PierSunLab
{
    const string North = "Assets/North Pier.unity";
    const string Prefab = "Assets/Evening sun.prefab";

    public static void Create()
    {
        const string flag = ".mags-sun-instance";
        if (Application.isBatchMode || EditorApplication.isPlayingOrWillChangePlaymode ||
            Application.unityVersion != "6000.5.10f1" || new DirectoryInfo(Application.dataPath).Parent?.Name != "Lab" ||
            !File.Exists(".mags-disposable") || new FileInfo(".mags-disposable").Length != 0 ||
            !File.Exists(flag) || File.ReadAllText(flag) != "linked-instance-v1" ||
            !File.Exists("Assets/Editor/PierLab.cs") || !File.Exists("Assets/PierWalk.cs") ||
            Directory.Exists(".git") || File.Exists(".git") ||
            (File.GetAttributes("Assets") & FileAttributes.ReparsePoint) != 0 ||
            new[] { North, Prefab, "Assets/Harbour.unity", "Assets/Lantern.prefab", "Assets/PierRenderer.asset",
                "Assets/PierPipeline.asset", "Assets/Oak.mat", "Assets/Iron.mat", "Assets/Amber.mat",
                "Assets/Water.mat" }.Any(p => File.Exists(p) || File.Exists(p + ".meta")))
            throw new InvalidOperationException("Requires a new, empty, sealed North Pier sun lab.");
        PierLab.Create();
        var original = SceneManager.GetActiveScene();
        var other = SceneManager.GetSceneByPath("Assets/Harbour.unity");
        if (original.path != North || original.isDirty || !other.isLoaded || other.isDirty ||
            SceneManager.sceneCount != 2 || !EditorSceneManager.CloseScene(other, true))
            throw new InvalidOperationException("Unexpected fixture layout.");
        var go = original.GetRootGameObjects().Single(o => o.name == "Evening sun");
        var sun = go.GetComponent<Light>();
        sun.intensity = 1.125f;
        sun.bounceIntensity = .75f;
        var source = PrefabUtility.SaveAsPrefabAssetAndConnect(go, Prefab, InteractionMode.AutomatedAction, out var saved);
        if (!source || !saved) throw new InvalidOperationException("Could not seed fixture asset.");
        sun = go.GetComponent<Light>();
        sun.intensity = 1.7f;
        sun.bounceIntensity = .4375f;
        PrefabUtility.RecordPrefabInstancePropertyModifications(sun);
        var twin = (GameObject)PrefabUtility.InstantiatePrefab(source, original);
        twin.name = "Reserve sun";
        twin.GetComponent<Light>().enabled = false;
        PrefabUtility.RecordPrefabInstancePropertyModifications(twin);
        PrefabUtility.RecordPrefabInstancePropertyModifications(twin.GetComponent<Light>());
        RenderSettings.sun = sun;
        EditorSceneManager.MarkSceneDirty(original);
        if (!EditorSceneManager.SaveScene(original)) throw new InvalidOperationException("Could not save fixture.");
        var scene = EditorSceneManager.OpenScene(North, OpenSceneMode.Single);
        var selected = scene.GetRootGameObjects().Single(o => o.name == "Evening sun").GetComponent<Light>();
        var otherSun = scene.GetRootGameObjects().Single(o => o.name == "Reserve sun").GetComponent<Light>();
        var asset = AssetDatabase.LoadAssetAtPath<GameObject>(Prefab).GetComponent<Light>();
        if (scene.isDirty || RenderSettings.sun != selected ||
            PrefabUtility.GetCorrespondingObjectFromSource(selected) != asset ||
            PrefabUtility.GetCorrespondingObjectFromSource(otherSun) != asset ||
            selected.intensity != 1.7f || selected.bounceIntensity != .4375f || !selected.enabled ||
            otherSun.enabled || otherSun.intensity != 1.125f || otherSun.bounceIntensity != .75f ||
            asset.intensity != 1.125f || asset.bounceIntensity != .75f || !asset.enabled)
            throw new InvalidOperationException("Did not reopen the expected linked scene and source.");
        using var so = new SerializedObject(selected);
        if (!so.FindProperty("m_Intensity").prefabOverride || !so.FindProperty("m_BounceIntensity").prefabOverride)
            throw new InvalidOperationException("Both initial light overrides are required.");
        Debug.Log("MAGS_LINKED_SUN_READY");
    }
}
