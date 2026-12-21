using System.IO;
using UnityEngine;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine.SceneManagement;

[InitializeOnLoad]
static class ReviewEvidence {
    static ReviewEvidence() {
        if (!Application.isBatchMode && File.Exists(".mags-disposable"))
            EditorApplication.update += Check;
    }
    static void Check() {
        const string input = "Library/check-scene-menu";
        const string scene = "Assets/North Pier.unity";
        if (EditorApplication.isCompiling || EditorApplication.isUpdating ||
            EditorApplication.isPlayingOrWillChangePlaymode ||
            !File.Exists(input) || !File.Exists(".mags-disposable")) return;
        var active = SceneManager.GetActiveScene();
        if (active.path != scene || SceneManager.sceneCount != 1) return;
        string cmd = File.ReadAllText(input).Trim();
        File.Delete(input);
        bool ok = false;
        if ((cmd == "Undo" || cmd == "Redo") && Selection.activeGameObject != null &&
            Selection.activeGameObject.name == "Pier Lantern" && Selection.activeGameObject.scene == active) {
            ok = EditorApplication.ExecuteMenuItem("Edit/" + cmd);
        } else if (cmd=="Reopen" && !active.isDirty) {
            ok = EditorSceneManager.OpenScene(scene).isLoaded;
        }
        File.WriteAllText("Library/scene-menu-result",cmd+":"+ok);
    }
}
