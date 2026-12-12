using System;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;

namespace Studio.AgentBridge
{
    /// <summary>
    /// Window > Studio > Agent Studio: talk to GameDev Agent Studio without leaving Unity.
    /// Prompts, quick edits, "fix console errors", "explain selection" and bug reports are
    /// written to Library/AgentBridge/requests/; the panel below shows the studio's status.
    /// </summary>
    internal sealed class AgentStudioWindow : EditorWindow
    {
        const string PromptControl = "agent-studio-prompt";
        static readonly string[] Tabs = { "Studio", "Chat" };

        string _prompt = "";
        bool _attachSelection = true;
        bool _attachConsole;
        Vector2 _scroll;
        double _nextRefresh;
        JObject _status;
        long _statusAge = -1;
        int _tab;
        readonly AgentStudioChat _chat = new AgentStudioChat();

        [MenuItem("Window/Studio/Agent Studio", false, 2000)]
        internal static void Open()
        {
            GetWindow<AgentStudioWindow>("Agent Studio");
        }

        void OnEnable()
        {
            EditorApplication.update += Refresh;
        }

        void OnDisable()
        {
            EditorApplication.update -= Refresh;
        }

        void Refresh()
        {
            if (_tab == 1 && _chat.Poll()) Repaint();
            if (EditorApplication.timeSinceStartup < _nextRefresh) return;
            _nextRefresh = EditorApplication.timeSinceStartup + 1.0;
            _status = StudioRequests.ReadStatus(out _statusAge);
            Repaint();
        }

        void OnGUI()
        {
            _tab = GUILayout.Toolbar(_tab, Tabs);
            DrawConnection();
            if (_tab == 1)
            {
                _chat.Draw(this);
                return;
            }
            EditorGUILayout.Space();
            DrawPrompt();
            EditorGUILayout.Space();
            _scroll = EditorGUILayout.BeginScrollView(_scroll);
            DrawStatus();
            DrawSent();
            EditorGUILayout.EndScrollView();
        }

        void DrawConnection()
        {
            bool studio = _statusAge >= 0 && _statusAge < StudioRequests.StudioFreshMs;
            long hb = Bridge.LastHeartbeatUtcMs > 0 ? Bridge.UtcNowMs() - Bridge.LastHeartbeatUtcMs : -1;
            using (new EditorGUILayout.HorizontalScope())
            {
                EditorGUILayout.LabelField(studio ? "● Studio app connected" : "○ Studio app not running", EditorStyles.boldLabel);
                GUILayout.FlexibleSpace();
                EditorGUILayout.LabelField("bridge " + Bridge.BridgeVersion + (hb >= 0 && hb < 5000 ? " · serving" : " · idle"),
                    EditorStyles.miniLabel, GUILayout.Width(160));
                if (GUILayout.Button("Bridge details", EditorStyles.miniButton, GUILayout.Width(90)))
                    EditorApplication.ExecuteMenuItem("Window/Studio/Agent Bridge");
            }
            if (!studio)
                EditorGUILayout.HelpBox("Start GameDev Agent Studio and open this project; requests sent now are picked up when it starts.", MessageType.None);
        }

        void DrawPrompt()
        {
            EditorGUILayout.LabelField("Ask the studio", EditorStyles.boldLabel);
            Event e = Event.current;
            bool send = e.type == EventType.KeyDown && (e.keyCode == KeyCode.Return || e.keyCode == KeyCode.KeypadEnter) &&
                        (e.control || e.command) && GUI.GetNameOfFocusedControl() == PromptControl;
            GUI.SetNextControlName(PromptControl);
            _prompt = EditorGUILayout.TextArea(_prompt, GUILayout.MinHeight(56));
            using (new EditorGUILayout.HorizontalScope())
            {
                _attachSelection = EditorGUILayout.ToggleLeft("Selection", _attachSelection, GUILayout.Width(90));
                _attachConsole = EditorGUILayout.ToggleLeft("Console warnings/errors", _attachConsole);
            }
            bool hasText = !string.IsNullOrWhiteSpace(_prompt);
            using (new EditorGUILayout.HorizontalScope())
            {
                using (new EditorGUI.DisabledScope(!hasText))
                {
                    if (GUILayout.Button(new GUIContent("Send", "New feature, asset or question (Ctrl+Enter)")) || (send && hasText))
                        SendPrompt(StudioRequests.KindPrompt);
                    if (GUILayout.Button(new GUIContent("Quick edit", "Small change: one agent, no blueprint, compile-checked, you apply the diff")))
                        SendPrompt(StudioRequests.KindQuickEdit);
                }
            }
            using (new EditorGUILayout.HorizontalScope())
            {
                int errors = StudioRequests.RecentErrorCount(15 * 60 * 1000);
                if (GUILayout.Button(errors > 0 ? $"Fix console errors ({errors})" : "Fix console errors")) StudioMenus.FixConsoleErrors();
                using (new EditorGUI.DisabledScope(Selection.objects.Length == 0 && Selection.assetGUIDs.Length == 0))
                {
                    if (GUILayout.Button("Explain selection"))
                        StudioRequests.Send(StudioRequests.KindExplain, _prompt, new StudioRequests.Options { IncludeSelection = true });
                }
                if (GUILayout.Button(new GUIContent("Bug report", "Screenshot + console + note (Ctrl+Alt+B)"))) StudioMenus.BugReport();
            }
            DrawRecorder();
        }

        void DrawRecorder()
        {
            using (new EditorGUILayout.HorizontalScope())
            {
                if (PlaytestRecorder.IsActive)
                {
                    string state = PlaytestRecorder.IsRecording
                        ? $"● REC {PlaytestRecorder.ActiveName}  {PlaytestRecorder.Elapsed:0}s · {PlaytestRecorder.ErrorCount} error(s)"
                        : $"○ {PlaytestRecorder.ActiveName} armed — press Play";
                    EditorGUILayout.LabelField(state, EditorStyles.boldLabel);
                    if (GUILayout.Button(new GUIContent("■ Stop recording", "Save replay.json, log.json and screenshots to Tests/Replays/<name>/"), GUILayout.Width(130)))
                        PlaytestRecorder.StopFromUi();
                }
                else if (GUILayout.Button(new GUIContent("● Record playtest",
                             "Enter Play Mode and record your input, console errors and a screenshot every 5 s into Tests/Replays/<name>/ — replayable as a regression test")))
                {
                    PlaytestRecorder.StartFromUi();
                }
            }
        }

        void SendPrompt(string kind)
        {
            try
            {
                StudioRequests.Send(kind, _prompt.Trim(), new StudioRequests.Options
                {
                    IncludeSelection = _attachSelection,
                    IncludeConsole = _attachConsole,
                    ConsoleSinceUtcMs = Bridge.UtcNowMs() - 30 * 60 * 1000,
                });
                _prompt = "";
                GUI.FocusControl(null);
            }
            catch (Exception ex)
            {
                EditorUtility.DisplayDialog("Agent Studio", "Could not send the request: " + ex.Message, "OK");
            }
        }

        void DrawStatus()
        {
            EditorGUILayout.LabelField("Studio", EditorStyles.boldLabel);
            if (_status == null)
            {
                EditorGUILayout.LabelField("  no status yet");
                return;
            }
            bool autopilot = JUtil.Bool(_status["autopilot"], false);
            int review = JUtil.Int(_status["awaitingReview"], 0);
            long pausedUntil = JUtil.Long(_status["pausedUntil"], 0);
            EditorGUILayout.LabelField("Autopilot", autopilot ? "on" : "off");
            EditorGUILayout.LabelField("Awaiting your review", review.ToString());
            if (pausedUntil > Bridge.UtcNowMs())
            {
                long secs = (pausedUntil - Bridge.UtcNowMs()) / 1000;
                EditorGUILayout.LabelField("Rate-limit pause", $"resumes in {secs / 60}m {secs % 60}s");
            }

            if (_status["agents"] is JArray agents && agents.Count > 0)
            {
                EditorGUILayout.LabelField("Agents", EditorStyles.miniBoldLabel);
                foreach (JToken a in agents)
                {
                    string label = $"  {(string)a["role"]} [{(string)a["state"]}]";
                    string detail = (string)a["detail"] ?? "";
                    string task = (string)a["task"];
                    EditorGUILayout.LabelField(label, string.IsNullOrEmpty(task) ? detail : task + " — " + detail);
                }
            }
            if (_status["gates"] is JArray gates && gates.Count > 0)
            {
                EditorGUILayout.LabelField("Features", EditorStyles.miniBoldLabel);
                foreach (JToken g in gates)
                {
                    string title = (string)g["title"];
                    EditorGUILayout.LabelField("  " + (string.IsNullOrEmpty(title) ? (string)g["idea"] : title), (string)g["state"]);
                }
            }
            if (_status["events"] is JArray events && events.Count > 0)
            {
                EditorGUILayout.LabelField("Recent", EditorStyles.miniBoldLabel);
                for (int i = events.Count - 1; i >= 0; i--)
                {
                    JToken ev = events[i];
                    long ms = JUtil.Long(ev["utcMs"], 0);
                    string time = ms > 0 ? DateTimeOffset.FromUnixTimeMilliseconds(ms).ToLocalTime().ToString("HH:mm:ss") : "";
                    string level = (string)ev["level"] ?? "info";
                    MessageType type = level == "error" ? MessageType.Error : level == "warn" ? MessageType.Warning : MessageType.None;
                    EditorGUILayout.HelpBox(time + "  " + (string)ev["text"], type);
                }
            }
        }

        void DrawSent()
        {
            var sent = StudioRequests.Sent;
            if (sent.Count == 0) return;
            EditorGUILayout.Space();
            EditorGUILayout.LabelField("Sent from Unity", EditorStyles.boldLabel);
            for (int i = sent.Count - 1; i >= 0; i--)
            {
                StudioRequests.SentRequest r = sent[i];
                string text = string.IsNullOrEmpty(r.Text) ? "" : (r.Text.Length > 60 ? r.Text.Substring(0, 60) + "..." : r.Text);
                EditorGUILayout.LabelField($"{r.Time:HH:mm:ss}  {r.Kind}  {text}", StudioRequests.RequestState(r.Id), EditorStyles.miniLabel);
            }
        }
    }
}
