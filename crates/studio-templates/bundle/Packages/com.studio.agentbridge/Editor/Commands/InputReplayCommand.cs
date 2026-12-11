using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;
#if STUDIO_HAS_INPUTSYSTEM
using UnityEngine.InputSystem;
using UnityEngine.InputSystem.LowLevel;
#endif

namespace Studio.AgentBridge
{
    /// <summary>One timed input event of a replay file (see docs/agentbridge-protocol.md).</summary>
    internal sealed class ReplayEvent
    {
        public float T;
        public string Device;
        public string Control;
        public JToken Value;
    }

    /// <summary>Deterministic input replay file, format version 1.</summary>
    internal sealed class ReplayFile
    {
        public int Version;
        public float Fps;
        public float Duration;
        public List<ReplayEvent> Events;

        static readonly string[] Devices = { "Keyboard", "Mouse", "Gamepad" };

        public static ReplayFile Load(string fullPath)
        {
            if (!File.Exists(fullPath)) throw new CliException("replay file not found: " + fullPath);
            JObject o;
            try
            {
                o = JObject.Parse(File.ReadAllText(fullPath));
            }
            catch (Exception e)
            {
                throw new CliException("replay file is not valid JSON: " + e.Message);
            }

            int version = JUtil.Int(o["version"], 1);
            if (version != 1) throw new CliException("unsupported replay version " + version + " (expected 1)");
            if (!(o["events"] is JArray arr)) throw new CliException("replay file needs an 'events' array");

            var events = new List<ReplayEvent>();
            int index = 0;
            foreach (JToken tok in arr)
            {
                if (!(tok is JObject e)) throw new CliException($"events[{index}] must be an object");
                string device = (string)e["device"];
                if (!Devices.Contains(device)) throw new CliException($"events[{index}].device must be Keyboard, Mouse or Gamepad");
                string control = (string)e["control"];
                if (string.IsNullOrEmpty(control)) throw new CliException($"events[{index}].control is required");
                JToken value = e["value"];
                if (JUtil.IsNull(value)) throw new CliException($"events[{index}].value is required");
                if (!(value.Type == JTokenType.Integer || value.Type == JTokenType.Float || value.Type == JTokenType.Boolean ||
                      (value is JArray va && va.Count == 2)))
                    throw new CliException($"events[{index}].value must be a number or [x, y]");
                float t = (float)JUtil.Double(e["t"], -1);
                if (t < 0) throw new CliException($"events[{index}].t must be a non-negative number of seconds");
                events.Add(new ReplayEvent { T = t, Device = device, Control = control, Value = value });
                index++;
            }
            events = events.OrderBy(ev => ev.T).ToList(); // stable: equal times keep file order

            float lastT = events.Count > 0 ? events[events.Count - 1].T : 0f;
            float duration = (float)JUtil.Double(o["duration"], lastT + 0.5);
            return new ReplayFile
            {
                Version = version,
                Fps = (float)JUtil.Double(o["fps"], 60),
                Duration = Math.Max(duration, lastT),
                Events = events,
            };
        }
    }

    internal static class InputReplayCommand
    {
        [CliCommand("input_replay", Exclusive = true,
            Description = "Enter play mode, replay a deterministic Input System recording and sample a probe object's motion.")]
        public static object Run(JObject args)
        {
#if STUDIO_HAS_INPUTSYSTEM
            string full = ProjectPaths.FullUnderProject(CliArgs.RequireStr(args, "replayPath"));
            ReplayFile.Load(full); // validate before touching play mode
            string scenePath = CliArgs.Str(args, "scenePath");
            if (!string.IsNullOrEmpty(scenePath) &&
                AssetDatabase.LoadAssetAtPath<SceneAsset>(ProjectPaths.NormalizeAssetPath(scenePath)) == null)
                throw new CliException("scene not found: " + scenePath);
            return CliAsync.Start<InputReplayJob>(new JObject { ["phase"] = "init", ["replayFull"] = full });
#else
            throw new CliException("input_replay requires the Input System package (com.unity.inputsystem). " +
                                   "Install it, or drive legacy Input Manager projects through eval.");
#endif
        }
    }

#if STUDIO_HAS_INPUTSYSTEM
    internal sealed class InputReplayJob : ICliJob
    {
        const int MaxSamples = 4000;

        sealed class Runtime
        {
            public ReplayFile Replay;
            public int Next;
            public readonly Dictionary<string, Dictionary<string, JToken>> Held = new Dictionary<string, Dictionary<string, JToken>>();
            public readonly List<InputDevice> AddedDevices = new List<InputDevice>();
            public readonly JArray Samples = new JArray();
            public int LastFrame = -1;
            public int ProbeRetryFrame;
            public GameObject Probe;
            public bool HasPrev;
            public Vector3 PrevPos;
            public float PrevT;
            public float PeakSpeed;
            public double SpeedSum;
            public int SpeedCount;
            public int EventsApplied;
        }

        static readonly Dictionary<string, Runtime> s_runtime = new Dictionary<string, Runtime>();

        public void Tick(CliJobContext job)
        {
            switch (job.Phase)
            {
                case "init":
                    PlayModeHelper.SetStartScene(job, CliArgs.Str(job.Args, "scenePath"));
                    PlayModeHelper.Enter(job);
                    return;
                case "entering":
                    if (PlayModeHelper.CheckEnterFailed(job)) return;
                    if (!PlayModeHelper.IsSettled(job)) return;
                    Begin(job);
                    return;
                case "playing":
                    Step(job);
                    return;
                case "exiting":
                    if (!PlayModeHelper.IsStopped) return;
                    PlayModeHelper.RestoreStartScene(job);
                    s_runtime.Remove(job.Id);
                    job.Complete(job.State["result"]);
                    return;
                default:
                    job.Fail("unexpected phase " + job.Phase);
                    return;
            }
        }

        public void Abort(CliJobContext job, string reason)
        {
            if (s_runtime.TryGetValue(job.Id, out Runtime rt)) RemoveAddedDevices(rt);
            s_runtime.Remove(job.Id);
            RestoreRuntimeSettings(job);
            PlayModeHelper.RestoreStartScene(job);
            if (EditorApplication.isPlaying) EditorApplication.ExitPlaymode();
        }

        Runtime GetRuntime(CliJobContext job)
        {
            if (s_runtime.TryGetValue(job.Id, out Runtime rt)) return rt;
            rt = new Runtime
            {
                Replay = ReplayFile.Load((string)job.State["replayFull"]),
                Next = JUtil.Int(job.State["next"], 0),
            };
            s_runtime[job.Id] = rt;
            return rt;
        }

        void Begin(CliJobContext job)
        {
            GetRuntime(job);
            job.State["t0"] = Time.time;
            job.State["frame0"] = Time.frameCount;
            job.State["prevTimeScale"] = Time.timeScale;
            job.State["timeScaleOverridden"] = true;
            Time.timeScale = Mathf.Max(0.01f, CliArgs.Float(job.Args, "timeScale", 1f));
            ApplyInputSettings(job);
            job.Phase = "playing";
            job.Save();
        }

        void Step(CliJobContext job)
        {
            if (!EditorApplication.isPlaying)
            {
                RestoreRuntimeSettings(job);
                PlayModeHelper.RestoreStartScene(job);
                job.Fail("play mode ended before the replay finished");
                return;
            }
            Runtime rt = GetRuntime(job);
            float t = Time.time - (float)JUtil.Double(job.State["t0"], 0);

            var touched = new HashSet<string>();
            while (rt.Next < rt.Replay.Events.Count && rt.Replay.Events[rt.Next].T <= t)
            {
                ReplayEvent e = rt.Replay.Events[rt.Next++];
                if (!rt.Held.TryGetValue(e.Device, out Dictionary<string, JToken> controls))
                    rt.Held[e.Device] = controls = new Dictionary<string, JToken>();
                controls[e.Control] = e.Value;
                touched.Add(e.Device);
                rt.EventsApplied++;
            }
            foreach (string device in touched) Flush(rt, device);
            job.State["next"] = rt.Next;

            if (Time.frameCount != rt.LastFrame)
            {
                rt.LastFrame = Time.frameCount;
                Sample(job, rt, t);
            }

            if (t >= rt.Replay.Duration) Finish(job, rt, t);
        }

        void Sample(CliJobContext job, Runtime rt, float t)
        {
            if (rt.Probe == null && Time.frameCount >= rt.ProbeRetryFrame)
            {
                rt.ProbeRetryFrame = Time.frameCount + 30;
                string path = CliArgs.Str(job.Args, "probeObjectPath");
                try
                {
                    rt.Probe = !string.IsNullOrEmpty(path) ? GameObject.Find(path) : GameObject.FindWithTag("Player");
                }
                catch (Exception)
                {
                    rt.Probe = null;
                }
                if (rt.Probe != null) job.State["probe"] = JsonValue.HierarchyPath(rt.Probe.transform);
            }
            if (rt.Probe == null) return;

            Vector3 pos = rt.Probe.transform.position;
            Vector3 vel = Vector3.zero;
            if (rt.HasPrev && t > rt.PrevT)
            {
                vel = (pos - rt.PrevPos) / (t - rt.PrevT);
                float speed = vel.magnitude;
                rt.PeakSpeed = Mathf.Max(rt.PeakSpeed, speed);
                rt.SpeedSum += speed;
                rt.SpeedCount++;
            }
            rt.HasPrev = true;
            rt.PrevPos = pos;
            rt.PrevT = t;
            if (rt.Samples.Count < MaxSamples)
            {
                rt.Samples.Add(new JObject
                {
                    ["t"] = Math.Round(t, 4),
                    ["position"] = JsonValue.Vec(pos),
                    ["velocity"] = JsonValue.Vec(vel),
                });
            }
        }

        void Finish(CliJobContext job, Runtime rt, float t)
        {
            // Release everything we pressed so nothing stays held.
            foreach (KeyValuePair<string, Dictionary<string, JToken>> device in rt.Held.ToList())
            {
                foreach (string control in device.Value.Keys.ToList())
                {
                    JToken v = device.Value[control];
                    device.Value[control] = v is JArray ? (JToken)new JArray { 0, 0 } : new JValue(0);
                }
                Flush(rt, device.Key);
            }
            RemoveAddedDevices(rt);

            job.State["result"] = new JObject
            {
                ["framesSimulated"] = Time.frameCount - JUtil.Int(job.State["frame0"], Time.frameCount),
                ["durationS"] = Math.Round(t, 4),
                ["samples"] = rt.Samples,
                ["peakSpeed"] = Math.Round(rt.PeakSpeed, 4),
                ["avgSpeed"] = rt.SpeedCount > 0 ? Math.Round(rt.SpeedSum / rt.SpeedCount, 4) : 0.0,
                ["eventsApplied"] = rt.EventsApplied,
                ["probe"] = job.State["probe"] ?? JValue.CreateNull(),
            };
            RestoreRuntimeSettings(job);
            PlayModeHelper.Exit(job);
        }

        /// <summary>
        /// Queues one state event per device carrying the full desired state of every control
        /// the replay has touched (StateEvent.From copies the device's current state, which does
        /// not yet include events queued this frame, so events must not be split per control).
        /// </summary>
        static void Flush(Runtime rt, string deviceName)
        {
            InputDevice device = Device(rt, deviceName);
            Dictionary<string, JToken> controls = rt.Held[deviceName];
            using (StateEvent.From(device, out InputEventPtr eventPtr))
            {
                foreach (KeyValuePair<string, JToken> kv in controls)
                {
                    InputControl control = device.TryGetChildControl(kv.Key);
                    if (control == null) throw new CliException($"{deviceName} has no control '{kv.Key}'");
                    Write(control, kv.Value, eventPtr);
                }
                InputSystem.QueueEvent(eventPtr);
            }
            // Relative controls are one-shot; the Input System resets them every frame.
            foreach (string key in controls.Keys.Where(IsRelative).ToList()) controls.Remove(key);
        }

        static bool IsRelative(string control) =>
            control == "delta" || control == "scroll" || control.EndsWith("/delta", StringComparison.Ordinal);

        static InputDevice Device(Runtime rt, string name)
        {
            InputDevice device;
            switch (name)
            {
                case "Keyboard":
                    device = Keyboard.current;
                    if (device == null) device = Add<Keyboard>(rt);
                    return device;
                case "Mouse":
                    device = Mouse.current;
                    if (device == null) device = Add<Mouse>(rt);
                    return device;
                case "Gamepad":
                    device = Gamepad.current;
                    if (device == null) device = Add<Gamepad>(rt);
                    return device;
                default:
                    throw new CliException("unsupported device " + name);
            }
        }

        static T Add<T>(Runtime rt) where T : InputDevice
        {
            T d = InputSystem.AddDevice<T>();
            rt.AddedDevices.Add(d);
            return d;
        }

        static void RemoveAddedDevices(Runtime rt)
        {
            foreach (InputDevice d in rt.AddedDevices)
            {
                try
                {
                    if (d != null && d.added) InputSystem.RemoveDevice(d);
                }
                catch (Exception)
                {
                    // device already gone
                }
            }
            rt.AddedDevices.Clear();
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
            throw new CliException($"control '{control.path}' ({control.valueType.Name}) is not supported by the replayer");
        }

        static void ApplyInputSettings(CliJobContext job)
        {
#if STUDIO_INPUTSYSTEM_1_1_OR_NEWER
            InputSettings settings = InputSystem.settings;
            job.State["prevBackgroundBehavior"] = (int)settings.backgroundBehavior;
            job.State["prevEditorInputBehavior"] = (int)settings.editorInputBehaviorInPlayMode;
            job.State["inputSettingsOverridden"] = true;
            // Deliver replayed input even when the Game view is not focused.
            settings.backgroundBehavior = InputSettings.BackgroundBehavior.IgnoreFocus;
            settings.editorInputBehaviorInPlayMode = InputSettings.EditorInputBehaviorInPlayMode.AllDeviceInputAlwaysGoesToGameView;
#endif
        }

        static void RestoreRuntimeSettings(CliJobContext job)
        {
            if (JUtil.Bool(job.State["timeScaleOverridden"], false))
            {
                Time.timeScale = (float)JUtil.Double(job.State["prevTimeScale"], 1);
                job.State["timeScaleOverridden"] = false;
            }
#if STUDIO_INPUTSYSTEM_1_1_OR_NEWER
            if (JUtil.Bool(job.State["inputSettingsOverridden"], false))
            {
                InputSettings settings = InputSystem.settings;
                settings.backgroundBehavior = (InputSettings.BackgroundBehavior)JUtil.Int(job.State["prevBackgroundBehavior"], 0);
                settings.editorInputBehaviorInPlayMode =
                    (InputSettings.EditorInputBehaviorInPlayMode)JUtil.Int(job.State["prevEditorInputBehavior"], 0);
                job.State["inputSettingsOverridden"] = false;
            }
#endif
        }
    }
#endif
}
