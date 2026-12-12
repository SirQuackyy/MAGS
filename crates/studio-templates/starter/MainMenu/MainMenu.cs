using System;
using Game.Starter.SaveSlots;
using Game.Starter.Settings;
using Game.Starter.UI;
using UnityEngine;
using UnityEngine.Events;
using UnityEngine.UIElements;

namespace Game.Starter.Menus
{
    /// <summary>
    /// Title screen: New game, Continue (newest save), Load, Settings, Credits, Quit — gamepad
    /// navigable, labels from the <c>UI</c> string table (<c>menu.*</c>). Put it in your menu
    /// scene with the SettingsMenu and SaveSlotsScreen (system_kit_hookup adds all three).
    /// Credits: a <c>creditsScene</c>, your own <see cref="onCredits"/> handler, or the text
    /// asset <c>Resources/Credits</c> (the studio's licence audit can generate it) shown in a
    /// scrolling panel.
    /// </summary>
    [DisallowMultipleComponent]
    public sealed class MainMenu : MonoBehaviour, IUiScreen
    {
        [Tooltip("Scene loaded by New game.")]
        [SerializeField] string firstScene = "";
        [Tooltip("Optional credits scene (else onCredits, else Resources/Credits text).")]
        [SerializeField] string creditsScene = "";
        [SerializeField] UnityEvent onCredits = new UnityEvent();
        [SerializeField] string titleOverride = "";
        [SerializeField] int sortingOrder = 200;

        /// <summary>New game pressed (before the first scene loads): reset your game state here.</summary>
        public static event Action NewGameRequested;

        UIDocument _doc;
        StyleSheet _style;
        VisualElement _root;
        VisualElement _credits;
        bool _built;

        public bool IsOpen => ScreenHost.IsVisible(_root);

        [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.SubsystemRegistration)]
        static void ResetStatics()
        {
            NewGameRequested = null;
        }

        void Awake()
        {
            _doc = ScreenHost.Create(gameObject, sortingOrder);
            _style = Resources.Load<StyleSheet>("StarterMainMenu");
        }

        void OnEnable() => _built = false;

        void OnDestroy() => UiStack.Remove(this);

        void Start()
        {
            Time.timeScale = 1f;
            AudioListener.pause = false;
            UnityEngine.Cursor.lockState = CursorLockMode.None;
            UnityEngine.Cursor.visible = true;
            Build();
            UiStack.Clear();
            UiStack.Push(this);
        }

        void Update()
        {
            if (!_built)
            {
                bool open = UiStack.Top == (IUiScreen)this;
                Build();
                if (open) Show();
            }
        }

        public void Show()
        {
            if (!_built) Build();
            Rebuild();
            ScreenHost.SetVisible(_root, true);
            ScreenHost.FocusFirst(_root);
        }

        public void Hide() => ScreenHost.SetVisible(_root, false);

        void Build()
        {
            if (_doc == null || _doc.rootVisualElement == null) return;
            _root = ScreenHost.BuildRoot(_doc, "mainmenu-root", _style);
            _root.AddToClassList("mainmenu-root");
            _built = true;
        }

        void Rebuild()
        {
            _root.Clear();
            var column = new VisualElement();
            column.AddToClassList("mainmenu-column");
            _root.Add(column);
            string title = string.IsNullOrEmpty(titleOverride) ? Application.productName : titleOverride;
            ScreenHost.AddLabel(column, title, "mainmenu-title");
            string newest = SaveSlotsScreen.NewestSlot();
            if (newest != null)
                ScreenHost.AddButton(column, UiText.Get("menu.continue", "Continue"), () => SaveSlotsScreen.LoadSlot(newest), "studio-primary");
            ScreenHost.AddButton(column, UiText.Get("menu.new_game", "New game"), NewGame, newest == null ? "studio-primary" : null);
            if (SaveSlotsScreen.Instance != null && newest != null)
                ScreenHost.AddButton(column, UiText.Get("menu.load", "Load game"), SaveSlotsScreen.OpenForLoad);
            if (SettingsMenu.Instance != null)
                ScreenHost.AddButton(column, UiText.Get("menu.settings", "Settings"), () => SettingsMenu.Instance.Open());
            ScreenHost.AddButton(column, UiText.Get("menu.credits", "Credits"), ShowCredits);
            ScreenHost.AddButton(column, UiText.Get("menu.quit", "Quit"), Quit, "studio-danger");
            ScreenHost.AddLabel(_root, "v" + Application.version, "mainmenu-version");
        }

        void NewGame()
        {
            NewGameRequested?.Invoke();
            if (string.IsNullOrEmpty(firstScene))
            {
                Debug.LogWarning("[MainMenu] set firstScene to the scene New game should load");
                return;
            }
            UiStack.Clear();
            SceneLoader.Load(firstScene);
        }

        void ShowCredits()
        {
            if (!string.IsNullOrEmpty(creditsScene))
            {
                UiStack.Clear();
                SceneLoader.Load(creditsScene);
                return;
            }
            if (onCredits != null && onCredits.GetPersistentEventCount() > 0)
            {
                onCredits.Invoke();
                return;
            }
            TextAsset text = Resources.Load<TextAsset>("Credits");
            _credits = new VisualElement();
            _credits.AddToClassList("studio-modal");
            VisualElement panel = ScreenHost.Panel(_credits, UiText.Get("menu.credits", "Credits"));
            panel.AddToClassList("mainmenu-credits");
            var scroll = new ScrollView();
            scroll.AddToClassList("mainmenu-credits-scroll");
            ScreenHost.AddLabel(scroll, text != null ? text.text : UiText.Get("menu.no_credits", "Add a Resources/Credits text file (the studio's licence audit can write one)."), "studio-label");
            panel.Add(scroll);
            Button back = ScreenHost.AddButton(panel, UiText.Get("ui.back", "Back"), CloseCredits, "studio-primary");
            ScreenHost.OnCancel(_credits, CloseCredits);
            _root.Add(_credits);
            back.Focus();
        }

        void CloseCredits()
        {
            if (_credits == null) return;
            _credits.RemoveFromHierarchy();
            _credits = null;
            ScreenHost.FocusFirst(_root);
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
