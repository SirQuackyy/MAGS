using System;
using System.IO;
using System.Text.RegularExpressions;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.Compilation;

namespace Studio.AgentBridge
{
    internal static class CompileCommand
    {
        [CliCommand("compile", Exclusive = true,
            Description = "Refresh assets, recompile scripts and report compiler errors/warnings (survives the domain reload).")]
        public static object Run(JObject args)
        {
            int timeoutSec = CliArgs.Int(args, "timeoutSec", 180);
            if (timeoutSec <= 0 || timeoutSec > 3600) throw new CliException("timeoutSec must be in (0, 3600]");
            return CliAsync.Start<CompileJob>(new JObject
            {
                ["phase"] = "init",
                ["timeoutSec"] = timeoutSec,
                ["errors"] = new JArray(),
                ["warnings"] = new JArray(),
            });
        }

        static readonly Regex CodePattern = new Regex(@"\b(?:error|warning|info)\s+([A-Z]{2,}\d{3,5})\s*:\s*(.*)$",
            RegexOptions.Singleline | RegexOptions.CultureInvariant);

        static readonly Regex BareCode = new Regex(@"\b(CS\d{4})\b", RegexOptions.CultureInvariant);

        internal static JObject ToJson(CompilerMessage m)
        {
            string text = m.message ?? "";
            string code = "";
            string message = text;
            Match match = CodePattern.Match(text);
            if (match.Success)
            {
                code = match.Groups[1].Value;
                message = match.Groups[2].Value.Trim();
            }
            else
            {
                Match bare = BareCode.Match(text);
                if (bare.Success) code = bare.Groups[1].Value;
            }

            string file = m.file ?? "";
            if (file.Length > 0)
            {
                try
                {
                    file = Path.IsPathRooted(file) ? ProjectPaths.ToRelative(file) : file;
                }
                catch (Exception)
                {
                    // keep as reported
                }
                file = file.Replace('\\', '/');
            }

            return new JObject
            {
                ["file"] = file,
                ["line"] = m.line,
                ["column"] = m.column,
                ["code"] = code,
                ["message"] = message,
            };
        }
    }

    internal sealed class CompileJob : ICliJob
    {
        /// <summary>How long to wait for compilation to start before concluding nothing needed compiling.</summary>
        const long StartGraceMs = 2000;

        public void Tick(CliJobContext job)
        {
            long now = Bridge.UtcNowMs();
            switch (job.Phase)
            {
                case "init":
                    job.Phase = "waiting";
                    job.State["requestedUtcMs"] = now;
                    job.Save(); // Refresh/compilation can reload the domain
                    AssetDatabase.Refresh(ImportAssetOptions.ForceSynchronousImport);
                    CompilationPipeline.RequestScriptCompilation();
                    return;

                case "waiting":
                {
                    if (job.ElapsedMs > JUtil.Int(job.State["timeoutSec"], 180) * 1000L)
                    {
                        job.Fail("compilation did not finish within " + JUtil.Int(job.State["timeoutSec"], 180) + " s");
                        return;
                    }
                    if (job.ResumedAfterReload)
                    {
                        // Scripts compiled successfully and the domain reloaded.
                        job.State["compiled"] = true;
                        Finish(job);
                        return;
                    }
                    if (EditorApplication.isCompiling || EditorApplication.isUpdating) return;
                    if (JUtil.Bool(job.State["compileFinished"], false))
                    {
                        job.State["compiled"] = true;
                        Finish(job);
                        return;
                    }
                    if (JUtil.Bool(job.State["compileObserved"], false)) return; // started; wait for compilationFinished
                    long requested = JUtil.Long(job.State["requestedUtcMs"], now);
                    if (now - requested < StartGraceMs) return;

                    if (EditorUtility.scriptCompilationFailed && !JUtil.Bool(job.State["forced"], false))
                    {
                        // Nothing changed but the project is already broken: force a clean build to collect the errors.
                        job.State["forced"] = true;
                        job.State["requestedUtcMs"] = now;
                        job.Save();
                        CompilationPipeline.RequestScriptCompilation(RequestScriptCompilationOptions.CleanBuildCache);
                        return;
                    }
                    job.State["compiled"] = false;
                    Finish(job);
                    return;
                }

                default:
                    job.Fail("unexpected phase " + job.Phase);
                    return;
            }
        }

        public void Abort(CliJobContext job, string reason)
        {
            // Compilation cannot be cancelled; nothing to undo.
        }

        static void Finish(CliJobContext job)
        {
            var errors = job.State["errors"] as JArray ?? new JArray();
            var warnings = job.State["warnings"] as JArray ?? new JArray();
            bool compiled = JUtil.Bool(job.State["compiled"], false);
            job.Complete(new JObject
            {
                ["compiled"] = compiled,
                ["succeeded"] = errors.Count == 0 && !EditorUtility.scriptCompilationFailed,
                ["errors"] = errors,
                ["warnings"] = warnings,
                ["durationMs"] = job.ElapsedMs,
            });
        }
    }

    /// <summary>
    /// Records compiler output into the active compile job. Re-subscribed after every
    /// domain reload; messages are saved to the job file before the reload happens.
    /// </summary>
    [InitializeOnLoad]
    internal static class CompileTracker
    {
        static CompileTracker()
        {
            CompilationPipeline.compilationStarted += OnStarted;
            CompilationPipeline.assemblyCompilationFinished += OnAssemblyFinished;
            CompilationPipeline.compilationFinished += OnFinished;
        }

        static CliJobContext ActiveJob() => JobStore.FindActive("compile", j => j.Phase == "waiting");

        static void OnStarted(object context)
        {
            try
            {
                CliJobContext job = ActiveJob();
                if (job == null) return;
                job.State["compileObserved"] = true;
                job.Save();
            }
            catch (Exception)
            {
                // never break compilation callbacks
            }
        }

        static void OnAssemblyFinished(string assemblyPath, CompilerMessage[] messages)
        {
            try
            {
                CliJobContext job = ActiveJob();
                if (job == null) return;
                job.State["compileObserved"] = true;
                if (!(job.State["errors"] is JArray errors))
                {
                    errors = new JArray();
                    job.State["errors"] = errors;
                }
                if (!(job.State["warnings"] is JArray warnings))
                {
                    warnings = new JArray();
                    job.State["warnings"] = warnings;
                }
                foreach (CompilerMessage m in messages)
                {
                    JArray target = m.type == CompilerMessageType.Error ? errors
                        : m.type == CompilerMessageType.Warning ? warnings
                        : null;
                    if (target == null || target.Count >= 500) continue;
                    JObject entry = CompileCommand.ToJson(m);
                    if (!Contains(target, entry)) target.Add(entry);
                }
                job.Save();
            }
            catch (Exception)
            {
                // never break compilation callbacks
            }
        }

        static void OnFinished(object context)
        {
            try
            {
                CliJobContext job = ActiveJob();
                if (job == null) return;
                job.State["compileFinished"] = true;
                job.Save();
            }
            catch (Exception)
            {
                // never break compilation callbacks
            }
        }

        static bool Contains(JArray list, JObject entry)
        {
            foreach (JToken t in list)
            {
                if (JToken.DeepEquals(t, entry)) return true;
            }
            return false;
        }
    }
}
