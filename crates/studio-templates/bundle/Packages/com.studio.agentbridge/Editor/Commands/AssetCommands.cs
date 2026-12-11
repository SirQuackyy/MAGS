using System;
using System.IO;
using Newtonsoft.Json.Linq;
using UnityEditor;

namespace Studio.AgentBridge
{
    internal static class AssetCommands
    {
        [CliCommand("asset_refresh", Description = "Re-import specific assets, or refresh the whole AssetDatabase.")]
        public static object Refresh(JObject args)
        {
            string[] paths = CliArgs.StrArray(args, "paths");
            var imported = new JArray();
            if (paths == null || paths.Length == 0)
            {
                AssetDatabase.Refresh(ImportAssetOptions.ForceSynchronousImport);
                return new JObject { ["imported"] = imported, ["refreshed"] = true };
            }
            foreach (string raw in paths)
            {
                string p = ProjectPaths.NormalizeAssetPath(raw);
                string full = ProjectPaths.Full(p);
                bool isDir = Directory.Exists(full);
                if (!isDir && !File.Exists(full)) throw new CliException("not found: " + p);
                ImportAssetOptions options = ImportAssetOptions.ForceUpdate | ImportAssetOptions.ForceSynchronousImport;
                if (isDir) options |= ImportAssetOptions.ImportRecursive;
                AssetDatabase.ImportAsset(p, options);
                imported.Add(p);
            }
            return new JObject { ["imported"] = imported, ["refreshed"] = false };
        }

        /// <summary>
        /// Moves an accepted Tier-2 asset from _Staging/ into Assets/ and imports it.
        /// <c>from</c> must be under _Staging/, <c>to</c> under Assets/. If <c>to</c> is an
        /// existing folder (or ends with '/') the item keeps its name inside that folder.
        /// </summary>
        [CliCommand("import_staged", Description = "Move a reviewed asset from _Staging/ into Assets/ and import it.")]
        public static object ImportStaged(JObject args)
        {
            string rawTo = CliArgs.RequireStr(args, "to");
            string from = ProjectPaths.NormalizeRelative(CliArgs.RequireStr(args, "from"));
            string to = ProjectPaths.NormalizeRelative(rawTo);
            if (!from.StartsWith("_Staging/", StringComparison.Ordinal))
                throw new CliException("'from' must be under _Staging/: " + from);
            if (!(to == "Assets" || to.StartsWith("Assets/", StringComparison.Ordinal)))
                throw new CliException("'to' must be under Assets/: " + to);

            string fromFull = ProjectPaths.Full(from);
            string toFull = ProjectPaths.Full(to);
            if (!ProjectPaths.IsUnder(fromFull, Path.Combine(ProjectPaths.Root, "_Staging")))
                throw new CliException("'from' escapes _Staging/: " + from);
            if (!ProjectPaths.IsUnder(toFull, Path.Combine(ProjectPaths.Root, "Assets")))
                throw new CliException("'to' escapes Assets/: " + to);

            bool sourceIsDir = Directory.Exists(fromFull);
            if (!sourceIsDir && !File.Exists(fromFull)) throw new CliException("staged item not found: " + from);

            bool intoFolder = Directory.Exists(toFull) || rawTo.TrimEnd().EndsWith("/", StringComparison.Ordinal) ||
                              rawTo.TrimEnd().EndsWith("\\", StringComparison.Ordinal);
            string dest = intoFolder ? Path.Combine(toFull, Path.GetFileName(fromFull)) : toFull;
            if (File.Exists(dest) || Directory.Exists(dest))
                throw new CliException("destination already exists: " + ProjectPaths.ToRelative(dest));

            string destDir = Path.GetDirectoryName(dest);
            if (!string.IsNullOrEmpty(destDir)) Directory.CreateDirectory(destDir);
            if (sourceIsDir) Directory.Move(fromFull, dest);
            else File.Move(fromFull, dest);

            // Refresh (rather than ImportAsset) so newly created parent folders get imported too.
            AssetDatabase.Refresh(ImportAssetOptions.ForceSynchronousImport);

            var imported = new JArray();
            if (sourceIsDir)
            {
                foreach (string f in Directory.GetFiles(dest, "*", SearchOption.AllDirectories))
                {
                    if (f.EndsWith(".meta", StringComparison.OrdinalIgnoreCase)) continue;
                    imported.Add(ProjectPaths.ToRelative(f));
                }
            }
            else
            {
                imported.Add(ProjectPaths.ToRelative(dest));
            }
            return new JObject { ["imported"] = imported };
        }
    }
}
