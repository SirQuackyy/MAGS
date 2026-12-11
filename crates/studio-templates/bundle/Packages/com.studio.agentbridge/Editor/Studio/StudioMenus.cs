using System;
using UnityEditor;
using UnityEditor.ShortcutManagement;
using UnityEngine;

namespace Studio.AgentBridge
{
    /// <summary>Project / Hierarchy context menus, the Window menu entries and the bug-report shortcut.</summary>
    internal static class StudioMenus
    {
        const int AssetsPriority = 2000;
        const long FixConsoleWindowMs = 15 * 60 * 1000;

        [MenuItem("Assets/Studio/Ask Agent About This...", false, AssetsPriority)]
        static void AskAboutAsset()
        {
            StudioPromptPopup.Open(StudioRequests.KindExplain, "Ask the agents about the selected asset(s). Leave empty for a general explanation.", false, null);
        }

        [MenuItem("Assets/Studio/Ask Agent About This...", true)]
        static bool AskAboutAssetValidate()
        {
            return Selection.assetGUIDs.Length > 0 || Selection.activeObject != null;
        }

        [MenuItem("Assets/Studio/Make Variant...", false, AssetsPriority + 1)]
        static void MakeVariant()
        {
            StudioPromptPopup.Open(StudioRequests.KindVariant, "Describe the variant (colour, material, shape, mood...). The asset agents make it and send it to review.", false, null);
        }

        [MenuItem("Assets/Studio/Make Variant...", true)]
        static bool MakeVariantValidate()
        {
            return Selection.assetGUIDs.Length > 0;
        }

        [MenuItem("GameObject/Studio/Ask Agent About This...", false, 30)]
        static void AskAboutGameObject(MenuCommand command)
        {
            // Unity invokes GameObject menu items once per selected object; act only once.
            UnityEngine.Object[] selected = Selection.objects;
            if (command != null && command.context != null && selected.Length > 1 && command.context != selected[0]) return;
            StudioPromptPopup.Open(StudioRequests.KindExplain, "Ask the agents about the selected object(s).", false, null);
        }

        [MenuItem("GameObject/Studio/Ask Agent About This...", true)]
        static bool AskAboutGameObjectValidate()
        {
            return Selection.activeGameObject != null;
        }

        [MenuItem("Window/Studio/Fix Console Errors", false, 2101)]
        internal static void FixConsoleErrors()
        {
            long since = Bridge.UtcNowMs() - FixConsoleWindowMs;
            var options = new StudioRequests.Options
            {
                IncludeSelection = false,
                IncludeConsole = true,
                ConsoleMinRank = 2,
                ConsoleLimit = 30,
                ConsoleSinceUtcMs = since,
            };
            if (StudioRequests.RecentErrorCount(FixConsoleWindowMs) == 0 &&
                !EditorUtility.DisplayDialog("Fix console errors", "No errors were logged in the last 15 minutes. Send the request anyway (the agent will compile and check)?", "Send", "Cancel"))
            {
                return;
            }
            StudioRequests.Send(StudioRequests.KindFixConsole, "", options);
        }

        [MenuItem("Window/Studio/Bug Report...", false, 2102)]
        static void BugReportMenu()
        {
            BugReport();
        }

        /// <summary>Ctrl+Alt+B (Cmd+Alt+B on macOS): screenshot + console + selection + note.</summary>
        [Shortcut("Studio/Bug Report", KeyCode.B, ShortcutModifiers.Action | ShortcutModifiers.Alt)]
        internal static void BugReport()
        {
            string shot = null;
            try
            {
                shot = StudioRequests.CaptureScreenshot(Guid.NewGuid().ToString("N"));
            }
            catch (Exception e)
            {
                Debug.LogWarning("[Agent Studio] screenshot failed: " + e.Message);
            }
            StudioPromptPopup.Open(StudioRequests.KindBugReport, "What went wrong? What did you do, and what did you expect?", true, shot);
        }
    }

    /// <summary>Small note window used by the context menus and the bug-report shortcut.</summary>
    internal sealed class StudioPromptPopup : EditorWindow
    {
        const string TextControl = "studio-request-text";

        string _kind;
        string _hint;
        string _text = "";
        string _screenshot;
        bool _includeSelection = true;
        bool _includeConsole;
        bool _focused;
        string _selectionSummary = "";

        internal static void Open(string kind, string hint, bool includeConsole, string screenshot)
        {
            var w = CreateInstance<StudioPromptPopup>();
            w._kind = kind;
            w._hint = hint;
            w._includeConsole = includeConsole;
            w._screenshot = screenshot;
            int count = Selection.objects.Length;
            w._selectionSummary = count == 0 ? "nothing selected" : count == 1 ? Selection.objects[0].name : count + " objects selected";
            w.titleContent = new GUIContent(Title(kind));
            Rect main = EditorGUIUtility.GetMainWindowPosition();
            var size = new Vector2(480, 250);
            w.position = new Rect(main.x + (main.width - size.x) / 2, main.y + (main.height - size.y) / 3, size.x, size.y);
            w.ShowUtility();
            w.Focus();
        }

        static string Title(string kind)
        {
            switch (kind)
            {
                case StudioRequests.KindBugReport: return "Bug report";
                case StudioRequests.KindVariant: return "Make variant";
                case StudioRequests.KindExplain: return "Ask the agents";
                case StudioRequests.KindQuickEdit: return "Quick edit";
                default: return "Agent Studio";
            }
        }

        void OnGUI()
        {
            Event e = Event.current;
            if (e.type == EventType.KeyDown)
            {
                if (e.keyCode == KeyCode.Escape)
                {
                    Close();
                    GUIUtility.ExitGUI();
                }
                if ((e.keyCode == KeyCode.Return || e.keyCode == KeyCode.KeypadEnter) && (e.control || e.command))
                {
                    Submit(_kind);
                    GUIUtility.ExitGUI();
                }
            }

            EditorGUILayout.LabelField(_hint, EditorStyles.wordWrappedLabel);
            GUI.SetNextControlName(TextControl);
            _text = EditorGUILayout.TextArea(_text, GUILayout.ExpandHeight(true));
            if (!_focused)
            {
                EditorGUI.FocusTextInControl(TextControl);
                _focused = true;
            }
            _includeSelection = EditorGUILayout.ToggleLeft("Attach selection (" + _selectionSummary + ")", _includeSelection);
            _includeConsole = EditorGUILayout.ToggleLeft("Attach recent console warnings/errors", _includeConsole);
            if (!string.IsNullOrEmpty(_screenshot)) EditorGUILayout.LabelField("Screenshot", _screenshot, EditorStyles.miniLabel);
            if (!StudioRequests.StudioConnected())
                EditorGUILayout.HelpBox("The GameDev Agent Studio app is not running; the request waits until it starts.", MessageType.Info);
            using (new EditorGUILayout.HorizontalScope())
            {
                GUILayout.FlexibleSpace();
                if (GUILayout.Button("Cancel", GUILayout.Width(80))) Close();
                if (_kind == StudioRequests.KindPrompt && GUILayout.Button("Quick edit", GUILayout.Width(90))) Submit(StudioRequests.KindQuickEdit);
                if (GUILayout.Button("Send  (Ctrl+Enter)", GUILayout.Width(130))) Submit(_kind);
            }
        }

        void Submit(string kind)
        {
            try
            {
                StudioRequests.Send(kind, _text, new StudioRequests.Options
                {
                    IncludeSelection = _includeSelection,
                    IncludeConsole = _includeConsole,
                    ConsoleMinRank = 1,
                    ConsoleLimit = 25,
                    ConsoleSinceUtcMs = Bridge.UtcNowMs() - 30 * 60 * 1000,
                    ScreenshotRelative = _screenshot,
                });
                Close();
            }
            catch (Exception ex)
            {
                EditorUtility.DisplayDialog("Agent Studio", "Could not send the request: " + ex.Message, "OK");
            }
        }
    }
}
