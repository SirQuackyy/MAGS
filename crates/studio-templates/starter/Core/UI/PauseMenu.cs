using UnityEngine;
using UnityEngine.UIElements;

namespace Game.Starter
{
    /// <summary>
    /// UI Toolkit pause menu (Esc / Start): Resume, Master/Music/Effects volume sliders bound to
    /// <see cref="AudioManager"/>, Quit. Uses Resources/StarterPauseMenu.uxml + .uss when present
    /// (edit them in UI Builder) and builds the same layout in code otherwise. Pausing sets
    /// Time.timeScale = 0 and releases the cursor; gameplay scripts can check <see cref="IsPaused"/>.
    /// </summary>
    [DisallowMultipleComponent]
    public sealed class PauseMenu : MonoBehaviour
    {
        [SerializeField] VisualTreeAsset layout = null;
        [SerializeField] StyleSheet style = null;
        [Tooltip("Leave empty to create a scale-with-screen-size PanelSettings at run time.")]
        [SerializeField] PanelSettings panelSettings = null;
        [SerializeField] bool lockCursorWhenPlaying = true;
        [SerializeField] int sortingOrder = 100;

        public static bool IsPaused { get; private set; }

        UIDocument _document;
        VisualElement _root;
        bool _bound;

        [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.SubsystemRegistration)]
        static void ResetStatics()
        {
            IsPaused = false;
        }

        void Awake()
        {
            if (layout == null) layout = Resources.Load<VisualTreeAsset>("StarterPauseMenu");
            if (style == null) style = Resources.Load<StyleSheet>("StarterPauseMenu");
            _document = GetComponent<UIDocument>();
            if (_document == null) _document = gameObject.AddComponent<UIDocument>();
            if (_document.panelSettings == null)
            {
                if (panelSettings == null)
                {
                    panelSettings = ScriptableObject.CreateInstance<PanelSettings>();
                    panelSettings.scaleMode = PanelScaleMode.ScaleWithScreenSize;
                    panelSettings.referenceResolution = new Vector2Int(1920, 1080);
                }
                _document.panelSettings = panelSettings;
            }
            _document.sortingOrder = sortingOrder;
            if (layout != null && _document.visualTreeAsset == null) _document.visualTreeAsset = layout;
        }

        void OnEnable()
        {
            _bound = false; // UIDocument rebuilds its tree when re-enabled
        }

        void Start()
        {
            AudioManager.EnsureExists();
            Bind();
            SetPaused(false);
        }

        void Bind()
        {
            if (_bound || _document == null) return;
            VisualElement docRoot = _document.rootVisualElement;
            if (docRoot == null) return;
            if (layout == null || docRoot.Q("pause-root") == null) BuildInCode(docRoot);
            if (style != null && !docRoot.styleSheets.Contains(style)) docRoot.styleSheets.Add(style);
            _root = docRoot.Q("pause-root");
            BindSlider(docRoot.Q<Slider>("master"), AudioManager.Channel.Master);
            BindSlider(docRoot.Q<Slider>("music"), AudioManager.Channel.Music);
            BindSlider(docRoot.Q<Slider>("sfx"), AudioManager.Channel.Sfx);
            Button resume = docRoot.Q<Button>("resume");
            if (resume != null) resume.clicked += () => SetPaused(false);
            Button quit = docRoot.Q<Button>("quit");
            if (quit != null) quit.clicked += Quit;
            _bound = true;
            Show(IsPaused);
        }

        static void BindSlider(Slider slider, AudioManager.Channel channel)
        {
            if (slider == null) return;
            AudioManager audio = AudioManager.EnsureExists();
            slider.lowValue = 0f;
            slider.highValue = 1f;
            slider.SetValueWithoutNotify(audio.GetVolume(channel));
            slider.RegisterValueChangedCallback(evt =>
            {
                AudioManager a = AudioManager.Instance;
                if (a != null) a.SetVolume(channel, evt.newValue);
            });
        }

        /// <summary>Same structure as StarterPauseMenu.uxml, for projects without the asset.</summary>
        static void BuildInCode(VisualElement docRoot)
        {
            var root = new VisualElement { name = "pause-root" };
            root.AddToClassList("pause-root");
            root.style.position = Position.Absolute;
            root.style.left = 0;
            root.style.top = 0;
            root.style.right = 0;
            root.style.bottom = 0;
            root.style.alignItems = Align.Center;
            root.style.justifyContent = Justify.Center;
            root.style.backgroundColor = new Color(0f, 0f, 0f, 0.6f);

            var panel = new VisualElement { name = "pause-panel" };
            panel.AddToClassList("pause-panel");
            panel.style.width = 520;
            panel.style.paddingLeft = 32;
            panel.style.paddingRight = 32;
            panel.style.paddingTop = 24;
            panel.style.paddingBottom = 24;
            panel.style.backgroundColor = new Color(0.12f, 0.13f, 0.16f, 0.95f);

            var title = new Label("Paused");
            title.AddToClassList("pause-title");
            title.style.fontSize = 36;
            title.style.unityTextAlign = TextAnchor.MiddleCenter;
            title.style.marginBottom = 16;
            title.style.color = Color.white;
            panel.Add(title);
            panel.Add(new Slider("Master", 0f, 1f) { name = "master" });
            panel.Add(new Slider("Music", 0f, 1f) { name = "music" });
            panel.Add(new Slider("Effects", 0f, 1f) { name = "sfx" });
            panel.Add(new Button { name = "resume", text = "Resume" });
            panel.Add(new Button { name = "quit", text = "Quit" });
            root.Add(panel);
            docRoot.Add(root);
        }

        void Update()
        {
            if (!_bound) Bind();
            if (StarterInput.PausePressed && !SceneLoader.IsLoading) SetPaused(!IsPaused);
        }

        public void SetPaused(bool paused)
        {
            IsPaused = paused;
            Time.timeScale = paused ? 0f : 1f;
            StarterInput.Enabled = !paused;
            if (lockCursorWhenPlaying)
            {
                // fully qualified: UnityEngine.UIElements also has a Cursor type
                UnityEngine.Cursor.lockState = paused ? CursorLockMode.None : CursorLockMode.Locked;
                UnityEngine.Cursor.visible = paused;
            }
            Show(paused);
            if (!paused && AudioManager.Instance != null) AudioManager.Instance.SaveSettings();
        }

        void Show(bool visible)
        {
            if (_root != null) _root.style.display = visible ? DisplayStyle.Flex : DisplayStyle.None;
        }

        void OnDestroy()
        {
            if (IsPaused)
            {
                Time.timeScale = 1f;
                IsPaused = false;
                StarterInput.Enabled = true;
            }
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
