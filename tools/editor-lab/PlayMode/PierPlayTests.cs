#if UNITY_EDITOR
using System.Collections;
using System.IO;
using System.Linq;
using NUnit.Framework;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.InputSystem;
using UnityEngine.InputSystem.LowLevel;
using UnityEngine.SceneManagement;
using UnityEngine.TestTools;

// Test Runner owns this additive copy. Do not start an Editor or touch a
// native device. This exercises fixture input, not a physical controller.
public class PierPlayTests
{
    const string Path = "Assets/North Pier.unity";
    Scene scene;
    bool background;
    Gamepad pad;
    Keyboard keyboard;
    InputSettings originalSettings;
    InputSettings batchSettings;
    GameObject player;

    [UnitySetUp]
    public IEnumerator Load()
    {
        Assert.IsTrue(File.Exists(".mags-disposable"));
        background=Application.runInBackground;
        Assert.IsTrue(Application.isPlaying);
        Assert.IsFalse(SceneManager.GetSceneByPath(Path).isLoaded);
        yield return EditorSceneManager.LoadSceneAsyncInPlayMode(Path,new LoadSceneParameters(LoadSceneMode.Additive));
        scene=SceneManager.GetSceneByPath(Path);
        player=scene.GetRootGameObjects().Single(g=>g.name=="Player");
        Assert.IsNotNull(player.GetComponent("PierWalk"));
    }

    [UnityTest]
    public IEnumerator VirtualKeyboardReleases()
    {
        // A batch Editor has no focused Game view. Give only this virtual
        // keyboard test an in-memory routing policy and restore it in teardown.
        // Interactive runs must continue to exercise the actual focus policy.
        if (Application.isBatchMode)
        {
            originalSettings = InputSystem.settings;
            batchSettings = Object.Instantiate(originalSettings);
            batchSettings.hideFlags = HideFlags.HideAndDontSave;
            batchSettings.editorInputBehaviorInPlayMode = InputSettings.EditorInputBehaviorInPlayMode.AllDeviceInputAlwaysGoesToGameView;
            batchSettings.backgroundBehavior = InputSettings.BackgroundBehavior.IgnoreFocus;
            InputSystem.settings = batchSettings;
        }
        keyboard=InputSystem.AddDevice<Keyboard>("PierLab keyboard");
        float origin=player.transform.position.z;
        InputSystem.QueueStateEvent(keyboard,new KeyboardState(Key.W));
        yield return new WaitForSeconds(.35f);
        Assert.Greater(player.transform.position.z,origin+.25f);
        InputSystem.QueueStateEvent(keyboard,new KeyboardState());
        yield return new WaitForSeconds(.15f);
        float stopped=player.transform.position.z;
        yield return new WaitForSeconds(.25f);
        Assert.IsFalse(keyboard.wKey.isPressed);
        Assert.AreEqual(stopped,player.transform.position.z,.001f);
    }

    [UnityTest]
    public IEnumerator VirtualGamepadMovesAndReleases()
    {
        pad=InputSystem.AddDevice<Gamepad>("PierLab gamepad");
        float origin=player.transform.position.z;
        InputSystem.QueueStateEvent(pad,new GamepadState { leftStick=Vector2.up });
        yield return new WaitForSeconds(.35f);
        Assert.Greater(player.transform.position.z,origin+.25f);
        InputSystem.QueueStateEvent(pad,new GamepadState());
        yield return new WaitForSeconds(.15f);
        float stopped=player.transform.position.z;
        yield return new WaitForSeconds(.25f);
        Assert.AreEqual(stopped,player.transform.position.z,.001f);
    }

    [UnityTearDown]
    public IEnumerator Cleanup()
    {
        try
        {
            if (keyboard!=null && keyboard.added) InputSystem.RemoveDevice(keyboard);
        }
        finally
        {
            if (originalSettings != null)
            {
                InputSystem.settings = originalSettings;
                Object.Destroy(batchSettings);
                originalSettings = null;
                batchSettings = null;
            }
        }
        if (pad!=null && pad.added) InputSystem.RemoveDevice(pad);
        if (scene.IsValid() && scene.isLoaded) yield return SceneManager.UnloadSceneAsync(scene);
        Application.runInBackground=background;
    }
}
#endif
