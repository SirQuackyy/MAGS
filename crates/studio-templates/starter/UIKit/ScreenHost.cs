using System.Collections.Generic;
using UnityEngine;
using UnityEngine.UIElements;
#if STARTER_UGUI
using UnityEngine.EventSystems;
#endif
#if STARTER_UGUI && STARTER_INPUT_SYSTEM && ENABLE_INPUT_SYSTEM
using UnityEngine.InputSystem.UI;
#endif

namespace Game.Starter.UI
{
    /// <summary>
    /// Shared plumbing for the starter screens: a UIDocument on a GameObject with one shared
    /// <see cref="PanelSettings"/> (scale-with-screen-size, scaled by the text-size setting),
    /// the <c>StarterTheme</c> style sheet, focus helpers for gamepad navigation and an
    /// EventSystem so keyboard / gamepad navigation works in every scene.
    /// </summary>
    public static class ScreenHost
    {
        /// <summary>Class on every screen root: carries the --studio-* theme variables.</summary>
        public const string ThemeClass = "studio-theme";

        static PanelSettings s_panel;
        static StyleSheet s_theme;
        static bool s_hooked;

        [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.SubsystemRegistration)]
        static void ResetStatics()
        {
            s_panel = null;
            s_theme = null;
            s_hooked = false;
        }

        /// <summary>One PanelSettings for all starter screens (so the UI-scale setting applies everywhere).</summary>
        public static PanelSettings SharedPanelSettings
        {
            get
            {
                if (s_panel == null)
                {
                    s_panel = ScriptableObject.CreateInstance<PanelSettings>();
                    s_panel.name = "StarterScreens (runtime)";
                    s_panel.scaleMode = PanelScaleMode.ScaleWithScreenSize;
                    s_panel.referenceResolution = new Vector2Int(1920, 1080);
                    s_panel.match = 0.5f;
                    s_panel.scale = AccessibilityOptions.TextScale;
                }
                if (!s_hooked)
                {
                    s_hooked = true;
                    AccessibilityOptions.Changed += () =>
                    {
                        if (s_panel != null) s_panel.scale = AccessibilityOptions.TextScale;
                    };
                }
                return s_panel;
            }
        }

        /// <summary>The shared theme style sheet (Resources/StarterTheme.uss).</summary>
        public static StyleSheet Theme
        {
            get
            {
                if (s_theme == null) s_theme = Resources.Load<StyleSheet>("StarterTheme");
                return s_theme;
            }
        }

        /// <summary>Get or add a UIDocument on <paramref name="go"/> wired to the shared panel settings.</summary>
        public static UIDocument Create(GameObject go, int sortingOrder, PanelSettings panel = null)
        {
            UIDocument doc = go.GetComponent<UIDocument>();
            if (doc == null) doc = go.AddComponent<UIDocument>();
            if (doc.panelSettings == null) doc.panelSettings = panel != null ? panel : SharedPanelSettings;
            doc.sortingOrder = sortingOrder;
            EnsureEventSystem();
            return doc;
        }

        /// <summary>
        /// A full-screen root for a screen: theme class + <c>studio-screen</c>, the theme style
        /// sheet and the screen's own sheet. Hidden until shown.
        /// </summary>
        public static VisualElement BuildRoot(UIDocument doc, string name, StyleSheet screenStyle)
        {
            VisualElement docRoot = doc.rootVisualElement;
            if (Theme != null && !docRoot.styleSheets.Contains(Theme)) docRoot.styleSheets.Add(Theme);
            if (screenStyle != null && !docRoot.styleSheets.Contains(screenStyle)) docRoot.styleSheets.Add(screenStyle);
            VisualElement old = docRoot.Q(name);
            if (old != null) old.RemoveFromHierarchy();
            var root = new VisualElement { name = name };
            root.AddToClassList(ThemeClass);
            root.AddToClassList("studio-screen");
            root.pickingMode = PickingMode.Position;
            SetVisible(root, false);
            docRoot.Add(root);
            return root;
        }

        public static VisualElement Panel(VisualElement parent, string title)
        {
            var panel = new VisualElement();
            panel.AddToClassList("studio-panel");
            if (!string.IsNullOrEmpty(title))
            {
                var t = new Label(title);
                t.AddToClassList("studio-title");
                panel.Add(t);
            }
            parent.Add(panel);
            return panel;
        }

        public static Button AddButton(VisualElement parent, string text, System.Action onClick, string extraClass = null)
        {
            var b = new Button(onClick) { text = text };
            b.AddToClassList("studio-button");
            if (!string.IsNullOrEmpty(extraClass)) b.AddToClassList(extraClass);
            parent.Add(b);
            return b;
        }

        public static Label AddLabel(VisualElement parent, string text, string cssClass = "studio-label")
        {
            var l = new Label(text);
            if (!string.IsNullOrEmpty(cssClass)) l.AddToClassList(cssClass);
            parent.Add(l);
            return l;
        }

        public static void SetVisible(VisualElement e, bool visible)
        {
            if (e != null) e.style.display = visible ? DisplayStyle.Flex : DisplayStyle.None;
        }

        public static bool IsVisible(VisualElement e) => e != null && e.style.display != DisplayStyle.None;

        /// <summary>Focus the first enabled focusable control (buttons first) so a gamepad can navigate at once.</summary>
        public static void FocusFirst(VisualElement root)
        {
            if (root == null) return;
            var all = new List<VisualElement>();
            root.Query<VisualElement>().ForEach(all.Add);
            foreach (VisualElement e in all)
            {
                if (e is Button && e.enabledInHierarchy && e.focusable && e.resolvedStyle.display != DisplayStyle.None)
                {
                    e.Focus();
                    return;
                }
            }
            foreach (VisualElement e in all)
            {
                if (e.focusable && e.canGrabFocus && e.enabledInHierarchy)
                {
                    e.Focus();
                    return;
                }
            }
        }

        /// <summary>Calls <paramref name="onCancel"/> for Esc / gamepad B (navigation cancel) inside <paramref name="root"/>.</summary>
        public static void OnCancel(VisualElement root, System.Action onCancel)
        {
            root.RegisterCallback<NavigationCancelEvent>(evt =>
            {
                onCancel();
                evt.StopPropagation();
            });
        }

        /// <summary>
        /// UI Toolkit runtime panels navigate with keyboard / gamepad through an EventSystem:
        /// add one (Input System UI module when the Input System is active) if the scene has none.
        /// </summary>
        public static void EnsureEventSystem()
        {
#if STARTER_UGUI
            if (EventSystem.current != null || Object.FindAnyObjectByType<EventSystem>() != null) return;
            var go = new GameObject("EventSystem (starter)");
            go.AddComponent<EventSystem>();
#if STARTER_INPUT_SYSTEM && ENABLE_INPUT_SYSTEM
            go.AddComponent<InputSystemUIInputModule>();
#elif ENABLE_LEGACY_INPUT_MANAGER
            go.AddComponent<StandaloneInputModule>();
#endif
            Object.DontDestroyOnLoad(go);
#endif
        }
    }
}
