using System;
using System.Collections.Generic;
using System.IO;
using System.Text;
using Newtonsoft.Json;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;
using UnityEngine.SceneManagement;
#if STUDIO_HAS_INPUTSYSTEM
using UnityEngine.InputSystem;
using UnityEngine.InputSystem.Controls;
using UnityEngine.InputSystem.LowLevel;
#endif

namespace Studio.AgentBridge
{
    /// <summary>
    /// <c>input_record</c>: records a human playtest into <c>Tests/Replays/&lt;name&gt;/</c> —
    /// <c>replay.json</c> (input replay format v1, playable with <c>input_replay</c>),
    /// <c>log.json</c> (console errors/exceptions with timestamps, screenshot list) and
    /// <c>shots/*.png</c> (Game view every <c>screenshotEverySec</c> seconds of game time).
    /// </summary>
    internal static class InputRecordCommand
    {
        [CliCommand("input_record", AllowWhilePlaying = true,
            Description = "Record a playtest (Input System devices, periodic Game-view screenshots, console errors) into Tests/Replays/<name>/.")]
        public static object Run(JObject args)
        {
            string action = CliArgs.Str(args, "action", "status");
            switch (action)
            {
                case "start":
                    return PlaytestRecorder.Start(
                        CliArgs.Str(args, "name"),
                        CliArgs.Float(args, "screenshotEverySec", 5f),
                        CliArgs.Bool(args, "enterPlayMode", true),
                        CliArgs.Str(args, "description"),
                        CliArgs.Float(args, "positionEverySec", 0.25f),
                        CliArgs.Str(args, "track"));
                case "stop":
                    return PlaytestRecorder.Stop(CliArgs.Bool(args, "exitPlayMode", false), "stopped");
                case "status":
                    return PlaytestRecorder.Status();
                default:
                    throw new CliException("action must be start, stop or status");
            }
        }
    }

    /// <summary>
    /// Records what the player loop sees: after every player input update (dynamic or fixed) the
    /// Keyboard, Mouse and Gamepad controls are compared with their previous values and changes
    /// become replay events stamped with game time since the recording began (<c>Time.time</c>,
    /// the clock <c>input_replay</c> uses). State lives in <c>Library/AgentBridge/recording.json</c>
    /// so a recording armed in Edit Mode survives the domain reload of entering Play Mode.
    /// </summary>
    [InitializeOnLoad]
    internal static class PlaytestRecorder
    {
        const int MaxEvents = 200000;
        const int MaxErrors = 500;
        const int MaxShots = 400;
        const int MaxTutorialEvents = 5000;
        const string ReplaysRoot = "Tests/Replays";
        /// <summary>Debug.Log prefix of the tutorial starter kit's step events (kept in log.json → tutorial).</summary>
        const string TutorialPrefix = "[StudioTutorial] ";
        const int MaxPositions = 100000;
        const int MaxTelemetry = 20000;
        const string DefaultTrack = "tag:Player";

        static JObject s_state;
        static JArray s_events = new JArray();
        static JArray s_errors = new JArray();
        static JArray s_shots = new JArray();
        static JArray s_tutorial = new JArray();
        // 0.7.0 heatmap data: [t, x, y, z] of the tracked object and StudioTelemetry events
        static JArray s_positions = new JArray();
        static JArray s_telemetry = new JArray();
        static readonly Dictionary<string, JToken> s_last = new Dictionary<string, JToken>();
        static int s_frames;
        static int s_warnings;
        static float s_nextShot;
        static float s_nextPos;
        static bool s_hooked;
        static bool s_truncated;
        static Transform s_tracked;
        static float s_nextTrackSearch;
        static Delegate s_telemetryHandler;
        static System.Reflection.EventInfo s_telemetryEvent;

        static string StatePath => Path.Combine(BridgePaths.Root, "recording.json");

        static PlaytestRecorder()
        {
            EditorApplication.playModeStateChanged += OnPlayModeChanged;
            AssemblyReloadEvents.beforeAssemblyReload += OnBeforeReload;
            EditorApplication.delayCall += Resume;
        }

        /// <summary>True while a recording is armed (waiting for Play) or running.</summary>
        public static bool IsActive
        {
            get
            {
                LoadState();
                return s_state != null && JUtil.Bool(s_state["active"], false);
            }
        }

        public static bool IsRecording => s_hooked;

        public static string ActiveName => s_state != null ? (string)s_state["name"] : null;

        public static int ErrorCount => s_errors.Count;

        public static float Elapsed => s_hooked ? Now() : 0f;

        /// <param name="positionEverySec">Game seconds between position samples of <paramref name="track"/> (0 = none).</param>
        /// <param name="track">What to follow for heatmaps: a hierarchy path or <c>tag:&lt;Tag&gt;</c> (default <c>tag:Player</c>).</param>
        public static JObject Start(string name, float everySec, bool enterPlayMode, string description, float positionEverySec = 0.25f, string track = null)
        {
#if STUDIO_HAS_INPUTSYSTEM
            if (IsActive) throw new CliException($"already recording '{ActiveName}' — stop it first");
            if (JobStore.ExclusiveJob != null)
                throw new CliException("a play-mode job (" + JobStore.ExclusiveJob.Command + ") is running; record after it finishes");

            string safe = SafeName(name);
            string dir = ReplaysRoot + "/" + safe;
            for (int n = 2; File.Exists(Path.Combine(ProjectPaths.Full(dir), "replay.json")); n++)
                dir = ReplaysRoot + "/" + safe + "-" + n;
            Directory.CreateDirectory(Path.Combine(ProjectPaths.Full(dir), "shots"));

            JToken last = s_state != null ? s_state["last"] : null;
            s_state = new JObject
            {
                ["active"] = true,
                ["armed"] = !EditorApplication.isPlaying,
                ["name"] = Path.GetFileName(dir),
                ["dir"] = dir,
                ["every"] = Math.Max(0f, everySec),
                ["posEvery"] = positionEverySec > 0f ? Math.Max(0.02f, Math.Min(10f, positionEverySec)) : 0f,
                ["track"] = string.IsNullOrWhiteSpace(track) ? DefaultTrack : track.Trim(),
                ["description"] = description ?? "",
                ["startedUtcMs"] = Bridge.UtcNowMs(),
                ["scene"] = SceneManager.GetActiveScene().path,
                ["unityVersion"] = Application.unityVersion,
                ["last"] = last ?? JValue.CreateNull(),
            };
            ResetBuffers();
            SaveState();
            if (EditorApplication.isPlaying)
                Hook();
            else if (enterPlayMode)
                EditorApplication.EnterPlaymode();
            return Status();
#else
            throw new CliException("input_record requires the Input System package (com.unity.inputsystem).");
#endif
        }

        public static JObject Stop(bool exitPlayMode, string reason)
        {
            if (!IsActive) throw new CliException("no playtest is being recorded");
            if (!s_hooked && s_events.Count == 0)
            {
                // Armed but Play was never pressed: cancel instead of saving an empty replay.
                string dir = (string)s_state["dir"];
                JToken last = s_state["last"];
                s_state = new JObject { ["active"] = false, ["last"] = last ?? JValue.CreateNull() };
                SaveState();
                TryDeleteEmptyDir(ProjectPaths.Full(dir));
                return new JObject { ["cancelled"] = true, ["dir"] = dir };
            }
            JObject summary = Finish(reason);
            if (exitPlayMode && EditorApplication.isPlaying) EditorApplication.ExitPlaymode();
            return summary;
        }

        public static JObject Status()
        {
            LoadState();
            bool active = s_state != null && JUtil.Bool(s_state["active"], false);
            var o = new JObject
            {
#if STUDIO_HAS_INPUTSYSTEM
                ["available"] = true,
#else
                ["available"] = false,
#endif
                ["recording"] = active && s_hooked,
                ["armed"] = active && !s_hooked,
                ["name"] = active ? s_state["name"] : JValue.CreateNull(),
                ["dir"] = active ? s_state["dir"] : JValue.CreateNull(),
                ["elapsedS"] = Math.Round(Elapsed, 2),
                ["events"] = s_events.Count,
                ["errors"] = s_errors.Count,
                ["shots"] = s_shots.Count,
                ["tutorialEvents"] = s_tutorial.Count,
                ["positions"] = s_positions.Count,
                ["telemetry"] = s_telemetry.Count,
                ["isPlaying"] = EditorApplication.isPlaying,
                ["last"] = s_state != null && s_state["last"] != null ? s_state["last"] : JValue.CreateNull(),
            };
            return o;
        }

        /// <summary>Agent Studio window buttons.</summary>
        internal static void StartFromUi()
        {
            try
            {
                Start(null, 5f, true, "recorded from the Agent Studio window");
            }
            catch (CliException e)
            {
                EditorUtility.DisplayDialog("Record playtest", e.Message, "OK");
            }
        }

        internal static void StopFromUi()
        {
            try
            {
                JObject r = Stop(false, "stopped");
                Debug.Log($"[Studio] playtest saved to {(string)r["dir"]} ({r["durationS"]} s, {r["events"]} input events, {r["errors"]} error(s))");
            }
            catch (CliException e)
            {
                EditorUtility.DisplayDialog("Record playtest", e.Message, "OK");
            }
        }

        // ------------------------------------------------------------------ lifecycle

        static void Resume()
        {
            LoadState();
            if (s_state == null || !JUtil.Bool(s_state["active"], false) || s_hooked) return;
            LoadPartial();
            if (EditorApplication.isPlaying)
            {
                Hook();
            }
            else if (!JUtil.Bool(s_state["armed"], false) && !EditorApplication.isPlayingOrWillChangePlaymode)
            {
                // The Editor restarted (or play mode ended during a reload) mid-recording: keep what we have.
                Finish("editor reloaded");
            }
        }

        static void OnPlayModeChanged(PlayModeStateChange change)
        {
            if (change == PlayModeStateChange.EnteredPlayMode)
            {
                LoadState();
                if (s_state != null && JUtil.Bool(s_state["active"], false) && !s_hooked)
                {
                    LoadPartial();
                    Hook();
                }
            }
            else if (change == PlayModeStateChange.ExitingPlayMode && s_hooked)
            {
                Finish("play mode ended");
            }
        }

        static void OnBeforeReload()
        {
            if (!s_hooked) return;
            // Recompile during play: keep the buffers across the reload.
            var partial = new JObject
            {
                ["events"] = s_events,
                ["errors"] = s_errors,
                ["shots"] = s_shots,
                ["tutorial"] = s_tutorial,
                ["positions"] = s_positions,
                ["telemetry"] = s_telemetry,
                ["frames"] = s_frames,
                ["warnings"] = s_warnings,
                ["nextShot"] = s_nextShot,
                ["nextPos"] = s_nextPos,
                ["lastValues"] = JObject.FromObject(s_last),
            };
            WriteJson(Path.Combine(ProjectPaths.Full((string)s_state["dir"]), ".partial.json"), partial);
            Unhook();
        }

        static void Hook()
        {
#if STUDIO_HAS_INPUTSYSTEM
            if (s_hooked) return;
            if (JUtil.IsNull(s_state["t0"])) s_state["t0"] = Time.time;
            s_state["armed"] = false;
            if (string.IsNullOrEmpty((string)s_state["scene"])) s_state["scene"] = SceneManager.GetActiveScene().path;
            SaveState();
            float every = (float)JUtil.Double(s_state["every"], 5);
            if (s_nextShot <= 0f) s_nextShot = every > 0 ? Math.Min(1f, every) : float.MaxValue;
            InputSystem.onAfterUpdate += OnAfterInputUpdate;
            Application.logMessageReceived += OnLog;
            EditorApplication.update += OnEditorUpdate;
            HookTelemetry();
            s_tracked = null;
            s_nextTrackSearch = 0f;
            s_hooked = true;
#endif
        }

        static void Unhook()
        {
#if STUDIO_HAS_INPUTSYSTEM
            InputSystem.onAfterUpdate -= OnAfterInputUpdate;
#endif
            Application.logMessageReceived -= OnLog;
            EditorApplication.update -= OnEditorUpdate;
            UnhookTelemetry();
            s_tracked = null;
            s_hooked = false;
        }

        // ------------------------------------------------------------------ heatmap data (0.7.0)

        /// <summary>
        /// Subscribes to <c>Game.Starter.StudioTelemetry.Recorded</c> (the starter kit's runtime API) by
        /// reflection, so the bridge does not depend on the game's assemblies.
        /// </summary>
        static void HookTelemetry()
        {
            UnhookTelemetry();
            try
            {
                foreach (System.Reflection.Assembly asm in AppDomain.CurrentDomain.GetAssemblies())
                {
                    Type t = asm.GetType("Game.Starter.StudioTelemetry", false);
                    if (t == null) continue;
                    System.Reflection.EventInfo ev = t.GetEvent("Recorded", System.Reflection.BindingFlags.Public | System.Reflection.BindingFlags.Static);
                    if (ev == null || ev.EventHandlerType != typeof(Action<string, Vector3, string>)) continue;
                    s_telemetryHandler = new Action<string, Vector3, string>(OnTelemetry);
                    ev.AddEventHandler(null, s_telemetryHandler);
                    s_telemetryEvent = ev;
                    return;
                }
            }
            catch (Exception e)
            {
                Debug.LogWarning("[Studio] input_record: telemetry hook failed: " + e.Message);
            }
        }

        static void UnhookTelemetry()
        {
            if (s_telemetryEvent == null || s_telemetryHandler == null) return;
            try
            {
                s_telemetryEvent.RemoveEventHandler(null, s_telemetryHandler);
            }
            catch (Exception)
            {
                // the game assembly was reloaded; nothing to remove
            }
            s_telemetryEvent = null;
            s_telemetryHandler = null;
        }

        static void OnTelemetry(string name, Vector3 p, string data)
        {
            if (!s_hooked || string.IsNullOrEmpty(name) || s_telemetry.Count >= MaxTelemetry) return;
            s_telemetry.Add(new JObject
            {
                ["t"] = Math.Round(Now(), 3),
                ["name"] = Clip(name, 64),
                ["p"] = new JArray(Math.Round(p.x, 3), Math.Round(p.y, 3), Math.Round(p.z, 3)),
                ["data"] = Clip(data, 256),
            });
        }

        static Transform ResolveTracked()
        {
            if (s_tracked != null) return s_tracked;
            float now = Time.realtimeSinceStartup;
            if (now < s_nextTrackSearch) return null;
            s_nextTrackSearch = now + 1f; // the player may spawn later: look again once a second
            string track = s_state != null ? (string)s_state["track"] : null;
            if (string.IsNullOrEmpty(track)) track = DefaultTrack;
            try
            {
                GameObject go = track.StartsWith("tag:", StringComparison.Ordinal) ? GameObject.FindWithTag(track.Substring(4)) : GameObject.Find(track);
                s_tracked = go != null ? go.transform : null;
            }
            catch (UnityException)
            {
                s_tracked = null; // undefined tag
            }
            return s_tracked;
        }

        static void SamplePosition(float t)
        {
            float every = s_state != null ? (float)JUtil.Double(s_state["posEvery"], 0.25) : 0f;
            if (every <= 0f || t < s_nextPos || s_positions.Count >= MaxPositions) return;
            Transform tr = ResolveTracked();
            if (tr == null) return;
            s_nextPos = t + every;
            Vector3 p = tr.position;
            s_positions.Add(new JArray(Math.Round(t, 3), Math.Round(p.x, 3), Math.Round(p.y, 3), Math.Round(p.z, 3)));
        }

        /// <summary>Commit, branch and app version of the project (reads .git without running git).</summary>
        internal static JObject BuildInfo()
        {
            var o = new JObject { ["commit"] = "", ["branch"] = "", ["appVersion"] = Application.version };
            try
            {
                string root = ProjectPaths.Root;
                string gitDir = Path.Combine(root, ".git");
                if (File.Exists(gitDir))
                {
                    // linked worktree: ".git" is a file "gitdir: <path>"
                    string line = File.ReadAllText(gitDir).Trim();
                    if (!line.StartsWith("gitdir:", StringComparison.Ordinal)) return o;
                    string p = line.Substring(7).Trim();
                    gitDir = Path.IsPathRooted(p) ? p : Path.GetFullPath(Path.Combine(root, p));
                }
                if (!Directory.Exists(gitDir) || !File.Exists(Path.Combine(gitDir, "HEAD"))) return o;
                string commonDir = gitDir;
                string cd = Path.Combine(gitDir, "commondir");
                if (File.Exists(cd))
                {
                    string c = File.ReadAllText(cd).Trim();
                    commonDir = Path.IsPathRooted(c) ? c : Path.GetFullPath(Path.Combine(gitDir, c));
                }
                string head = File.ReadAllText(Path.Combine(gitDir, "HEAD")).Trim();
                if (head.StartsWith("ref:", StringComparison.Ordinal))
                {
                    string r = head.Substring(4).Trim();
                    o["branch"] = r.StartsWith("refs/heads/", StringComparison.Ordinal) ? r.Substring(11) : r;
                    string sha = ReadLooseRef(gitDir, r) ?? ReadLooseRef(commonDir, r) ?? ReadPackedRef(commonDir, r);
                    if (sha != null) o["commit"] = sha;
                }
                else if (IsSha(head))
                {
                    o["commit"] = head;
                }
            }
            catch (Exception)
            {
                // not a git checkout, or unreadable: leave commit/branch empty
            }
            return o;
        }

        static bool IsSha(string s)
        {
            if (s == null || s.Length != 40) return false;
            foreach (char c in s)
            {
                if (!((c >= '0' && c <= '9') || (c >= 'a' && c <= 'f'))) return false;
            }
            return true;
        }

        static string ReadLooseRef(string dir, string refName)
        {
            if (refName.Contains("..")) return null;
            string p = Path.Combine(dir, refName.Replace('/', Path.DirectorySeparatorChar));
            if (!File.Exists(p)) return null;
            string s = File.ReadAllText(p).Trim();
            return IsSha(s) ? s : null;
        }

        static string ReadPackedRef(string dir, string refName)
        {
            string p = Path.Combine(dir, "packed-refs");
            if (!File.Exists(p)) return null;
            foreach (string line in File.ReadAllLines(p))
            {
                if (line.Length > 41 && line[40] == ' ' && line.Substring(41).Trim() == refName && IsSha(line.Substring(0, 40))) return line.Substring(0, 40);
            }
            return null;
        }

        static JObject Finish(string reason)
        {
            LoadState();
            float duration = s_hooked ? Now() : LastEventTime();
            Unhook();
            string dir = (string)s_state["dir"];
            string full = ProjectPaths.Full(dir);
            Directory.CreateDirectory(full);
            float lastT = LastEventTime();
            duration = Math.Max(duration, lastT + 0.25f);

            var replay = new JObject
            {
                ["version"] = 1,
                ["fps"] = duration > 0 && s_frames > 0 ? Math.Round(s_frames / duration) : 60,
                ["duration"] = Math.Round(duration, 3),
                ["description"] = (string)s_state["description"] ?? "",
                ["recordedWith"] = "input_record",
                ["scene"] = s_state["scene"],
                ["events"] = s_events,
            };
            long ended = Bridge.UtcNowMs();
            var log = new JObject
            {
                ["version"] = 1,
                ["name"] = s_state["name"],
                ["scene"] = s_state["scene"],
                ["startedUtcMs"] = s_state["startedUtcMs"],
                ["endedUtcMs"] = ended,
                ["durationS"] = Math.Round(duration, 3),
                ["unityVersion"] = Application.unityVersion,
                ["frames"] = s_frames,
                ["events"] = s_events.Count,
                ["truncated"] = s_truncated,
                ["warnings"] = s_warnings,
                ["errors"] = s_errors,
                ["shots"] = s_shots,
                ["tutorial"] = s_tutorial,
                ["replay"] = "replay.json",
                ["stopReason"] = reason,
                ["positionEverySec"] = s_state["posEvery"] ?? 0,
                ["tracked"] = s_state["track"] ?? DefaultTrack,
                ["positions"] = s_positions,
                ["telemetry"] = s_telemetry,
                ["build"] = BuildInfo(),
            };
            WriteJson(Path.Combine(full, "replay.json"), replay);
            WriteJson(Path.Combine(full, "log.json"), log);
            AtomicFile.TryDelete(Path.Combine(full, ".partial.json"));

            var summary = new JObject
            {
                ["name"] = s_state["name"],
                ["dir"] = dir,
                ["replayPath"] = dir + "/replay.json",
                ["logPath"] = dir + "/log.json",
                ["durationS"] = Math.Round(duration, 3),
                ["events"] = s_events.Count,
                ["errors"] = s_errors.Count,
                ["shots"] = s_shots.Count,
                ["tutorialEvents"] = s_tutorial.Count,
                ["positions"] = s_positions.Count,
                ["telemetry"] = s_telemetry.Count,
                ["stopReason"] = reason,
                ["endedUtcMs"] = ended,
            };
            s_state = new JObject { ["active"] = false, ["last"] = summary };
            SaveState();
            ResetBuffers();
            return summary;
        }

        // ------------------------------------------------------------------ sampling

        static float Now()
        {
            float t0 = s_state != null ? (float)JUtil.Double(s_state["t0"], 0) : 0f;
            return Math.Max(0f, Time.time - t0);
        }

        static float LastEventTime()
        {
            if (s_events.Count == 0) return 0f;
            return (float)JUtil.Double(s_events[s_events.Count - 1]["t"], 0);
        }

#if STUDIO_HAS_INPUTSYSTEM
        static void OnAfterInputUpdate()
        {
            if (!EditorApplication.isPlaying || s_state == null) return;
            InputUpdateType type = InputState.currentUpdateType;
            if (type != InputUpdateType.Dynamic && type != InputUpdateType.Fixed && type != InputUpdateType.Manual) return;
            if (type != InputUpdateType.Fixed) s_frames++;
            float t = Now();
            try
            {
                PollKeyboard(Keyboard.current, t);
                PollMouse(Mouse.current, t);
                PollGamepad(Gamepad.current, t);
            }
            catch (Exception e)
            {
                // never break the player loop; the recording just misses this update
                Debug.LogWarning("[Studio] input_record: " + e.Message);
            }
        }

        static void PollKeyboard(Keyboard kb, float t)
        {
            if (kb == null) return;
            foreach (KeyControl key in kb.allKeys)
            {
                if (key != null) Button("Keyboard", key.name, key, t);
            }
        }

        static void PollMouse(Mouse m, float t)
        {
            if (m == null) return;
            Button("Mouse", "leftButton", m.leftButton, t);
            Button("Mouse", "rightButton", m.rightButton, t);
            Button("Mouse", "middleButton", m.middleButton, t);
            Button("Mouse", "forwardButton", m.forwardButton, t);
            Button("Mouse", "backButton", m.backButton, t);
            Vector("Mouse", "position", m.position, t, 1f, 0);
            OneShot("Mouse", "delta", m.delta, t);
            OneShot("Mouse", "scroll", m.scroll, t);
        }

        static void PollGamepad(Gamepad g, float t)
        {
            if (g == null) return;
            Button("Gamepad", "buttonSouth", g.buttonSouth, t);
            Button("Gamepad", "buttonNorth", g.buttonNorth, t);
            Button("Gamepad", "buttonEast", g.buttonEast, t);
            Button("Gamepad", "buttonWest", g.buttonWest, t);
            Button("Gamepad", "leftShoulder", g.leftShoulder, t);
            Button("Gamepad", "rightShoulder", g.rightShoulder, t);
            Button("Gamepad", "leftStickButton", g.leftStickButton, t);
            Button("Gamepad", "rightStickButton", g.rightStickButton, t);
            Button("Gamepad", "startButton", g.startButton, t);
            Button("Gamepad", "selectButton", g.selectButton, t);
            Button("Gamepad", "dpad/up", g.dpad.up, t);
            Button("Gamepad", "dpad/down", g.dpad.down, t);
            Button("Gamepad", "dpad/left", g.dpad.left, t);
            Button("Gamepad", "dpad/right", g.dpad.right, t);
            Axis("Gamepad", "leftTrigger", g.leftTrigger, t);
            Axis("Gamepad", "rightTrigger", g.rightTrigger, t);
            Vector("Gamepad", "leftStick", g.leftStick, t, 0.01f, 3);
            Vector("Gamepad", "rightStick", g.rightStick, t, 0.01f, 3);
        }

        static void Button(string device, string control, ButtonControl c, float t)
        {
            if (c == null) return;
            int v = c.isPressed ? 1 : 0;
            string key = device + "/" + control;
            int prev = s_last.TryGetValue(key, out JToken p) ? (int)p : 0;
            if (v == prev) return;
            s_last[key] = v;
            Emit(device, control, new JValue(v), t);
        }

        static void Axis(string device, string control, AxisControl c, float t)
        {
            if (c == null) return;
            double v = Math.Round(c.ReadValue(), 3);
            string key = device + "/" + control;
            double prev = s_last.TryGetValue(key, out JToken p) ? (double)p : 0.0;
            if (Math.Abs(v - prev) < 0.01 && !(v == 0.0 && prev != 0.0)) return;
            s_last[key] = v;
            Emit(device, control, new JValue(v), t);
        }

        static void Vector(string device, string control, Vector2Control c, float t, float step, int digits)
        {
            if (c == null) return;
            Vector2 raw = c.ReadValue();
            double x = Math.Round(raw.x, digits), y = Math.Round(raw.y, digits);
            string key = device + "/" + control;
            double px = 0, py = 0;
            if (s_last.TryGetValue(key, out JToken p) && p is JArray a)
            {
                px = (double)a[0];
                py = (double)a[1];
            }
            bool toZero = x == 0 && y == 0 && (px != 0 || py != 0);
            if (Math.Abs(x - px) < step && Math.Abs(y - py) < step && !toZero) return;
            var value = new JArray(x, y);
            s_last[key] = value;
            Emit(device, control, value, t);
        }

        static void OneShot(string device, string control, Vector2Control c, float t)
        {
            if (c == null) return;
            Vector2 v = c.ReadValue();
            if (v.x == 0f && v.y == 0f) return;
            Emit(device, control, new JArray(Math.Round(v.x, 2), Math.Round(v.y, 2)), t);
        }
#endif

        static void Emit(string device, string control, JToken value, float t)
        {
            if (s_events.Count >= MaxEvents)
            {
                s_truncated = true;
                return;
            }
            s_events.Add(new JObject
            {
                ["t"] = Math.Round(t, 4),
                ["device"] = device,
                ["control"] = control,
                ["value"] = value,
            });
        }

        static void OnEditorUpdate()
        {
            if (!s_hooked || !EditorApplication.isPlaying || EditorApplication.isPaused) return;
            float t = Now();
            SamplePosition(t);
            if (t < s_nextShot || s_shots.Count >= MaxShots) return;
            float every = (float)JUtil.Double(s_state["every"], 5);
            s_nextShot = every > 0 ? t + every : float.MaxValue;
            string file = $"shots/{s_shots.Count:000}_{t:0.0}s.png".Replace(',', '.');
            string full = Path.Combine(ProjectPaths.Full((string)s_state["dir"]), file);
            try
            {
                ScreenCapture.CaptureScreenshot(full);
                s_shots.Add(new JObject { ["t"] = Math.Round(t, 3), ["file"] = file });
            }
            catch (Exception)
            {
                // no Game view: skip this shot
            }
        }

        static void OnLog(string condition, string stackTrace, LogType type)
        {
            if (condition != null && condition.StartsWith("[Studio] input_record", StringComparison.Ordinal)) return;
            if (type == LogType.Log && condition != null && condition.StartsWith(TutorialPrefix, StringComparison.Ordinal))
            {
                if (s_tutorial.Count < MaxTutorialEvents) s_tutorial.Add(TutorialEvent(condition.Substring(TutorialPrefix.Length)));
                return;
            }
            if (type == LogType.Warning)
            {
                s_warnings++;
                return;
            }
            if (type == LogType.Log || s_errors.Count >= MaxErrors) return;
            s_errors.Add(new JObject
            {
                ["t"] = Math.Round(s_hooked ? Now() : 0f, 3),
                ["level"] = type == LogType.Exception ? "exception" : type == LogType.Assert ? "assert" : "error",
                ["message"] = Clip(condition, 2000),
                ["stack"] = Clip(stackTrace, 4000),
            });
        }

        /// <summary>A tutorial step event (JSON payload of a <c>[StudioTutorial]</c> line) stamped with the recording time.</summary>
        static JObject TutorialEvent(string payload)
        {
            float t = s_hooked ? Now() : 0f;
            try
            {
                if (JToken.Parse(payload) is JObject o)
                {
                    o["t"] = Math.Round(t, 3);
                    return o;
                }
            }
            catch (JsonException)
            {
                // not JSON: keep the raw line
            }
            return new JObject { ["t"] = Math.Round(t, 3), ["message"] = TutorialPrefix + Clip(payload, 1000) };
        }

        // ------------------------------------------------------------------ storage

        static void ResetBuffers()
        {
            s_events = new JArray();
            s_errors = new JArray();
            s_shots = new JArray();
            s_tutorial = new JArray();
            s_positions = new JArray();
            s_telemetry = new JArray();
            s_last.Clear();
            s_frames = 0;
            s_warnings = 0;
            s_nextShot = 0f;
            s_nextPos = 0f;
            s_truncated = false;
        }

        static void LoadPartial()
        {
            if (s_state == null || JUtil.IsNull(s_state["dir"])) return;
            string path = Path.Combine(ProjectPaths.Full((string)s_state["dir"]), ".partial.json");
            if (!File.Exists(path)) return;
            try
            {
                JObject p = JObject.Parse(File.ReadAllText(path));
                s_events = p["events"] as JArray ?? new JArray();
                s_errors = p["errors"] as JArray ?? new JArray();
                s_shots = p["shots"] as JArray ?? new JArray();
                s_tutorial = p["tutorial"] as JArray ?? new JArray();
                s_positions = p["positions"] as JArray ?? new JArray();
                s_telemetry = p["telemetry"] as JArray ?? new JArray();
                s_frames = JUtil.Int(p["frames"], 0);
                s_warnings = JUtil.Int(p["warnings"], 0);
                s_nextShot = (float)JUtil.Double(p["nextShot"], 0);
                s_nextPos = (float)JUtil.Double(p["nextPos"], 0);
                s_last.Clear();
                if (p["lastValues"] is JObject lv)
                {
                    foreach (KeyValuePair<string, JToken> kv in lv) s_last[kv.Key] = kv.Value;
                }
            }
            catch (Exception e)
            {
                Debug.LogWarning("[Studio] input_record: could not restore the recording after a reload: " + e.Message);
            }
            AtomicFile.TryDelete(path);
        }

        static void LoadState()
        {
            if (s_state != null) return;
            try
            {
                if (File.Exists(StatePath)) s_state = JObject.Parse(File.ReadAllText(StatePath));
            }
            catch (Exception)
            {
                s_state = null;
            }
        }

        static void SaveState()
        {
            BridgePaths.EnsureDirectoriesSafe();
            WriteJson(StatePath, s_state);
        }

        static void WriteJson(string path, JToken value)
        {
            if (!AtomicFile.TryWrite(path, value.ToString(Formatting.Indented), out string error))
                Debug.LogWarning("[Studio] input_record: could not write " + path + ": " + error);
        }

        internal static string SafeName(string name)
        {
            if (string.IsNullOrWhiteSpace(name)) name = "playtest-" + DateTime.Now.ToString("yyyyMMdd-HHmmss");
            var sb = new StringBuilder();
            foreach (char c in name.Trim())
            {
                if ((c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9') || c == '-' || c == '_') sb.Append(c);
                else if (sb.Length > 0 && sb[sb.Length - 1] != '-') sb.Append('-');
            }
            string s = sb.ToString().Trim('-');
            if (s.Length > 64) s = s.Substring(0, 64);
            return s.Length == 0 ? "playtest" : s;
        }

        static void TryDeleteEmptyDir(string dir)
        {
            try
            {
                string shots = Path.Combine(dir, "shots");
                if (Directory.Exists(shots) && Directory.GetFileSystemEntries(shots).Length == 0) Directory.Delete(shots);
                if (Directory.Exists(dir) && Directory.GetFileSystemEntries(dir).Length == 0) Directory.Delete(dir);
            }
            catch (Exception)
            {
                // best effort
            }
        }

        static string Clip(string s, int max) => string.IsNullOrEmpty(s) ? "" : s.Length <= max ? s : s.Substring(0, max) + "…";
    }
}
