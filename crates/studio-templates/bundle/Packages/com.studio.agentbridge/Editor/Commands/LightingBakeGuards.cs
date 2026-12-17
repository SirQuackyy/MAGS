#if UNITY_6000_0_OR_NEWER
using System;
using System.IO;
using Newtonsoft.Json.Linq;

namespace Studio.AgentBridge
{
    // Keep the pure guards runnable without a live Editor or an actual bake.
    internal static partial class LightingCommands
    {
        const string BakeStale = "Bake setup changed. Inspect the saved scene and review again.";

        internal static bool MixedBakePlan(JObject p)
        {
            if (p == null || p.Count != 8 || p["bakedGI"]?.Type != JTokenType.Boolean ||
                (bool)p["bakedGI"] != true || (string)p["mixedBakeMode"] != "Shadowmask" ||
                (p["lightmapResolution"]?.Type != JTokenType.Float &&
                 p["lightmapResolution"]?.Type != JTokenType.Integer) ||
                p["lightmapMaxSize"]?.Type != JTokenType.Integer ||
                p["directSampleCount"]?.Type != JTokenType.Integer ||
                p["indirectSampleCount"]?.Type != JTokenType.Integer)
                throw new CliException(BakeStale);
            bool mixed = (string)p["mode"] == "mixed" && (string)p["lightBakeType"] == "Mixed";
            if (!mixed && !((string)p["mode"] == "baked" && (string)p["lightBakeType"] == "Baked"))
                throw new CliException(BakeStale);
            double resolution = (double)p["lightmapResolution"];
            long max = (long)p["lightmapMaxSize"], direct = (long)p["directSampleCount"], indirect = (long)p["indirectSampleCount"];
            if (!(resolution == 10 && max == 512 && direct == 16 && indirect == 64) &&
                !(resolution == 20 && max == 1024 && direct == 32 && indirect == 256) &&
                !(resolution == 40 && max == 2048 && direct == 64 && indirect == 512))
                throw new CliException(BakeStale);
            return mixed;
        }

        // Treat an orphaned .meta, a case variant and a dangling symlink as
        // occupied. File.Exists alone misses dangling links. Never adopt a
        // same-name output directory left by an artist or a different scene.
        internal static bool BakeSlotFree(string full)
        {
            var name = Path.GetFileName(full);
            int seen = 0;
            foreach (var entry in Directory.EnumerateFileSystemEntries(Path.GetDirectoryName(full)))
            {
                string item = Path.GetFileName(entry);
                if (++seen > 32000 || name.Equals(item, StringComparison.OrdinalIgnoreCase) ||
                    (name + ".meta").Equals(item, StringComparison.OrdinalIgnoreCase))
                    return false;
            }
            return true;
        }

        internal static bool CompletedOnce(int starts, bool completed, bool cancelled, bool running) =>
            starts == 1 && completed && !cancelled && !running;

        internal static void MatchBakeReview(JObject expected, JToken current)
        {
            if (expected == null || (string)expected["blocker"] != "" || !JToken.DeepEquals(expected, current))
                throw new CliException(BakeStale);
        }
    }
}
#endif
