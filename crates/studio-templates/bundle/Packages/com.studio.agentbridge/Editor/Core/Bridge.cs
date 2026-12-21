using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;
using System.Threading;
using Newtonsoft.Json;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;
using Debug = UnityEngine.Debug;

namespace Studio.AgentBridge
{
    /// <summary>
    /// The Editor side of the MAGS mailbox (see docs/agentbridge-protocol.md).
    /// Requests arrive as files in <c>Library/AgentBridge/inbox</c>, responses are written to
    /// <c>outbox</c>. There is no socket, pipe or HTTP listener.
    /// </summary>
    [InitializeOnLoad]
    public static class Bridge
    {
        public const int Protocol = 1;
        internal static string Epoch { get; private set; } = Guid.NewGuid().ToString("N");
        internal static int EditorPid => s_pid;

        public const int DefaultTimeoutMs = 30000;

        /// <summary>Keep in sync with package.json "version" (used when PackageInfo is unavailable).</summary>
        public const string Version = "0.11.0-preview.2";

        const double HeartbeatIntervalSec = 1.0;
        const double InboxScanIntervalSec = 0.01;
        const int MaxRequestsPerTick = 4;
        const double TickBudgetMs = 50.0;
        const int MaxRecent = 50;

        public struct RecentCommand
        {
            public DateTime Time;
            public string Id;
            public string Command;
            public bool Ok;
            public long DurationMs;
            public string Error;
        }

        sealed class CachedRequest
        {
            public DateTime WriteTime;
            public BridgeRequest Request;
        }

        static readonly List<RecentCommand> s_recent = new List<RecentCommand>();
        static readonly List<KeyValuePair<string, string>> s_pendingWrites = new List<KeyValuePair<string, string>>();
        static readonly Dictionary<string, CachedRequest> s_parsed = new Dictionary<string, CachedRequest>(StringComparer.Ordinal);
        static double s_lastHeartbeat = double.MinValue;
        static double s_lastScan = double.MinValue;
        static List<string> s_captureSink;
        static bool s_serving;
        static string s_lastUpdateError;
        static int s_pid;
        static string s_bridgeVersion;
        static string s_currentRequestId;
        // Positive authorization belongs to this desktop request on the
        // dispatcher thread, never to an arbitrary nested editor_objects call.
        [ThreadStatic] static JObject s_snapRequest;
        internal static bool DesktopSnapRequest(JObject args) =>
            args!=null && ReferenceEquals(s_snapRequest,args);
        internal static bool IsSnapRequest(JObject args) => args!=null &&
            (args["snapProbe"]!=null || args["snapEdit"]!=null || args["snapFree"]!=null ||
             (args["action"]?.Type==JTokenType.String &&
                ((string)args["action"]=="snapQuery" || (string)args["action"]=="snapCommit")));
        static double s_lastConsoleFlush = double.MinValue;

        /// <summary>True when this Editor answers the mailbox (interactive Editor, or batch mode with -agentbridgeServe).</summary>
        public static bool IsServing => s_serving;

        public static IReadOnlyList<RecentCommand> Recent => s_recent;

        public static long LastHeartbeatUtcMs { get; private set; }

        /// <summary>Id of the request whose command is currently executing (null outside a command).</summary>
        public static string CurrentRequestId => s_currentRequestId;

        /// <summary>Installed package version (from the Package Manager), falling back to <see cref="Version"/>.</summary>
        public static string BridgeVersion
        {
            get
            {
                if (s_bridgeVersion == null)
                {
                    try
                    {
                        UnityEditor.PackageManager.PackageInfo info =
                            UnityEditor.PackageManager.PackageInfo.FindForAssembly(typeof(Bridge).Assembly);
                        s_bridgeVersion = info != null && !string.IsNullOrEmpty(info.version) ? info.version : Version;
                    }
                    catch (Exception)
                    {
                        s_bridgeVersion = Version;
                    }
                }
                return s_bridgeVersion;
            }
        }

        /// <summary>Project folder name (what Unity Hub shows).</summary>
        public static string ProjectName => Path.GetFileName(ProjectPaths.Root);

        static Bridge()
        {
            try
            {
                s_pid = Process.GetCurrentProcess().Id;
                BridgePaths.EnsureDirectories();
                s_serving = !Application.isBatchMode || BatchEntry.HasArg("-agentbridgeServe");
                ConsoleLog.Init();
                EditorApplication.update += OnUpdate;
                AssemblyReloadEvents.beforeAssemblyReload += JobStore.SaveAll;
                AssemblyReloadEvents.beforeAssemblyReload += ConsoleLog.Flush;
                EditorApplication.playModeStateChanged += OnPlayModeStateChanged;
                EditorApplication.quitting += OnQuitting;
                Application.logMessageReceived += OnLogMessage;
                EvalCommand.PurgeStaleArtifacts();
                ScreenshotCommand.PurgeOldShots();
                if (s_serving)
                {
                    RecoverInterruptedRequests();
                    WriteHeartbeat();
                }
            }
            catch (Exception e)
            {
                Debug.LogWarning("[AgentBridge] initialisation failed: " + e);
            }
        }

        public static long UtcNowMs() => DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();

        static long ToUnixMs(DateTime utc)
        {
            if (utc == DateTime.MinValue || utc == DateTime.MaxValue) return UtcNowMs();
            return new DateTimeOffset(DateTime.SpecifyKind(utc, DateTimeKind.Utc)).ToUnixTimeMilliseconds();
        }

        // ------------------------------------------------------------------ update loop

        static void OnUpdate()
        {
            try
            {
                FlushPendingWrites();
                double now = EditorApplication.timeSinceStartup;
                if (s_serving && now - s_lastHeartbeat >= HeartbeatIntervalSec)
                {
                    s_lastHeartbeat = now;
                    WriteHeartbeat();
                }
                if (now - s_lastConsoleFlush >= 0.5)
                {
                    s_lastConsoleFlush = now;
                    ConsoleLog.Flush();
                }
                JobStore.TickAll();
                if (s_serving && now - s_lastScan >= InboxScanIntervalSec)
                {
                    s_lastScan = now;
                    PumpInbox();
                }
                s_lastUpdateError = null;
            }
            catch (Exception e)
            {
                // Never throw out of EditorApplication.update; log each distinct failure once.
                string msg = e.ToString();
                if (msg != s_lastUpdateError)
                {
                    s_lastUpdateError = msg;
                    Debug.LogWarning("[AgentBridge] update error: " + e);
                }
            }
        }

        static void OnPlayModeStateChanged(PlayModeStateChange change)
        {
            try
            {
                Epoch = Guid.NewGuid().ToString("N");
                JobStore.SaveAll();
            }
            catch (Exception e)
            {
                Debug.LogWarning("[AgentBridge] failed to persist jobs: " + e.Message);
            }
        }

        static void OnQuitting()
        {
            try
            {
                JobStore.SaveAll();
                ConsoleLog.Flush();
                if (s_serving) AtomicFile.TryDelete(BridgePaths.Heartbeat);
            }
            catch (Exception)
            {
                // quitting anyway
            }
        }

        static void OnLogMessage(string condition, string stackTrace, LogType type)
        {
            try
            {
                string line = FormatLog(condition, stackTrace, type);
                if (s_captureSink != null && s_captureSink.Count < CliJobContext.MaxLogLines) s_captureSink.Add(line);
                JobStore.AppendLog(line);
            }
            catch (Exception)
            {
                // never recurse into logging
            }
        }

        static string FormatLog(string condition, string stackTrace, LogType type)
        {
            var sb = new StringBuilder();
            sb.Append('[').Append(type).Append("] ").Append(condition);
            if ((type == LogType.Error || type == LogType.Exception || type == LogType.Assert) && !string.IsNullOrEmpty(stackTrace))
            {
                string[] lines = stackTrace.Split('\n');
                for (int i = 0; i < lines.Length && i < 5; i++)
                {
                    string l = lines[i].Trim();
                    if (l.Length > 0) sb.Append("\n    ").Append(l);
                }
            }
            return sb.ToString();
        }

        /// <summary>
        /// Writes the heartbeat immediately (e.g. right before a long blocking job such as a
        /// player build, so the last heartbeat on disk carries its busyJobId).
        /// </summary>
        internal static void ForceHeartbeat()
        {
            if (!s_serving) return;
            s_lastHeartbeat = EditorApplication.timeSinceStartup;
            WriteHeartbeat();
        }

        static void WriteHeartbeat()
        {
            CliJobContext busy = JobStore.ExclusiveJob;
            var hb = new JObject
            {
                ["protocol"] = Protocol,
                ["bridgeVersion"] = BridgeVersion,
#if STUDIO_HAS_TIMELINE
                ["cameraInterpolation"] = 1,
                ["cutsceneProvenance"] = 1,
#endif
                ["unityVersion"] = Application.unityVersion,
                ["projectPath"] = ProjectPaths.RootForward,
                ["projectName"] = ProjectName,
                ["pid"] = s_pid,
                ["isPlaying"] = EditorApplication.isPlaying,
                ["isCompiling"] = EditorApplication.isCompiling,
                ["isUpdating"] = EditorApplication.isUpdating,
                ["busyJobId"] = busy != null ? (JToken)busy.Id : JValue.CreateNull(),
                ["utcMs"] = UtcNowMs(),
            };
            if (AtomicFile.TryWrite(BridgePaths.Heartbeat, hb.ToString(Formatting.None), out _))
                LastHeartbeatUtcMs = UtcNowMs();
        }

        // ------------------------------------------------------------------ inbox

        static DateTime SafeWriteTime(string path)
        {
            try { return File.GetLastWriteTimeUtc(path); }
            catch (Exception) { return DateTime.MaxValue; }
        }

        // Background Editors may call EditorApplication.update only a few
        // times a second. The foreground preview timer can service a single
        // read or begin on the main thread. Never advance a write, a job or a
        // request ahead of another client's work from a render callback.
        internal static void PollPreviewControl(string owner)
        {
            if (!s_serving || s_currentRequestId!=null || string.IsNullOrEmpty(owner) ||
                JobStore.ExclusiveJob!=null || EditorApplication.isPlayingOrWillChangePlaymode ||
                EditorApplication.isUpdating || EditorApplication.isCompiling) return;
            try
            {
                var files=Directory.GetFiles(BridgePaths.Inbox,"*.json");
                if (files.Length!=1) return;
                var path=files[0];
                if (new FileInfo(path).Length>4096) return;
                TryHandle(path,SafeWriteTime(path),owner);
            }
            catch (IOException) { } // The normal update owns races and recovery.
            catch (UnauthorizedAccessException) { }
        }

        static void PumpInbox()
        {
            string[] files;
            try
            {
                files = Directory.GetFiles(BridgePaths.Inbox, "*.json");
            }
            catch (Exception)
            {
                BridgePaths.EnsureDirectoriesSafe();
                return;
            }
            if (files.Length == 0)
            {
                if (s_parsed.Count > 0) s_parsed.Clear();
                return;
            }

            var ordered = files
                .Where(f => f.EndsWith(".json", StringComparison.OrdinalIgnoreCase))
                .Select(f => new KeyValuePair<string, DateTime>(f, SafeWriteTime(f)))
                .OrderBy(kv => kv.Value)
                .ThenBy(kv => kv.Key, StringComparer.Ordinal)
                .ToList();

            var sw = Stopwatch.StartNew();
            int handled = 0;
            foreach (KeyValuePair<string, DateTime> f in ordered)
            {
                if (handled >= MaxRequestsPerTick || sw.Elapsed.TotalMilliseconds > TickBudgetMs) break;
                if (TryHandle(f.Key, f.Value)) handled++;
            }

            if (s_parsed.Count > files.Length)
            {
                var present = new HashSet<string>(files, StringComparer.Ordinal);
                foreach (string stale in s_parsed.Keys.Where(k => !present.Contains(k)).ToList()) s_parsed.Remove(stale);
            }
        }

        /// <summary>Returns true when the request was consumed (answered or started), false when deferred.</summary>
        static bool TryHandle(string path, DateTime writeTime, string previewOwner=null)
        {
            string stem = Path.GetFileNameWithoutExtension(path);
            if (!BridgeRequest.IsSafeId(stem))
            {
                if (previewOwner!=null) return false;
                AtomicFile.TryDelete(path);
                return true;
            }
            string outPath = BridgePaths.OutboxFile(stem);

            BridgeRequest req;
            if (s_parsed.TryGetValue(path, out CachedRequest cached) && cached.WriteTime == writeTime)
            {
                req = cached.Request;
            }
            else
            {
                string text;
                try
                {
                    text = File.ReadAllText(path, AtomicFile.Utf8NoBom);
                }
                catch (Exception)
                {
                    return false; // locked; retry next tick
                }
                try
                {
                    req = BridgeRequest.Parse(text, stem, ToUnixMs(writeTime));
                }
                catch (Exception e)
                {
                    if (previewOwner!=null) return false;
                    if (Take(path, out string taken))
                    {
                        WriteResponse(outPath, BuildResponse(stem, false, null, "malformed request: " + e.Message, null, 0));
                        RecordRecent(stem, "?", false, 0, "malformed request");
                        AtomicFile.TryDelete(taken);
                    }
                    return true;
                }
                s_parsed[path] = new CachedRequest { WriteTime = writeTime, Request = req };
            }

            if (previewOwner!=null)
            {
                if (req.Command!="editor_objects" || req.Args?["editorEpoch"]?.Type!=JTokenType.String || (string)req.Args["editorEpoch"]!=Epoch) return false;
                if (req.Args["action"]?.Type!=JTokenType.String) return false;
                var action=(string)req.Args["action"];
                if (action!="status" && !(action=="begin" && !IsSnapRequest(req.Args) && req.Args["owner"]?.Type==JTokenType.String && (string)req.Args["owner"]==previewOwner))
                    return false;
            }
            CommandEntry entry = CommandRegistry.Find(req.Command);
            if (entry == null)
            {
                Reject(path, outPath, req, $"unknown command '{req.Command}'. Known commands: " +
                                           string.Join(", ", CommandRegistry.All.Keys.OrderBy(k => k, StringComparer.Ordinal)));
                return true;
            }

            string blocked = BlockReason(entry);
            if (blocked != null)
            {
                if (UtcNowMs() > req.DeadlineUtcMs)
                {
                    Reject(path, outPath, req, $"timed out after {req.TimeoutMs} ms waiting for the Editor ({blocked})");
                    return true;
                }
                return false; // deferred: stays in the inbox
            }

            if (UtcNowMs() > req.DeadlineUtcMs)
            {
                Reject(path, outPath, req, $"timed out after {req.TimeoutMs} ms before execution");
                return true;
            }

            if (!Take(path, out string takenPath)) return false;
            s_parsed.Remove(path);
            try
            {
                Execute(req, entry, outPath, false);
            }
            finally
            {
                AtomicFile.TryDelete(takenPath);
            }
            return true;
        }

        /// <summary>Claims an inbox file by renaming it so it is never executed twice.</summary>
        static bool Take(string path, out string taken)
        {
            taken = path + ".taken";
            try
            {
                if (File.Exists(taken)) File.Delete(taken);
                File.Move(path, taken);
                return true;
            }
            catch (Exception)
            {
                return false;
            }
        }

        static void Reject(string path, string outPath, BridgeRequest req, string error)
        {
            if (!Take(path, out string taken)) return;
            s_parsed.Remove(path);
            WriteResponse(outPath, BuildResponse(req.Id, false, null, error, null, 0));
            RecordRecent(req.Id, req.Command, false, 0, error);
            AtomicFile.TryDelete(taken);
        }

        static string BlockReason(CommandEntry e)
        {
            if (e.Name == "ping") return null;
            if (EditorApplication.isCompiling) return "compiling scripts";
            if (EditorApplication.isUpdating) return "importing assets";
            CliJobContext busy = JobStore.ExclusiveJob;
            if (busy != null && (e.Attribute.Exclusive || !e.Attribute.AllowWhilePlaying))
                return "busy with " + busy.Command + " job " + busy.Id;
            if (EditorApplication.isPlayingOrWillChangePlaymode && !e.Attribute.AllowWhilePlaying)
                return "Editor is in play mode";
            return null;
        }

        /// <summary>
        /// Answers <c>*.json.taken</c> files left behind by a crash or Editor restart so the
        /// caller does not wait for its full timeout.
        /// </summary>
        static void RecoverInterruptedRequests()
        {
            string[] taken;
            try
            {
                taken = Directory.GetFiles(BridgePaths.Inbox, "*.taken");
            }
            catch (Exception)
            {
                return;
            }
            foreach (string t in taken)
            {
                string name = Path.GetFileName(t);
                if (!name.EndsWith(".json.taken", StringComparison.OrdinalIgnoreCase)) continue;
                string stem = name.Substring(0, name.Length - ".json.taken".Length);
                if (BridgeRequest.IsSafeId(stem) && !JobStore.HasJob(stem))
                {
                    WriteResponse(BridgePaths.OutboxFile(stem),
                        BuildResponse(stem, false, null, "interrupted: the Editor restarted or reloaded while executing this request", null, 0));
                }
                AtomicFile.TryDelete(t);
            }
        }

        // ------------------------------------------------------------------ execution

        internal static void Execute(BridgeRequest req, CommandEntry entry, string responsePath, bool exitOnComplete)
        {
            var sw = Stopwatch.StartNew();
            var logs = new List<string>();
            object ret = null;
            string error = null;

            List<string> previousSink = s_captureSink;
            string previousRequest = s_currentRequestId;
            var previousSnap = s_snapRequest;
            s_snapRequest = null;
            s_captureSink = logs;
            s_currentRequestId = req.Id;
            try
            {
                if (req.Args["editorEpoch"] != null && (string)req.Args["editorEpoch"] != Epoch)
                    throw new CliException("Editor session changed. Refresh before continuing.");
                if (req.Command=="build_scene_order" && (req.Role!="studio" || exitOnComplete))
                    throw new CliException("Scene order requires the attached desktop.");
                if (req.Command=="editor_objects" &&
                    ((string)req.Args["action"]=="selectGroup" || (string)req.Args["action"]=="editGroupLights" || (string)req.Args["action"]=="editGroupBoolean") &&
                    (req.Role!="studio" || exitOnComplete))
                    throw new CliException("Group selection and editing require the attached desktop.");
                if (req.Command=="editor_objects" && (string)req.Args["action"]=="inspectPinned" &&
                    (req.Role!="studio" || exitOnComplete))
                    throw new CliException("Pinned inspection requires the attached desktop.");
                if (req.Command=="editor_objects" && (string)req.Args["action"]=="inspect" &&
                    ((string)req.Args["op"]=="revert" || (string)req.Args["op"]=="createUiChild" ||
                     (string)req.Args["op"]=="addUrp" || (string)req.Args["op"]=="addAudioFilter" ||
                     (string)req.Args["op"]=="addParticles" || (string)req.Args["op"]=="setElement") &&
                    (req.Role!="studio" || exitOnComplete))
                    throw new CliException("This Inspector review requires the attached desktop.");
                if ((req.Command=="lighting_study" || req.Command=="lighting_apply_reviewed" ||
                    req.Command=="lighting_restore_reviewed" || req.Command=="lighting_bake_reviewed" ||
                    (req.Command=="lighting_bake_status" && req.Args["ticket"]!=null) ||
                    (req.Command=="lighting_snapshot" && (req.Args["reviewPlan"]!=null || req.Args["reviewFrame"]!=null))) &&
                    (req.Role!="studio" || exitOnComplete))
                    throw new CliException("Lighting comparison requires the attached desktop.");
                if (req.Command=="destructible_build_reviewed" && (req.Role!="studio" || exitOnComplete))
                    throw new CliException("Destructible prefab review requires the attached desktop.");
                if (req.Command=="dress_scene_reviewed" && (req.Role!="studio" || exitOnComplete))
                    throw new CliException("Dressing review requires the attached desktop.");
                if (req.Command=="data_table_reviewed" && (req.Role!="studio" || exitOnComplete))
                    throw new CliException("Balance review requires the attached desktop.");
                if (req.Command=="cutscene_cue_read" && (req.Role!="studio" || exitOnComplete))
                    throw new CliException("Cue timing readback requires the attached desktop.");
                if (req.Command=="cutscene_camera_read" && (req.Role!="studio" || exitOnComplete))
                    throw new CliException("Camera key readback requires the attached desktop.");
                if ((req.Command=="animation_clip_read" || req.Command=="animation_pose_read" || req.Command=="animation_source_clips" || req.Command=="animation_source_clip_keys" || req.Command=="animation_source_clip_pose") && (req.Role!="studio" || exitOnComplete))
                    throw new CliException("Animation clip inspection requires the attached desktop.");
                if (req.Command=="cutscene_animator" && (req.Role!="studio" || exitOnComplete))
                    throw new CliException("Animator cue lookup requires the attached desktop.");
                if (req.Command=="editor_ink_preview" && (req.Role!="studio" || exitOnComplete))
                    throw new CliException("Ink story playback requires the attached desktop.");
                if (req.Command=="forge_preflight" && (req.Role!="studio" || !exitOnComplete))
                    throw new CliException("Forge preflight requires a dedicated desktop scratch import.");
                if (req.Command=="editor_objects" && (string)req.Args["action"]=="saveAs" &&
                    req.Args["saveAsScope"]!=null && (req.Role!="studio" || exitOnComplete))
                    throw new CliException("Scoped Save As requires the attached desktop.");
                if (req.Command=="editor_objects" && req.Role!="studio" &&
                    ((string)req.Args["action"]=="newScene" || (string)req.Args["action"]=="openScene"))
                    throw new CliException("Scene dialogs require the desktop.");
                if (req.Command=="editor_objects" && req.Role!="studio" &&
                    ((string)req.Args["action"]=="assetUsage" || (string)req.Args["action"]=="assetVerify" || (string)req.Args["action"]=="assetMove" || (string)req.Args["action"]=="assetPlan" || (string)req.Args["action"]=="assetLocate"))
                    throw new CliException("Project asset organization requires the desktop.");
                if (req.Command=="editor_objects" && (string)req.Args["action"]=="assetPivot" &&
                    (req.Role!="studio" || exitOnComplete))
                    throw new CliException("Sprite pivot review requires the attached desktop.");
                if (req.Command=="editor_objects" && (string)req.Args["action"]=="hierarchyView" &&
                    (req.Role!="studio" || exitOnComplete))
                    throw new CliException("Hierarchy visibility requires the attached desktop.");
                if (req.Command=="editor_objects" && (string)req.Args["action"]=="hierarchyMove" &&
                    (req.Role!="studio" || exitOnComplete))
                    throw new CliException("Moving Hierarchy objects requires the attached desktop.");
                if (req.Command=="editor_objects" && req.Role!="studio" &&
                    ((string)req.Args["action"]=="reviewDelete" || (string)req.Args["action"]=="deleteObject"))
                    throw new CliException("Hierarchy deletion requires the desktop.");
                if (req.Command=="editor_objects" && IsSnapRequest(req.Args))
                {
                    if (req.Role!="studio" || exitOnComplete)
                        throw new CliException("Scene snapping requires the attached desktop.");
                    s_snapRequest=req.Args;
                }
                ret = entry.Invoke(req.Args);
            }
            catch (Exception e)
            {
                error = Describe(e);
            }
            finally
            {
                s_captureSink = previousSink;
                s_currentRequestId = previousRequest;
                s_snapRequest = previousSnap;
            }

            if (error == null && ret is CliAsync job)
            {
                try
                {
                    JobStore.Start(req, entry, job, responsePath, exitOnComplete, logs);
                    return;
                }
                catch (Exception e)
                {
                    error = Describe(e);
                }
            }

            JToken result = null;
            if (error == null)
            {
                try
                {
                    result = JsonValue.From(ret);
                }
                catch (Exception e)
                {
                    error = "failed to serialise result: " + e.Message;
                }
            }

            long ms = sw.ElapsedMilliseconds;
            string json = BuildResponse(req.Id, error == null, result, error, logs, ms);
            RecordRecent(req.Id, req.Command, error == null, ms, error);
            if (exitOnComplete)
            {
                WriteResponseNow(responsePath, json);
                EditorApplication.Exit(error == null ? 0 : 1);
                return;
            }
            WriteResponse(responsePath, json);
        }

        /// <summary>Executes one request in batch mode (see <see cref="BatchEntry.Run"/>).</summary>
        internal static void RunBatchRequest(string requestPath, string responsePath)
        {
            BridgeRequest req;
            string stem = Path.GetFileNameWithoutExtension(requestPath);
            try
            {
                req = BridgeRequest.Parse(File.ReadAllText(requestPath, AtomicFile.Utf8NoBom),
                    BridgeRequest.IsSafeId(stem) ? stem : "batch", UtcNowMs());
            }
            catch (Exception e)
            {
                WriteResponseNow(responsePath, BuildResponse(BridgeRequest.IsSafeId(stem) ? stem : "batch", false, null,
                    "malformed request: " + e.Message, null, 0));
                EditorApplication.Exit(2);
                return;
            }

            // Unity start-up can take minutes; in batch mode the timeout counts from now.
            req.CreatedUtcMs = UtcNowMs();

            CommandEntry entry = CommandRegistry.Find(req.Command);
            if (entry == null)
            {
                WriteResponseNow(responsePath, BuildResponse(req.Id, false, null, $"unknown command '{req.Command}'", null, 0));
                EditorApplication.Exit(2);
                return;
            }
            Execute(req, entry, responsePath, true);
        }

        internal static string Describe(Exception e)
        {
            while ((e is TargetInvocationException || e is AggregateException) && e.InnerException != null)
                e = e.InnerException;
            if (e is CliException) return e.Message;
            string stack = e.StackTrace ?? "";
            if (stack.Length > 2000) stack = stack.Substring(0, 2000) + "...";
            return e.GetType().Name + ": " + e.Message + (stack.Length > 0 ? "\n" + stack : "");
        }

        // ------------------------------------------------------------------ responses

        internal static string BuildResponse(string id, bool ok, JToken result, string error, IEnumerable<string> logs, long durationMs)
        {
            var logArray = new JArray();
            if (logs != null)
            {
                foreach (string l in logs) logArray.Add(l);
            }
            var o = new JObject
            {
                ["protocol"] = Protocol,
                ["id"] = id,
                ["ok"] = ok,
                ["result"] = ok && result != null ? result : JValue.CreateNull(),
                ["error"] = ok ? JValue.CreateNull() : (JToken)(error ?? "unknown error"),
                ["logs"] = logArray,
                ["durationMs"] = durationMs,
            };
            return o.ToString(Formatting.None);
        }

        static void SaveDesktopReceipt(string path, string json)
        {
            try
            {
                string id = Path.GetFileNameWithoutExtension(path);
                if (!Guid.TryParseExact(id, "D", out _) || path != BridgePaths.OutboxFile(id)) return;
                string folder = Path.Combine(BridgePaths.Root, "studio-receipts");
                if (!File.Exists(Path.Combine(folder, id + ".pending")) ||
                    (File.GetAttributes(folder) & FileAttributes.ReparsePoint) != 0) return;
                var result = JObject.Parse(json);
                if ((string)result["id"] != id || (int?)result["protocol"] != Protocol ||
                    result["ok"]?.Type != JTokenType.Boolean) return;
                string error = (string)result["error"] ?? "";
                if (error.StartsWith("interrupted:", StringComparison.Ordinal) ||
                    error.StartsWith("failed to serialise result:", StringComparison.Ordinal)) return;
                var receipt = new JObject { ["protocol"] = Protocol, ["id"] = id, ["ok"] = (bool)result["ok"] };
                AtomicFile.TryWrite(Path.Combine(folder, id + ".json"), receipt.ToString(Formatting.None), out _);
            }
            catch (Exception ex) when (ex is IOException || ex is UnauthorizedAccessException ||
                ex is ArgumentException || ex is JsonException || ex is InvalidCastException || ex is FormatException)
            {
                // A missing receipt leaves the desktop locked after a lost
                // acknowledgement. Always deliver the original response.
            }
        }

        internal static void WriteResponse(string path, string json)
        {
            // Keep the terminal status independently of outbox delivery. No
            // paths, logs, values or command arguments go into this receipt.
            SaveDesktopReceipt(path, json);
            if (!AtomicFile.TryWrite(path, json, out _))
                s_pendingWrites.Add(new KeyValuePair<string, string>(path, json));
        }

        /// <summary>Synchronous write with retries; used right before EditorApplication.Exit.</summary>
        internal static void WriteResponseNow(string path, string json)
        {
            string lastError = null;
            for (int attempt = 0; attempt < 20; attempt++)
            {
                if (AtomicFile.TryWrite(path, json, out lastError)) return;
                Thread.Sleep(50);
            }
            Debug.LogError($"[AgentBridge] could not write response to {path}: {lastError}");
        }

        static void FlushPendingWrites()
        {
            if (s_pendingWrites.Count == 0) return;
            for (int i = s_pendingWrites.Count - 1; i >= 0; i--)
            {
                KeyValuePair<string, string> w = s_pendingWrites[i];
                if (AtomicFile.TryWrite(w.Key, w.Value, out _)) s_pendingWrites.RemoveAt(i);
            }
        }

        internal static void RecordRecent(string id, string command, bool ok, long durationMs, string error)
        {
            s_recent.Add(new RecentCommand
            {
                Time = DateTime.Now,
                Id = id,
                Command = command,
                Ok = ok,
                DurationMs = durationMs,
                Error = error,
            });
            if (s_recent.Count > MaxRecent) s_recent.RemoveAt(0);
        }

        /// <summary>
        /// Aborts active jobs, deletes pending requests and responses older than a minute.
        /// Used by the Agent Bridge window.
        /// </summary>
        public static void ClearMailbox()
        {
            JobStore.AbortAll("mailbox cleared from the Agent Bridge window");
            s_parsed.Clear();
            DeleteAll(BridgePaths.Inbox, "*", TimeSpan.Zero);
            DeleteAll(BridgePaths.Outbox, "*", TimeSpan.FromMinutes(1));
        }

        static void DeleteAll(string dir, string pattern, TimeSpan minAge)
        {
            try
            {
                foreach (string f in Directory.GetFiles(dir, pattern))
                {
                    if (minAge > TimeSpan.Zero && DateTime.UtcNow - SafeWriteTime(f) < minAge) continue;
                    AtomicFile.TryDelete(f);
                }
            }
            catch (Exception)
            {
                // directory missing
            }
        }
    }
}
