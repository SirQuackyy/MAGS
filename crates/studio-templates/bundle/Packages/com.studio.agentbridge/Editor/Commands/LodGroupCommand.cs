using System;
using System.Collections.Generic;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;

namespace Studio.AgentBridge
{
    /// <summary>
    /// Build a prefab with a LODGroup from separate LOD model assets (LOD0 first), e.g. the
    /// gltfpack-simplified Rock.glb / Rock_LOD1.glb / Rock_LOD2.glb from the studio's auto-LOD.
    /// </summary>
    internal static class LodGroupCommand
    {
        [CliCommand("lod_group_create", Description = "Create a prefab with a LODGroup from LOD model assets (LOD0 first).")]
        public static object Run(JObject args)
        {
            string[] lods = CliArgs.StrArray(args, "lods");
            if (lods == null || lods.Length < 2 || lods.Length > 8) throw new CliException("lods must list 2-8 model assets, LOD0 first");
            string output = ProjectPaths.NormalizeAssetPath(CliArgs.RequireStr(args, "output"));
            if (!output.StartsWith("Assets/", StringComparison.Ordinal) || !output.EndsWith(".prefab", StringComparison.Ordinal)) throw new CliException("output must be an Assets/.../*.prefab path");
            bool overwrite = CliArgs.Bool(args, "overwrite", false);
            if (!overwrite && AssetDatabase.LoadAssetAtPath<GameObject>(output) != null) throw new CliException(output + " already exists (pass overwrite: true)");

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

            string name = System.IO.Path.GetFileNameWithoutExtension(output);
            var root = new GameObject(name);
            try
            {
                var levels = new LOD[sources.Count];
                for (int i = 0; i < sources.Count; i++)
                {
                    var inst = PrefabUtility.InstantiatePrefab(sources[i]) as GameObject;
                    if (inst == null) inst = UnityEngine.Object.Instantiate(sources[i]);
                    inst.name = name + "_LOD" + i;
                    inst.transform.SetParent(root.transform, false);
                    // default transitions: halve the screen height per level, cull below 2 %
                    float h = i < heights.Count ? heights[i] : Mathf.Max(0.02f, 0.6f / Mathf.Pow(2.5f, i));
                    levels[i] = new LOD(h, inst.GetComponentsInChildren<Renderer>(true));
                }
                for (int i = 1; i < levels.Length; i++)
                {
                    if (levels[i].screenRelativeTransitionHeight >= levels[i - 1].screenRelativeTransitionHeight)
                        throw new CliException("heights must be strictly decreasing (LOD0 highest)");
                }
                var group = root.AddComponent<LODGroup>();
                group.SetLODs(levels);
                group.RecalculateBounds();
                PrefabUtility.SaveAsPrefabAsset(root, output, out bool ok);
                if (!ok) throw new CliException("saving " + output + " failed");
                var result = new JArray();
                foreach (LOD l in levels) result.Add(new JObject { ["height"] = l.screenRelativeTransitionHeight, ["renderers"] = l.renderers.Length });
                return new JObject { ["prefab"] = output, ["lods"] = result };
            }
            finally
            {
                UnityEngine.Object.DestroyImmediate(root);
            }
        }
    }
}
