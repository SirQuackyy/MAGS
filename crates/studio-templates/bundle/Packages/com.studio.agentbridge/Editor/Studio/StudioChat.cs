using System;
using System.Collections.Generic;
using System.IO;
using Newtonsoft.Json;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;

namespace Studio.AgentBridge
{
    /// <summary>
    /// In-Editor chat mailbox (Agent Studio window → Chat). Files only, no sockets:
    /// <c>Library/AgentBridge/chat/inbox/&lt;id&gt;.json</c> (written here, tmp + rename; the studio claims it),
    /// <c>chat/stream/&lt;message&gt;.json</c> (the reply being written, rewritten by the studio) and
    /// <c>chat/history.json</c> (all conversations; written only by the studio, read here).
    /// </summary>
    internal static class StudioChat
    {
        public const string ModeAsk = "ask";
        public const string ModeEdit = "edit";
        public const string ModeAuto = "auto";

        const int MaxObjects = 10;
        const int MaxComponents = 12;
        const int MaxFields = 20;
        const int MaxValueChars = 160;
        const int MaxAssets = 20;
        const int MaxCopiedChars = 4000;
        const int MaxTextChars = 8000;

        public static string Dir => Path.Combine(BridgePaths.Root, "chat");
        public static string InboxDir => Path.Combine(Dir, "inbox");
        public static string StreamDir => Path.Combine(Dir, "stream");
        public static string HistoryPath => Path.Combine(Dir, "history.json");

        public sealed class Options
        {
            public bool IncludeSelection = true;
            public bool IncludeConsoleErrors;
            public bool IncludeCopiedText;
        }

        static JObject s_history;
        static DateTime s_historyWrite;

        public static string NewId()
        {
            return Guid.NewGuid().ToString("N");
        }

        /// <summary>Writes a chat message for the studio and returns its id.</summary>
        public static string SendMessage(string conversation, string mode, string text, Options options)
        {
            options = options ?? new Options();
            string id = NewId();
            string t = (text ?? "").Trim();
            if (t.Length > MaxTextChars) t = t.Substring(0, MaxTextChars);
            var request = new JObject
            {
                ["id"] = id,
                ["conversation"] = conversation,
                ["kind"] = "message",
                ["mode"] = mode,
                ["text"] = t,
                ["selection"] = options.IncludeSelection ? SelectionDetail() : null,
                ["scene"] = StudioRequests.CurrentScenePath(),
                ["playMode"] = EditorApplication.isPlaying,
                ["console"] = options.IncludeConsoleErrors ? RecentErrors() : new JArray(),
                ["copied"] = options.IncludeCopiedText ? CopiedText() : null,
                ["from"] = "unity",
                ["createdAt"] = Bridge.UtcNowMs(),
                ["unityVersion"] = Application.unityVersion,
            };
            Write(id, request);
            return id;
        }

        /// <summary>Apply / review / discard an Edit reply, or start a new conversation.</summary>
        public static void SendAction(string conversation, string type, string idea, string message)
        {
            string id = NewId();
            var request = new JObject
            {
                ["id"] = id,
                ["conversation"] = conversation,
                ["kind"] = "action",
                ["action"] = new JObject { ["type"] = type, ["idea"] = idea, ["message"] = message },
                ["from"] = "unity",
                ["createdAt"] = Bridge.UtcNowMs(),
                ["unityVersion"] = Application.unityVersion,
            };
            Write(id, request);
        }

        static void Write(string id, JObject request)
        {
            Directory.CreateDirectory(InboxDir);
            string path = Path.Combine(InboxDir, id + ".json");
            if (!AtomicFile.TryWrite(path, request.ToString(Formatting.None), out string error))
                throw new IOException("could not write the chat message: " + error);
        }

        /// <summary>Text on the clipboard (e.g. a Console entry copied with Ctrl+C), capped.</summary>
        public static string CopiedText()
        {
            string t = EditorGUIUtility.systemCopyBuffer ?? "";
            t = t.Trim();
            if (t.Length > MaxCopiedChars) t = t.Substring(0, MaxCopiedChars);
            return t;
        }

        static JArray RecentErrors()
        {
            ConsoleLog.Flush();
            var arr = new JArray();
            foreach (ConsoleLog.Entry e in ConsoleLog.Query(Bridge.UtcNowMs() - 15 * 60 * 1000, 2, 5))
            {
                arr.Add(new JObject { ["level"] = e.Level, ["message"] = e.Message, ["stack"] = e.Stack });
            }
            return arr;
        }

        /// <summary>Selected scene objects (components + key serialized fields) and assets, capped.</summary>
        public static JObject SelectionDetail()
        {
            var objects = new JArray();
            var assets = new JArray();
            bool truncated = false;
            foreach (GameObject go in Selection.gameObjects)
            {
                if (go == null || EditorUtility.IsPersistent(go)) continue;
                if (objects.Count >= MaxObjects)
                {
                    truncated = true;
                    break;
                }
                objects.Add(ObjectDetail(go, ref truncated));
            }
            var seen = new HashSet<string>(StringComparer.Ordinal);
            foreach (string guid in Selection.assetGUIDs)
            {
                string path = AssetDatabase.GUIDToAssetPath(guid);
                if (string.IsNullOrEmpty(path) || !seen.Add(path)) continue;
                if (assets.Count >= MaxAssets)
                {
                    truncated = true;
                    break;
                }
                Type t = AssetDatabase.GetMainAssetTypeAtPath(path);
                assets.Add(new JObject
                {
                    ["path"] = path,
                    ["type"] = AssetDatabase.IsValidFolder(path) ? "Folder" : (t != null ? t.Name : "Asset"),
                    ["guid"] = guid,
                });
            }
            return new JObject { ["objects"] = objects, ["assets"] = assets, ["truncated"] = truncated };
        }

        static JObject ObjectDetail(GameObject go, ref bool truncated)
        {
            var components = new JArray();
            Component[] all = go.GetComponents<Component>();
            foreach (Component c in all)
            {
                if (components.Count >= MaxComponents)
                {
                    truncated = true;
                    break;
                }
                if (c == null)
                {
                    components.Add(new JObject { ["type"] = "(missing script)", ["fields"] = new JArray() });
                    continue;
                }
                var comp = new JObject { ["type"] = c.GetType().Name, ["fields"] = Fields(c, ref truncated) };
                if (c is Behaviour b) comp["enabled"] = b.enabled;
                else if (c is Renderer r) comp["enabled"] = r.enabled;
                else if (c is Collider col) comp["enabled"] = col.enabled;
                components.Add(comp);
            }
            string prefab = PrefabUtility.GetPrefabAssetPathOfNearestInstanceRoot(go);
            return new JObject
            {
                ["hierarchyPath"] = StudioRequests.HierarchyPath(go.transform),
                ["active"] = go.activeSelf,
                ["tag"] = go.tag,
                ["layer"] = LayerMask.LayerToName(go.layer),
                ["prefab"] = string.IsNullOrEmpty(prefab) ? null : prefab,
                ["components"] = components,
            };
        }

        static JArray Fields(Component c, ref bool truncated)
        {
            var fields = new JArray();
            try
            {
                var so = new SerializedObject(c);
                SerializedProperty it = so.GetIterator();
                bool enterChildren = true;
                while (it.NextVisible(enterChildren))
                {
                    enterChildren = false;
                    if (it.propertyPath == "m_Script") continue;
                    if (fields.Count >= MaxFields)
                    {
                        truncated = true;
                        break;
                    }
                    string value;
                    try
                    {
                        JToken v = SerializedValueUtil.Read(it, 0);
                        value = v == null ? "null" : v.ToString(Formatting.None);
                    }
                    catch (Exception)
                    {
                        value = "(" + it.propertyType + ")";
                    }
                    if (value.Length > MaxValueChars) value = value.Substring(0, MaxValueChars) + "...";
                    fields.Add(new JObject { ["name"] = it.displayName, ["value"] = value });
                }
            }
            catch (Exception)
            {
                // some built-in components refuse SerializedObject in Play Mode; the type name is still useful
            }
            return fields;
        }

        /// <summary>Latest history.json (cached by write time), or null.</summary>
        public static JObject ReadHistory()
        {
            try
            {
                if (!File.Exists(HistoryPath))
                {
                    s_history = null;
                    return null;
                }
                DateTime written = File.GetLastWriteTimeUtc(HistoryPath);
                if (s_history == null || written != s_historyWrite)
                {
                    s_history = JObject.Parse(File.ReadAllText(HistoryPath, AtomicFile.Utf8NoBom));
                    s_historyWrite = written;
                }
            }
            catch (Exception)
            {
                // torn or locked: keep the previous snapshot
            }
            return s_history;
        }

        /// <summary>The streaming reply for an assistant message, or null.</summary>
        public static JObject ReadStream(string messageId)
        {
            if (string.IsNullOrEmpty(messageId) || messageId.IndexOfAny(Path.GetInvalidFileNameChars()) >= 0 || messageId.Contains("..")) return null;
            try
            {
                string p = Path.Combine(StreamDir, messageId + ".json");
                return File.Exists(p) ? JObject.Parse(File.ReadAllText(p, AtomicFile.Utf8NoBom)) : null;
            }
            catch (Exception)
            {
                return null;
            }
        }

        public static bool IsPending(string state)
        {
            return state == "thinking" || state == "streaming" || state == "working" || state == "sent";
        }

        /// <summary>Splits Markdown-ish text into (isCode, text) blocks on ``` fences.</summary>
        public static List<KeyValuePair<bool, string>> Blocks(string text)
        {
            var result = new List<KeyValuePair<bool, string>>();
            var current = new System.Text.StringBuilder();
            bool code = false;
            foreach (string raw in (text ?? "").Replace("\r\n", "\n").Split('\n'))
            {
                if (raw.TrimStart().StartsWith("```", StringComparison.Ordinal))
                {
                    string chunk = current.ToString().TrimEnd('\n');
                    if (code || chunk.Trim().Length > 0) result.Add(new KeyValuePair<bool, string>(code, chunk));
                    current.Length = 0;
                    code = !code;
                    continue;
                }
                current.Append(raw).Append('\n');
            }
            string rest = current.ToString().TrimEnd('\n');
            if (rest.Trim().Length > 0) result.Add(new KeyValuePair<bool, string>(code, rest));
            return result;
        }
    }
}
