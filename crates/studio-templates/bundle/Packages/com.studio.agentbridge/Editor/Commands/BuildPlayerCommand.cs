using System;
using System.IO;
using System.Linq;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.Build.Reporting;
using UnityEngine;

namespace Studio.AgentBridge
{
    internal static class BuildPlayerCommand
    {
        [CliCommand("build_player", Exclusive = true, Description = "Build a standalone player: target windows64 (.exe) or macos (.app); Development by default.")]
        public static object Run(JObject args)
        {
            string output = CliArgs.RequireStr(args, "outputPath");
            string target = CliArgs.Str(args, "target") ?? (Application.platform == RuntimePlatform.OSXEditor ? "macos" : "windows64");
            if (target != "windows64" && target != "macos")
                throw new CliException("target must be windows64 or macos");
            string ext = target == "macos" ? ".app" : ".exe";
            string full = Path.IsPathRooted(output) ? Path.GetFullPath(output) : ProjectPaths.Full(ProjectPaths.NormalizeRelative(output));
            if (!full.EndsWith(ext, StringComparison.OrdinalIgnoreCase))
                full = Path.Combine(full, SanitizeFileName(PlayerSettings.productName) + ext);
            foreach (string forbidden in new[] { "Assets", "Library", "ProjectSettings", "Packages", "_Staging" })
            {
                if (ProjectPaths.IsUnder(full, Path.Combine(ProjectPaths.Root, forbidden)))
                    throw new CliException("outputPath must not be inside " + forbidden + "/ (Unity would import or overwrite it)");
            }

            string[] scenes = CliArgs.StrArray(args, "scenes");
            if (scenes == null || scenes.Length == 0)
                scenes = EditorBuildSettings.scenes.Where(s => s.enabled).Select(s => s.path).ToArray();
            else
                scenes = scenes.Select(ProjectPaths.NormalizeAssetPath).ToArray();
            if (scenes.Length == 0) throw new CliException("no scenes to build: add scenes to Build Settings or pass 'scenes'");
            foreach (string s in scenes)
            {
                if (AssetDatabase.LoadAssetAtPath<SceneAsset>(s) == null) throw new CliException("scene not found: " + s);
            }

            var scenesJson = new JArray();
            foreach (string s in scenes) scenesJson.Add(s);
            return CliAsync.Start<BuildPlayerJob>(new JObject
            {
                ["phase"] = "init",
                ["outputFull"] = full,
                ["scenes"] = scenesJson,
                ["development"] = CliArgs.Bool(args, "development", true),
                ["target"] = target,
            });
        }

        static string SanitizeFileName(string name)
        {
            if (string.IsNullOrWhiteSpace(name)) return "Game";
            foreach (char c in Path.GetInvalidFileNameChars()) name = name.Replace(c, '_');
            return name.Trim();
        }
    }

    internal sealed class BuildPlayerJob : ICliJob
    {
        public void Tick(CliJobContext job)
        {
            string output = (string)job.State["outputFull"];
            if (job.Phase == "building")
            {
                // We were reloaded in the middle of BuildPlayer; the report object is gone.
                job.Complete(new JObject
                {
                    ["result"] = "Unknown",
                    ["outputPath"] = output.Replace('\\', '/'),
                    ["totalSizeBytes"] = File.Exists(output) ? new FileInfo(output).Length : 0,
                    ["durationS"] = Math.Round(job.ElapsedMs / 1000.0, 1),
                    ["errors"] = new JArray { "the Editor reloaded during the build; check the Editor log" },
                });
                return;
            }

            string dir = Path.GetDirectoryName(output);
            if (!string.IsNullOrEmpty(dir)) Directory.CreateDirectory(dir);
            var scenes = ((JArray)job.State["scenes"]).Select(t => (string)t).ToArray();
            bool development = JUtil.Bool(job.State["development"], true);

            job.Phase = "building";
            job.Save();

            var options = new BuildPlayerOptions
            {
                scenes = scenes,
                locationPathName = output,
                target = (string)job.State["target"] == "macos" ? BuildTarget.StandaloneOSX : BuildTarget.StandaloneWindows64,
                targetGroup = BuildTargetGroup.Standalone,
                options = development ? BuildOptions.Development : BuildOptions.None,
            };
            BuildReport report = BuildPipeline.BuildPlayer(options);
            BuildSummary summary = report.summary;

            var errors = new JArray();
            foreach (BuildStep step in report.steps)
            {
                foreach (BuildStepMessage message in step.messages)
                {
                    if ((message.type == LogType.Error || message.type == LogType.Exception) && errors.Count < 100)
                        errors.Add(message.content);
                }
            }

            job.Complete(new JObject
            {
                ["result"] = summary.result.ToString(),
                ["totalSizeBytes"] = (long)summary.totalSize,
                ["durationS"] = Math.Round(summary.totalTime.TotalSeconds, 1),
                ["outputPath"] = output.Replace('\\', '/'),
                ["development"] = development,
                ["totalErrors"] = summary.totalErrors,
                ["totalWarnings"] = summary.totalWarnings,
                ["errors"] = errors,
            });
        }

        public void Abort(CliJobContext job, string reason)
        {
            // BuildPipeline.BuildPlayer is synchronous; nothing to undo.
        }
    }
}
