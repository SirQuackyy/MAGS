using System;
using System.Collections.Generic;
using System.IO;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;
#if STUDIO_HAS_RECORDER
using UnityEditor.Recorder;
using UnityEditor.Recorder.Encoder;
using UnityEditor.Recorder.Input;
#endif

namespace Studio.AgentBridge
{
    /// <summary>
    /// Play Mode captures (0.6.0):
    /// <list type="bullet">
    /// <item><c>capture_frames</c> — a fixed-rate PNG sequence of the Game view (flash /
    /// photosensitivity analysis, GIF sources). Game time advances exactly 1/fps per frame
    /// (<see cref="Time.captureDeltaTime"/>) however slowly frames are written.</item>
    /// <item><c>trailer_capture</c> — an MP4 through Unity Recorder (<c>com.unity.recorder</c> ≥ 4.0)
    /// or, without it, the same PNG sequence for the studio to encode with ffmpeg; optionally
    /// driven by a deterministic input replay (the <c>input_replay</c> job runs inside it).</item>
    /// </list>
    /// </summary>
    internal static class CaptureCommands
    {
        internal const string FramePattern = "frame_{0:D5}.png";

        [CliCommand("capture_frames", Exclusive = true, AllowWhilePlaying = true,
            Description = "Capture a fixed-rate PNG sequence of the Game view in Play Mode (enters Play Mode if needed).")]
        public static object CaptureFrames(JObject args)
        {
            int count = Math.Max(2, Math.Min(3600, CliArgs.Int(args, "count", 45)));
            int fps = Math.Max(1, Math.Min(120, CliArgs.Int(args, "fps", 15)));
            string outDir = OutDir(args, "frames");
            string scenePath = CliArgs.Str(args, "scenePath");
            if (!string.IsNullOrEmpty(scenePath) && EditorApplication.isPlaying)
                throw new CliException("already in Play Mode: omit scenePath to capture the running game, or exit Play Mode first");
            ValidateScene(scenePath);
            PrepareDir(outDir);
            return CliAsync.Start<CaptureFramesJob>(new JObject
            {
                ["phase"] = EditorApplication.isPlaying ? "warmup-start" : "init",
                ["outDir"] = outDir,
                ["count"] = count,
                ["fps"] = fps,
                ["enteredPlayMode"] = !EditorApplication.isPlaying,
                ["warmupSec"] = Math.Max(0f, CliArgs.Float(args, "warmupSec", EditorApplication.isPlaying ? 0f : 1f)),
            });
        }

        [CliCommand("trailer_capture", Exclusive = true,
            Description = "Record gameplay in Play Mode to MP4 (Unity Recorder) or a PNG sequence, optionally driven by an input replay.")]
        public static object TrailerCapture(JObject args)
        {
            ParseResolution(args, out int width, out int height);
            int fps = Math.Max(10, Math.Min(120, CliArgs.Int(args, "fps", 30)));
            float duration = Math.Max(1f, Math.Min(600f, CliArgs.Float(args, "durationSec", 30f)));
            ValidateScene(CliArgs.Str(args, "scenePath"));
            string outDir = OutDir(args, "trailer");
            PrepareDir(outDir);

            string replay = CliArgs.Str(args, "replay");
            string replayFull = null;
            if (!string.IsNullOrEmpty(replay))
            {
#if STUDIO_HAS_INPUTSYSTEM
                replayFull = ResolveReplay(replay);
                ReplayFile r = ReplayFile.Load(replayFull);
                duration = Math.Min(duration, r.Duration);
#else
                throw new CliException("replay needs the Input System package (com.unity.inputsystem)");
#endif
            }

            bool useRecorder = !CliArgs.Bool(args, "forceFrames", false);
#if !STUDIO_HAS_RECORDER
            useRecorder = false;
#endif
            var state = new JObject
            {
                ["phase"] = "init",
                ["tc_outDir"] = outDir,
                ["tc_width"] = width,
                ["tc_height"] = height,
                ["tc_fps"] = fps,
                ["tc_duration"] = duration,
                ["tc_recorder"] = useRecorder,
                ["tc_audio"] = CliArgs.Bool(args, "audio", true),
                ["tc_name"] = SafeName(CliArgs.Str(args, "name", "trailer")),
            };
            if (replayFull != null) state["replayFull"] = replayFull;
            return CliAsync.Start<TrailerCaptureJob>(state);
        }

        static void ValidateScene(string scenePath)
        {
            if (!string.IsNullOrEmpty(scenePath) &&
                AssetDatabase.LoadAssetAtPath<SceneAsset>(ProjectPaths.NormalizeAssetPath(scenePath)) == null)
                throw new CliException("scene not found: " + scenePath);
        }

        static string OutDir(JObject args, string kind)
        {
            string o = CliArgs.Str(args, "outDir");
            if (string.IsNullOrEmpty(o))
            {
                string id = Bridge.CurrentRequestId;
                if (!BridgeRequest.IsSafeId(id)) id = Guid.NewGuid().ToString("N");
                return Path.Combine(BridgePaths.Root, "captures", kind + "-" + id);
            }
            return ProjectPaths.FullUnderProject(o);
        }

        static void PrepareDir(string dir)
        {
            Directory.CreateDirectory(dir);
            foreach (string f in Directory.GetFiles(dir, "frame_*.png")) AtomicFile.TryDelete(f);
        }

        internal static string SafeName(string s)
        {
            var chars = new List<char>();
            foreach (char c in s ?? "")
            {
                if (char.IsLetterOrDigit(c) || c == '-' || c == '_') chars.Add(c);
            }
            string n = new string(chars.ToArray());
            return n.Length == 0 ? "trailer" : (n.Length > 60 ? n.Substring(0, 60) : n);
        }

        static void ParseResolution(JObject args, out int width, out int height)
        {
            width = 1920;
            height = 1080;
            JToken r = args["resolution"];
            if (r is JArray a && a.Count == 2)
            {
                width = JUtil.Int(a[0], width);
                height = JUtil.Int(a[1], height);
            }
            else if (r != null && r.Type == JTokenType.String)
            {
                string[] parts = ((string)r).ToLowerInvariant().Split('x');
                if (parts.Length != 2 || !int.TryParse(parts[0], out width) || !int.TryParse(parts[1], out height))
                    throw new CliException("resolution must be \"<w>x<h>\" or [w, h]");
            }
            if (width < 320 || height < 180 || width > 7680 || height > 4320)
                throw new CliException("resolution must be between 320x180 and 7680x4320");
            // H.264 needs even dimensions
            width -= width % 2;
            height -= height % 2;
        }

#if STUDIO_HAS_INPUTSYSTEM
        /// <summary>"Tests/Replays/&lt;name&gt;" folder (fork-recorded playtests keep replay.json inside), a .json path, or a bare name.</summary>
        static string ResolveReplay(string replay)
        {
            var candidates = new List<string>();
            string r = replay.Replace('\\', '/');
            if (!r.Contains("/")) r = "Tests/Replays/" + r;
            candidates.Add(r);
            candidates.Add(r + "/replay.json");
            candidates.Add(r + ".json");
            foreach (string c in candidates)
            {
                string full = ProjectPaths.FullUnderProject(c);
                if (File.Exists(full)) return full;
            }
            throw new CliException("replay not found: " + replay + " (looked for " + string.Join(", ", candidates) + ")");
        }
#endif
    }

    /// <summary>
    /// Shared frame-sequence writer: one Game view PNG per player frame while
    /// <see cref="Time.captureDeltaTime"/> pins game time to 1/fps per frame.
    /// </summary>
    internal static class FrameSequence
    {
        public static void Begin(CliJobContext job, string prefix, int fps)
        {
            job.State[prefix + "prevCaptureDelta"] = Time.captureDeltaTime;
            job.State[prefix + "captureOverridden"] = true;
            Time.captureDeltaTime = 1f / fps;
            job.State[prefix + "written"] = 0;
            job.State[prefix + "lastFrame"] = -1;
        }

        /// <summary>Requests the current frame if not done yet. Returns the number of frames requested.</summary>
        public static int Step(CliJobContext job, string prefix, string dir)
        {
            int written = JUtil.Int(job.State[prefix + "written"], 0);
            if (Time.frameCount == JUtil.Int(job.State[prefix + "lastFrame"], -1)) return written;
            job.State[prefix + "lastFrame"] = Time.frameCount;
            ScreenCapture.CaptureScreenshot(Path.Combine(dir, string.Format(CaptureCommands.FramePattern, written)));
            written++;
            job.State[prefix + "written"] = written;
            return written;
        }

        public static void Restore(CliJobContext job, string prefix)
        {
            if (!JUtil.Bool(job.State[prefix + "captureOverridden"], false)) return;
            Time.captureDeltaTime = (float)JUtil.Double(job.State[prefix + "prevCaptureDelta"], 0);
            job.State[prefix + "captureOverridden"] = false;
        }

        /// <summary>Frames on disk with a complete PNG header.</summary>
        public static int CountReady(string dir, int expected, out int width, out int height)
        {
            width = height = 0;
            int ready = 0;
            for (int i = 0; i < expected; i++)
            {
                string p = Path.Combine(dir, string.Format(CaptureCommands.FramePattern, i));
                if (File.Exists(p) && ScreenshotCommand.TryReadPngSize(p, out int w, out int h))
                {
                    ready++;
                    width = w;
                    height = h;
                }
            }
            return ready;
        }
    }

    internal sealed class CaptureFramesJob : ICliJob
    {
        const string P = "cf_";

        public void Tick(CliJobContext job)
        {
            string dir = (string)job.State["outDir"];
            switch (job.Phase)
            {
                case "init":
                    PlayModeHelper.SetStartScene(job, CliArgs.Str(job.Args, "scenePath"));
                    PlayModeHelper.Enter(job);
                    return;
                case "entering":
                    if (PlayModeHelper.CheckEnterFailed(job)) return;
                    if (!PlayModeHelper.IsSettled(job)) return;
                    job.Phase = "warmup-start";
                    return;
                case "warmup-start":
                    if (!EditorApplication.isPlaying)
                    {
                        job.Fail("play mode is not running");
                        return;
                    }
                    job.State["t0"] = Time.realtimeSinceStartup;
                    job.Phase = "warmup";
                    return;
                case "warmup":
                    if (!EnsurePlaying(job)) return;
                    if (Time.realtimeSinceStartup - (float)JUtil.Double(job.State["t0"], 0) < (float)JUtil.Double(job.State["warmupSec"], 0)) return;
                    FrameSequence.Begin(job, P, JUtil.Int(job.State["fps"], 15));
                    job.Phase = "capturing";
                    return;
                case "capturing":
                    if (!EnsurePlaying(job)) return;
                    if (FrameSequence.Step(job, P, dir) >= JUtil.Int(job.State["count"], 2))
                    {
                        FrameSequence.Restore(job, P);
                        job.State["flushStart"] = Bridge.UtcNowMs();
                        job.Phase = "flushing";
                    }
                    return;
                case "flushing":
                {
                    int expected = JUtil.Int(job.State[P + "written"], 0);
                    int ready = FrameSequence.CountReady(dir, expected, out int w, out int h);
                    bool timedOut = Bridge.UtcNowMs() - JUtil.Long(job.State["flushStart"], 0) > 15000;
                    if (ready < expected && !timedOut && EditorApplication.isPlaying) return;
                    job.State["result"] = new JObject
                    {
                        ["outDir"] = dir.Replace('\\', '/'),
                        ["pattern"] = "frame_%05d.png",
                        ["frames"] = ready,
                        ["requested"] = expected,
                        ["fps"] = JUtil.Int(job.State["fps"], 15),
                        ["width"] = w,
                        ["height"] = h,
                    };
                    if (JUtil.Bool(job.State["enteredPlayMode"], false)) PlayModeHelper.Exit(job);
                    else job.Complete(job.State["result"]);
                    return;
                }
                case "exiting":
                    if (!PlayModeHelper.IsStopped) return;
                    PlayModeHelper.RestoreStartScene(job);
                    job.Complete(job.State["result"]);
                    return;
                default:
                    job.Fail("unexpected phase " + job.Phase);
                    return;
            }
        }

        bool EnsurePlaying(CliJobContext job)
        {
            if (EditorApplication.isPlaying) return true;
            FrameSequence.Restore(job, P);
            PlayModeHelper.RestoreStartScene(job);
            job.Fail("play mode ended during the capture");
            return false;
        }

        public void Abort(CliJobContext job, string reason)
        {
            FrameSequence.Restore(job, P);
            PlayModeHelper.RestoreStartScene(job);
            if (JUtil.Bool(job.State["enteredPlayMode"], false) && EditorApplication.isPlaying) EditorApplication.ExitPlaymode();
        }
    }

    /// <summary>
    /// trailer_capture. Without a replay it owns the play-mode state machine; with one it
    /// wraps <see cref="InputReplayJob"/> (same job context/state, phases init → entering →
    /// playing → exiting) and records while the replay plays, so input is applied exactly as
    /// <c>input_replay</c> does. Its own state keys use the <c>tc_</c> prefix.
    /// </summary>
    internal sealed class TrailerCaptureJob : ICliJob
    {
        const string P = "tc_";
#if STUDIO_HAS_RECORDER
        static readonly Dictionary<string, RecorderController> s_recorders = new Dictionary<string, RecorderController>();
#endif
#if STUDIO_HAS_INPUTSYSTEM
        readonly InputReplayJob m_replay = new InputReplayJob();
#endif

        bool HasReplay(CliJobContext job) => !JUtil.IsNull(job.State["replayFull"]);

        public void Tick(CliJobContext job)
        {
#if STUDIO_HAS_INPUTSYSTEM
            if (HasReplay(job))
            {
                TickWithReplay(job);
                return;
            }
#endif
            switch (job.Phase)
            {
                case "init":
                    PlayModeHelper.SetStartScene(job, CliArgs.Str(job.Args, "scenePath"));
                    PlayModeHelper.Enter(job);
                    return;
                case "entering":
                    if (PlayModeHelper.CheckEnterFailed(job)) return;
                    if (!PlayModeHelper.IsSettled(job)) return;
                    StartCapture(job);
                    job.Phase = "playing";
                    job.Save();
                    return;
                case "playing":
                    if (!EditorApplication.isPlaying)
                    {
                        StopCapture(job);
                        PlayModeHelper.RestoreStartScene(job);
                        job.Fail("play mode ended before the capture finished");
                        return;
                    }
                    StepCapture(job);
                    if (Time.time - (float)JUtil.Double(job.State[P + "t0"], 0) >= (float)JUtil.Double(job.State[P + "duration"], 30))
                    {
                        StopCapture(job);
                        PlayModeHelper.Exit(job);
                    }
                    return;
                case "exiting":
                    if (!PlayModeHelper.IsStopped) return;
                    PlayModeHelper.RestoreStartScene(job);
                    job.Complete(Result(job, null));
                    return;
                default:
                    job.Fail("unexpected phase " + job.Phase);
                    return;
            }
        }

#if STUDIO_HAS_INPUTSYSTEM
        void TickWithReplay(CliJobContext job)
        {
            string before = job.Phase;
            if (before == "playing")
            {
                if (!JUtil.Bool(job.State[P + "started"], false)) StartCapture(job);
                else if (!JUtil.Bool(job.State[P + "stopped"], false))
                {
                    StepCapture(job);
                    // durationSec shorter than the replay: stop recording, let the replay finish
                    if (Time.time - (float)JUtil.Double(job.State[P + "t0"], 0) >= (float)JUtil.Double(job.State[P + "duration"], 30)) StopCapture(job);
                }
            }
            if (before == "exiting" && PlayModeHelper.IsStopped && !JUtil.Bool(job.State[P + "merged"], false))
            {
                // InputReplayJob completes with State["result"]: swap in the combined result first.
                job.State["result"] = Result(job, job.State["result"]);
                job.State[P + "merged"] = true;
            }
            m_replay.Tick(job);
            if (job.Phase == "exiting" && before == "playing") StopCapture(job); // replay finished; still in play mode this frame
            if (job.IsDone) return;
            if (before == "playing" && !EditorApplication.isPlaying) StopCapture(job);
        }
#endif

        void StartCapture(CliJobContext job)
        {
            job.State[P + "t0"] = Time.time;
            job.State[P + "started"] = true;
            string dir = (string)job.State[P + "outDir"];
            int fps = JUtil.Int(job.State[P + "fps"], 30);
#if STUDIO_HAS_RECORDER
            if (JUtil.Bool(job.State[P + "recorder"], false))
            {
                try
                {
                    string file = Path.Combine(dir, (string)job.State[P + "name"]);
                    var controllerSettings = ScriptableObject.CreateInstance<RecorderControllerSettings>();
                    var movie = ScriptableObject.CreateInstance<MovieRecorderSettings>();
                    movie.name = "Studio Trailer";
                    movie.Enabled = true;
                    movie.EncoderSettings = new CoreEncoderSettings
                    {
                        EncodingQuality = CoreEncoderSettings.VideoEncodingQuality.High,
                        Codec = CoreEncoderSettings.OutputCodec.MP4,
                    };
                    movie.ImageInputSettings = new GameViewInputSettings
                    {
                        OutputWidth = JUtil.Int(job.State[P + "width"], 1920),
                        OutputHeight = JUtil.Int(job.State[P + "height"], 1080),
                    };
                    movie.AudioInputSettings.PreserveAudio = JUtil.Bool(job.State[P + "audio"], true);
                    movie.OutputFile = file; // Recorder appends .mp4
                    controllerSettings.AddRecorderSettings(movie);
                    controllerSettings.SetRecordModeToManual();
                    controllerSettings.FrameRatePlayback = FrameRatePlayback.Constant;
                    controllerSettings.FrameRate = fps;
                    controllerSettings.CapFrameRate = true;
                    RecorderOptions.VerboseMode = false;
                    var controller = new RecorderController(controllerSettings);
                    controller.PrepareRecording();
                    if (!controller.StartRecording()) throw new InvalidOperationException("RecorderController.StartRecording returned false");
                    s_recorders[job.Id] = controller;
                    job.State[P + "video"] = (file + ".mp4").Replace('\\', '/');
                    job.State[P + "mode"] = "unity-recorder";
                    return;
                }
                catch (Exception e)
                {
                    job.Log("Unity Recorder failed (" + e.Message + "); falling back to a PNG sequence");
                }
            }
#endif
            string frames = Path.Combine(dir, "frames");
            Directory.CreateDirectory(frames);
            job.State[P + "framesDir"] = frames;
            job.State[P + "mode"] = "frames";
            FrameSequence.Begin(job, P, fps);
        }

        void StepCapture(CliJobContext job)
        {
            if ((string)job.State[P + "mode"] == "frames") FrameSequence.Step(job, P, (string)job.State[P + "framesDir"]);
        }

        void StopCapture(CliJobContext job)
        {
            if (!JUtil.Bool(job.State[P + "started"], false) || JUtil.Bool(job.State[P + "stopped"], false)) return;
            job.State[P + "stopped"] = true;
            job.State[P + "recordedSec"] = Math.Round(Time.time - (float)JUtil.Double(job.State[P + "t0"], 0), 3);
#if STUDIO_HAS_RECORDER
            if (s_recorders.TryGetValue(job.Id, out RecorderController c))
            {
                try
                {
                    if (c.IsRecording()) c.StopRecording();
                }
                catch (Exception e)
                {
                    job.Log("stopping Unity Recorder: " + e.Message);
                }
                s_recorders.Remove(job.Id);
            }
#endif
            FrameSequence.Restore(job, P);
        }

        static JObject Result(CliJobContext job, JToken replayResult)
        {
            string mode = (string)job.State[P + "mode"] ?? "none";
            var r = new JObject
            {
                ["mode"] = mode,
                ["outDir"] = ((string)job.State[P + "outDir"]).Replace('\\', '/'),
                ["fps"] = JUtil.Int(job.State[P + "fps"], 30),
                ["width"] = JUtil.Int(job.State[P + "width"], 1920),
                ["height"] = JUtil.Int(job.State[P + "height"], 1080),
                ["durationS"] = job.State[P + "recordedSec"] ?? 0,
                ["replay"] = JUtil.IsNull(replayResult) ? (JToken)JValue.CreateNull() : replayResult,
            };
            if (mode == "unity-recorder")
            {
                string v = (string)job.State[P + "video"];
                r["video"] = v;
                r["videoExists"] = v != null && File.Exists(v);
            }
            else if (mode == "frames")
            {
                string dir = (string)job.State[P + "framesDir"];
                int expected = JUtil.Int(job.State[P + "written"], 0);
                r["framesDir"] = dir.Replace('\\', '/');
                r["pattern"] = "frame_%05d.png";
                r["frames"] = FrameSequence.CountReady(dir, expected, out int w, out int h);
                r["requested"] = expected;
                if (w > 0)
                {
                    r["width"] = w;
                    r["height"] = h;
                }
#if !STUDIO_HAS_RECORDER
                r["note"] = "Unity Recorder (com.unity.recorder) is not installed: frames were captured instead; the studio encodes them with ffmpeg.";
#endif
            }
            return r;
        }

        public void Abort(CliJobContext job, string reason)
        {
            StopCapture(job);
#if STUDIO_HAS_INPUTSYSTEM
            if (HasReplay(job))
            {
                m_replay.Abort(job, reason);
                return;
            }
#endif
            PlayModeHelper.RestoreStartScene(job);
            if (EditorApplication.isPlaying) EditorApplication.ExitPlaymode();
        }
    }
}
