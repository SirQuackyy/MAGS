using UnityEngine;
using UnityEngine.UIElements;

namespace Game.Starter.Credits
{
    /// <summary>
    /// UI Toolkit credits screen built from the studio-generated <see cref="CreditsData"/>
    /// (third-party software, art &amp; audio, fonts, generated content). Shows the license next to
    /// every entry, opens http(s) links in the browser, and can scroll by itself like film credits.
    /// Open it from your main / pause menu with <see cref="SetOpen"/> or <see cref="Toggle"/>.
    /// </summary>
    [DisallowMultipleComponent]
    [AddComponentMenu("Starter/Credits/Credits Screen")]
    public sealed class CreditsScreen : MonoBehaviour
    {
        [Tooltip("Resources path of the generated credits JSON (without extension).")]
        [SerializeField] string resourcePath = CreditsData.ResourcePath;
        [SerializeField] bool openOnStart = false;
        [Tooltip("Scroll automatically (pixels per second, 0 = off).")]
        [SerializeField] float autoScrollSpeed = 0f;
        [Tooltip("Leave empty to create PanelSettings at run time.")]
        [SerializeField] PanelSettings panelSettings = null;
        [SerializeField] int sortingOrder = 300;
        [SerializeField] int fontSize = 24;
        [Tooltip("Lines shown above the generated list (e.g. your team).")]
        [SerializeField] string[] extraLines = { };

        UIDocument _document;
        VisualElement _root;
        ScrollView _scroll;
        CreditsData _data;

        public bool IsOpen => _root != null && _root.style.display == DisplayStyle.Flex;

        void Awake()
        {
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
        }

        void OnEnable()
        {
            Reload();
            SetOpen(openOnStart);
        }

        void Update()
        {
            if (_scroll == null || autoScrollSpeed <= 0f || !IsOpen) return;
            Vector2 offset = _scroll.scrollOffset;
            offset.y += autoScrollSpeed * Time.unscaledDeltaTime;
            _scroll.scrollOffset = offset;
        }

        public void SetOpen(bool open)
        {
            if (_root != null) _root.style.display = open ? DisplayStyle.Flex : DisplayStyle.None;
            if (open && _scroll != null) _scroll.scrollOffset = Vector2.zero;
        }

        public void Toggle() => SetOpen(!IsOpen);

        /// <summary>Re-read the credits JSON and rebuild the screen.</summary>
        public void Reload()
        {
            _data = CreditsData.Load(resourcePath);
            Rebuild();
        }

        void Rebuild()
        {
            if (_document == null) return;
            VisualElement docRoot = _document.rootVisualElement;
            if (docRoot == null) return;
            bool wasOpen = IsOpen;
            docRoot.Clear();

            _root = new VisualElement { name = "credits-screen" };
            _root.style.position = Position.Absolute;
            _root.style.left = 0;
            _root.style.right = 0;
            _root.style.top = 0;
            _root.style.bottom = 0;
            _root.style.backgroundColor = new Color(0.05f, 0.05f, 0.08f, 0.96f);
            _root.style.alignItems = Align.Center;
            _root.style.paddingTop = 40;
            _root.style.paddingBottom = 40;

            Label title = new Label(_data != null && !string.IsNullOrEmpty(_data.title) ? _data.title : "Credits");
            title.style.fontSize = fontSize * 2;
            title.style.unityFontStyleAndWeight = FontStyle.Bold;
            title.style.color = Color.white;
            title.style.marginBottom = 20;
            _root.Add(title);

            _scroll = new ScrollView(ScrollViewMode.Vertical);
            _scroll.style.flexGrow = 1;
            _scroll.style.width = new Length(70, LengthUnit.Percent);
            _root.Add(_scroll);

            foreach (string line in extraLines)
            {
                if (!string.IsNullOrEmpty(line)) _scroll.Add(MakeLabel(line, fontSize, new Color(0.9f, 0.9f, 0.9f)));
            }

            if (_data == null || _data.sections.Length == 0)
            {
                _scroll.Add(MakeLabel("No credits file yet — generate it in GameDev Agent Studio → Licenses.", fontSize, new Color(0.7f, 0.7f, 0.7f)));
            }
            else
            {
                foreach (CreditsSection section in _data.sections)
                {
                    if (section == null) continue;
                    Label heading = MakeLabel(section.heading, Mathf.RoundToInt(fontSize * 1.3f), new Color(1f, 0.85f, 0.4f));
                    heading.style.marginTop = 24;
                    heading.style.marginBottom = 8;
                    heading.style.unityFontStyleAndWeight = FontStyle.Bold;
                    _scroll.Add(heading);
                    if (section.entries == null) continue;
                    foreach (CreditsEntry e in section.entries)
                    {
                        if (e != null) _scroll.Add(MakeEntry(e));
                    }
                }
            }

            Button close = new Button(() => SetOpen(false)) { text = "Close" };
            close.style.fontSize = fontSize;
            close.style.marginTop = 16;
            close.style.paddingLeft = 24;
            close.style.paddingRight = 24;
            _root.Add(close);

            docRoot.Add(_root);
            SetOpen(wasOpen);
        }

        VisualElement MakeEntry(CreditsEntry e)
        {
            VisualElement box = new VisualElement();
            box.style.alignItems = Align.Center;
            box.style.marginBottom = 10;
            Label name = MakeLabel(e.name, fontSize, Color.white);
            name.style.unityFontStyleAndWeight = FontStyle.Bold;
            box.Add(name);
            string detail = string.IsNullOrEmpty(e.author) ? e.license : e.author + " — " + e.license;
            box.Add(MakeLabel(detail, Mathf.RoundToInt(fontSize * 0.8f), new Color(0.8f, 0.8f, 0.85f)));
            if (!string.IsNullOrEmpty(e.notes)) box.Add(MakeLabel(e.notes, Mathf.RoundToInt(fontSize * 0.7f), new Color(0.65f, 0.65f, 0.7f)));
            if (IsWebLink(e.url))
            {
                string url = e.url;
                Button link = new Button(() => Application.OpenURL(url)) { text = url };
                link.style.fontSize = Mathf.RoundToInt(fontSize * 0.7f);
                link.style.backgroundColor = new Color(0f, 0f, 0f, 0f);
                link.style.color = new Color(0.55f, 0.75f, 1f);
                box.Add(link);
            }
            return box;
        }

        static bool IsWebLink(string url)
        {
            return !string.IsNullOrEmpty(url) && (url.StartsWith("https://", System.StringComparison.Ordinal) || url.StartsWith("http://", System.StringComparison.Ordinal));
        }

        static Label MakeLabel(string text, int size, Color color)
        {
            Label l = new Label(text ?? string.Empty);
            l.style.fontSize = size;
            l.style.color = color;
            l.style.whiteSpace = WhiteSpace.Normal;
            l.style.unityTextAlign = TextAnchor.MiddleCenter;
            return l;
        }
    }
}
