using System;
using System.Collections.Generic;
using System.IO;
using System.Security.Cryptography;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

namespace Studio.AgentBridge
{
    /// <summary>
    /// Build a prefab with a LODGroup from separate LOD model assets (LOD0 first), e.g. the
    /// gltfpack-simplified Rock.glb / Rock_LOD1.glb / Rock_LOD2.glb from the studio's auto-LOD.
    /// </summary>
    internal static class LodGroupCommand
    {
        [CliCommand("lod_group_create", Description = "Create a prefab with a LODGroup from LOD model assets (LOD0 first).")]
        public static object Run(JObject args) => Build(args, false);

        [CliCommand("lod_group_create_reviewed", Description = "Create a new prefab from three exact reviewed GLB files.")]
        public static object RunReviewed(JObject args) => Build(args, true);

        static object Build(JObject args, bool reviewed)
        {
            string[] lods = CliArgs.StrArray(args, "lods");
            if (lods == null || lods.Length < 2 || lods.Length > 8) throw new CliException("lods must list 2-8 model assets, LOD0 first");
            string output = ProjectPaths.NormalizeAssetPath(CliArgs.RequireStr(args, "output"));
            if (!output.StartsWith("Assets/", StringComparison.Ordinal) || !output.EndsWith(".prefab", StringComparison.Ordinal)) throw new CliException("output must be an Assets/.../*.prefab path");
            bool overwrite = CliArgs.Bool(args, "overwrite", false);
            if (!overwrite && AssetDatabase.LoadAssetAtPath<GameObject>(output) != null) throw new CliException(output + " already exists (pass overwrite: true)");
            if (reviewed)
            {
                if (EditorApplication.isPlayingOrWillChangePlaymode) throw new CliException("Stop Play Mode to apply LODs.");
                if (overwrite || lods.Length != 3) throw new CliException("Expected three reviewed LODs and a new prefab.");
                VerifyReview(args, lods, output);
                foreach (string model in lods)
                    AssetDatabase.ImportAsset(model, ImportAssetOptions.ForceSynchronousImport);
                VerifyReview(args, lods, output);
            }

            var heights = new List<float>();
            if (args["heights"] is JArray ha)
            {
                foreach (JToken h in ha) heights.Add(Mathf.Clamp01((float)JUtil.Double(h, 0)));
            }
            var sources = new List<GameObject>();
            foreach (string l in lods)
            {
                string p = ProjectPaths.NormalizeAssetPath(l);
                var go = AssetDatabase.LoadAssetAtPath<GameObject>(p);
                if (go == null) throw new CliException(p + " is not an imported model / prefab");
                sources.Add(go);
            }

            string name = Path.GetFileNameWithoutExtension(output);
            var scratch = reviewed ? EditorSceneManager.NewPreviewScene() : default;
            var root = new GameObject(name);
            try
            {
                if (reviewed) SceneManager.MoveGameObjectToScene(root, scratch);
                var levels = new LOD[sources.Count];
                for (int i = 0; i < sources.Count; i++)
                {
                    var inst = (reviewed
                        ? PrefabUtility.InstantiatePrefab(sources[i], root.transform)
                        : PrefabUtility.InstantiatePrefab(sources[i])) as GameObject;
                    if (inst == null) inst = UnityEngine.Object.Instantiate(sources[i]);
                    inst.name = name + "_LOD" + i;
                    inst.transform.SetParent(root.transform, false);
                    // default transitions: halve the screen height per level, cull below 2 %
                    float h = i < heights.Count ? heights[i] : Mathf.Max(0.02f, 0.6f / Mathf.Pow(2.5f, i));
                    levels[i] = new LOD(h, inst.GetComponentsInChildren<Renderer>(true));
                    if (reviewed && levels[i].renderers.Length == 0) throw new CliException("Reviewed LOD has no renderer: " + lods[i]);
                }
                for (int i = 1; i < levels.Length; i++)
                {
                    if (levels[i].screenRelativeTransitionHeight >= levels[i - 1].screenRelativeTransitionHeight)
                        throw new CliException("heights must be strictly decreasing (LOD0 highest)");
                }
                var group = root.AddComponent<LODGroup>();
                group.SetLODs(levels);
                group.RecalculateBounds();
                if (reviewed) VerifyReview(args, lods, output);
                PrefabUtility.SaveAsPrefabAsset(root, output, out bool ok);
                if (!ok) throw new CliException("saving " + output + " failed");
                var result = new JArray();
                foreach (LOD l in levels) result.Add(new JObject { ["height"] = l.screenRelativeTransitionHeight, ["renderers"] = l.renderers.Length });
                return new JObject { ["prefab"] = output, ["lods"] = result };
            }
            finally
            {
                UnityEngine.Object.DestroyImmediate(root);
                if (reviewed) EditorSceneManager.ClosePreviewScene(scratch);
            }
        }

        static void VerifyReview(JObject args, string[] lods, string output)
        {
            var hashes = CliArgs.StrArray(args, "sha256");
            if (hashes == null || hashes.Length != lods.Length) throw new CliException("Missing reviewed GLB hashes.");
            var source = lods[0];
            if (!source.EndsWith(".glb", StringComparison.OrdinalIgnoreCase)) throw new CliException("Expected a self-contained GLB.");
            var stem = source.Substring(0, source.Length - 4);
            var ext = source.Substring(source.Length - 4);
            if (output != stem + "_LODs.prefab" || lods[1] != stem + "_LOD1" + ext || lods[2] != stem + "_LOD2" + ext)
                throw new CliException("LOD paths differ from the reviewed asset family.");
            string fullOutput = CheckedReviewPath(output);
            if (File.Exists(fullOutput) || Directory.Exists(fullOutput) ||
                File.Exists(fullOutput + ".meta") || Directory.Exists(fullOutput + ".meta") ||
                !string.IsNullOrEmpty(AssetDatabase.AssetPathToGUID(output, AssetPathToGUIDOptions.OnlyExistingAssets)))
                throw new CliException("The reviewed prefab destination already exists.");
            for (int i = 0; i < lods.Length; i++)
            {
                string path = CheckedReviewPath(lods[i]);
                using var stream = File.OpenRead(path);
                using var sha = SHA256.Create();
                string actual = BitConverter.ToString(sha.ComputeHash(stream)).Replace("-", "").ToLowerInvariant();
                if (actual != hashes[i]) throw new CliException("A reviewed LOD changed: " + lods[i]);
            }
        }

        static string CheckedReviewPath(string relative)
        {
            if (relative != ProjectPaths.NormalizeAssetPath(relative) || !relative.StartsWith("Assets/", StringComparison.Ordinal))
                throw new CliException("Reviewed LOD paths must be under Assets/.");
            string full = ProjectPaths.Full(relative);
            string assets = ProjectPaths.Full("Assets");
            for (string path = full; ProjectPaths.IsUnder(path, assets); path = Path.GetDirectoryName(path))
            {
                if ((File.Exists(path) || Directory.Exists(path)) && (File.GetAttributes(path) & FileAttributes.ReparsePoint) != 0)
                    throw new CliException("Reviewed LOD path is redirected.");
            }
            return full;
        }
    }
}
