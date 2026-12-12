using System;
using System.Collections.Generic;
using Game.Starter.UI;
using UnityEngine;
using UnityEngine.Audio;
using UnityEngine.UIElements;
#if STARTER_INPUT_SYSTEM
using Game.Starter.Accessibility;
#endif

namespace Game.Starter.Settings
{
    /// <summary>
    /// UI Toolkit settings menu with Graphics / Audio / Controls / Gameplay / Accessibility tabs.
    /// Changes apply live (<see cref="SettingsStore.Apply"/>) and are saved when the menu
    /// closes. Open it from your own UI with <see cref="Open"/> (the pause and main menu kits
    /// do). Gamepad: d-pad / stick to move, A to change, B to go back. Labels are keys in the
    /// <c>UI</c> string table (<c>settings.*</c>).
    /// </summary>
    [DisallowMultipleComponent]
    public sealed class SettingsMenu : MonoBehaviour, IUiScreen
    {
        [Tooltip("Optional mixer: exposed parameters below receive the volumes in dB.")]
        [SerializeField] AudioMixer mixer = null;
        [SerializeField] string masterParameter = "MasterVolume";
        [SerializeField] string musicParameter = "MusicVolume";
        [SerializeField] string effectsParameter = "SfxVolume";
        [SerializeField] string voiceParameter = "VoiceVolume";
#if STARTER_INPUT_SYSTEM
        [Tooltip("Controls tab: the accessibility kit's rebinding screen (found in the scene when empty).")]
        [SerializeField] RebindingScreen rebinding = null;
#endif
        [SerializeField] int sortingOrder = 300;
        [SerializeField] bool openOnStart = false;

        public static SettingsMenu Instance { get; private set; }

        /// <summary>Raised after the menu closed (settings saved).</summary>
        public static event Action Closed;

        static readonly string[] TabIds = { "graphics", "audio", "controls", "gameplay", "accessibility" };
        static readonly string[] TabNames = { "Graphics", "Audio", "Controls", "Gameplay", "Accessibility" };
        static readonly int[] FpsCaps = { 0, 30, 60, 90, 120, 144, 240 };
        static readonly FullScreenMode[] WindowModes = { FullScreenMode.ExclusiveFullScreen, FullScreenMode.FullScreenWindow, FullScreenMode.Windowed };

        UIDocument _doc;
        StyleSheet _style;
        VisualElement _root;
        VisualElement _tabs;
        ScrollView _content;
        GameSettings _edit;
        int _tab;
        bool _built;
        bool _waitingForRebind;

        public bool IsOpen => ScreenHost.IsVisible(_root);

        [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.SubsystemRegistration)]
        static void ResetStatics()
        {
            Instance = null;
            Closed = null;
        }

        void Awake()
        {
            Instance = this;
            _doc = ScreenHost.Create(gameObject, sortingOrder);
            _style = Resources.Load<StyleSheet>("StarterSettingsMenu");
            SettingsApplier.Mixer = mixer;
            SettingsApplier.MasterParam = masterParameter;
            SettingsApplier.MusicParam = musicParameter;
            SettingsApplier.SfxParam = effectsParameter;
            SettingsApplier.VoiceParam = voiceParameter;
            if (mixer != null) SettingsApplier.Apply(SettingsStore.Current);
        }

        void OnEnable()
        {
            _built = false; // UIDocument rebuilds its tree when re-enabled
            UiText.LanguageChanged += OnLanguageChanged;
        }

        void OnDisable()
        {
            UiText.LanguageChanged -= OnLanguageChanged;
        }

        void OnDestroy()
        {
            if (Instance == this) Instance = null;
            UiStack.Remove(this);
        }

        void Start()
        {
            Build();
            if (openOnStart) Open();
        }

        void Update()
        {
            if (!_built) Build();
#if STARTER_INPUT_SYSTEM
            if (_waitingForRebind && rebinding != null && !rebinding.IsOpen)
            {
                _waitingForRebind = false;
                if (UiStack.Top == (IUiScreen)this) Show();
            }
#endif
        }

        /// <summary>Open on top of whatever starter screen is showing.</summary>
        public void Open() => UiStack.Push(this);

        /// <summary>Save and close (back to the screen below, if any).</summary>
        public void Close()
        {
            SettingsStore.Save();
            if (UiStack.Top == (IUiScreen)this) UiStack.Back();
            else
            {
                Hide();
                UiStack.Remove(this);
            }
            Closed?.Invoke();
        }

        public void Show()
        {
            if (!_built) Build();
            _edit = SettingsStore.Current.Clone();
            RebuildTabs();
            RebuildContent();
            ScreenHost.SetVisible(_root, true);
            ScreenHost.FocusFirst(_root);
        }

        public void Hide() => ScreenHost.SetVisible(_root, false);

        void OnLanguageChanged()
        {
            if (!_built) return;
            bool open = IsOpen;
            Build();
            if (open) Show();
        }

        // ------------------------------------------------------------------ layout

        void Build()
        {
            if (_doc == null || _doc.rootVisualElement == null) return;
            _root = ScreenHost.BuildRoot(_doc, "settings-root", _style);
            VisualElement panel = ScreenHost.Panel(_root, UiText.Get("settings.title", "Settings"));
            panel.AddToClassList("settings-panel");
            _tabs = new VisualElement();
            _tabs.AddToClassList("studio-tabs");
            panel.Add(_tabs);
            _content = new ScrollView();
            _content.AddToClassList("settings-content");
            panel.Add(_content);
            var footer = new VisualElement();
            footer.AddToClassList("studio-row");
            footer.AddToClassList("settings-footer");
            ScreenHost.AddButton(footer, UiText.Get("settings.reset", "Reset to defaults"), ResetDefaults, "studio-danger");
            ScreenHost.AddButton(footer, UiText.Get("ui.back", "Back"), Close, "studio-primary");
            panel.Add(footer);
            ScreenHost.OnCancel(_root, Close);
            _built = true;
        }

        void RebuildTabs()
        {
            _tabs.Clear();
            for (int i = 0; i < TabIds.Length; i++)
            {
                int index = i;
                Button b = ScreenHost.AddButton(_tabs, UiText.Get("settings.tab." + TabIds[i], TabNames[i]), () =>
                {
                    _tab = index;
                    RebuildTabs();
                    RebuildContent();
                }, "studio-tab");
                if (i == _tab) b.AddToClassList("studio-selected");
            }
        }

        void RebuildContent()
        {
            _content.Clear();
            switch (TabIds[_tab])
            {
                case "graphics":
                    BuildGraphics();
                    break;
                case "audio":
                    BuildAudio();
                    break;
                case "controls":
                    BuildControls();
                    break;
                case "gameplay":
                    BuildGameplay();
                    break;
                default:
                    BuildAccessibility();
                    break;
            }
        }

        void Changed()
        {
            SettingsStore.Apply(_edit);
            _edit = SettingsStore.Current.Clone();
        }

        void ResetDefaults()
        {
            SettingsStore.ResetToDefaults();
            _edit = SettingsStore.Current.Clone();
            RebuildContent();
        }

        // ------------------------------------------------------------------ tabs

        void BuildGraphics()
        {
            var sizes = new List<Vector2Int>();
            foreach (Resolution r in Screen.resolutions)
            {
                var v = new Vector2Int(r.width, r.height);
                if (!sizes.Contains(v)) sizes.Add(v);
            }
            var current = new Vector2Int(_edit.resolutionWidth > 0 ? _edit.resolutionWidth : Screen.width, _edit.resolutionHeight > 0 ? _edit.resolutionHeight : Screen.height);
            if (!sizes.Contains(current)) sizes.Add(current);
            sizes.Sort((a, b) => a.x != b.x ? a.x.CompareTo(b.x) : a.y.CompareTo(b.y));
            var sizeNames = new List<string>();
            foreach (Vector2Int s in sizes) sizeNames.Add($"{s.x} × {s.y}");
            AddDropdown("settings.graphics.resolution", "Resolution", sizeNames, sizes.IndexOf(current), i =>
            {
                _edit.resolutionWidth = sizes[i].x;
                _edit.resolutionHeight = sizes[i].y;
            });
            var modes = new List<string>
            {
                UiText.Get("settings.graphics.fullscreen", "Fullscreen"),
                UiText.Get("settings.graphics.borderless", "Borderless window"),
                UiText.Get("settings.graphics.windowed", "Windowed"),
            };
            AddDropdown("settings.graphics.window_mode", "Window mode", modes, Mathf.Max(0, Array.IndexOf(WindowModes, _edit.windowMode)), i => _edit.windowMode = WindowModes[i]);
            AddToggle("settings.graphics.vsync", "V-Sync", _edit.vsync, v => _edit.vsync = v);
            var quality = new List<string>(QualitySettings.names);
            if (quality.Count > 0)
            {
                int q = _edit.qualityLevel >= 0 ? _edit.qualityLevel : QualitySettings.GetQualityLevel();
                AddDropdown("settings.graphics.quality", "Quality", quality, Mathf.Clamp(q, 0, quality.Count - 1), i => _edit.qualityLevel = i);
            }
            var caps = new List<string>();
            foreach (int c in FpsCaps) caps.Add(c == 0 ? UiText.Get("settings.graphics.unlimited", "Unlimited") : c.ToString());
            AddDropdown("settings.graphics.fps_cap", "Frame-rate cap", caps, Mathf.Max(0, Array.IndexOf(FpsCaps, _edit.fpsCap)), i => _edit.fpsCap = FpsCaps[i]);
            AddPercent("settings.graphics.render_scale", "Render scale", _edit.renderScale, 0.5f, 2f, v => _edit.renderScale = v);
        }

        void BuildAudio()
        {
            AddPercent("settings.audio.master", "Master volume", _edit.masterVolume, 0f, 1f, v => _edit.masterVolume = v);
            AddPercent("settings.audio.music", "Music", _edit.musicVolume, 0f, 1f, v => _edit.musicVolume = v);
            AddPercent("settings.audio.effects", "Effects", _edit.sfxVolume, 0f, 1f, v => _edit.sfxVolume = v);
            AddPercent("settings.audio.voice", "Voice", _edit.voiceVolume, 0f, 1f, v => _edit.voiceVolume = v);
        }

        void BuildControls()
        {
#if STARTER_INPUT_SYSTEM
            if (rebinding == null) rebinding = UnityEngine.Object.FindAnyObjectByType<RebindingScreen>();
            if (rebinding != null)
            {
                ScreenHost.AddButton(_content, UiText.Get("settings.controls.rebind", "Change key / button bindings…"), () =>
                {
                    _waitingForRebind = true;
                    Hide();
                    rebinding.SetOpen(true);
                });
            }
            else
            {
                ScreenHost.AddLabel(_content, UiText.Get("settings.controls.no_rebinding", "Add the accessibility kit's RebindingScreen to the scene to remap controls."), "studio-dim");
            }
#else
            ScreenHost.AddLabel(_content, UiText.Get("settings.controls.needs_input_system", "Remapping controls needs the Input System package."), "studio-dim");
#endif
            AddToggle("settings.controls.hold_to_toggle", "Hold buttons become toggles", _edit.holdToToggle, v => _edit.holdToToggle = v);
        }

        void BuildGameplay()
        {
            string[] codes = SettingsApplier.AvailableLanguages();
            if (codes.Length > 0)
            {
                var names = new List<string>();
                foreach (string c in codes) names.Add(SettingsApplier.LanguageName(c));
                AddDropdown("settings.gameplay.language", "Language", names, Mathf.Max(0, Array.IndexOf(codes, _edit.language)), i => _edit.language = codes[i]);
            }
            AddToggle("settings.gameplay.subtitles", "Subtitles", _edit.subtitles, v => _edit.subtitles = v);
            AddNumber("settings.gameplay.camera_sensitivity", "Camera sensitivity", _edit.cameraSensitivity, 0.1f, 5f, "0.0x", v => _edit.cameraSensitivity = v);
            AddToggle("settings.gameplay.invert_y", "Invert camera Y", _edit.invertY, v => _edit.invertY = v);
        }

        void BuildAccessibility()
        {
            AddPercent("settings.access.text_size", "Text & UI size", _edit.textScale, 0.75f, 2f, v => _edit.textScale = v);
            var modes = new List<string>
            {
                UiText.Get("settings.access.cb_none", "Off"),
                UiText.Get("settings.access.cb_protanopia", "Protanopia (red-weak)"),
                UiText.Get("settings.access.cb_deuteranopia", "Deuteranopia (green-weak)"),
                UiText.Get("settings.access.cb_tritanopia", "Tritanopia (blue-weak)"),
            };
            AddDropdown("settings.access.colorblind", "Colour-blind mode", modes, (int)_edit.colorblindMode, i => _edit.colorblindMode = (ColorblindMode)i);
            AddToggle("settings.access.reduce_flashing", "Reduce flashing", _edit.reduceFlashing, v => _edit.reduceFlashing = v);
            AddPercent("settings.access.screen_shake", "Screen shake", _edit.screenShake, 0f, 1f, v => _edit.screenShake = v);
            AddToggle("settings.access.hold_to_toggle", "Hold buttons become toggles", _edit.holdToToggle, v => _edit.holdToToggle = v);
        }

        // ------------------------------------------------------------------ controls

        void AddToggle(string key, string fallback, bool value, Action<bool> set)
        {
            var t = new Toggle(UiText.Get(key, fallback)) { value = value };
            t.AddToClassList("studio-field");
            t.RegisterValueChangedCallback(e =>
            {
                set(e.newValue);
                Changed();
            });
            _content.Add(t);
        }

        void AddDropdown(string key, string fallback, List<string> choices, int index, Action<int> set)
        {
            var d = new DropdownField(UiText.Get(key, fallback), choices, Mathf.Clamp(index, 0, Mathf.Max(0, choices.Count - 1)));
            d.AddToClassList("studio-field");
            d.RegisterValueChangedCallback(e =>
            {
                int i = choices.IndexOf(e.newValue);
                if (i < 0) return;
                set(i);
                Changed();
            });
            _content.Add(d);
        }

        void AddPercent(string key, string fallback, float value, float min, float max, Action<float> set)
        {
            AddNumber(key, fallback, value, min, max, "P0", set);
        }

        void AddNumber(string key, string fallback, float value, float min, float max, string format, Action<float> set)
        {
            var row = new VisualElement();
            row.AddToClassList("studio-row");
            var s = new Slider(UiText.Get(key, fallback), min, max) { value = Mathf.Clamp(value, min, max) };
            s.AddToClassList("studio-field");
            s.AddToClassList("settings-slider");
            var readout = new Label(Format(s.value, format));
            readout.AddToClassList("settings-value");
            s.RegisterValueChangedCallback(e =>
            {
                readout.text = Format(e.newValue, format);
                set(e.newValue);
                Changed();
            });
            row.Add(s);
            row.Add(readout);
            _content.Add(row);
        }

        static string Format(float v, string format) => format == "P0" ? Mathf.RoundToInt(v * 100f) + "%" : v.ToString(format == "0.0x" ? "0.0" : format) + (format == "0.0x" ? "×" : "");
    }
}
