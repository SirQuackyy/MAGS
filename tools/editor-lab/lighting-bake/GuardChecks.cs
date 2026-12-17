// Offline tests of the same pure guards that run on the Unity main thread.
using System;
using System.IO;
using Newtonsoft.Json.Linq;
using static Studio.AgentBridge.LightingCommands;

namespace Studio.AgentBridge
{
    internal static class GuardChecks
    {
        static int checks;
        static void Require(bool ok, string why)
        {
            if (!ok) throw new InvalidOperationException(why);
            checks++;
        }

        static void Refused(Action action, string why)
        {
            try { action(); }
            catch (CliException) { checks++; return; }
            throw new InvalidOperationException(why);
        }

        static void Plans()
        {
            foreach (bool mixed in new[] { true, false })
            foreach (var (resolution, size, direct, indirect) in new[] {
                (10.0, 512, 16, 64), (20.0, 1024, 32, 256), (40.0, 2048, 64, 512) })
            {
                var plan = new JObject {
                    ["mode"] = mixed ? "mixed" : "baked", ["bakedGI"] = true,
                    ["mixedBakeMode"] = "Shadowmask", ["lightBakeType"] = mixed ? "Mixed" : "Baked",
                    ["lightmapResolution"] = resolution, ["lightmapMaxSize"] = size,
                    ["directSampleCount"] = direct, ["indirectSampleCount"] = indirect
                };
                Require(MixedBakePlan(plan) == mixed, "Wrong preset");
                foreach (var change in new JObject {
                    ["mode"] = "realtime", ["lightBakeType"] = mixed ? "Baked" : "Mixed",
                    ["mixedBakeMode"] = "Subtractive", ["bakedGI"] = false,
                    ["lightmapResolution"] = resolution + 0.01, ["lightmapMaxSize"] = size * 2,
                    ["directSampleCount"] = direct - 1, ["indirectSampleCount"] = (double)indirect,
                    ["saveAll"] = true })
                {
                    var altered = (JObject)plan.DeepClone();
                    altered[change.Key] = change.Value;
                    Refused(() => MixedBakePlan(altered), "Invalid plan accepted for " + change.Key);
                }
            }
        }

        static void Receipts()
        {
            var review = JObject.Parse(@"{'epoch':'here','ticket':'one','file':'hash','guid':'identity',
                'scope':'scope','scene':'Assets/Pier.unity','lightsChanged':1,'dependency':'inputs',
                'output':'Assets/Pier','settings':'Assets/MAGS-one.lighting','plan':{'mode':'mixed'},'blocker':''}");
            MatchBakeReview(review, JObject.Parse(review.ToString()));
            Refused(() => MatchBakeReview(null, review), "Missing proposal");
            Refused(() => MatchBakeReview(review, null), "Missing receipt");
            foreach (var field in review)
            {
                var external = (JObject)review.DeepClone();
                external[field.Key] = "new";
                Refused(() => MatchBakeReview(review, external), "Changed " + field.Key);
            }
            review["blocker"] = "Existing output";
            Refused(() => MatchBakeReview(review, review.DeepClone()), "Blocked proposal");
            for (int n = 0; n <= 2; n++)
            for (int mask = 0; mask < 8; mask++)
                Require(CompletedOnce(n, (mask & 1) != 0, (mask & 2) != 0, (mask & 4) != 0)
                    == (n == 1 && mask == 1), "Wrong bake completed");
        }

        public static void Main()
        {
            Plans();
            Receipts();
            // The runner owns this fresh working directory. Never delete, replace,
            // or open a caller-supplied file, even on the failure path.
            var root = Directory.CreateTempSubdirectory("bake-").FullName;
            string InRoot(string name) => Path.Combine(root, name);
            Require(BakeSlotFree(InRoot("Pier")), "Empty slot refused");
            Directory.CreateDirectory(InRoot("Pier"));
            Require(!BakeSlotFree(InRoot("PIER")), "Existing output directory");
            File.WriteAllText(InRoot("Old.meta"), "artist");
            Require(!BakeSlotFree(InRoot("Old")), "Orphan metadata");
            File.WriteAllText(InRoot("Study.lighting"), "preserve");
            Require(!BakeSlotFree(InRoot("Study.lighting")), "Existing settings");
            File.CreateSymbolicLink(InRoot("Missing"), InRoot("broken"));
            Require(!BakeSlotFree(InRoot("Missing")), "Broken link");
            Require(File.ReadAllText(InRoot("Study.lighting")) == "preserve", "Settings changed");
            Console.WriteLine("Reviewed bake guards passed " + checks + " offline checks");
        }
    }
}
