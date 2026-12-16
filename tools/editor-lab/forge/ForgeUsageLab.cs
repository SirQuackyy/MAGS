// Opt-in test fixture. Never install in a game or in the bridge package.
using System;
using System.IO;
using System.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

[InitializeOnLoad]
static class ForgeUsageLab
{
    const string Trigger = "Library/mags-forge-create-links";
    const string Folder = "Assets/Usage Lab";
    const string Result = "Library/mags-forge-links-result";
    static ForgeUsageLab()
    {
        if (File.Exists(".mags-disposable") && !Application.isBatchMode)
            EditorApplication.update += Create;
    }

    static void Create()
    {
        if (!File.Exists(Trigger) || !File.Exists(".mags-disposable") ||
            !File.Exists(".git/mags-allow-forge") || !File.Exists("Library/allow-forge-check") ||
            EditorApplication.isCompiling || EditorApplication.isUpdating ||
            EditorApplication.isPlayingOrWillChangePlaymode) return;
        var scene = SceneManager.GetActiveScene();
        if (scene.path != "Assets/North Pier.unity" || scene.isDirty || SceneManager.sceneCount!=1) return;
        File.Delete(Trigger);
        try
        {
            if (Directory.Exists(Folder) || File.Exists(Folder+".meta")) throw new Exception("Occupied fixture");
            var target = Directory.GetFiles("Assets/_Project/Art/Models/forge", "00Forgeimpact-*.glb").Single().Replace('\\','/');
            var model = AssetDatabase.LoadAssetAtPath<GameObject>(target);
            if (!model) throw new Exception("Check GLB importer");
            var mesh = model.GetComponentsInChildren<MeshFilter>(true).First(f=>f.sharedMesh).sharedMesh;
            if (AssetDatabase.GetAssetPath(mesh)!=target) throw new Exception("Unexpected mesh owner");
            if (string.IsNullOrEmpty(AssetDatabase.CreateFolder("Assets","Usage Lab"))) throw new Exception("No fixture folder");
            var temp=EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Additive);
            try
            {
                var go = new GameObject("Lantern mount",typeof(MeshFilter));
                SceneManager.MoveGameObjectToScene(go,temp);
                go.GetComponent<MeshFilter>().sharedMesh=mesh;
                foreach (var name in new[]{"Beacon","Lantern mount","Pier rail"})
                {
                    string path=Folder+"/"+name+".prefab";
                    if (!PrefabUtility.SaveAsPrefabAsset(go,path)) throw new Exception("No prefab");
                }
                if (!EditorSceneManager.SaveScene(temp,Folder+"/Harbour display.unity")) throw new Exception("No scene");
            }
            finally { EditorSceneManager.CloseScene(temp,true); }
            var direct = AssetDatabase.GetAllAssetPaths().Where(p=>p.StartsWith(Folder+"/") &&
                AssetDatabase.GetDependencies(p,false).Contains(target)).OrderBy(p=>p).ToArray();
            if (direct.Length!=4 || scene.isDirty) throw new Exception("Unexpected saved references");
            File.WriteAllLines(Result,direct);
        }
        catch (Exception e) { File.WriteAllText(Result,"FAILED "+e.GetType().Name+" "+e.Message); }
    }
}
