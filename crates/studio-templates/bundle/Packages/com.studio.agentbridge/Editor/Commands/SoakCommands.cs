using System;
using System.Collections.Generic;
using System.IO;
using System.Text;
using Newtonsoft.Json;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;
using UnityEngine.Profiling;
using UnityEngine.SceneManagement;

namespace Studio.AgentBridge
{
    /// <summary>
    /// Soak testing (0.8.0). <c>soak_session start</c> begins an hours-long session: optionally
    /// enters Play Mode and drives seeded random input (<c>input: random</c>), or only samples
    /// while something else plays (<c>input: external</c> — the studio's input replays or AI
    /// playtests). Every <c>sampleEverySec</c> the Editor appends one JSON line to
    /// <c>Library/AgentBridge/soak/&lt;name&gt;/samples.jsonl</c>: managed/native memory, GC count,
    /// texture/mesh/material/audio-clip and scene-object counts, frame-time p50/p95/max and the
    /// errors logged since the last sample. The session ends at its deadline (≤ 12 h), on
    /// <c>stop</c>, or when Play Mode stops unexpectedly (recorded as an event). State survives
    /// domain reloads in <c>Library/AgentBridge/soak-session.json</c>.
    /// </summary>
    internal static class SoakCommands
    {
        public const int MaxMinutes = 12 * 60;

        [CliCommand("soak_session", AllowWhilePlaying = true,
            Description = "Soak test session: start (optionally entering Play Mode with seeded random input) samples memory, object counts, frame times and errors to Library/AgentBridge/soak/<name>/samples.jsonl until the deadline; stop ends it; status reports progress.")]
        public static object Run(JObject args)
        {
            string action = CliArgs.Str(args, "action", "status");
            switch (action)
            {
                case "start":
                {
                    if (SoakSession.Active) throw new CliException("a soak session ('" + SoakSession.Name + "') is running — stop it first");
                    string name = CliArgs.RequireStr(args, "name");
                    if (name.Length > 64 || !IsSafeName(name)) throw new CliException("name may use letters, digits, - and _ (≤ 64 chars)");
                    int minutes = CliArgs.Int(args, "durationMin", 30);
                    if (minutes < 1 || minutes > MaxMinutes) throw new CliException("durationMin must be 1.." + MaxMinutes);
                    int every = CliArgs.Int(args, "sampleEverySec", 10);
                    if (every < 1 || every > 300) throw new CliException("sampleEverySec must be 1..300");
                    string input = CliArgs.Str(args, "input", "random");
                    if (input != "random" && input != "idle" && input != "external") throw new CliException("input must be random, idle or external");
#if !STUDIO_HAS_INPUTSYSTEM
                    if (input == "random") throw new CliException("random input needs the Input System package (com.unity.inputsystem); use input: idle");
#endif
                    bool enterPlay = CliArgs.Bool(args, "enterPlayMode", input != "external");
                    string scene = CliArgs.Str(args, "scene");
                    if (!string.IsNullOrEmpty(scene) && AssetDatabase.LoadAssetAtPath<SceneAsset>(ProjectPaths.NormalizeAssetPath(scene)) == null)
                        throw new CliException("scene not found: " + scene);
                    var state = new JObject
                    {
                        ["phase"] = "init",
                        ["name"] = name,
                        ["durationMin"] = minutes,
                        ["sampleEverySec"] = every,
                        ["input"] = input,
                        ["seed"] = CliArgs.Int(args, "seed", 1),
                        ["scene"] = scene ?? "",
                    };
                    if (!enterPlay)
                    {
                        SoakSession.Begin(state, false);
                        return SoakSession.Status();
                    }
                    if (EditorApplication.isPlayingOrWillChangePlaymode) throw new CliException("exit Play Mode first: the session enters Play Mode itself");
                    if (JobStore.ExclusiveJob != null) throw new CliException("a play-mode job (" + JobStore.ExclusiveJob.Command + ") is running");
                    return CliAsync.Start<SoakStartJob>(state);
                }
                case "stop":
                    SoakSession.End("stopped");
                    return SoakSession.Status();
                case "status":
                    return SoakSession.Status();
                default:
                    throw new CliException("action must be start, stop or status");
            }
        }

        [CliCommand("soak_sample", AllowWhilePlaying = true,
            Description = "One soak sample now: memory (allocated/reserved/mono/graphics), GC count, texture/mesh/material/audio-clip and scene-object counts, frame times and errors since the last sample.")]
        public static object Sample(JObject args) => SoakSession.TakeSample(false);

        static bool IsSafeName(string s)
        {
            foreach (char c in s)
            {
                if (!(char.IsLetterOrDigit(c) || c == '-' || c == '_')) return false;
            }
            return s.Length > 0;
        }
    }

    internal sealed class SoakStartJob : ICliJob
    {
        public void Tick(CliJobContext job)
        {
            switch (job.Phase)
            {
                case "init":
                    PlayModeHelper.SetStartScene(job, (string)job.State["scene"]);
                    PlayModeHelper.Enter(job);
                    return;
                case "entering":
                    if (PlayModeHelper.CheckEnterFailed(job)) return;
                    if (!PlayModeHelper.IsSettled(job)) return;
                    PlayModeHelper.RestoreStartScene(job); // only needed for entering
                    SoakSession.Begin(job.State, true);
                    job.Complete(SoakSession.Status());
                    return;
                default:
                    job.Fail("unexpected phase " + job.Phase);
                    return;
            }
        }

        public void Abort(CliJobContext job, string reason)
        {
            PlayModeHelper.RestoreStartScene(job);
            if (EditorApplication.isPlaying) EditorApplication.ExitPlaymode();
        }
    }

    /// <summary>Persistent soak state, the sampler and the random input driver.</summary>
    [InitializeOnLoad]
    internal static class SoakSession
    {
        const int MaxFrameSamples = 200000;

        static JObject s_state;
        static readonly List<float> s_frameMs = new List<float>();
        static int s_lastFrame = -1;
        static long s_lastSampleUtc;
        static int s_errors, s_warnings;
        static string s_lastError;
        static bool s_ending;
#if STUDIO_HAS_INPUTSYSTEM
        static InputInjector s_input;
        static System.Random s_rng;
        static int s_holdUntilFrame;
        static readonly List<KeyValuePair<string, string>> s_held = new List<KeyValuePair<string, string>>();
#endif

        static string StatePath => Path.Combine(BridgePaths.Root, "soak-session.json");

        static SoakSession()
        {
            EditorApplication.update += Tick;
            EditorApplication.playModeStateChanged += OnPlayModeChanged;
            Application.logMessageReceived += OnLog;
            AssemblyReloadEvents.beforeAssemblyReload += ReleaseInput;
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
                Debug.LogWarning("[Studio] soak_session: could not write " + StatePath + ": " + error);
        }

        static string SamplesPath(string name) => Path.Combine(BridgePaths.Root, "soak", name, "samples.jsonl");

        public static void Begin(JObject args, bool enteredPlayMode)
        {
            long now = Bridge.UtcNowMs();
            string name = (string)args["name"];
            string path = SamplesPath(name);
            Directory.CreateDirectory(Path.GetDirectoryName(path));
            File.WriteAllText(path, "", AtomicFile.Utf8NoBom);
            s_state = new JObject
            {
                ["active"] = true,
                ["name"] = name,
                ["input"] = (string)args["input"],
                ["seed"] = JUtil.Int(args["seed"], 1),
                ["sampleEverySec"] = JUtil.Int(args["sampleEverySec"], 10),
                ["startedUtcMs"] = now,
                ["deadlineUtcMs"] = now + JUtil.Long(args["durationMin"], 30) * 60000L,
                ["enteredPlayMode"] = enteredPlayMode,
                ["samplesPath"] = Path.GetFullPath(path).Replace('\\', '/'),
                ["samples"] = 0,
                ["unityVersion"] = Application.unityVersion,
            };
            s_ending = false;
            s_frameMs.Clear();
            s_errors = s_warnings = 0;
            s_lastError = null;
            s_lastSampleUtc = 0;
            Save();
            AppendEvent("start", (string)args["input"]);
            WriteSample();
        }

        /// <summary>Ends the active session (idempotent): writes the end event, exits Play Mode it entered.</summary>
        public static void End(string reason)
        {
            if (!Active || s_ending) return;
            s_ending = true;
            try
            {
                WriteSample();
                AppendEvent("end", reason);
                ReleaseInput();
                s_state["active"] = false;
                s_state["endReason"] = reason;
                s_state["endedUtcMs"] = Bridge.UtcNowMs();
                Save();
                if (JUtil.Bool(s_state["enteredPlayMode"], false) && EditorApplication.isPlaying) EditorApplication.ExitPlaymode();
            }
            finally
            {
                s_ending = false;
            }
        }

        public static JObject Status()
        {
            JObject st = State;
            if (st == null) return new JObject { ["active"] = false };
            var o = (JObject)st.DeepClone();
            long now = Bridge.UtcNowMs();
            o["elapsedSec"] = Math.Round((JUtil.Long(st["endedUtcMs"], now) - JUtil.Long(st["startedUtcMs"], now)) / 1000.0, 1);
            o["remainingSec"] = Active ? Math.Max(0, (JUtil.Long(st["deadlineUtcMs"], now) - now) / 1000) : 0;
            o["playing"] = EditorApplication.isPlaying;
            return o;
        }

        static void Tick()
        {
            if (!Active) return;
            if (EditorApplication.isPlaying && Time.frameCount != s_lastFrame)
            {
                if (s_lastFrame >= 0 && s_frameMs.Count < MaxFrameSamples) s_frameMs.Add(Time.unscaledDeltaTime * 1000f);
                s_lastFrame = Time.frameCount;
#if STUDIO_HAS_INPUTSYSTEM
                if ((string)State["input"] == "random" && !EditorApplication.isPaused) DriveRandomInput();
#endif
            }
            long now = Bridge.UtcNowMs();
            if (now - s_lastSampleUtc >= JUtil.Long(State["sampleEverySec"], 10) * 1000L) WriteSample();
            if (now >= JUtil.Long(State["deadlineUtcMs"], long.MaxValue)) End("duration");
        }

        static void OnPlayModeChanged(PlayModeStateChange change)
        {
            if (change != PlayModeStateChange.ExitingPlayMode || !Active || s_ending) return;
            ReleaseInput();
            if (!JUtil.Bool(State["enteredPlayMode"], false))
            {
                AppendEvent("playModeExit", "external driver");
                return;
            }
            AppendEvent("playModeExited", "Play Mode stopped before the session ended");
            End("playModeExited");
        }

        static void OnLog(string condition, string stackTrace, LogType type)
        {
            if (!Active) return;
            if (type == LogType.Error || type == LogType.Exception || type == LogType.Assert)
            {
                s_errors++;
                s_lastError = condition != null && condition.Length > 300 ? condition.Substring(0, 300) : condition;
            }
            else if (type == LogType.Warning)
            {
                s_warnings++;
            }
        }

        static void WriteSample()
        {
            if (State == null) return;
            JObject sample = TakeSample(true);
            s_lastSampleUtc = Bridge.UtcNowMs();
            try
            {
                File.AppendAllText((string)State["samplesPath"], sample.ToString(Formatting.None) + "\n", AtomicFile.Utf8NoBom);
                s_state["samples"] = JUtil.Int(s_state["samples"], 0) + 1;
                if (JUtil.Int(s_state["samples"], 0) % 6 == 1) Save();
            }
            catch (Exception e)
            {
                Debug.LogWarning("[Studio] soak sample not written: " + e.Message);
            }
        }

        static void AppendEvent(string ev, string detail)
        {
            if (State == null) return;
            var o = new JObject
            {
                ["event"] = ev,
                ["detail"] = detail ?? "",
                ["utcMs"] = Bridge.UtcNowMs(),
                ["t"] = Math.Round((Bridge.UtcNowMs() - JUtil.Long(State["startedUtcMs"], Bridge.UtcNowMs())) / 1000.0, 2),
            };
            try
            {
                File.AppendAllText((string)State["samplesPath"], o.ToString(Formatting.None) + "\n", AtomicFile.Utf8NoBom);
            }
            catch (Exception)
            {
                // the session folder was removed
            }
        }

        static double Mb(long bytes) => Math.Round(bytes / (1024.0 * 1024.0), 2);

        /// <summary>One sample; <paramref name="consume"/> resets the per-interval counters.</summary>
        public static JObject TakeSample(bool consume)
        {
            long now = Bridge.UtcNowMs();
            long started = State != null ? JUtil.Long(State["startedUtcMs"], now) : now;
            var frames = new List<float>(s_frameMs);
            frames.Sort();
            float P(float q) => frames.Count == 0 ? 0f : frames[Math.Min(frames.Count - 1, (int)Math.Floor(q * (frames.Count - 1)))];
            int gameObjects = 0;
            foreach (GameObject go in Resources.FindObjectsOfTypeAll<GameObject>())
            {
                if (go.scene.IsValid() && (go.hideFlags & HideFlags.HideInHierarchy) == 0) gameObjects++;
            }
            var o = new JObject
            {
                ["t"] = Math.Round((now - started) / 1000.0, 2),
                ["utcMs"] = now,
                ["playing"] = EditorApplication.isPlaying,
                ["paused"] = EditorApplication.isPaused,
                ["frame"] = EditorApplication.isPlaying ? Time.frameCount : 0,
                ["allocatedMB"] = Mb(Profiler.GetTotalAllocatedMemoryLong()),
                ["reservedMB"] = Mb(Profiler.GetTotalReservedMemoryLong()),
                ["monoUsedMB"] = Mb(Profiler.GetMonoUsedSizeLong()),
                ["monoHeapMB"] = Mb(Profiler.GetMonoHeapSizeLong()),
                ["gfxMB"] = Mb(Profiler.GetAllocatedMemoryForGraphicsDriver()),
                ["gcCount"] = GC.CollectionCount(0),
                ["textures"] = Resources.FindObjectsOfTypeAll(typeof(Texture)).Length,
                ["meshes"] = Resources.FindObjectsOfTypeAll(typeof(Mesh)).Length,
                ["materials"] = Resources.FindObjectsOfTypeAll(typeof(Material)).Length,
                ["audioClips"] = Resources.FindObjectsOfTypeAll(typeof(AudioClip)).Length,
                ["gameObjects"] = gameObjects,
                ["frames"] = frames.Count,
                ["frameMsP50"] = Math.Round(P(0.5f), 2),
                ["frameMsP95"] = Math.Round(P(0.95f), 2),
                ["frameMsMax"] = Math.Round(frames.Count == 0 ? 0f : frames[frames.Count - 1], 2),
                ["errors"] = s_errors,
                ["warnings"] = s_warnings,
                ["lastError"] = s_lastError != null ? (JToken)s_lastError : JValue.CreateNull(),
            };
            if (consume)
            {
                s_frameMs.Clear();
                s_errors = s_warnings = 0;
                s_lastError = null;
            }
            return o;
        }

        static void ReleaseInput()
        {
#if STUDIO_HAS_INPUTSYSTEM
            if (s_input == null) return;
            try
            {
                s_input.ReleaseAll();
                if (EditorApplication.isPlaying) s_input.Flush();
                s_input.RemoveAddedDevices();
            }
            catch (Exception)
            {
                // devices already gone with the play session
            }
            s_input = null;
            s_held.Clear();
#endif
        }

#if STUDIO_HAS_INPUTSYSTEM
        static readonly string[][] Palette =
        {
            new[] { "keyboard", "w" }, new[] { "keyboard", "a" }, new[] { "keyboard", "s" }, new[] { "keyboard", "d" },
            new[] { "keyboard", "space" }, new[] { "keyboard", "leftShift" }, new[] { "keyboard", "e" },
            new[] { "mouse", "leftButton" }, new[] { "mouse", "rightButton" },
            new[] { "gamepad", "leftStick" }, new[] { "gamepad", "buttonSouth" }, new[] { "gamepad", "buttonWest" },
        };

        /// <summary>Seeded random presses: 1–3 controls held for 10–90 frames, then a new set.</summary>
        static void DriveRandomInput()
        {
            try
            {
                if (s_input == null)
                {
                    s_input = new InputInjector();
                    s_rng = new System.Random(JUtil.Int(State["seed"], 1) ^ Time.frameCount);
                    s_holdUntilFrame = 0;
                }
                if (Time.frameCount >= s_holdUntilFrame)
                {
                    foreach (KeyValuePair<string, string> h in s_held) s_input.Release(h.Key, h.Value);
                    s_held.Clear();
                    int count = 1 + s_rng.Next(3);
                    for (int i = 0; i < count; i++)
                    {
                        string[] pick = Palette[s_rng.Next(Palette.Length)];
                        string device = InputInjector.NormalizeDevice(pick[0]);
                        JToken value = pick[1] == "leftStick"
                            ? (JToken)new JArray((float)(s_rng.NextDouble() * 2 - 1), (float)(s_rng.NextDouble() * 2 - 1))
                            : new JValue(1);
                        s_input.Set(device, pick[1], value);
                        s_held.Add(new KeyValuePair<string, string>(device, pick[1]));
                    }
                    s_holdUntilFrame = Time.frameCount + 10 + s_rng.Next(81);
                }
                s_input.Flush();
            }
            catch (Exception e)
            {
                // a control this project's devices lack: fall back to sampling only
                Debug.LogWarning("[Studio] soak random input stopped: " + e.Message);
                s_state["input"] = "idle";
                ReleaseInput();
                Save();
            }
        }
#endif
    }
}
