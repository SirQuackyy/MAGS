using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using Newtonsoft.Json;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;
#if STUDIO_HAS_INPUTSYSTEM
using UnityEngine.InputSystem;
using UnityEngine.InputSystem.LowLevel;
#endif

namespace Studio.AgentBridge
{
    /// <summary>
    /// AI playtester (0.6.0). <c>play_session start|stop|status</c> enters/leaves Play Mode and
    /// records the whole session with the <c>input_record</c> recorder (so every AI session is a
    /// replayable <c>Tests/Replays/&lt;name&gt;/</c> recording); <c>play_step</c> injects Input
    /// System state for a number of frames and returns a Game-view screenshot, requested state,
    /// new console errors and basic signals (player position, FPS).
    /// Caps: a session has a step cap and a wall-clock deadline; past the deadline the watchdog
    /// stops the recording and exits Play Mode even if nobody calls <c>stop</c>.
    /// </summary>
    internal static class PlaySessionCommand
    {
        [CliCommand("play_session", AllowWhilePlaying = true,
            Description = "AI playtest session: start enters Play Mode and records it (input_record), stop saves it and exits Play Mode, status reports steps/time left.")]
        public static object Run(JObject args)
        {
            string action = CliArgs.Str(args, "action", "status");
            switch (action)
            {
                case "start":
                {
#if STUDIO_HAS_INPUTSYSTEM
                    if (JobStore.ExclusiveJob != null)
                        throw new CliException("a play-mode job (" + JobStore.ExclusiveJob.Command + ") is running; start the session after it finishes");
                    if (AiPlaySession.Active) throw new CliException($"an AI play session ('{AiPlaySession.Name}') is already running — stop it first");
                    if (PlaytestRecorder.IsActive) throw new CliException($"a playtest ('{PlaytestRecorder.ActiveName}') is being recorded — stop it first");
                    if (EditorApplication.isPlaying || EditorApplication.isPlayingOrWillChangePlaymode)
                        throw new CliException("exit Play Mode first: an AI session starts from Edit Mode so it is recorded from the first frame");
                    string scene = CliArgs.Str(args, "scene");
                    if (!string.IsNullOrEmpty(scene) &&
                        AssetDatabase.LoadAssetAtPath<SceneAsset>(ProjectPaths.NormalizeAssetPath(scene)) == null)
                        throw new CliException("scene not found: " + scene);
                    return CliAsync.Start<PlaySessionStartJob>(new JObject { ["phase"] = "init" });
#else
                    throw new CliException("play_session requires the Input System package (com.unity.inputsystem).");
#endif
                }
                case "stop":
                    return CliAsync.Start<PlaySessionStopJob>(new JObject { ["phase"] = "init" });
                case "status":
                    return AiPlaySession.Status();
                default:
                    throw new CliException("action must be start, stop or status");
            }
        }
    }

    /// <summary>Persistent AI session state (<c>Library/AgentBridge/ai-session.json</c>) and the cap watchdog.</summary>
    [InitializeOnLoad]
    internal static class AiPlaySession
    {
        public const int HardMaxSteps = 1000;
        public const int HardMaxMinutes = 60;

#if STUDIO_HAS_INPUTSYSTEM
        const bool Available = true;
#else
        const bool Available = false;
#endif

        static JObject s_state;
        static double s_nextCheck;

        static string StatePath => Path.Combine(BridgePaths.Root, "ai-session.json");

        static AiPlaySession()
        {
            EditorApplication.update += Watch;
            EditorApplication.playModeStateChanged += OnPlayModeChanged;
        }

        static JObject State
        {
            get
            {
                if (s_state == null)
                {
                    try
                    {
                        if (File.Exists(StatePath)) s_state = JObject.Parse(File.ReadAllText(StatePath));
                    }
                    catch (Exception)
                    {
                        s_state = null;
                    }
                }
                return s_state;
            }
        }

        public static bool Active => State != null && JUtil.Bool(State["active"], false);
        public static string Name => Active ? (string)State["name"] : null;

        static void Save()
        {
            BridgePaths.EnsureDirectoriesSafe();
            if (!AtomicFile.TryWrite(StatePath, s_state.ToString(Formatting.Indented), out string error))
                Debug.LogWarning("[Studio] play_session: could not write " + StatePath + ": " + error);
        }

        public static void Begin(string name, string scene, int maxSteps, int maxMinutes, float screenshotEverySec, string goal)
        {
            SceneAsset previous = EditorSceneManager.playModeStartScene;
            bool overrideScene = !string.IsNullOrEmpty(scene);
            if (overrideScene)
                EditorSceneManager.playModeStartScene = AssetDatabase.LoadAssetAtPath<SceneAsset>(ProjectPaths.NormalizeAssetPath(scene));
            long now = Bridge.UtcNowMs();
            s_state = new JObject
            {
                ["active"] = true,
                ["phase"] = "starting",
                ["name"] = name,
                ["scene"] = scene ?? "",
                ["goal"] = goal ?? "",
                ["steps"] = 0,
                ["maxSteps"] = Mathf.Clamp(maxSteps, 1, HardMaxSteps),
                ["startedUtcMs"] = now,
                ["deadlineUtcMs"] = now + (long)Mathf.Clamp(maxMinutes, 1, HardMaxMinutes) * 60000L,
                ["screenshotEverySec"] = screenshotEverySec,
                ["startSceneOverridden"] = overrideScene,
                ["prevStartScene"] = previous != null ? AssetDatabase.GetAssetPath(previous) : "",
            };
            Save();
        }

        public static void SetPhase(string phase)
        {
            if (State == null) return;
            s_state["phase"] = phase;
            Save();
        }

        public static void SetRecording(string name, string dir)
        {
            if (State == null) return;
            s_state["recording"] = name;
            s_state["recordingDir"] = dir;
            Save();
        }

        /// <summary>Counts one step; throws when a cap is reached (the agent should stop and report).</summary>
        public static JObject CountStep()
        {
            if (!Active) return null;
            int steps = JUtil.Int(s_state["steps"], 0);
            int max = JUtil.Int(s_state["maxSteps"], HardMaxSteps);
            if (steps >= max)
                throw new CliException($"step cap reached ({max} steps) — stop the session (play_session stop) and write your report");
            if (Bridge.UtcNowMs() > JUtil.Long(s_state["deadlineUtcMs"], long.MaxValue))
                throw new CliException("time cap reached — stop the session (play_session stop) and write your report");
            s_state["steps"] = steps + 1;
            Save();
            return Summary();
        }

        public static JObject Summary()
        {
            if (State == null) return null;
            long left = JUtil.Long(s_state["deadlineUtcMs"], 0) - Bridge.UtcNowMs();
            return new JObject
            {
                ["name"] = s_state["name"],
                ["phase"] = s_state["phase"],
                ["recording"] = s_state["recording"] ?? JValue.CreateNull(),
                ["steps"] = s_state["steps"],
                ["maxSteps"] = s_state["maxSteps"],
                ["remainingS"] = Math.Max(0, left / 1000),
                ["deadlineUtcMs"] = s_state["deadlineUtcMs"],
            };
        }

        public static JObject Status()
        {
            return new JObject
            {
                ["available"] = Available,
                ["active"] = Active,
                ["session"] = Active ? (JToken)Summary() : JValue.CreateNull(),
                ["last"] = State != null && State["last"] != null ? State["last"] : JValue.CreateNull(),
                ["isPlaying"] = EditorApplication.isPlaying,
                ["recorder"] = PlaytestRecorder.Status(),
            };
        }

        /// <summary>Restores the play-mode start scene (Edit Mode only) and marks the session finished.</summary>
        public static void End(string reason, JToken recording)
        {
            if (State == null) return;
            RestoreStartScene();
            var last = new JObject
            {
                ["name"] = s_state["name"],
                ["steps"] = s_state["steps"],
                ["reason"] = reason,
                ["endedUtcMs"] = Bridge.UtcNowMs(),
                ["recording"] = recording ?? s_state["recordingSummary"] ?? JValue.CreateNull(),
            };
            s_state = new JObject { ["active"] = false, ["last"] = last };
            Save();
        }

        public static void RememberRecording(JToken summary)
        {
            if (State == null || summary == null) return;
            s_state["recordingSummary"] = summary;
            Save();
        }

        static void RestoreStartScene()
        {
            if (s_state == null || !JUtil.Bool(s_state["startSceneOverridden"], false)) return;
            if (EditorApplication.isPlaying) return; // restored once play mode has ended
            string previous = (string)s_state["prevStartScene"];
            EditorSceneManager.playModeStartScene = string.IsNullOrEmpty(previous) ? null : AssetDatabase.LoadAssetAtPath<SceneAsset>(previous);
            s_state["startSceneOverridden"] = false;
        }

        static void OnPlayModeChanged(PlayModeStateChange change)
        {
            if (change != PlayModeStateChange.EnteredEditMode || !Active) return;
            string phase = (string)s_state["phase"];
            // "starting" is handled by the start job; "stopping" by the stop job.
            if (phase == "running" || phase == "expired")
                End(phase == "expired" ? "time cap reached" : "play mode ended", null);
        }

        /// <summary>Wall-clock cap: stop the recording and leave Play Mode even if nobody calls stop.</summary>
        static void Watch()
        {
            if (EditorApplication.timeSinceStartup < s_nextCheck) return;
            s_nextCheck = EditorApplication.timeSinceStartup + 1.0;
            if (!Active || (string)s_state["phase"] != "running") return;
            if (Bridge.UtcNowMs() <= JUtil.Long(s_state["deadlineUtcMs"], long.MaxValue)) return;
            Debug.LogWarning($"[Studio] AI play session '{Name}' reached its time cap — saving the recording and exiting Play Mode");
            try
            {
                if (PlaytestRecorder.IsActive) RememberRecording(PlaytestRecorder.Stop(false, "ai session time cap"));
            }
            catch (CliException)
            {
                // nothing recorded
            }
            SetPhase("expired");
            if (EditorApplication.isPlaying) EditorApplication.ExitPlaymode();
            else End("time cap reached", null);
        }
    }

#if STUDIO_HAS_INPUTSYSTEM
    internal sealed class PlaySessionStartJob : ICliJob
    {
        public void Tick(CliJobContext job)
        {
            switch (job.Phase)
            {
                case "init":
                {
                    JObject a = job.Args;
                    string name = PlaytestRecorder.SafeName(CliArgs.Str(a, "name") ?? "ai-" + DateTime.Now.ToString("yyyyMMdd-HHmmss"));
                    float every = Mathf.Clamp(CliArgs.Float(a, "screenshotEverySec", 5f), 0f, 600f);
                    string goal = CliArgs.Str(a, "goal");
                    AiPlaySession.Begin(name, CliArgs.Str(a, "scene"), CliArgs.Int(a, "maxSteps", 120), CliArgs.Int(a, "maxMinutes", 15), every, goal);
                    // On an exception the job store calls Abort, which ends the session again.
                    JObject rec = PlaytestRecorder.Start(name, every, false, "AI playtest" + (string.IsNullOrEmpty(goal) ? "" : ": " + goal));
                    AiPlaySession.SetRecording((string)rec["name"], (string)rec["dir"]);
                    PlayModeHelper.Enter(job); // saves the job; the recorder hooks in on EnteredPlayMode
                    return;
                }
                case "entering":
                    if (!EditorApplication.isPlayingOrWillChangePlaymode && job.ElapsedMs > 15000)
                    {
                        Cleanup(EditorUtility.scriptCompilationFailed
                            ? "could not enter play mode: fix the script compilation errors first"
                            : "could not enter play mode within 15 s");
                        job.Fail(EditorUtility.scriptCompilationFailed
                            ? "could not enter play mode: fix the script compilation errors first"
                            : "could not enter play mode within 15 s");
                        return;
                    }
                    if (!PlayModeHelper.IsSettled(job, 5)) return;
                    AiPlaySession.SetPhase("running");
                    job.Complete(new JObject
                    {
                        ["session"] = AiPlaySession.Summary(),
                        ["scene"] = SceneManager.GetActiveScene().path,
                        ["recorder"] = PlaytestRecorder.Status(),
                    });
                    return;
                default:
                    job.Fail("unexpected phase " + job.Phase);
                    return;
            }
        }

        static void Cleanup(string reason)
        {
            try
            {
                if (PlaytestRecorder.IsActive) PlaytestRecorder.Stop(false, reason);
            }
            catch (CliException)
            {
                // nothing recorded
            }
            AiPlaySession.End(reason, null);
        }

        public void Abort(CliJobContext job, string reason)
        {
            Cleanup("start aborted: " + reason);
            if (EditorApplication.isPlaying) EditorApplication.ExitPlaymode();
        }
    }
#endif

    internal sealed class PlaySessionStopJob : ICliJob
    {
        public void Tick(CliJobContext job)
        {
            switch (job.Phase)
            {
                case "init":
                {
                    JToken summary = null;
                    if (PlaytestRecorder.IsActive)
                    {
                        try
                        {
                            summary = PlaytestRecorder.Stop(false, CliArgs.Str(job.Args, "reason") ?? "ai session stopped");
                        }
                        catch (CliException)
                        {
                            summary = null;
                        }
                    }
                    if (!AiPlaySession.Active && summary == null && !EditorApplication.isPlaying)
                    {
                        job.Complete(new JObject { ["stopped"] = false, ["message"] = "no AI play session is running", ["status"] = AiPlaySession.Status() });
                        return;
                    }
                    AiPlaySession.RememberRecording(summary);
                    job.State["summary"] = summary ?? JValue.CreateNull();
                    job.State["session"] = AiPlaySession.Summary() ?? (JToken)JValue.CreateNull();
                    AiPlaySession.SetPhase("stopping");
                    if (EditorApplication.isPlaying)
                    {
                        PlayModeHelper.Exit(job);
                        return;
                    }
                    Finish(job);
                    return;
                }
                case "exiting":
                    if (!PlayModeHelper.IsStopped) return;
                    Finish(job);
                    return;
                default:
                    job.Fail("unexpected phase " + job.Phase);
                    return;
            }
        }

        static void Finish(CliJobContext job)
        {
            JToken summary = job.State["summary"];
            AiPlaySession.End("stopped", JUtil.IsNull(summary) ? null : summary);
            job.Complete(new JObject
            {
                ["stopped"] = true,
                ["session"] = job.State["session"],
                ["recording"] = summary ?? JValue.CreateNull(),
            });
        }

        public void Abort(CliJobContext job, string reason)
        {
            if (EditorApplication.isPlaying) EditorApplication.ExitPlaymode();
        }
    }

    internal static class PlayStepCommand
    {
        public const int MaxFrames = 600;
        public const int MaxActions = 32;
        public const int MaxStateQueries = 32;

        [CliCommand("play_step", AllowWhilePlaying = true,
            Description = "AI playtester step: hold Input System controls for N frames, then return a Game-view screenshot, requested state, new console errors and player/FPS signals.")]
        public static object Run(JObject args)
        {
#if STUDIO_HAS_INPUTSYSTEM
            if (!EditorApplication.isPlaying) throw new CliException("not in Play Mode — start a session with play_session first");
            if (EditorApplication.isPaused) throw new CliException("the Editor is paused — unpause Play Mode first");
            int frames = CliArgs.Int(args, "frames", 30);
            if (frames < 1 || frames > MaxFrames) throw new CliException($"frames must be 1..{MaxFrames}");
            JArray actions = args["actions"] as JArray ?? new JArray();
            if (actions.Count > MaxActions) throw new CliException($"at most {MaxActions} actions per step");
            var normalized = new JArray();
            int index = 0;
            foreach (JToken tok in actions)
            {
                if (!(tok is JObject act)) throw new CliException($"actions[{index}] must be an object");
                string device = InputInjector.NormalizeDevice((string)act["device"]);
                if (device == null) throw new CliException($"actions[{index}].device must be keyboard, mouse or gamepad");
                string control = (string)act["control"];
                if (string.IsNullOrEmpty(control)) throw new CliException($"actions[{index}].control is required");
                JToken value = act["value"] ?? new JValue(1);
                if (!(value.Type == JTokenType.Integer || value.Type == JTokenType.Float || value.Type == JTokenType.Boolean ||
                      (value is JArray va && va.Count == 2)))
                    throw new CliException($"actions[{index}].value must be a number, a boolean or [x, y]");
                if (value.Type == JTokenType.Boolean) value = new JValue((bool)value ? 1 : 0);
                InputInjector.ValidateControl(device, control);
                int hold = JUtil.Int(act["holdFrames"], frames);
                normalized.Add(new JObject
                {
                    ["device"] = device,
                    ["control"] = control,
                    ["value"] = value,
                    ["holdFrames"] = Mathf.Clamp(hold, 1, frames),
                });
                index++;
            }
            string[] state = CliArgs.StrArray(args, "state") ?? new string[0];
            if (state.Length > MaxStateQueries) throw new CliException($"at most {MaxStateQueries} state queries per step");
            JObject session = AiPlaySession.CountStep(); // throws at the step/time cap
            return CliAsync.Start<PlayStepJob>(new JObject
            {
                ["phase"] = "init",
                ["frames"] = frames,
                ["actions"] = normalized,
                ["session"] = session ?? (JToken)JValue.CreateNull(),
            });
#else
            throw new CliException("play_step requires the Input System package (com.unity.inputsystem).");
#endif
        }
    }

#if STUDIO_HAS_INPUTSYSTEM
    /// <summary>
    /// Injects Input System state like <c>input_replay</c> does: one state event per device
    /// carrying every held control (StateEvent.From copies the device's current state, so
    /// controls must not be split across events in one frame).
    /// </summary>
    internal sealed class InputInjector
    {
        readonly Dictionary<string, Dictionary<string, JToken>> m_Held = new Dictionary<string, Dictionary<string, JToken>>();
        readonly List<InputDevice> m_Added = new List<InputDevice>();

        public static string NormalizeDevice(string name)
        {
            switch ((name ?? "").ToLowerInvariant())
            {
                case "keyboard":
                    return "Keyboard";
                case "mouse":
                    return "Mouse";
                case "gamepad":
                    return "Gamepad";
                default:
                    return null;
            }
        }

        static InputDevice Current(string device)
        {
            switch (device)
            {
                case "Keyboard":
                    return Keyboard.current;
                case "Mouse":
                    return Mouse.current;
                case "Gamepad":
                    return Gamepad.current;
                default:
                    return null;
            }
        }

        public static void ValidateControl(string device, string control)
        {
            InputDevice d = Current(device);
            if (d == null) return; // added on first use; validated then
            InputControl c = d.TryGetChildControl(control);
            if (c == null)
                throw new CliException($"{device} has no control '{control}' (examples — Keyboard: w, a, s, d, space, leftShift, escape, enter, upArrow; " +
                                       "Mouse: leftButton, rightButton, position, delta, scroll; Gamepad: buttonSouth, buttonEast, leftStick, rightStick, dpad/up, leftTrigger, startButton)");
            if (!(c is InputControl<float> || c is InputControl<Vector2> || c is InputControl<int>))
                throw new CliException($"control '{c.path}' ({c.valueType.Name}) is not supported (buttons, axes, sticks and vectors are)");
        }

        public static bool IsRelative(string control) =>
            control == "delta" || control == "scroll" || control.EndsWith("/delta", StringComparison.Ordinal);

        /// <summary>Absolute controls that keep their value when released (the cursor stays put).</summary>
        public static bool KeepsValue(string control) => control == "position" || control.EndsWith("/position", StringComparison.Ordinal);

        public void Set(string device, string control, JToken value)
        {
            if (!m_Held.TryGetValue(device, out Dictionary<string, JToken> controls))
                m_Held[device] = controls = new Dictionary<string, JToken>();
            controls[control] = value;
        }

        public void Release(string device, string control)
        {
            if (!m_Held.TryGetValue(device, out Dictionary<string, JToken> controls) || !controls.ContainsKey(control)) return;
            if (KeepsValue(control))
            {
                controls.Remove(control);
                return;
            }
            JToken v = controls[control];
            controls[control] = v is JArray ? (JToken)new JArray { 0, 0 } : new JValue(0);
        }

        public void ReleaseAll()
        {
            foreach (KeyValuePair<string, Dictionary<string, JToken>> d in m_Held.ToList())
            {
                foreach (string c in d.Value.Keys.ToList()) Release(d.Key, c);
            }
        }

        public int Flush()
        {
            int written = 0;
            foreach (string device in m_Held.Keys.ToList())
            {
                Dictionary<string, JToken> controls = m_Held[device];
                if (controls.Count == 0) continue;
                InputDevice d = Device(device);
                using (StateEvent.From(d, out InputEventPtr eventPtr))
                {
                    foreach (KeyValuePair<string, JToken> kv in controls)
                    {
                        InputControl control = d.TryGetChildControl(kv.Key);
                        if (control == null) throw new CliException($"{device} has no control '{kv.Key}'");
                        Write(control, kv.Value, eventPtr);
                        written++;
                    }
                    InputSystem.QueueEvent(eventPtr);
                }
                // Relative controls are one-shot (the Input System resets them every frame); released
                // controls have now been written as zero and are dropped.
                foreach (string key in controls.Keys.ToList())
                {
                    JToken v = controls[key];
                    bool zero = v is JArray a ? a.Count == 2 && (float)a[0] == 0f && (float)a[1] == 0f : (v.Type == JTokenType.Integer || v.Type == JTokenType.Float) && (float)v == 0f;
                    if (IsRelative(key) || zero) controls.Remove(key);
                }
            }
            return written;
        }

        InputDevice Device(string name)
        {
            InputDevice d = Current(name);
            if (d != null) return d;
            switch (name)
            {
                case "Keyboard":
                    d = InputSystem.AddDevice<Keyboard>();
                    break;
                case "Mouse":
                    d = InputSystem.AddDevice<Mouse>();
                    break;
                case "Gamepad":
                    d = InputSystem.AddDevice<Gamepad>();
                    break;
                default:
                    throw new CliException("unsupported device " + name);
            }
            m_Added.Add(d);
            return d;
        }

        public void RemoveAddedDevices()
        {
            foreach (InputDevice d in m_Added)
            {
                try
                {
                    if (d != null && d.added) InputSystem.RemoveDevice(d);
                }
                catch (Exception)
                {
                    // already gone
                }
            }
            m_Added.Clear();
        }

        static void Write(InputControl control, JToken value, InputEventPtr eventPtr)
        {
            if (control is InputControl<float> floatControl)
            {
                float f = value is JArray a ? a[0].ToObject<float>() : value.ToObject<float>();
                floatControl.WriteValueIntoEvent(f, eventPtr);
                return;
            }
            if (control is InputControl<Vector2> vectorControl)
            {
                if (!(value is JArray xy) || xy.Count != 2)
                    throw new CliException($"control '{control.path}' expects [x, y]");
                vectorControl.WriteValueIntoEvent(new Vector2(xy[0].ToObject<float>(), xy[1].ToObject<float>()), eventPtr);
                return;
            }
            if (control is InputControl<int> intControl)
            {
                intControl.WriteValueIntoEvent(value.ToObject<int>(), eventPtr);
                return;
            }
            throw new CliException($"control '{control.path}' ({control.valueType.Name}) is not supported");
        }
    }

    internal sealed class PlayStepJob : ICliJob
    {
        const long ShotTimeoutMs = 8000;
        const int MaxErrors = 30;

        sealed class Runtime
        {
            public readonly InputInjector Injector = new InputInjector();
            public readonly HashSet<int> Released = new HashSet<int>();
            public int Written;
        }

        static readonly Dictionary<string, Runtime> s_runtime = new Dictionary<string, Runtime>();

        public void Tick(CliJobContext job)
        {
            if (job.ResumedAfterReload && job.Phase != "init" && job.Phase != "shot")
            {
                RestoreInputSettings(job);
                job.Fail("scripts were reloaded during the step (recompile?) — held input was dropped; retry the step");
                return;
            }
            if (!EditorApplication.isPlaying)
            {
                Cleanup(job);
                job.Fail("play mode ended during the step");
                return;
            }
            switch (job.Phase)
            {
                case "init":
                    Begin(job);
                    return;
                case "running":
                    Step(job);
                    return;
                case "shot":
                    WaitForShot(job);
                    return;
                default:
                    job.Fail("unexpected phase " + job.Phase);
                    return;
            }
        }

        public void Abort(CliJobContext job, string reason)
        {
            Cleanup(job);
        }

        void Begin(CliJobContext job)
        {
            var rt = new Runtime();
            s_runtime[job.Id] = rt;
            job.State["frame0"] = Time.frameCount;
            job.State["time0"] = Time.time;
            job.State["real0"] = Time.realtimeSinceStartupAsDouble;
            job.State["sinceUtcMs"] = Bridge.UtcNowMs();
            ApplyInputSettings(job);
            foreach (JToken a in (JArray)job.State["actions"])
                rt.Injector.Set((string)a["device"], (string)a["control"], a["value"]);
            rt.Written += rt.Injector.Flush();
            job.Phase = "running";
        }

        void Step(CliJobContext job)
        {
            if (!s_runtime.TryGetValue(job.Id, out Runtime rt))
            {
                job.Fail("step state lost (domain reload) — retry the step");
                return;
            }
            int elapsed = Time.frameCount - JUtil.Int(job.State["frame0"], Time.frameCount);
            int frames = JUtil.Int(job.State["frames"], 30);
            var actions = (JArray)job.State["actions"];
            bool changed = false;
            for (int i = 0; i < actions.Count; i++)
            {
                if (rt.Released.Contains(i)) continue;
                if (elapsed < JUtil.Int(actions[i]["holdFrames"], frames)) continue;
                rt.Injector.Release((string)actions[i]["device"], (string)actions[i]["control"]);
                rt.Released.Add(i);
                changed = true;
            }
            if (changed) rt.Written += rt.Injector.Flush();
            if (elapsed < frames) return;

            rt.Injector.ReleaseAll();
            rt.Written += rt.Injector.Flush();
            job.State["result"] = Result(job, rt, elapsed);
            if (JUtil.Bool(job.Args["screenshot"], true))
            {
                Directory.CreateDirectory(BridgePaths.Shots);
                string path = Path.Combine(BridgePaths.Shots, "play-step-" + job.Id + ".png");
                AtomicFile.TryDelete(path);
                ScreenCapture.CaptureScreenshot(path);
                job.State["shot"] = path;
                job.State["shotRequestedUtcMs"] = Bridge.UtcNowMs();
                job.Phase = "shot";
                return;
            }
            Finish(job);
        }

        void WaitForShot(CliJobContext job)
        {
            string path = (string)job.State["shot"];
            if (File.Exists(path) && ScreenshotCommand.TryReadPngSize(path, out int width, out int height))
            {
                long size = new FileInfo(path).Length;
                if (JUtil.Long(job.State["lastSize"], -1) == size)
                {
                    ((JObject)job.State["result"])["screenshot"] = ScreenshotCommand.Result(path, width, height, "game");
                    Finish(job);
                    return;
                }
                job.State["lastSize"] = size;
                return;
            }
            if (Bridge.UtcNowMs() - JUtil.Long(job.State["shotRequestedUtcMs"], 0) > ShotTimeoutMs)
            {
                ((JObject)job.State["result"])["screenshotError"] = "the Game view did not write a screenshot within 8 s (is a Game view open?)";
                Finish(job);
            }
        }

        void Finish(CliJobContext job)
        {
            Cleanup(job);
            job.Complete(job.State["result"]);
        }

        static void Cleanup(CliJobContext job)
        {
            if (s_runtime.TryGetValue(job.Id, out Runtime rt))
            {
                try
                {
                    rt.Injector.ReleaseAll();
                    if (EditorApplication.isPlaying) rt.Injector.Flush();
                }
                catch (Exception)
                {
                    // best effort: devices may be gone
                }
                rt.Injector.RemoveAddedDevices();
                s_runtime.Remove(job.Id);
            }
            RestoreInputSettings(job);
        }

        JObject Result(CliJobContext job, Runtime rt, int elapsed)
        {
            double real = Time.realtimeSinceStartupAsDouble - JUtil.Double(job.State["real0"], Time.realtimeSinceStartupAsDouble);
            float t0 = (float)JUtil.Double(job.State["time0"], Time.time);
            var result = new JObject
            {
                ["framesAdvanced"] = elapsed,
                ["gameTimeS"] = Math.Round(Time.time, 4),
                ["stepGameTimeS"] = Math.Round(Time.time - t0, 4),
                ["realTimeS"] = Math.Round(real, 4),
                ["fps"] = real > 0 ? Math.Round(elapsed / real, 1) : 0.0,
                ["timeScale"] = Time.timeScale,
                ["scene"] = SceneManager.GetActiveScene().path,
                ["inputsWritten"] = rt.Written,
                ["player"] = Player(CliArgs.Str(job.Args, "playerPath")),
                ["state"] = ReadState(CliArgs.StrArray(job.Args, "state") ?? new string[0]),
                ["errors"] = Errors(JUtil.Long(job.State["sinceUtcMs"], 0)),
                ["session"] = job.State["session"] ?? JValue.CreateNull(),
                ["recording"] = PlaytestRecorder.IsRecording ? (JToken)PlaytestRecorder.ActiveName : JValue.CreateNull(),
                ["recordingTimeS"] = Math.Round(PlaytestRecorder.Elapsed, 3),
            };
            return result;
        }

        static JToken Player(string path)
        {
            GameObject go = null;
            try
            {
                go = !string.IsNullOrEmpty(path) ? GameObject.Find(path) : GameObject.FindWithTag("Player");
            }
            catch (Exception)
            {
                go = null;
            }
            if (go == null) return JValue.CreateNull();
            return new JObject
            {
                ["path"] = JsonValue.HierarchyPath(go.transform),
                ["position"] = JsonValue.Vec(go.transform.position),
                ["active"] = go.activeInHierarchy,
            };
        }

        static JArray Errors(long sinceUtcMs)
        {
            var arr = new JArray();
            foreach (ConsoleLog.Entry e in ConsoleLog.Query(sinceUtcMs, 2, MaxErrors))
            {
                string stack = e.Stack ?? "";
                if (stack.Length > 1500) stack = stack.Substring(0, 1500) + "…";
                arr.Add(new JObject { ["level"] = e.Level, ["message"] = e.Message, ["stack"] = stack });
            }
            return arr;
        }

        /// <summary>
        /// <c>"Path/To/Object"</c> → <c>{active, position}</c>;
        /// <c>"Path/To/Object:Component.member[.member…]"</c> → that field/property value (read-only reflection).
        /// </summary>
        static JObject ReadState(string[] queries)
        {
            var o = new JObject();
            foreach (string q in queries)
            {
                if (string.IsNullOrEmpty(q) || o.ContainsKey(q)) continue;
                try
                {
                    o[q] = ReadOne(q);
                }
                catch (Exception e)
                {
                    o[q] = new JObject { ["error"] = e is CliException ? e.Message : Bridge.Describe(e) };
                }
            }
            return o;
        }

        static JToken ReadOne(string query)
        {
            int colon = query.LastIndexOf(':');
            string path = colon >= 0 ? query.Substring(0, colon) : query;
            GameObject go = GameObject.Find(path);
            if (go == null) throw new CliException("object not found (must be active): " + path);
            if (colon < 0)
                return new JObject { ["active"] = go.activeInHierarchy, ["position"] = JsonValue.Vec(go.transform.position) };

            string[] parts = query.Substring(colon + 1).Split('.');
            if (parts.Length < 2) throw new CliException("use Path:Component.member");
            Component comp = go.GetComponents<Component>().FirstOrDefault(c => c != null && c.GetType().Name == parts[0]);
            if (comp == null) throw new CliException($"'{path}' has no component {parts[0]}");
            object value = comp;
            for (int i = 1; i < parts.Length; i++)
            {
                if (value == null) return JValue.CreateNull();
                value = Member(value, parts[i]);
            }
            return JsonValue.From(value);
        }

        static object Member(object target, string name)
        {
            const BindingFlags Flags = BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic;
            for (Type t = target.GetType(); t != null; t = t.BaseType)
            {
                FieldInfo f = t.GetField(name, Flags | BindingFlags.DeclaredOnly);
                if (f != null) return f.GetValue(target);
                PropertyInfo p = t.GetProperty(name, Flags | BindingFlags.DeclaredOnly);
                if (p != null && p.GetIndexParameters().Length == 0 && p.GetGetMethod(true) != null) return p.GetValue(target, null);
            }
            throw new CliException($"{target.GetType().Name} has no field or property '{name}'");
        }

        static void ApplyInputSettings(CliJobContext job)
        {
#if STUDIO_INPUTSYSTEM_1_1_OR_NEWER
            InputSettings settings = InputSystem.settings;
            job.State["prevBackgroundBehavior"] = (int)settings.backgroundBehavior;
            job.State["prevEditorInputBehavior"] = (int)settings.editorInputBehaviorInPlayMode;
            job.State["inputSettingsOverridden"] = true;
            // Deliver injected input even when the Game view is not focused.
            settings.backgroundBehavior = InputSettings.BackgroundBehavior.IgnoreFocus;
            settings.editorInputBehaviorInPlayMode = InputSettings.EditorInputBehaviorInPlayMode.AllDeviceInputAlwaysGoesToGameView;
#endif
        }

        static void RestoreInputSettings(CliJobContext job)
        {
#if STUDIO_INPUTSYSTEM_1_1_OR_NEWER
            if (!JUtil.Bool(job.State["inputSettingsOverridden"], false)) return;
            InputSettings settings = InputSystem.settings;
            settings.backgroundBehavior = (InputSettings.BackgroundBehavior)JUtil.Int(job.State["prevBackgroundBehavior"], 0);
            settings.editorInputBehaviorInPlayMode = (InputSettings.EditorInputBehaviorInPlayMode)JUtil.Int(job.State["prevEditorInputBehavior"], 0);
            job.State["inputSettingsOverridden"] = false;
#endif
        }
    }
#endif
}
