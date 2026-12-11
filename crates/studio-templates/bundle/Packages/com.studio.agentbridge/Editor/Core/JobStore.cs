using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using Newtonsoft.Json;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;

namespace Studio.AgentBridge
{
    /// <summary>
    /// In-flight asynchronous jobs. Every job is mirrored to <c>jobs/&lt;id&gt;.json</c> and
    /// reloaded lazily after a domain reload, so play-mode-crossing work can resume.
    /// </summary>
    public static class JobStore
    {
        static List<CliJobContext> s_jobs;
        static readonly Dictionary<string, ICliJob> s_handlers = new Dictionary<string, ICliJob>(StringComparer.Ordinal);

        static List<CliJobContext> Jobs
        {
            get
            {
                EnsureLoaded();
                return s_jobs;
            }
        }

        public static IEnumerable<CliJobContext> Active => Jobs.Where(j => !j.Done).ToArray();

        public static CliJobContext ExclusiveJob
        {
            get
            {
                foreach (CliJobContext j in Jobs)
                {
                    if (j.Exclusive && !j.Done) return j;
                }
                return null;
            }
        }

        public static CliJobContext FindActive(string command, Func<CliJobContext, bool> predicate = null)
        {
            foreach (CliJobContext j in Jobs)
            {
                if (j.Done || j.Command != command) continue;
                if (predicate == null || predicate(j)) return j;
            }
            return null;
        }

        public static bool HasJob(string id) => Jobs.Any(j => j.Id == id);

        static void EnsureLoaded()
        {
            if (s_jobs != null) return;
            s_jobs = new List<CliJobContext>();
            string[] files;
            try
            {
                files = Directory.GetFiles(BridgePaths.Jobs, "*.json");
            }
            catch (Exception)
            {
                return;
            }
            foreach (string f in files)
            {
                if (!f.EndsWith(".json", StringComparison.OrdinalIgnoreCase)) continue;
                try
                {
                    CliJobContext ctx = CliJobContext.FromJson(JObject.Parse(File.ReadAllText(f, AtomicFile.Utf8NoBom)));
                    if (ctx.ExitOnComplete && !Application.isBatchMode)
                    {
                        // Left behind by a batch-mode Editor that died. Never resume it here:
                        // completing it would call EditorApplication.Exit on the user's Editor.
                        Bridge.WriteResponse(ctx.ResponsePath, Bridge.BuildResponse(ctx.Id, false, null,
                            "interrupted: the batch-mode Editor exited before the job finished", ctx.Logs, 0));
                        AtomicFile.TryDelete(f);
                        continue;
                    }
                    if (ctx.ExitOnComplete && Application.isBatchMode &&
                        ctx.OwnerPid != System.Diagnostics.Process.GetCurrentProcess().Id)
                    {
                        // A previous batch process was killed mid-job. Fail its request and drop it;
                        // resuming it here would hit its deadline and Exit() this new batch run.
                        Bridge.WriteResponse(ctx.ResponsePath, Bridge.BuildResponse(ctx.Id, false, null,
                            "interrupted: the batch-mode Editor running this job was stopped", ctx.Logs, 0));
                        AtomicFile.TryDelete(f);
                        continue;
                    }
                    if (!ctx.ExitOnComplete && Application.isBatchMode && !BatchEntry.HasArg("-agentbridgeServe"))
                        continue; // belongs to the interactive Editor's mailbox; leave it for that Editor
                    ctx.ResumedAfterReload = true;
                    s_jobs.Add(ctx);
                }
                catch (Exception e)
                {
                    Debug.LogWarning($"[AgentBridge] dropping unreadable job file {f}: {e.Message}");
                    AtomicFile.TryDelete(f);
                }
            }
        }

        internal static void Start(BridgeRequest req, CommandEntry entry, CliAsync job, string responsePath,
            bool exitOnComplete, List<string> logs)
        {
            var ctx = new CliJobContext
            {
                Id = req.Id,
                Command = req.Command,
                Args = req.Args,
                State = job.InitialState,
                HandlerTypeName = job.HandlerType.AssemblyQualifiedName,
                ResponsePath = responsePath,
                ExitOnComplete = exitOnComplete,
                Exclusive = entry.Attribute.Exclusive,
                CreatedUtcMs = req.CreatedUtcMs,
                StartedUtcMs = Bridge.UtcNowMs(),
                DeadlineUtcMs = req.DeadlineUtcMs,
            };
            if (logs != null)
            {
                foreach (string l in logs) ctx.Log(l);
            }
            Jobs.Add(ctx);
            Save(ctx);
            if (ctx.Exclusive) Bridge.ForceHeartbeat();
        }

        internal static void TickAll()
        {
            if (Jobs.Count == 0) return;
            foreach (CliJobContext job in Jobs.ToArray())
            {
                if (!job.Done)
                {
                    if (Bridge.UtcNowMs() > job.DeadlineUtcMs)
                    {
                        SafeAbort(job, "timeout");
                        job.Fail($"timed out after {job.DeadlineUtcMs - job.CreatedUtcMs} ms (phase: {job.Phase ?? "?"})");
                    }
                    else
                    {
                        ICliJob handler = ResolveHandler(job.HandlerTypeName);
                        if (handler == null)
                        {
                            job.Fail("job handler type not found: " + job.HandlerTypeName);
                        }
                        else
                        {
                            try
                            {
                                handler.Tick(job);
                            }
                            catch (Exception e)
                            {
                                job.Fail(Bridge.Describe(e));
                                SafeAbort(job, "exception");
                            }
                            job.ResumedAfterReload = false;
                        }
                    }
                }
                if (job.Done) Finish(job);
            }
        }

        /// <summary>Persists one job. No-op for finished jobs.</summary>
        public static void Save(CliJobContext job)
        {
            if (job == null || job.Done) return;
            AtomicFile.TryWrite(BridgePaths.JobFile(job.Id), job.ToJson().ToString(Formatting.None), out _);
        }

        /// <summary>Persists every active job (called before domain reloads and play-mode transitions).</summary>
        public static void SaveAll()
        {
            if (s_jobs == null) return;
            foreach (CliJobContext j in s_jobs)
            {
                if (!j.Done) Save(j);
            }
        }

        internal static void AppendLog(string line)
        {
            if (s_jobs == null) return;
            foreach (CliJobContext j in s_jobs)
            {
                if (!j.Done) j.Log(line);
            }
        }

        /// <summary>Aborts and fails every active job (used by "Clear mailbox").</summary>
        public static void AbortAll(string reason)
        {
            foreach (CliJobContext job in Jobs.ToArray())
            {
                if (job.Done) continue;
                SafeAbort(job, reason);
                job.Fail("aborted: " + reason);
                Finish(job);
            }
        }

        static void SafeAbort(CliJobContext job, string reason)
        {
            try
            {
                ResolveHandler(job.HandlerTypeName)?.Abort(job, reason);
            }
            catch (Exception e)
            {
                Debug.LogWarning($"[AgentBridge] abort of job {job.Id} ({job.Command}) failed: {e.Message}");
            }
        }

        static void Finish(CliJobContext job)
        {
            s_jobs.Remove(job);
            AtomicFile.TryDelete(BridgePaths.JobFile(job.Id));
            long ms = Math.Max(0, Bridge.UtcNowMs() - job.StartedUtcMs);
            string json = Bridge.BuildResponse(job.Id, job.Ok, job.Result, job.Error, job.Logs, ms);
            Bridge.RecordRecent(job.Id, job.Command, job.Ok, ms, job.Error);
            if (job.ExitOnComplete)
            {
                Bridge.WriteResponseNow(job.ResponsePath, json);
                EditorApplication.Exit(job.Ok ? 0 : 1);
            }
            else
            {
                Bridge.WriteResponse(job.ResponsePath, json);
            }
        }

        static ICliJob ResolveHandler(string typeName)
        {
            if (string.IsNullOrEmpty(typeName)) return null;
            if (s_handlers.TryGetValue(typeName, out ICliJob cached)) return cached;
            Type t = Type.GetType(typeName, false);
            if (t == null)
            {
                string fullName = typeName.Split(',')[0].Trim();
                foreach (Type candidate in TypeCache.GetTypesDerivedFrom<ICliJob>())
                {
                    if (candidate.FullName == fullName)
                    {
                        t = candidate;
                        break;
                    }
                }
            }
            if (t == null || t.IsAbstract || !typeof(ICliJob).IsAssignableFrom(t)) return null;
            var handler = (ICliJob)Activator.CreateInstance(t);
            s_handlers[typeName] = handler;
            return handler;
        }
    }
}
