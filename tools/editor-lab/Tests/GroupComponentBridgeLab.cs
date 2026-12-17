using System;
using System.Diagnostics;
using System.IO;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

public static class GroupComponentBridgeLab
{
    const string ScenePath = "Assets/Group Inspector.unity";

    public static void Open()
    {
        string root = Path.GetFullPath(Path.Combine(Application.dataPath, ".."));
        string marker = Path.Combine(root, ".mags-group-component-live");
        if (!Application.isBatchMode || !File.Exists(marker)
            || !File.Exists(Path.Combine(root, ".mags-disposable"))
            || File.Exists(Path.Combine(root, ScenePath)))
            throw new InvalidOperationException("Use a fresh, marked Inspector lab in batch mode.");
        string nonce = File.ReadAllText(marker);
        if (nonce.Length != 32) throw new InvalidOperationException("Invalid Inspector lab nonce.");
        var scene = EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);
        var first = new GameObject("Lantern A");
        first.AddComponent<BoxCollider>();
        first.AddComponent<BoxCollider>().enabled = false;
        first.AddComponent<AudioSource>().playOnAwake = false;
        var second = new GameObject("Lantern B");
        second.transform.localPosition = Vector3.right;
        second.AddComponent<BoxCollider>();
        if (!EditorSceneManager.SaveScene(scene, ScenePath))
            throw new InvalidOperationException("Could not save the disposable scene.");
        Selection.objects = new UnityEngine.Object[] { first, second };
        if (Selection.count != 2 || !Selection.Contains(first) || !Selection.Contains(second) || scene.isDirty)
            throw new InvalidOperationException("The fixture selection did not settle.");
        string ready = Path.Combine(root, "Library/MagsGroupReady");
        string stop = Path.Combine(root, "Library/MagsGroupStop");
        File.WriteAllText(ready, nonce + ":" + Process.GetCurrentProcess().Id);
        double deadline = EditorApplication.timeSinceStartup + 130;
        void Tick()
        {
            if (File.Exists(stop) && File.ReadAllText(stop) == nonce)
            {
                EditorApplication.update -= Tick;
                EditorApplication.Exit(scene.isDirty ? 4 : 0);
            }
            else if (EditorApplication.timeSinceStartup >= deadline)
            {
                EditorApplication.update -= Tick;
                EditorApplication.Exit(5);
            }
        }
        EditorApplication.update += Tick;
    }
}
