#if STARTER_INPUT_SYSTEM
using System;
using UnityEngine;
using UnityEngine.InputSystem;
using UnityEngine.UIElements;

namespace Game.Starter.Accessibility
{
    /// <summary>
    /// UI Toolkit control-rebinding screen for an <see cref="InputActionAsset"/> (accessibility:
    /// players remap every control). Lists each binding per action map, rebinds interactively with
    /// <see cref="InputActionRebindingExtensions.PerformInteractiveRebinding"/> (Esc cancels), resets
    /// one binding or all, and persists overrides as JSON in PlayerPrefs
    /// (<c>SaveBindingOverridesAsJson</c> / <c>LoadBindingOverridesFromJson</c>). Overrides are loaded
    /// in Awake, so add this component to a scene loaded at startup even when the screen is hidden.
    /// Open it from your pause/settings menu with <see cref="SetOpen"/> or <see cref="Toggle"/>.
    /// </summary>
    [DisallowMultipleComponent]
    [AddComponentMenu("Starter/Accessibility/Rebinding Screen")]
    public sealed class RebindingScreen : MonoBehaviour
    {
        [SerializeField] InputActionAsset actions = null;
        [SerializeField] string playerPrefsKey = "input.bindingOverrides";
        [SerializeField] bool openOnStart = false;
        [Tooltip("Action maps not shown (the default UI map is navigation, not gameplay).")]
        [SerializeField] string[] hiddenMaps = { "UI" };
        [Tooltip("Leave empty to reuse another UIDocument's PanelSettings or create one at run time.")]
        [SerializeField] PanelSettings panelSettings = null;
        [SerializeField] int sortingOrder = 200;
        [SerializeField] int fontSize = 26;

        UIDocument _document;
        VisualElement _root;
        InputActionRebindingExtensions.RebindingOperation _operation;

        /// <summary>Raised after a binding changed (rebind, reset) and the overrides were saved.</summary>
        public event Action BindingsChanged;

        public InputActionAsset Actions
        {
            get => actions;
            set
            {
                actions = value;
                Load();
                Rebuild();
            }
        }

        public bool IsOpen => _root != null && _root.resolvedStyle.display == DisplayStyle.Flex;

        void Awake()
        {
            _document = GetComponent<UIDocument>();
            if (_document == null) _document = gameObject.AddComponent<UIDocument>();
            if (_document.panelSettings == null)
            {
                if (panelSettings == null)
                {
#if UNITY_6000_7_OR_NEWER
                    UIDocument[] others = FindObjectsByType<UIDocument>();
#else
                    UIDocument[] others = FindObjectsByType<UIDocument>(FindObjectsSortMode.None);
#endif
                    foreach (UIDocument other in others)
                    {
                        if (other != _document && other.panelSettings != null)
                        {
                            panelSettings = other.panelSettings;
                            break;
                        }
                    }
                }
                if (panelSettings == null)
                {
                    panelSettings = ScriptableObject.CreateInstance<PanelSettings>();
                    panelSettings.scaleMode = PanelScaleMode.ScaleWithScreenSize;
                    panelSettings.referenceResolution = new Vector2Int(1920, 1080);
                }
                _document.panelSettings = panelSettings;
            }
            _document.sortingOrder = sortingOrder;
            Load();
        }

        void OnEnable()
        {
            Rebuild();
            SetOpen(openOnStart);
        }

        void OnDisable()
        {
            CancelRebind();
        }

        public void SetOpen(bool open)
        {
            if (_root != null) _root.style.display = open ? DisplayStyle.Flex : DisplayStyle.None;
            if (!open) CancelRebind();
        }

        public void Toggle() => SetOpen(!IsOpen);

        /// <summary>Apply saved overrides (called automatically in Awake).</summary>
        public void Load()
        {
            if (actions == null) return;
            string json = PlayerPrefs.GetString(playerPrefsKey, string.Empty);
            if (!string.IsNullOrEmpty(json)) actions.LoadBindingOverridesFromJson(json);
        }

        public void Save()
        {
            if (actions == null) return;
            PlayerPrefs.SetString(playerPrefsKey, actions.SaveBindingOverridesAsJson());
            PlayerPrefs.Save();
            BindingsChanged?.Invoke();
        }

        public void ResetAll()
        {
            if (actions == null) return;
            CancelRebind();
            actions.RemoveAllBindingOverrides();
            Save();
            Rebuild();
        }

        void Rebuild()
        {
            if (_document == null) return;
            VisualElement docRoot = _document.rootVisualElement;
            if (docRoot == null) return;
            bool wasOpen = _root != null && _root.style.display == DisplayStyle.Flex;
            docRoot.Clear();

            _root = new VisualElement { name = "rebinding-screen" };
            _root.style.position = Position.Absolute;
            _root.style.left = 0;
            _root.style.top = 0;
            _root.style.right = 0;
            _root.style.bottom = 0;
            _root.style.backgroundColor = new Color(0.05f, 0.06f, 0.08f, 0.96f);
            _root.style.paddingLeft = 96;
            _root.style.paddingRight = 96;
            _root.style.paddingTop = 64;
            _root.style.paddingBottom = 48;
            _root.style.display = wasOpen ? DisplayStyle.Flex : DisplayStyle.None;

            _root.Add(MakeLabel("Controls", Mathf.RoundToInt(fontSize * 1.6f), true, Color.white));
            if (actions == null)
            {
                _root.Add(MakeLabel("No InputActionAsset assigned.", fontSize, false, new Color(1f, 0.75f, 0.4f)));
                docRoot.Add(_root);
                return;
            }

            var scroll = new ScrollView(ScrollViewMode.Vertical);
            scroll.style.flexGrow = 1;
            scroll.style.marginTop = 16;
            foreach (InputActionMap map in actions.actionMaps)
            {
                if (Array.IndexOf(hiddenMaps, map.name) >= 0) continue;
                Label header = MakeLabel(map.name, Mathf.RoundToInt(fontSize * 1.2f), true, new Color(0.62f, 0.78f, 1f));
                header.style.marginTop = 18;
                header.style.marginBottom = 6;
                scroll.Add(header);
                foreach (InputAction action in map.actions)
                {
                    for (int i = 0; i < action.bindings.Count; i++)
                    {
                        if (action.bindings[i].isComposite) continue; // parts are listed one by one
                        scroll.Add(MakeRow(action, i));
                    }
                }
            }
            _root.Add(scroll);

            var footer = new VisualElement();
            footer.style.flexDirection = FlexDirection.Row;
            footer.style.justifyContent = Justify.FlexEnd;
            footer.style.marginTop = 16;
            footer.Add(MakeButton("Reset all", ResetAll));
            footer.Add(MakeButton("Close", () => SetOpen(false)));
            _root.Add(footer);
            docRoot.Add(_root);
        }

        VisualElement MakeRow(InputAction action, int index)
        {
            InputBinding b = action.bindings[index];
            var row = new VisualElement();
            row.style.flexDirection = FlexDirection.Row;
            row.style.alignItems = Align.Center;
            row.style.marginBottom = 6;

            string name = b.isPartOfComposite ? action.name + " · " + b.name : action.name;
            Label title = MakeLabel(name, fontSize, false, new Color(0.95f, 0.95f, 0.95f));
            title.style.flexGrow = 1;
            Label device = MakeLabel(DeviceLabel(b), Mathf.RoundToInt(fontSize * 0.85f), false, new Color(0.72f, 0.76f, 0.82f));
            device.style.width = 260;

            Button bind = MakeButton(action.GetBindingDisplayString(index), null);
            bind.style.minWidth = 280;
            bind.clicked += () => StartRebind(action, index, bind);
            Button reset = MakeButton("Reset", () =>
            {
                CancelRebind();
                action.RemoveBindingOverride(index);
                Save();
                bind.text = action.GetBindingDisplayString(index);
            });

            row.Add(title);
            row.Add(device);
            row.Add(bind);
            row.Add(reset);
            return row;
        }

        static string DeviceLabel(InputBinding b)
        {
            string path = b.effectivePath ?? string.Empty;
            if (path.StartsWith("<Keyboard>", StringComparison.Ordinal) || path.StartsWith("<Mouse>", StringComparison.Ordinal)) return "Keyboard & Mouse";
            if (path.StartsWith("<Gamepad>", StringComparison.Ordinal) || path.StartsWith("<XInputController>", StringComparison.Ordinal) ||
                path.StartsWith("<DualShockGamepad>", StringComparison.Ordinal)) return "Gamepad";
            if (path.StartsWith("<Touchscreen>", StringComparison.Ordinal)) return "Touch";
            if (!string.IsNullOrEmpty(b.groups)) return b.groups.Trim(';').Replace(";", ", ");
            return "Any";
        }

        void StartRebind(InputAction action, int index, Button button)
        {
            CancelRebind();
            bool wasEnabled = action.enabled;
            action.Disable(); // an action must be disabled while it is rebound
            button.text = "Press a button…  (Esc cancels)";
            _operation = action.PerformInteractiveRebinding(index)
                .WithCancelingThrough("<Keyboard>/escape")
                .WithControlsExcluding("<Mouse>/position")
                .WithControlsExcluding("<Mouse>/delta")
                .WithControlsExcluding("<Pointer>/position")
                .OnMatchWaitForAnother(0.1f)
                .OnComplete(op => Finish(action, index, button, wasEnabled, true))
                .OnCancel(op => Finish(action, index, button, wasEnabled, false));
            _operation.Start();
        }

        void Finish(InputAction action, int index, Button button, bool wasEnabled, bool completed)
        {
            InputActionRebindingExtensions.RebindingOperation op = _operation;
            _operation = null;
            op?.Dispose();
            if (wasEnabled) action.Enable();
            if (completed) Save();
            button.text = action.GetBindingDisplayString(index);
        }

        void CancelRebind()
        {
            // OnCancel → Finish disposes the operation and restores the action.
            _operation?.Cancel();
        }

        Label MakeLabel(string text, int size, bool bold, Color color)
        {
            var l = new Label(text);
            l.style.fontSize = size;
            l.style.color = color;
            if (bold) l.style.unityFontStyleAndWeight = FontStyle.Bold;
            return l;
        }

        Button MakeButton(string text, Action onClick)
        {
            var b = new Button { text = text };
            if (onClick != null) b.clicked += onClick;
            b.style.fontSize = fontSize;
            b.style.color = Color.white;
            b.style.backgroundColor = new Color(0.18f, 0.21f, 0.27f);
            b.style.borderTopWidth = 0;
            b.style.borderBottomWidth = 0;
            b.style.borderLeftWidth = 0;
            b.style.borderRightWidth = 0;
            b.style.paddingLeft = 16;
            b.style.paddingRight = 16;
            b.style.paddingTop = 8;
            b.style.paddingBottom = 8;
            b.style.marginLeft = 8;
            return b;
        }
    }
}
#endif
