using System;
using System.Collections.Generic;
using System.Linq;
using Newtonsoft.Json.Linq;
using Unity.Profiling;
using UnityEditor;
using UnityEngine;

namespace Studio.AgentBridge
{
    internal static class ProfilerCaptureCommand
    {
        [CliCommand("profiler_capture", Exclusive = true,
            Description = "Enter play mode and record frame time, draw calls, SetPass calls, GC allocations and triangles.")]
        public static object Run(JObject args)
        {
            string scenePath = CliArgs.Str(args, "scenePath");
            if (!string.IsNullOrEmpty(scenePath) &&
                AssetDatabase.LoadAssetAtPath<SceneAsset>(ProjectPaths.NormalizeAssetPath(scenePath)) == null)
                throw new CliException("scene not found: " + scenePath);
            float seconds = CliArgs.Float(args, "seconds", 5f);
            float warmup = CliArgs.Float(args, "warmupSeconds", 1f);
            if (seconds <= 0 || seconds > 600) throw new CliException("seconds must be in (0, 600]");
            if (warmup < 0 || warmup > 120) throw new CliException("warmupSeconds must be in [0, 120]");
            return CliAsync.Start<ProfilerCaptureJob>(new JObject { ["phase"] = "init", ["seconds"] = seconds, ["warmup"] = warmup });
        }
    }

    internal sealed class ProfilerCaptureJob : ICliJob
    {
        const double FrameBudgetMs = 1000.0 / 60.0;

        sealed class Runtime : IDisposable
        {
            public ProfilerRecorder MainThread;
            public ProfilerRecorder DrawCalls;
            public ProfilerRecorder SetPassCalls;
            public ProfilerRecorder GcAlloc;
            public ProfilerRecorder Triangles;
            public readonly List<double> FrameMs = new List<double>();
            public readonly List<double> Draw = new List<double>();
            public readonly List<double> SetPass = new List<double>();
            public readonly List<double> Gc = new List<double>();
            public readonly List<double> Tris = new List<double>();
            public int LastFrame = -1;
            public int MarkerFrames;

            public static Runtime Start()
            {
                return new Runtime
                {
                    MainThread = ProfilerRecorder.StartNew(ProfilerCategory.Internal, "Main Thread", 1),
                    DrawCalls = ProfilerRecorder.StartNew(ProfilerCategory.Render, "Draw Calls Count", 1),
                    SetPassCalls = ProfilerRecorder.StartNew(ProfilerCategory.Render, "SetPass Calls Count", 1),
                    GcAlloc = ProfilerRecorder.StartNew(ProfilerCategory.Memory, "GC Allocated In Frame", 1),
                    Triangles = ProfilerRecorder.StartNew(ProfilerCategory.Render, "Triangles Count", 1),
                };
            }

            public void Dispose()
            {
                MainThread.Dispose();
                DrawCalls.Dispose();
                SetPassCalls.Dispose();
                GcAlloc.Dispose();
                Triangles.Dispose();
            }
        }

        static readonly Dictionary<string, Runtime> s_runtime = new Dictionary<string, Runtime>();

        public void Tick(CliJobContext job)
        {
            double now = EditorApplication.timeSinceStartup;
            switch (job.Phase)
            {
                case "init":
                    PlayModeHelper.SetStartScene(job, CliArgs.Str(job.Args, "scenePath"));
                    PlayModeHelper.Enter(job);
                    return;
                case "entering":
                    if (PlayModeHelper.CheckEnterFailed(job)) return;
                    if (!PlayModeHelper.IsSettled(job)) return;
                    job.State["warmupUntil"] = now + JUtil.Double(job.State["warmup"], 1);
                    job.Phase = "warmup";
                    job.Save();
                    return;
                case "warmup":
                    if (!EditorApplication.isPlaying)
                    {
                        Cleanup(job);
                        job.Fail("play mode ended during warm-up");
                        return;
                    }
                    if (now < JUtil.Double(job.State["warmupUntil"], 0)) return;
                    StartCapture(job, now);
                    return;
                case "capturing":
                    Capture(job, now);
                    return;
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

        public void Abort(CliJobContext job, string reason)
        {
            Cleanup(job);
            if (EditorApplication.isPlaying) EditorApplication.ExitPlaymode();
        }

        static void Cleanup(CliJobContext job)
        {
            if (s_runtime.TryGetValue(job.Id, out Runtime rt)) rt.Dispose();
            s_runtime.Remove(job.Id);
            PlayModeHelper.RestoreStartScene(job);
        }

        static void StartCapture(CliJobContext job, double now)
        {
            if (s_runtime.TryGetValue(job.Id, out Runtime old)) old.Dispose();
            s_runtime[job.Id] = Runtime.Start();
            job.State["captureUntil"] = now + JUtil.Double(job.State["seconds"], 5);
            job.Phase = "capturing";
            job.Save();
        }

        static void Capture(CliJobContext job, double now)
        {
            if (!EditorApplication.isPlaying)
            {
                Cleanup(job);
                job.Fail("play mode ended during the capture");
                return;
            }
            if (!s_runtime.TryGetValue(job.Id, out Runtime rt))
            {
                // A domain reload during capture dropped the native recorders: restart the window.
                StartCapture(job, now);
                return;
            }

            if (Time.frameCount != rt.LastFrame)
            {
                bool first = rt.LastFrame < 0;
                rt.LastFrame = Time.frameCount;
                if (!first)
                {
                    if (rt.MainThread.Valid && rt.MainThread.LastValue > 0)
                    {
                        rt.FrameMs.Add(rt.MainThread.LastValue / 1e6);
                        rt.MarkerFrames++;
                    }
                    else
                    {
                        rt.FrameMs.Add(Time.unscaledDeltaTime * 1000.0);
                    }
                    if (rt.DrawCalls.Valid) rt.Draw.Add(rt.DrawCalls.LastValue);
                    if (rt.SetPassCalls.Valid) rt.SetPass.Add(rt.SetPassCalls.LastValue);
                    if (rt.GcAlloc.Valid) rt.Gc.Add(rt.GcAlloc.LastValue);
                    if (rt.Triangles.Valid) rt.Tris.Add(rt.Triangles.LastValue);
                }
            }

            if (now < JUtil.Double(job.State["captureUntil"], 0)) return;

            job.State["result"] = BuildResult(job, rt);
            rt.Dispose();
            s_runtime.Remove(job.Id);
            PlayModeHelper.Exit(job);
        }

        static JObject BuildResult(CliJobContext job, Runtime rt)
        {
            int over = rt.FrameMs.Count(ms => ms > FrameBudgetMs);
            return new JObject
            {
                ["frames"] = rt.FrameMs.Count,
                ["captureSeconds"] = JUtil.Double(job.State["seconds"], 5),
                ["scenePath"] = CliArgs.Str(job.Args, "scenePath"),
                ["frameTimeSource"] = rt.MarkerFrames >= rt.FrameMs.Count / 2 ? "Main Thread marker" : "unscaledDeltaTime",
                ["frameTimeMs"] = Distribution(rt.FrameMs),
                ["framesOverBudget"] = over,
                ["frameBudgetMs"] = Math.Round(FrameBudgetMs, 3),
                ["drawCalls"] = AvgMax(rt.Draw),
                ["setPassCalls"] = AvgMax(rt.SetPass),
                ["gcAllocBytesPerFrame"] = AvgMax(rt.Gc),
                ["triangles"] = AvgMax(rt.Tris),
            };
        }

        static JObject Distribution(List<double> values)
        {
            if (values.Count == 0) return new JObject { ["avg"] = 0, ["p50"] = 0, ["p95"] = 0, ["p99"] = 0, ["max"] = 0 };
            List<double> sorted = values.OrderBy(v => v).ToList();
            return new JObject
            {
                ["avg"] = Math.Round(values.Average(), 3),
                ["p50"] = Math.Round(Percentile(sorted, 0.50), 3),
                ["p95"] = Math.Round(Percentile(sorted, 0.95), 3),
                ["p99"] = Math.Round(Percentile(sorted, 0.99), 3),
                ["max"] = Math.Round(sorted[sorted.Count - 1], 3),
            };
        }

        static JObject AvgMax(List<double> values)
        {
            if (values.Count == 0) return new JObject { ["avg"] = 0, ["max"] = 0, ["available"] = false };
            return new JObject
            {
                ["avg"] = Math.Round(values.Average(), 2),
                ["max"] = values.Max(),
            };
        }

        /// <summary>Nearest-rank percentile of an ascending list.</summary>
        static double Percentile(List<double> sorted, double p)
        {
            int rank = (int)Math.Ceiling(p * sorted.Count) - 1;
            return sorted[Math.Max(0, Math.Min(sorted.Count - 1, rank))];
        }
    }
}
