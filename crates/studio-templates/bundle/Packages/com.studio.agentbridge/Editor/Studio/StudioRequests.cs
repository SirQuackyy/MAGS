using System;
using System.Collections.Generic;
using System.IO;
using System.Text;
using Newtonsoft.Json;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

namespace Studio.AgentBridge
{
    /// <summary>
    /// Unity → Studio requests. The Agent Studio window, the Studio context menus and the
    /// bug-report shortcut write one JSON file per request into
    /// <c>Library/AgentBridge/requests/&lt;id&gt;.json</c> (tmp + rename). The studio app claims a
    /// request by renaming it to <c>&lt;id&gt;.json.taken</c>. In the other direction the app keeps
    /// <c>Library/AgentBridge/studio-status.json</c> current. Files only — no sockets.
    /// </summary>
    public static class StudioRequests
    {
        public const string KindPrompt = "prompt";
        public const string KindQuickEdit = "quick-edit";
        public const string KindFixConsole = "fix-console";
        public const string KindExplain = "explain";
        public const string KindBugReport = "bug-report";
        public const string KindVariant = "variant";

        /// <summary>The studio counts as connected when its status file is younger than this.</summary>
        public const long StudioFreshMs = 15000;

        const int MaxSent = 20;
        const int MaxSelection = 50;

        public sealed class Options
        {
            public bool IncludeSelection = true;
            public bool IncludeConsole;
            /// <summary>0 = logs, 1 = warnings, 2 = errors only.</summary>
            public int ConsoleMinRank = 1;
            public int ConsoleLimit = 20;
            /// <summary>Only console entries at or after this time (unix ms); 0 = everything buffered.</summary>
            public long ConsoleSinceUtcMs;
            /// <summary>Project-relative PNG, e.g. from <see cref="CaptureScreenshot"/>.</summary>
            public string ScreenshotRelative;
        }

        public struct SentRequest
        {
            public string Id;
            public string Kind;
            public string Text;
            public DateTime Time;
        }

        static readonly List<SentRequest> s_sent = new List<SentRequest>();
        static JObject s_status;
        static DateTime s_statusWrite;

        /// <summary>Requests sent from this Editor session, oldest first.</summary>
        public static IReadOnlyList<SentRequest> Sent => s_sent;

        /// <summary>Writes a request for the studio and returns its id.</summary>
        public static string Send(string kind, string text, Options options = null)
        {
            options = options ?? new Options();
            string id = Guid.NewGuid().ToString("N");
            JObject request = Build(id, kind, text, options);
            Directory.CreateDirectory(BridgePaths.Requests);
            string path = Path.Combine(BridgePaths.Requests, id + ".json");
            if (!AtomicFile.TryWrite(path, request.ToString(Formatting.Indented), out string error))
                throw new IOException("could not write the studio request: " + error);
            s_sent.Add(new SentRequest { Id = id, Kind = kind, Text = text ?? "", Time = DateTime.Now });
            if (s_sent.Count > MaxSent) s_sent.RemoveAt(0);
            Debug.Log($"[Agent Studio] sent {kind} request {id}" + (StudioConnected() ? "" : " (the studio app is not running; it will pick this up when it starts)"));
            return id;
        }

        internal static JObject Build(string id, string kind, string text, Options options)
        {
            return new JObject
            {
                ["id"] = id,
                ["kind"] = kind,
                ["text"] = text ?? "",
                ["selection"] = options.IncludeSelection ? SelectionJson() : new JArray(),
                ["scene"] = CurrentScenePath(),
                ["playMode"] = EditorApplication.isPlaying,
                ["consoleTail"] = options.IncludeConsole
                    ? ConsoleTail(options.ConsoleSinceUtcMs, options.ConsoleMinRank, options.ConsoleLimit)
                    : new JArray(),
                ["screenshot"] = string.IsNullOrEmpty(options.ScreenshotRelative) ? JValue.CreateNull() : new JValue(options.ScreenshotRelative),
                ["createdAt"] = Bridge.UtcNowMs(),
                ["unityVersion"] = Application.unityVersion,
            };
        }

        /// <summary>Active scene, or the prefab being edited in Prefab Mode.</summary>
        public static string CurrentScenePath()
        {
            PrefabStage stage = PrefabStageUtility.GetCurrentPrefabStage();
            if (stage != null && !string.IsNullOrEmpty(stage.assetPath)) return stage.assetPath;
            Scene scene = SceneManager.GetActiveScene();
            return scene.IsValid() ? scene.path ?? "" : "";
        }

        /// <summary>Assets (by path) and scene objects (by hierarchy path) in the current selection.</summary>
        public static JArray SelectionJson()
        {
            var items = new JArray();
            var seen = new HashSet<string>(StringComparer.Ordinal);
            foreach (UnityEngine.Object obj in Selection.objects)
            {
                if (obj == null || items.Count >= MaxSelection) continue;
                if (EditorUtility.IsPersistent(obj))
                {
                    string path = AssetDatabase.GetAssetPath(obj);
                    if (string.IsNullOrEmpty(path) || !seen.Add(path)) continue;
                    items.Add(new JObject { ["assetPath"] = path, ["type"] = obj.GetType().Name });
                }
                else if (obj is GameObject go)
                {
                    string h = HierarchyPath(go.transform);
                    if (!seen.Add("h:" + h)) continue;
                    items.Add(new JObject { ["hierarchyPath"] = h, ["type"] = "GameObject" });
                }
            }
            // Folders (and assets picked in the two-column Project view) only show up as GUIDs.
            foreach (string guid in Selection.assetGUIDs)
            {
                if (items.Count >= MaxSelection) break;
                string path = AssetDatabase.GUIDToAssetPath(guid);
                if (string.IsNullOrEmpty(path) || !seen.Add(path)) continue;
                Type t = AssetDatabase.GetMainAssetTypeAtPath(path);
                items.Add(new JObject
                {
                    ["assetPath"] = path,
                    ["type"] = AssetDatabase.IsValidFolder(path) ? "Folder" : (t != null ? t.Name : "Asset"),
                });
            }
            return items;
        }

        public static string HierarchyPath(Transform t)
        {
            var sb = new StringBuilder(t.name);
            for (Transform p = t.parent; p != null; p = p.parent) sb.Insert(0, p.name + "/");
            return sb.ToString();
        }

        public static JArray ConsoleTail(long sinceUtcMs, int minRank, int limit)
        {
            ConsoleLog.Flush();
            var entries = new JArray();
            foreach (ConsoleLog.Entry e in ConsoleLog.Query(sinceUtcMs, minRank, Math.Max(1, limit)))
            {
                entries.Add(new JObject
                {
                    ["level"] = e.Level,
                    ["message"] = e.Message,
                    ["stack"] = e.Stack,
                    ["utcMs"] = e.UtcMs,
                });
            }
            return entries;
        }

        /// <summary>Number of console errors/exceptions in the last <paramref name="windowMs"/>.</summary>
        public static int RecentErrorCount(long windowMs)
        {
            return ConsoleLog.Query(Bridge.UtcNowMs() - windowMs, 2, ConsoleLog.Capacity).Count;
        }

        /// <summary>
        /// Captures the Game view (Play Mode, written by Unity at the end of the frame) or the
        /// Scene view camera to <c>Library/AgentBridge/shots/req-&lt;token&gt;.png</c>.
        /// Returns the project-relative path, or null when there is nothing to capture.
        /// </summary>
        public static string CaptureScreenshot(string token)
        {
            Directory.CreateDirectory(BridgePaths.Shots);
            string abs = Path.Combine(BridgePaths.Shots, "req-" + token + ".png");
            AtomicFile.TryDelete(abs);
            if (EditorApplication.isPlaying)
            {
                ScreenCapture.CaptureScreenshot(abs);
            }
            else
            {
                SceneView view = SceneView.lastActiveSceneView;
                Camera cam = view != null ? view.camera : Camera.main;
                if (cam == null) return null;
                int w = view != null ? Mathf.Clamp((int)view.position.width, 64, 2560) : 1280;
                int h = view != null ? Mathf.Clamp((int)view.position.height, 64, 1440) : 720;
                ScreenshotCommand.RenderToPng(cam, w, h, abs);
            }
            return ProjectPaths.ToRelative(abs);
        }

        // ------------------------------------------------------------------ status

        /// <summary>Latest <c>studio-status.json</c> (cached by write time), or null.</summary>
        public static JObject ReadStatus(out long ageMs)
        {
            ageMs = -1;
            try
            {
                string path = BridgePaths.StudioStatus;
                if (!File.Exists(path))
                {
                    s_status = null;
                    return null;
                }
                DateTime written = File.GetLastWriteTimeUtc(path);
                if (s_status == null || written != s_statusWrite)
                {
                    s_status = JObject.Parse(File.ReadAllText(path, AtomicFile.Utf8NoBom));
                    s_statusWrite = written;
                }
            }
            catch (Exception)
            {
                // torn or locked: keep the previous snapshot
            }
            if (s_status != null)
            {
                long updated = JUtil.Long(s_status["updatedAt"], 0);
                ageMs = updated > 0 ? Bridge.UtcNowMs() - updated : -1;
            }
            return s_status;
        }

        public static bool StudioConnected()
        {
            ReadStatus(out long age);
            return age >= 0 && age < StudioFreshMs;
        }

        /// <summary>"pending" (waiting for the app), "picked up", or "gone".</summary>
        public static string RequestState(string id)
        {
            string pending = Path.Combine(BridgePaths.Requests, id + ".json");
            if (File.Exists(pending)) return "pending";
            if (File.Exists(pending + ".taken")) return "picked up";
            if (File.Exists(pending + ".bad")) return "rejected";
            if (s_status != null && s_status["acceptedRequests"] is JArray accepted)
            {
                foreach (JToken t in accepted)
                {
                    if ((string)t == id) return "picked up";
                }
            }
            return "gone";
        }
    }
}
