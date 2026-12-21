using System;
using System.IO;
using System.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.Rendering.Universal;
using UnityEngine.SceneManagement;

// Explicit -executeMethod in a new create.py lab only. The ordinary North Pier
// fixture stays untouched. Attach the reference before its first save.
public static class PierReferenceLab
{
    const string North = "Assets/North Pier.unity";
    const string Harbour = "Assets/Harbour.unity";

    static void Check(Scene scene, bool seed)
    {
        var roots = scene.GetRootGameObjects();
        var camera = roots.Single(o => o.name == "Main Camera").GetComponent<UniversalAdditionalCameraData>();
        var pier = roots.Single(o => o.name == "Pier");
        var twins = pier.transform.Cast<Transform>().Where(t => t.name == "Pier Lantern").ToArray();
        if (!camera || twins.Length != 2 || twins[0].localPosition.x <= 0 || twins[1].localPosition.x >= 0)
            throw new InvalidOperationException("Expected two ordered North Pier lanterns.");
        using var data = new SerializedObject(camera);
        using var field = data.FindProperty("m_VolumeTrigger");
        if (field == null || field.propertyType != SerializedPropertyType.ObjectReference)
            throw new InvalidOperationException("Expected URP Volume Trigger.");
        if (seed)
        {
            if (field.objectReferenceValue) throw new InvalidOperationException("Trigger already set.");
            field.objectReferenceValue = twins[1];
            if (!data.ApplyModifiedPropertiesWithoutUndo())
                throw new InvalidOperationException("Failed to prepare the referenced lantern.");
        }
        if (field.objectReferenceValue != twins[1])
            throw new InvalidOperationException("Wrong persisted lantern transform.");
    }

    public static void Create()
    {
        if (Application.isBatchMode || EditorApplication.isPlayingOrWillChangePlaymode ||
            Application.unityVersion != "6000.5.10f1" || new DirectoryInfo(Application.dataPath).Parent?.Name != "Lab" ||
            !File.Exists(".mags-disposable") || !File.Exists(".mags-reference-find") ||
            !File.Exists("Assets/Editor/PierLab.cs") || !File.Exists("Assets/PierWalk.cs") ||
            Directory.Exists(".git") || File.Exists(".git") ||
            (File.GetAttributes("Assets") & FileAttributes.ReparsePoint) != 0 ||
            new[] { North, Harbour, "Assets/Lantern.prefab", "Assets/PierRenderer.asset",
                "Assets/PierPipeline.asset", "Assets/Oak.mat", "Assets/Iron.mat", "Assets/Amber.mat",
                "Assets/Water.mat" }.Any(p => File.Exists(p) || File.Exists(p + ".meta")))
            throw new InvalidOperationException("Requires a new, empty and explicitly marked Find lab.");
        bool seeded = false;
        void Prepare(Scene scene, string path)
        {
            if (seeded || Path.GetFullPath(path) != Path.GetFullPath(North)) return;
            if (scene != SceneManager.GetActiveScene() || File.Exists(North))
                throw new InvalidOperationException("Only the first North Pier save can be prepared.");
            Check(scene, true);
            seeded = true;
        }
        EditorSceneManager.sceneSaving += Prepare;
        try { PierLab.Create(); }
        finally { EditorSceneManager.sceneSaving -= Prepare; }
        var active = SceneManager.GetActiveScene();
        var other = SceneManager.GetSceneByPath(Harbour);
        if (!seeded || active.path != North || active.isDirty || !other.isLoaded || other.isDirty ||
            SceneManager.sceneCount != 2)
            throw new InvalidOperationException("Unconfirmed clean fixture. No reopen.");
        // Verify that the native serialized reference survives an actual reopen.
        var reopened = EditorSceneManager.OpenScene(North, OpenSceneMode.Single);
        EditorSceneManager.OpenScene(Harbour, OpenSceneMode.Additive);
        Check(reopened, false);
        if (reopened.isDirty || SceneManager.GetActiveScene() != reopened)
            throw new InvalidOperationException("Reopened scene is not clean and active.");
        Debug.Log("MAGS_REFERENCE_READY second-lantern");
    }
}
