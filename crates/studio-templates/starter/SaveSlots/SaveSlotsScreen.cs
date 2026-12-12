using System;
using System.Collections;
using System.Globalization;
using System.IO;
using Game.Starter.UI;
using UnityEngine;
using UnityEngine.UIElements;

namespace Game.Starter.SaveSlots
{
    /// <summary>
    /// Save / load screen over the core <see cref="SaveService"/>: one card per slot with a
    /// thumbnail, date, play time and scene; save, load and delete (with confirmation).
    /// Your game provides the state to save through <see cref="CaptureState"/> and applies a
    /// loaded save in <see cref="SlotLoaded"/> (old saves are migrated by SaveService first).
    /// Thumbnails: call <see cref="CaptureThumbnail"/> right before your menu appears (the
    /// pause-menu kit does) so the picture shows the game, not the menu.
    /// </summary>
    [DisallowMultipleComponent]
    public sealed class SaveSlotsScreen : MonoBehaviour, IUiScreen
    {
        public enum Mode
        {
            Save,
            Load,
        }

        [SerializeField] int slotCount = 6;
        [Tooltip("Slots are <prefix>1…<prefix>N.")]
        [SerializeField] string slotPrefix = "slot";
        [Tooltip("Show SaveService's default slot (autosave) in Load mode.")]
        [SerializeField] bool showAutosave = true;
        [Tooltip("After loading, open the saved scene with the core SceneLoader.")]
        [SerializeField] bool loadSavedScene = true;
        [SerializeField] int sortingOrder = 320;
        [SerializeField] int thumbnailWidth = 320;

        public static SaveSlotsScreen Instance { get; private set; }

        /// <summary>Your game's current state for a save (null = nothing to save).</summary>
        public static Func<SaveData> CaptureState;

        /// <summary>A slot was loaded: apply <c>data</c> to your game.</summary>
        public static event Action<SaveData, string> SlotLoaded;

        public static event Action<string> SlotSaved;

        static byte[] s_pendingThumbnail;

        UIDocument _doc;
        StyleSheet _style;
        VisualElement _root;
        VisualElement _list;
        VisualElement _modal;
        Label _title;
        Mode _mode = Mode.Load;
        bool _built;

        public bool IsOpen => ScreenHost.IsVisible(_root);

        [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.SubsystemRegistration)]
        static void ResetStatics()
        {
            Instance = null;
            CaptureState = null;
            SlotLoaded = null;
            SlotSaved = null;
            s_pendingThumbnail = null;
        }

        void Awake()
        {
            Instance = this;
            _doc = ScreenHost.Create(gameObject, sortingOrder);
            _style = Resources.Load<StyleSheet>("StarterSaveSlots");
        }

        void OnEnable() => _built = false;

        void OnDestroy()
        {
            if (Instance == this) Instance = null;
            UiStack.Remove(this);
        }

        void Update()
        {
            if (!_built) Build();
        }

        public static void OpenForSave()
        {
            if (Instance != null) Instance.Open(Mode.Save);
            else Debug.LogWarning("[SaveSlots] add a SaveSlotsScreen to the scene (unity_system_kit_hookup kit=save-slots-ui)");
        }

        public static void OpenForLoad()
        {
            if (Instance != null) Instance.Open(Mode.Load);
            else Debug.LogWarning("[SaveSlots] add a SaveSlotsScreen to the scene (unity_system_kit_hookup kit=save-slots-ui)");
        }

        public void Open(Mode mode)
        {
            _mode = mode;
            UiStack.Push(this);
        }

        public void Close()
        {
            if (UiStack.Top == (IUiScreen)this) UiStack.Back();
            else
            {
                Hide();
                UiStack.Remove(this);
            }
        }

        public void Show()
        {
            if (!_built) Build();
            _title.text = _mode == Mode.Save ? UiText.Get("saves.title_save", "Save game") : UiText.Get("saves.title_load", "Load game");
            RebuildList();
            ScreenHost.SetVisible(_root, true);
            ScreenHost.FocusFirst(_list);
        }

        public void Hide()
        {
            CloseModal();
            ScreenHost.SetVisible(_root, false);
        }

        // ------------------------------------------------------------------ static API

        /// <summary>Slot names this screen shows (autosave first in Load mode).</summary>
        public string[] SlotNames(Mode mode)
        {
            int n = Mathf.Clamp(slotCount, 1, 50);
            bool auto = mode == Mode.Load && showAutosave && SaveService.Exists(SaveService.DefaultSlot);
            var names = new string[n + (auto ? 1 : 0)];
            int i = 0;
            if (auto) names[i++] = SaveService.DefaultSlot;
            for (int k = 1; k <= n; k++) names[i++] = slotPrefix + k;
            return names;
        }

        public static string ThumbnailPath(string slot) => Path.ChangeExtension(SaveService.PathFor(slot), ".png");

        /// <summary>Start of a menu: grab the frame (without UI on top yet) as the next save's thumbnail.</summary>
        public static void CaptureThumbnail(MonoBehaviour host)
        {
            if (host != null && host.isActiveAndEnabled) host.StartCoroutine(CaptureRoutine(Instance != null ? Instance.thumbnailWidth : 320));
        }

        static IEnumerator CaptureRoutine(int width)
        {
            yield return new WaitForEndOfFrame();
            Texture2D shot = ScreenCapture.CaptureScreenshotAsTexture();
            if (shot == null) yield break;
            try
            {
                int w = Mathf.Clamp(width, 64, 1024);
                int h = Mathf.Max(1, Mathf.RoundToInt(w * shot.height / (float)Mathf.Max(1, shot.width)));
                RenderTexture rt = RenderTexture.GetTemporary(w, h, 0);
                Graphics.Blit(shot, rt);
                RenderTexture prev = RenderTexture.active;
                RenderTexture.active = rt;
                var small = new Texture2D(w, h, TextureFormat.RGB24, false);
                small.ReadPixels(new Rect(0, 0, w, h), 0, 0);
                small.Apply();
                RenderTexture.active = prev;
                RenderTexture.ReleaseTemporary(rt);
                s_pendingThumbnail = small.EncodeToPNG();
                Destroy(small);
            }
            finally
            {
                Destroy(shot);
            }
        }

        /// <summary>Save the game into a slot (state from <see cref="CaptureState"/>). Returns false when there is nothing to save.</summary>
        public static bool SaveTo(string slot)
        {
            SaveData data = CaptureState != null ? CaptureState() : null;
            if (data == null)
            {
                Debug.LogWarning("[SaveSlots] nothing to save — set SaveSlotsScreen.CaptureState = () => yourSaveData");
                return false;
            }
            SaveService.Save(data, slot);
            if (s_pendingThumbnail != null)
            {
                try
                {
                    File.WriteAllBytes(ThumbnailPath(slot), s_pendingThumbnail);
                }
                catch (IOException e)
                {
                    Debug.LogWarning($"[SaveSlots] thumbnail not saved: {e.Message}");
                }
            }
            SlotSaved?.Invoke(slot);
            return true;
        }

        /// <summary>Load a slot (migrating old saves) and raise <see cref="SlotLoaded"/>.</summary>
        public static bool LoadSlot(string slot)
        {
            SaveData data = SaveService.Load(slot, out SaveLoadResult result);
            if (result.status == SaveLoadStatus.NewGame || result.status == SaveLoadStatus.Unreadable)
            {
                Debug.LogWarning($"[SaveSlots] {slot}: {result.status} {result.message}");
                return false;
            }
            UiStack.Clear();
            SlotLoaded?.Invoke(data, slot);
            bool loadScene = Instance == null || Instance.loadSavedScene;
            if (loadScene && !string.IsNullOrEmpty(data.scene)) SceneLoader.Load(data.scene);
            return true;
        }

        public static void DeleteSlot(string slot)
        {
            SaveService.Delete(slot);
            try
            {
                if (File.Exists(ThumbnailPath(slot))) File.Delete(ThumbnailPath(slot));
            }
            catch (IOException)
            {
            }
        }

        /// <summary>The most recently saved slot, or null (main menu "Continue").</summary>
        public static string NewestSlot()
        {
            string best = null;
            DateTime bestTime = DateTime.MinValue;
            foreach (string s in SaveService.Slots())
            {
                SlotInfo info = SlotInfo.Read(s);
                if (info.exists && !info.damaged && info.savedAt > bestTime)
                {
                    best = s;
                    bestTime = info.savedAt;
                }
            }
            return best;
        }

        // ------------------------------------------------------------------ slot metadata

        /// <summary>What a slot card shows, read without touching the file (no migration, no quarantine).</summary>
        public struct SlotInfo
        {
            public bool exists;
            public bool damaged;
            public DateTime savedAt;
            public float playTimeSeconds;
            public string scene;

            [Serializable]
            class Meta
            {
                public string savedAtUtc = "";
                public float playTimeSeconds;
                public string scene = "";
            }

            public static SlotInfo Read(string slot)
            {
                var info = new SlotInfo();
                string path = SaveService.PathFor(slot);
                if (!File.Exists(path)) path += ".bak";
                if (!File.Exists(path)) return info;
                info.exists = true;
                try
                {
                    if (new FileInfo(path).Length > SaveService.MaxFileBytes) throw new IOException("too large");
                    Meta m = JsonUtility.FromJson<Meta>(File.ReadAllText(path));
                    if (m == null) throw new IOException("empty");
                    DateTime.TryParse(m.savedAtUtc, CultureInfo.InvariantCulture, DateTimeStyles.RoundtripKind, out info.savedAt);
                    info.playTimeSeconds = m.playTimeSeconds;
                    info.scene = m.scene;
                }
                catch (Exception)
                {
                    info.damaged = true;
                }
                return info;
            }
        }

        // ------------------------------------------------------------------ layout

        void Build()
        {
            if (_doc == null || _doc.rootVisualElement == null) return;
            _root = ScreenHost.BuildRoot(_doc, "saveslots-root", _style);
            VisualElement panel = ScreenHost.Panel(_root, null);
            panel.AddToClassList("saveslots-panel");
            _title = ScreenHost.AddLabel(panel, "", "studio-title");
            var scroll = new ScrollView();
            scroll.AddToClassList("saveslots-scroll");
            _list = scroll.contentContainer;
            panel.Add(scroll);
            ScreenHost.AddButton(panel, UiText.Get("ui.back", "Back"), Close, "studio-primary");
            ScreenHost.OnCancel(_root, () =>
            {
                if (_modal != null) CloseModal();
                else Close();
            });
            _built = true;
        }

        void RebuildList()
        {
            _list.Clear();
            foreach (string slot in SlotNames(_mode))
            {
                SlotInfo info = SlotInfo.Read(slot);
                var card = new Button();
                card.AddToClassList("studio-button");
                card.AddToClassList("saveslots-card");
                var thumb = new VisualElement();
                thumb.AddToClassList("saveslots-thumb");
                Texture2D tex = LoadThumbnail(slot);
                if (tex != null) thumb.style.backgroundImage = new StyleBackground(tex);
                card.Add(thumb);
                var text = new VisualElement();
                text.AddToClassList("saveslots-text");
                string name = slot == SaveService.DefaultSlot ? UiText.Get("saves.autosave", "Autosave") : UiText.Format("saves.slot", "Slot {0}", slot.Substring(Math.Min(slotPrefix.Length, slot.Length)));
                ScreenHost.AddLabel(text, name, "saveslots-name");
                string detail;
                if (!info.exists) detail = UiText.Get("saves.empty", "Empty");
                else if (info.damaged) detail = UiText.Get("saves.damaged", "Damaged — loading will try the backup");
                else detail = $"{info.savedAt.ToLocalTime():g}   ·   {FormatTime(info.playTimeSeconds)}{(string.IsNullOrEmpty(info.scene) ? "" : "   ·   " + info.scene)}";
                ScreenHost.AddLabel(text, detail, "studio-dim");
                card.Add(text);
                string s = slot;
                card.clicked += () => OnSlot(s, info);
                bool usable = _mode == Mode.Save ? slot != SaveService.DefaultSlot : info.exists;
                card.SetEnabled(usable);
                _list.Add(card);
                if (info.exists && _mode == Mode.Load)
                {
                    Button del = ScreenHost.AddButton(_list, UiText.Get("saves.delete", "Delete"), () => Confirm(UiText.Format("saves.confirm_delete", "Delete {0}?", name), () =>
                    {
                        DeleteSlot(s);
                        RebuildList();
                    }), "studio-danger");
                    del.AddToClassList("saveslots-delete");
                }
            }
        }

        void OnSlot(string slot, SlotInfo info)
        {
            if (_mode == Mode.Save)
            {
                if (info.exists) Confirm(UiText.Get("saves.confirm_overwrite", "Overwrite this save?"), () => DoSave(slot));
                else DoSave(slot);
            }
            else
            {
                LoadSlot(slot);
            }
        }

        void DoSave(string slot)
        {
            if (SaveTo(slot)) RebuildList();
            ScreenHost.FocusFirst(_list);
        }

        void Confirm(string question, Action yes)
        {
            CloseModal();
            _modal = new VisualElement();
            _modal.AddToClassList("studio-modal");
            VisualElement box = ScreenHost.Panel(_modal, null);
            ScreenHost.AddLabel(box, question, "studio-subtitle");
            var row = new VisualElement();
            row.AddToClassList("studio-row");
            Button no = ScreenHost.AddButton(row, UiText.Get("ui.no", "No"), CloseModal);
            ScreenHost.AddButton(row, UiText.Get("ui.yes", "Yes"), () =>
            {
                CloseModal();
                yes();
            }, "studio-danger");
            box.Add(row);
            _root.Add(_modal);
            no.Focus();
        }

        void CloseModal()
        {
            if (_modal == null) return;
            _modal.RemoveFromHierarchy();
            _modal = null;
            ScreenHost.FocusFirst(_list);
        }

        static Texture2D LoadThumbnail(string slot)
        {
            string path = ThumbnailPath(slot);
            if (!File.Exists(path)) return null;
            try
            {
                var tex = new Texture2D(2, 2);
                return tex.LoadImage(File.ReadAllBytes(path)) ? tex : null;
            }
            catch (IOException)
            {
                return null;
            }
        }

        static string FormatTime(float seconds)
        {
            var t = TimeSpan.FromSeconds(Mathf.Max(0f, seconds));
            return t.TotalHours >= 1 ? $"{(int)t.TotalHours}h {t.Minutes:00}m" : $"{t.Minutes}m {t.Seconds:00}s";
        }
    }
}
