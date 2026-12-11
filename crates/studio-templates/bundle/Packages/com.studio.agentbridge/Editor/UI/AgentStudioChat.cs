using System;
using System.Collections.Generic;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;

namespace Studio.AgentBridge
{
    /// <summary>
    /// The Chat tab of Window > Studio > Agent Studio: talk to the studio about the project.
    /// Ask = a read-only answer; Edit = a Quick Edit in its own worktree that you review and apply;
    /// Auto = picked from the wording. The same conversations show in the studio app's Chat tab.
    /// </summary>
    internal sealed class AgentStudioChat
    {
        const string InputControl = "agent-studio-chat-input";
        static readonly string[] ModeLabels = { "Ask (read-only)", "Edit (Quick Edit)", "Auto" };
        static readonly string[] Modes = { StudioChat.ModeAsk, StudioChat.ModeEdit, StudioChat.ModeAuto };

        string _conversation;
        string _input = "";
        int _mode;
        bool _includeSelection = true;
        bool _includeErrors;
        bool _includeCopied;
        Vector2 _scroll;
        int _lastMessageCount = -1;
        double _nextPoll;
        JObject _history;
        GUIStyle _text;
        GUIStyle _code;
        GUIStyle _meta;

        /// <summary>Called from the window's update loop; returns true when a repaint is useful.</summary>
        public bool Poll()
        {
            double now = EditorApplication.timeSinceStartup;
            if (now < _nextPoll) return false;
            JObject before = _history;
            _history = StudioChat.ReadHistory();
            bool pending = AnyPending();
            _nextPoll = now + (pending ? 0.3 : 1.0);
            return pending || !ReferenceEquals(before, _history);
        }

        bool AnyPending()
        {
            JObject conv = Current();
            if (conv == null || !(conv["messages"] is JArray msgs)) return false;
            foreach (JToken m in msgs)
            {
                if ((string)m["role"] == "assistant" && StudioChat.IsPending((string)m["state"])) return true;
            }
            return false;
        }

        IEnumerable<JObject> Conversations()
        {
            if (_history != null && _history["conversations"] is JArray arr)
            {
                foreach (JToken c in arr)
                {
                    if (c is JObject o) yield return o;
                }
            }
        }

        JObject Current()
        {
            JObject newest = null;
            long best = long.MinValue;
            foreach (JObject c in Conversations())
            {
                if (_conversation != null && (string)c["id"] == _conversation) return c;
                long u = JUtil.Long(c["updatedMs"], 0);
                if (u > best)
                {
                    best = u;
                    newest = c;
                }
            }
            return _conversation == null ? newest : null;
        }

        void EnsureStyles()
        {
            if (_text != null) return;
            _text = new GUIStyle(EditorStyles.label) { wordWrap = true, richText = false };
            _code = new GUIStyle(EditorStyles.textArea) { wordWrap = true, richText = false };
            _meta = new GUIStyle(EditorStyles.miniLabel) { richText = false };
        }

        public void Draw(EditorWindow window)
        {
            EnsureStyles();
            if (_history == null) _history = StudioChat.ReadHistory();
            DrawConversationBar();
            JObject conv = Current();
            float width = Mathf.Max(120f, window.position.width - 40f);
            _scroll = EditorGUILayout.BeginScrollView(_scroll, GUILayout.ExpandHeight(true));
            int count = 0;
            if (conv == null || !(conv["messages"] is JArray msgs) || msgs.Count == 0)
            {
                EditorGUILayout.HelpBox(
                    "Ask a question about the project (Ask = read-only answer), or describe a change (Edit = a Quick Edit in its own worktree " +
                    "that you review and apply). Turn on Selection to include what is selected in the Hierarchy / Project window.",
                    MessageType.Info);
            }
            else
            {
                foreach (JToken m in msgs)
                {
                    if (m is JObject mo) DrawMessage(conv, mo, width);
                    count++;
                }
            }
            EditorGUILayout.EndScrollView();
            if (count != _lastMessageCount)
            {
                _lastMessageCount = count;
                _scroll.y = float.MaxValue; // follow the newest message
            }
            DrawComposer(conv);
        }

        void DrawConversationBar()
        {
            var ids = new List<string>();
            var titles = new List<string>();
            foreach (JObject c in Conversations())
            {
                ids.Add((string)c["id"]);
                string t = (string)c["title"];
                titles.Add(string.IsNullOrEmpty(t) ? "Chat" : (t.Length > 48 ? t.Substring(0, 48) + "..." : t));
            }
            using (new EditorGUILayout.HorizontalScope())
            {
                JObject cur = Current();
                int index = cur != null ? ids.IndexOf((string)cur["id"]) : -1;
                if (index < 0)
                {
                    // a new conversation that has no messages yet: keep it selected
                    ids.Insert(0, _conversation);
                    titles.Insert(0, "New conversation");
                    index = 0;
                }
                if (ids.Count > 0)
                {
                    int picked = EditorGUILayout.Popup(index, titles.ToArray());
                    if (picked != index && picked >= 0 && picked < ids.Count)
                    {
                        _conversation = ids[picked];
                        _lastMessageCount = -1;
                    }
                }
                else
                {
                    EditorGUILayout.LabelField("New conversation", EditorStyles.miniLabel);
                }
                if (GUILayout.Button("New chat", EditorStyles.miniButton, GUILayout.Width(70)))
                {
                    _conversation = StudioChat.NewId();
                    _lastMessageCount = -1;
                    TrySend(() => StudioChat.SendAction(_conversation, "new-conversation", null, null));
                }
            }
        }

        void DrawMessage(JObject conv, JObject m, float width)
        {
            string role = (string)m["role"] ?? "user";
            string state = (string)m["state"] ?? "";
            string text = (string)m["text"] ?? "";
            string id = (string)m["id"];
            if (role == "assistant" && StudioChat.IsPending(state))
            {
                JObject stream = StudioChat.ReadStream(id);
                if (stream != null)
                {
                    text = (string)stream["text"] ?? text;
                    state = (string)stream["state"] ?? state;
                }
            }
            string mode = (string)m["mode"] ?? "ask";
            string who = role == "user" ? ((string)m["from"] == "studio" ? "You (studio app)" : "You") : role == "assistant" ? "Studio" : "Note";
            string selection = (string)m["selectionSummary"];
            using (new EditorGUILayout.VerticalScope(role == "user" ? EditorStyles.helpBox : GUI.skin.box))
            {
                string head = who + "  ·  " + mode + (role == "assistant" ? "  ·  " + StateLabel(state) : "") +
                              (string.IsNullOrEmpty(selection) ? "" : "  ·  selection: " + selection);
                EditorGUILayout.LabelField(head, _meta);
                if (string.IsNullOrWhiteSpace(text) && StudioChat.IsPending(state))
                {
                    EditorGUILayout.LabelField(StateLabel(state), EditorStyles.miniLabel);
                }
                foreach (KeyValuePair<bool, string> block in StudioChat.Blocks(text))
                {
                    GUIStyle style = block.Key ? _code : _text;
                    float h = style.CalcHeight(new GUIContent(block.Value), width);
                    EditorGUILayout.SelectableLabel(block.Value, style, GUILayout.Height(h));
                }
                string idea = (string)m["idea"];
                if (role == "assistant" && state == "ready" && !string.IsNullOrEmpty(idea))
                {
                    using (new EditorGUILayout.HorizontalScope())
                    {
                        string convId = (string)conv["id"];
                        if (GUILayout.Button(new GUIContent("Review in studio", "Open the diff in GameDev Agent Studio")))
                            TrySend(() => StudioChat.SendAction(convId, "review", idea, id));
                        if (GUILayout.Button(new GUIContent("Apply…", "Merge this Quick Edit into your project")) &&
                            EditorUtility.DisplayDialog("Apply edit",
                                "Merge " + idea + " into your project? Unity re-imports the changed files. You can undo it from the studio's feature card.",
                                "Apply", "Cancel"))
                        {
                            TrySend(() => StudioChat.SendAction(convId, "apply", idea, id));
                        }
                        if (GUILayout.Button(new GUIContent("Discard", "Throw this edit away (your project is unchanged)")))
                            TrySend(() => StudioChat.SendAction(convId, "discard", idea, id));
                    }
                }
            }
        }

        static string StateLabel(string state)
        {
            switch (state)
            {
                case "thinking": return "thinking...";
                case "streaming": return "writing...";
                case "working": return "editing in a worktree...";
                case "ready": return "ready to review";
                case "done": return "done";
                case "applied": return "applied";
                case "discarded": return "discarded";
                case "error": return "error";
                default: return state;
            }
        }

        void DrawComposer(JObject conv)
        {
            EditorGUILayout.Space();
            using (new EditorGUILayout.HorizontalScope())
            {
                _mode = EditorGUILayout.Popup(_mode, ModeLabels, GUILayout.Width(140));
                int selected = Selection.gameObjects.Length + Selection.assetGUIDs.Length;
                _includeSelection = EditorGUILayout.ToggleLeft(selected > 0 ? $"Selection ({selected})" : "Selection", _includeSelection, GUILayout.Width(110));
                _includeErrors = EditorGUILayout.ToggleLeft(new GUIContent("Console errors", "Errors from the last 15 minutes"), _includeErrors, GUILayout.Width(110));
                _includeCopied = EditorGUILayout.ToggleLeft(new GUIContent("Copied text", "What you copied with Ctrl+C, e.g. a Console entry"), _includeCopied);
            }
            Event e = Event.current;
            bool send = e.type == EventType.KeyDown && (e.keyCode == KeyCode.Return || e.keyCode == KeyCode.KeypadEnter) &&
                        (e.control || e.command) && GUI.GetNameOfFocusedControl() == InputControl;
            GUI.SetNextControlName(InputControl);
            _input = EditorGUILayout.TextArea(_input, GUILayout.MinHeight(48));
            bool hasText = !string.IsNullOrWhiteSpace(_input);
            using (new EditorGUILayout.HorizontalScope())
            {
                EditorGUILayout.LabelField(Modes[_mode] == StudioChat.ModeEdit
                    ? "Edit runs in its own worktree; nothing changes until you Apply."
                    : "Ctrl+Enter to send", EditorStyles.miniLabel);
                using (new EditorGUI.DisabledScope(!hasText))
                {
                    if (GUILayout.Button("Send", GUILayout.Width(80)) || (send && hasText))
                    {
                        string target = conv != null ? (string)conv["id"] : (_conversation ?? StudioChat.NewId());
                        _conversation = target;
                        string text = _input;
                        var options = new StudioChat.Options { IncludeSelection = _includeSelection, IncludeConsoleErrors = _includeErrors, IncludeCopiedText = _includeCopied };
                        if (TrySend(() => StudioChat.SendMessage(target, Modes[_mode], text, options)))
                        {
                            _input = "";
                            GUI.FocusControl(null);
                        }
                        if (send) e.Use();
                    }
                }
            }
        }

        static bool TrySend(Action a)
        {
            try
            {
                a();
                return true;
            }
            catch (Exception ex)
            {
                EditorUtility.DisplayDialog("Agent Studio", "Could not send to the studio: " + ex.Message, "OK");
                return false;
            }
        }
    }
}
