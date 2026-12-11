using System.Collections;
using Game.Starter.SaveSlots;
using Game.Starter.Settings;
using Game.Starter.UI;
using UnityEngine;
using UnityEngine.UIElements;

namespace Game.Starter.Pause
{
    /// <summary>
    /// Pause menu (Esc / Start): Resume, Settings, Save, Load, Main menu, Quit — gamepad
    /// navigable, labels from the <c>UI</c> string table (<c>pause.*</c>). Pausing freezes
    /// time (<c>Time.timeScale = 0</c>), pauses audio (<c>AudioListener.pause</c>; mark UI
    /// sounds with <c>AudioSource.ignoreListenerPause</c>), disables gameplay input and frees
    /// the cursor. It replaces the core kit's simple PauseMenu (which it switches off).
    /// Esc / B inside a sub-screen (settings, save slots) goes back one screen.
    /// </summary>
    [DisallowMultipleComponent]
    public sealed class GamePauseMenu : MonoBehaviour, IUiScreen
    {
        [Tooltip("Scene for \"Main menu\" (empty hides the button).")]
        [SerializeField] string mainMenuScene = "";
        [SerializeField] bool allowSave = true;
        [SerializeField] bool lockCursorWhenPlaying = true;
        [SerializeField] int sortingOrder = 250;

        public static GamePauseMenu Instance { get; private set; }
        public static bool IsPaused { get; private set; }

        public static event System.Action<bool> PausedChanged;

        UIDocument _doc;
        StyleSheet _style;
        VisualElement _root;
        bool _built;
        bool _opening;

        public bool IsOpen => ScreenHost.IsVisible(_root);

        [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.SubsystemRegistration)]
        static void ResetStatics()
        {
            Instance = null;
            IsPaused = false;
            PausedChanged = null;
        }

        void Awake()
        {
            Instance = this;
            _doc = ScreenHost.Create(gameObject, sortingOrder);
            _style = Resources.Load<StyleSheet>("StarterGamePause");
            PauseMenu simple = Object.FindAnyObjectByType<PauseMenu>();
            if (simple != null)
            {
                Debug.LogWarning("[Pause] the core PauseMenu is in the scene too — disabling it (GamePauseMenu replaces it)", simple);
                simple.enabled = false;
            }
        }

        void OnEnable() => _built = false;

        void OnDestroy()
        {
            if (Instance == this) Instance = null;
            if (IsPaused) ApplyPause(false);
            UiStack.Remove(this);
        }

        void Start()
        {
            Build();
            if (lockCursorWhenPlaying && !IsPaused) SetCursor(false);
        }

        void Update()
        {
            if (!_built) Build();
            if (!StarterInput.PausePressed || SceneLoader.IsLoading || _opening) return;
            if (Time.frameCount - UiStack.LastChangeFrame <= 1) return; // a UI cancel already handled this press
            if (!IsPaused) SetPaused(true);
            else if (UiStack.Top == (IUiScreen)this) SetPaused(false);
            else UiStack.Back(); // in settings / save slots: one screen back
        }

        public void SetPaused(bool paused)
        {
            if (paused == IsPaused) return;
            if (paused)
            {
                ApplyPause(true);
                StartCoroutine(OpenAfterThumbnail());
            }
            else
            {
                UiStack.Clear();
                ApplyPause(false);
            }
        }

        IEnumerator OpenAfterThumbnail()
        {
            // grab the game frame for the next save's thumbnail before the menu covers it
            _opening = true;
            if (allowSave) SaveSlotsScreen.CaptureThumbnail(this);
            yield return new WaitForEndOfFrame();
            yield return null;
            _opening = false;
            if (IsPaused) UiStack.Push(this);
        }

        void ApplyPause(bool paused)
        {
            IsPaused = paused;
            Time.timeScale = paused ? 0f : 1f;
            AudioListener.pause = paused;
            StarterInput.Enabled = !paused;
            if (lockCursorWhenPlaying) SetCursor(paused);
            if (!paused) SettingsStore.Save();
            PausedChanged?.Invoke(paused);
        }

        static void SetCursor(bool free)
        {
            // fully qualified: UnityEngine.UIElements also has a Cursor type
            UnityEngine.Cursor.lockState = free ? CursorLockMode.None : CursorLockMode.Locked;
            UnityEngine.Cursor.visible = free;
        }

        public void Show()
        {
            if (!_built) Build();
            ScreenHost.SetVisible(_root, true);
            ScreenHost.FocusFirst(_root);
        }

        public void Hide() => ScreenHost.SetVisible(_root, false);

        void Build()
        {
            if (_doc == null || _doc.rootVisualElement == null) return;
            bool wasOpen = IsOpen;
            _root = ScreenHost.BuildRoot(_doc, "pause-root", _style);
            VisualElement panel = ScreenHost.Panel(_root, UiText.Get("pause.title", "Paused"));
            panel.AddToClassList("pause-panel");
            ScreenHost.AddButton(panel, UiText.Get("pause.resume", "Resume"), () => SetPaused(false), "studio-primary");
            if (SettingsMenu.Instance != null)
                ScreenHost.AddButton(panel, UiText.Get("pause.settings", "Settings"), () => SettingsMenu.Instance.Open());
            if (allowSave && SaveSlotsScreen.Instance != null)
            {
                ScreenHost.AddButton(panel, UiText.Get("pause.save", "Save game"), SaveSlotsScreen.OpenForSave);
                ScreenHost.AddButton(panel, UiText.Get("pause.load", "Load game"), SaveSlotsScreen.OpenForLoad);
            }
            if (!string.IsNullOrEmpty(mainMenuScene))
            {
                ScreenHost.AddButton(panel, UiText.Get("pause.main_menu", "Main menu"), () =>
                {
                    SetPaused(false);
                    SceneLoader.Load(mainMenuScene);
                });
            }
            ScreenHost.AddButton(panel, UiText.Get("pause.quit", "Quit game"), Quit, "studio-danger");
            ScreenHost.AddLabel(panel, UiText.Get("pause.hint", "Esc / Start to resume"), "studio-hint");
            // no cancel handler here: Esc / Start (the pause input) resumes, B inside sub-screens goes back
            _built = true;
            if (wasOpen) Show();
        }

        static void Quit()
        {
#if UNITY_EDITOR
            UnityEditor.EditorApplication.isPlaying = false;
#else
            Application.Quit();
#endif
        }
    }
}
