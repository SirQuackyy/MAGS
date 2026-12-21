using System;
using System.IO;
using System.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;

// Only copied to a new private North Pier clone by the lab operator.
public static class MagsOrderLab
{
    const string Pier = "Assets/North Pier.unity";
    const string Harbour = "Assets/Harbour.unity";
    const string Disabled = "Assets/MagsDisabled.unity";

    public static void Prepare()
    {
        if (Application.isBatchMode || !File.Exists(".mags-disposable") ||
            !File.Exists(".mags-snap-geometry") || !File.Exists(".mags-build-order") ||
            !File.Exists("Assets/Editor/PierLab.cs") || Application.unityVersion != "6000.5.10f1" ||
            !File.Exists(Pier) || !File.Exists(Harbour) || File.Exists(Disabled) ||
            Directory.Exists(".git") || File.Exists(".git") || File.Exists("Library/MagsOrderReady") ||
            Path.GetFileName(Directory.GetParent(Application.dataPath).FullName) != "Lab" ||
            UnityEditor.Build.Profile.BuildProfile.GetActiveBuildProfile() != null)
            throw new InvalidOperationException("A fresh North Pier lab with the shared scene list is required.");
        for (int i=0; i<EditorSceneManager.sceneCount; i++)
            if (EditorSceneManager.GetSceneAt(i).isDirty) throw new InvalidOperationException("Open scene is dirty.");
        var scene = EditorSceneManager.OpenScene(Pier, OpenSceneMode.Single);
        if (!scene.IsValid() || scene.isDirty || !AssetDatabase.CopyAsset(Harbour, Disabled))
            throw new InvalidOperationException("Could not prepare scene order.");
        EditorBuildSettings.scenes = new[] { new EditorBuildSettingsScene(Pier,true),
            new EditorBuildSettingsScene(Disabled,false), new EditorBuildSettingsScene(Harbour,true) };
        if (!EditorBuildSettings.scenes.Select(x => x.path).SequenceEqual(new[] { Pier, Disabled, Harbour }))
            throw new InvalidOperationException("Unity did not accept the required order.");
        File.WriteAllText("Library/MagsOrderReady", System.Diagnostics.Process.GetCurrentProcess().Id.ToString());
    }
}
