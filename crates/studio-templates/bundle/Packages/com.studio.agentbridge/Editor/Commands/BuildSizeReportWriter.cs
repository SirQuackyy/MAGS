using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using Newtonsoft.Json;
using Newtonsoft.Json.Linq;
using UnityEditor.Build.Reporting;

namespace Studio.AgentBridge
{
    /// <summary>
    /// After <c>build_player</c>: writes the packed size of every asset (from
    /// <see cref="BuildReport.packedAssets"/>) to Library/AgentBridge/build-reports/ so the studio
    /// can show size by category / asset and compare builds. Keeps the newest 40 reports.
    /// </summary>
    internal static class BuildSizeReportWriter
    {
        const int MaxAssets = 5000;
        const int Keep = 40;

        public static string Dir => Path.Combine(BridgePaths.Root, "build-reports");

        /// <summary>Returns the project-relative report path, or null when it could not be written.</summary>
        public static string TryWrite(BuildReport report, string target)
        {
            try
            {
                var sizes = new Dictionary<(string, string), long>();
                foreach (PackedAssets pa in report.packedAssets)
                {
                    foreach (PackedAssetInfo info in pa.contents)
                    {
                        string path = string.IsNullOrEmpty(info.sourceAssetPath) ? "(unknown)" : info.sourceAssetPath;
                        string type = info.type != null ? info.type.Name : "Object";
                        var key = (path, type);
                        sizes.TryGetValue(key, out long n);
                        sizes[key] = n + (long)info.packedSize;
                    }
                }
                var assets = new JArray();
                foreach (var kv in sizes.OrderByDescending(k => k.Value).Take(MaxAssets))
                {
                    assets.Add(new JObject { ["path"] = kv.Key.Item1, ["type"] = kv.Key.Item2, ["bytes"] = kv.Value });
                }
                BuildSummary summary = report.summary;
                long ts = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
                var json = new JObject
                {
                    ["version"] = 1,
                    ["target"] = target,
                    ["platform"] = summary.platform.ToString(),
                    ["tsMs"] = ts,
                    ["result"] = summary.result.ToString(),
                    ["totalSize"] = (long)summary.totalSize,
                    ["outputPath"] = (summary.outputPath ?? "").Replace('\\', '/'),
                    ["assets"] = assets,
                    ["assetsTruncated"] = sizes.Count > MaxAssets,
                };
                Directory.CreateDirectory(Dir);
                string file = Path.Combine(Dir, ts + "-" + target + ".json");
                if (!AtomicFile.TryWrite(file, json.ToString(Formatting.None), out string _)) return null;
                Prune();
                return "Library/AgentBridge/build-reports/" + Path.GetFileName(file);
            }
            catch (Exception)
            {
                return null; // a size report must never fail the build result
            }
        }

        static void Prune()
        {
            string[] files = Directory.GetFiles(Dir, "*.json");
            if (files.Length <= Keep) return;
            Array.Sort(files, StringComparer.Ordinal);
            for (int i = 0; i < files.Length - Keep; i++)
            {
                try { File.Delete(files[i]); }
                catch (Exception) { /* next time */ }
            }
        }
    }
}
