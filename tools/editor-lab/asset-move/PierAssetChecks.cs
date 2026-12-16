// Opt-in observer for the disposable Pier lab only. Never part of AgentBridge.
using System;
using System.IO;
using System.Linq;
using UnityEditor;
using UnityEngine;
using UnityEngine.SceneManagement;

[InitializeOnLoad]
static class PierAssetChecks
{
    const string Original = "Assets/Amber.mat";
    const string Destination = "Assets/Lighting/Pier Glow.mat";
    const string Request = "Library/fixture-asset-check";
    const string Result = "Library/fixture-asset-result";

    static PierAssetChecks()
    {
        if (File.Exists(".mags-disposable") && !Application.isBatchMode)
            EditorApplication.update += Check;
    }

    static void Check()
    {
        if (!File.Exists(Request) || !File.Exists(".mags-disposable") ||
            EditorApplication.isCompiling || EditorApplication.isUpdating ||
            EditorApplication.isPlayingOrWillChangePlaymode) return;
        var scene = SceneManager.GetActiveScene();
        if (scene.path != "Assets/North Pier.unity" || scene.isDirty) return;
        string action = File.ReadAllText(Request).Trim();
        File.Delete(Request);
        if (action == "finish")
        {
            for (int i=0; i<SceneManager.sceneCount; i++)
                if (SceneManager.GetSceneAt(i).isDirty) return;
            EditorApplication.Exit(0);
            return;
        }
        if (action == "folder" && !AssetDatabase.IsValidFolder("Assets/Lighting"))
            AssetDatabase.CreateFolder("Assets", "Lighting");
        if (action == "save-fixture" && File.Exists(Original))
            AssetDatabase.SaveAssetIfDirty(AssetDatabase.LoadAssetAtPath<Material>(Original));
        if (action == "replace" && File.Exists(Destination) && !File.Exists(Original))
            AssetDatabase.CopyAsset("Assets/Iron.mat", Original);
        if (action == "aside" && File.Exists(Destination) && File.Exists(Original))
            Move(Original, AssetDatabase.GenerateUniqueAssetPath("Assets/Lighting/Spare.mat"));
        if (action == "external" && !File.Exists(Original) && File.Exists(Destination))
            Move(Destination, Original);

        var prefab = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Lantern.prefab");
        string path = AssetDatabase.GetAssetPath(prefab.GetComponent<Renderer>().sharedMaterial);
        int count = GameObject.Find("Pier").GetComponentsInChildren<Renderer>().Count(r =>
            r.name == "Pier Lantern" && AssetDatabase.GetAssetPath(r.sharedMaterial) == path);
        File.WriteAllText(Result+".tmp", string.Join("|", path, AssetDatabase.AssetPathToGUID(path),
            count.ToString(), scene.isDirty.ToString(), scene.path,
            AssetDatabase.AssetPathToGUID(Original, AssetPathToGUIDOptions.OnlyExistingAssets)));
        File.Move(Result+".tmp",Result);
    }

    static void Move(string from, string to)
    {
        string error = AssetDatabase.MoveAsset(from, to);
        if (error.Length != 0) throw new InvalidOperationException(error);
    }
}
