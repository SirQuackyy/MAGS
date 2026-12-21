using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.SceneManagement;

namespace Studio.AgentBridge
{
    /// <summary>
    /// VFX generator (0.8.0): <c>vfx_build</c> turns a studio VFX plan into a Shuriken
    /// ParticleSystem prefab (every module set from the plan, sub-emitters as children, shared
    /// materials per texture + blend mode with the render pipeline's particle shader);
    /// <c>vfx_preview</c> simulates a prefab in a preview scene at the given times and renders
    /// one PNG per time. Nothing is added to the open scenes.
    /// </summary>
    internal static class VfxCommands
    {
        const string MaterialsDir = "Assets/_Project/VFX/Materials";
        const string TexturesDir = "Assets/_Project/VFX/Textures";

        [CliCommand("vfx_build", Description = "Build a Shuriken particle prefab from a studio VFX plan (modules, sub-emitters, particle material).")]
        public static object Build(JObject args)
        {
            if (!(args["plan"] is JObject plan)) throw new CliException("plan is required (studio VFX plan)");
            string prefabPath = ProjectPaths.NormalizeAssetPath(CliArgs.RequireStr(plan, "prefab_path"));
            if (!prefabPath.StartsWith("Assets/", StringComparison.Ordinal) || !prefabPath.EndsWith(".prefab", StringComparison.OrdinalIgnoreCase))
                throw new CliException("prefab_path must be an Assets/….prefab path");

            var materials = new JArray();
            var warnings = new JArray();
            if (AssetDatabase.IsValidFolder("Packages/com.unity.visualeffectgraph") || Type.GetType("UnityEngine.VFX.VisualEffect, Unity.VisualEffectGraph.Runtime", false) != null)
                warnings.Add("VFX Graph is installed — the studio builds Shuriken systems (VFX Graph assets are authored by hand)");

            Scene preview = EditorSceneManager.NewPreviewScene();
            GameObject root = null;
            try
            {
                root = new GameObject(CliArgs.Str(plan, "name", Path.GetFileNameWithoutExtension(prefabPath)));
                SceneManager.MoveGameObjectToScene(root, preview);
                ParticleSystem ps = root.AddComponent<ParticleSystem>();
                Configure(ps, plan, materials, warnings, false);
                int subIndex = 0;
                foreach (JToken st in plan["sub_emitters"] as JArray ?? new JArray())
                {
                    if (!(st is JObject se) || !(se["plan"] is JObject sp)) continue;
                    var child = new GameObject(CliArgs.Str(sp, "name", "Sub" + subIndex));
                    child.transform.SetParent(root.transform, false);
                    ParticleSystem cps = child.AddComponent<ParticleSystem>();
                    Configure(cps, sp, materials, warnings, true);
                    ParticleSystemSubEmitterType type;
                    switch ((string)se["on"])
                    {
                        case "birth": type = ParticleSystemSubEmitterType.Birth; break;
                        case "collision": type = ParticleSystemSubEmitterType.Collision; break;
                        default: type = ParticleSystemSubEmitterType.Death; break;
                    }
                    var sub = ps.subEmitters;
                    sub.enabled = true;
                    sub.AddSubEmitter(cps, type, CliArgs.Bool(se, "inherit_color", false) ? ParticleSystemSubEmitterProperties.InheritColor : ParticleSystemSubEmitterProperties.InheritNothing);
                    subIndex++;
                }
                AssetFieldWriter.EnsureParentFolder(prefabPath);
                bool existed = AssetDatabase.LoadAssetAtPath<GameObject>(prefabPath) != null;
                PrefabUtility.SaveAsPrefabAsset(root, prefabPath, out bool ok);
                if (!ok) throw new CliException("could not save " + prefabPath);
                return new JObject
                {
                    ["prefab"] = prefabPath,
                    ["guid"] = AssetDatabase.AssetPathToGUID(prefabPath),
                    ["replaced"] = existed,
                    ["systems"] = 1 + subIndex,
                    ["materials"] = materials,
                    ["pipeline"] = PipelineName(),
                    ["warnings"] = warnings,
                };
            }
            finally
            {
                if (root != null) UnityEngine.Object.DestroyImmediate(root);
                EditorSceneManager.ClosePreviewScene(preview);
            }
        }

        // ------------------------------------------------------------------ modules

        static float F(JToken t, float fallback) => t == null || t.Type == JTokenType.Null ? fallback : t.Value<float>();

        static float[] Pair(JToken t, float a, float b)
        {
            if (t is JArray arr && arr.Count >= 2) return new[] { arr[0].Value<float>(), arr[1].Value<float>() };
            return new[] { a, b };
        }

        static ParticleSystem.MinMaxCurve Range(JToken t, float a, float b)
        {
            float[] p = Pair(t, a, b);
            return Mathf.Approximately(p[0], p[1]) ? new ParticleSystem.MinMaxCurve(p[0]) : new ParticleSystem.MinMaxCurve(p[0], p[1]);
        }

        internal static Color Hex(string s, Color fallback)
        {
            if (!string.IsNullOrEmpty(s) && ColorUtility.TryParseHtmlString(s, out Color c)) return c;
            return fallback;
        }

        static void Configure(ParticleSystem ps, JObject plan, JArray materials, JArray warnings, bool isSub)
        {
            ps.Stop(true, ParticleSystemStopBehavior.StopEmittingAndClear);
            JObject m = plan["main"] as JObject ?? new JObject();
            var main = ps.main;
            main.duration = Mathf.Max(0.05f, F(m["duration"], 1f));
            main.loop = CliArgs.Bool(m, "looping", false);
            main.prewarm = main.loop && CliArgs.Bool(m, "prewarm", false);
            main.startLifetime = Range(m["lifetime"], 0.5f, 1f);
            main.startSpeed = Range(m["speed"], 1f, 2f);
            main.startSize = Range(m["size"], 0.2f, 0.4f);
            float[] rot = Pair(m["rotation"], 0f, 0f);
            main.startRotation = Mathf.Approximately(rot[0], rot[1]) ? new ParticleSystem.MinMaxCurve(rot[0] * Mathf.Deg2Rad) : new ParticleSystem.MinMaxCurve(rot[0] * Mathf.Deg2Rad, rot[1] * Mathf.Deg2Rad);
            JArray col = m["color"] as JArray;
            Color c0 = Hex(col != null && col.Count > 0 ? (string)col[0] : null, Color.white);
            Color c1 = Hex(col != null && col.Count > 1 ? (string)col[1] : null, c0);
            main.startColor = c0 == c1 ? new ParticleSystem.MinMaxGradient(c0) : new ParticleSystem.MinMaxGradient(c0, c1);
            main.gravityModifier = F(m["gravity"], 0f);
            main.maxParticles = Mathf.Clamp(m["max_particles"]?.Value<int>() ?? 100, 1, 100000);
            main.simulationSpace = (string)m["simulation_space"] == "world" ? ParticleSystemSimulationSpace.World : ParticleSystemSimulationSpace.Local;
            main.playOnAwake = !isSub && CliArgs.Bool(m, "play_on_awake", true);

            JObject e = plan["emission"] as JObject ?? new JObject();
            var emission = ps.emission;
            emission.enabled = true;
            emission.rateOverTime = F(e["rate"], 0f);
            emission.rateOverDistance = F(e["rate_over_distance"], 0f);
            var bursts = new List<ParticleSystem.Burst>();
            foreach (JToken bt in e["bursts"] as JArray ?? new JArray())
            {
                if (!(bt is JObject b)) continue;
                float[] count = Pair(b["count"], 10f, 10f);
                var burst = new ParticleSystem.Burst(F(b["time"], 0f), (short)Mathf.Clamp(count[0], 0, short.MaxValue), (short)Mathf.Clamp(count[1], 0, short.MaxValue));
                burst.cycleCount = Mathf.Max(1, b["cycles"]?.Value<int>() ?? 1);
                burst.repeatInterval = Mathf.Max(0.01f, F(b["interval"], 0.1f));
                bursts.Add(burst);
            }
            emission.SetBursts(bursts.ToArray());

            JObject s = plan["shape"] as JObject ?? new JObject();
            var shape = ps.shape;
            shape.enabled = true;
            switch ((string)s["kind"])
            {
                case "hemisphere": shape.shapeType = ParticleSystemShapeType.Hemisphere; break;
                case "cone": shape.shapeType = ParticleSystemShapeType.Cone; break;
                case "box": shape.shapeType = ParticleSystemShapeType.Box; break;
                case "circle": shape.shapeType = ParticleSystemShapeType.Circle; break;
                case "edge": shape.shapeType = ParticleSystemShapeType.SingleSidedEdge; break;
                default: shape.shapeType = ParticleSystemShapeType.Sphere; break;
            }
            shape.radius = (string)s["kind"] == "point" ? 0.0001f : Mathf.Max(0.0001f, F(s["radius"], 0.2f));
            shape.angle = F(s["angle"], 25f);
            shape.arc = F(s["arc"], 360f);
            shape.radiusThickness = Mathf.Clamp01(F(s["radius_thickness"], 1f));
            if (s["box_size"] is JArray bs && bs.Count >= 3) shape.scale = new Vector3(bs[0].Value<float>(), bs[1].Value<float>(), bs[2].Value<float>());
            if (s["rotation"] is JArray sr && sr.Count >= 3) shape.rotation = new Vector3(sr[0].Value<float>(), sr[1].Value<float>(), sr[2].Value<float>());

            var colorLife = ps.colorOverLifetime;
            if (plan["color_over_life"] is JArray keys && keys.Count > 0)
            {
                var ck = new List<GradientColorKey>();
                var ak = new List<GradientAlphaKey>();
                foreach (JToken kt in keys.Take(8))
                {
                    if (!(kt is JObject k)) continue;
                    float t = Mathf.Clamp01(F(k["t"], 0f));
                    ck.Add(new GradientColorKey(Hex((string)k["color"], Color.white), t));
                    ak.Add(new GradientAlphaKey(Mathf.Clamp01(F(k["alpha"], 1f)), t));
                }
                var g = new Gradient();
                g.SetKeys(ck.ToArray(), ak.ToArray());
                colorLife.enabled = true;
                colorLife.color = new ParticleSystem.MinMaxGradient(g);
            }
            else colorLife.enabled = false;

            var sizeLife = ps.sizeOverLifetime;
            if (plan["size_over_life"] is JArray sk && sk.Count > 0)
            {
                var curve = new AnimationCurve();
                float maxV = 0.0001f;
                foreach (JToken kt in sk)
                    if (kt is JArray kv && kv.Count >= 2) maxV = Mathf.Max(maxV, kv[1].Value<float>());
                foreach (JToken kt in sk)
                    if (kt is JArray kv && kv.Count >= 2) curve.AddKey(kv[0].Value<float>(), kv[1].Value<float>() / maxV);
                sizeLife.enabled = true;
                sizeLife.size = new ParticleSystem.MinMaxCurve(maxV, curve);
            }
            else sizeLife.enabled = false;

            float[] rs = Pair(plan["rotation_speed"], 0f, 0f);
            var rotLife = ps.rotationOverLifetime;
            rotLife.enabled = !(Mathf.Approximately(rs[0], 0f) && Mathf.Approximately(rs[1], 0f));
            if (rotLife.enabled) rotLife.z = new ParticleSystem.MinMaxCurve(rs[0] * Mathf.Deg2Rad, rs[1] * Mathf.Deg2Rad);

            JObject v = plan["velocity"] as JObject ?? new JObject();
            float drag = F(v["drag"], 0f);
            var limit = ps.limitVelocityOverLifetime;
            limit.enabled = drag > 0f;
            if (limit.enabled)
            {
                limit.drag = drag;
                limit.multiplyDragByParticleSize = false;
                limit.multiplyDragByParticleVelocity = false;
                limit.limit = 1000f;
            }
            float orbital = F(v["orbital_y"], 0f), radial = F(v["radial"], 0f);
            JArray lin = v["linear"] as JArray;
            Vector3 linear = lin != null && lin.Count >= 3 ? new Vector3(lin[0].Value<float>(), lin[1].Value<float>(), lin[2].Value<float>()) : Vector3.zero;
            var vel = ps.velocityOverLifetime;
            vel.enabled = orbital != 0f || radial != 0f || linear != Vector3.zero;
            if (vel.enabled)
            {
                vel.space = ParticleSystemSimulationSpace.Local;
                vel.x = linear.x;
                vel.y = linear.y;
                vel.z = linear.z;
                vel.orbitalY = orbital;
                vel.radial = radial;
            }

            JObject n = plan["noise"] as JObject ?? new JObject();
            float strength = F(n["strength"], 0f);
            var noise = ps.noise;
            noise.enabled = strength > 0f;
            if (noise.enabled)
            {
                noise.strength = strength;
                noise.frequency = Mathf.Max(0.0001f, F(n["frequency"], 0.5f));
                noise.scrollSpeed = F(n["scroll_speed"], 0f);
            }

            JObject col2 = plan["collision"] as JObject ?? new JObject();
            var collision = ps.collision;
            collision.enabled = CliArgs.Bool(col2, "enabled", false);
            if (collision.enabled)
            {
                collision.type = ParticleSystemCollisionType.World;
                collision.bounce = F(col2["bounce"], 0.3f);
                collision.dampen = F(col2["dampen"], 0.2f);
                collision.lifetimeLoss = F(col2["lifetime_loss"], 0f);
                collision.sendCollisionMessages = false;
            }

            JObject r = plan["renderer"] as JObject ?? new JObject();
            var renderer = ps.GetComponent<ParticleSystemRenderer>();
            switch ((string)r["mode"])
            {
                case "stretched":
                    renderer.renderMode = ParticleSystemRenderMode.Stretch;
                    renderer.lengthScale = F(r["length_scale"], 2f);
                    renderer.velocityScale = F(r["velocity_scale"], 0f);
                    break;
                case "horizontal": renderer.renderMode = ParticleSystemRenderMode.HorizontalBillboard; break;
                case "vertical": renderer.renderMode = ParticleSystemRenderMode.VerticalBillboard; break;
                default: renderer.renderMode = ParticleSystemRenderMode.Billboard; break;
            }
            renderer.sortingOrder = r["sorting_order"]?.Value<int>() ?? 0;
            bool additive = (string)r["blend"] != "alpha";
            Material mat = MaterialFor((string)r["texture"] ?? "soft_circle", additive, materials, warnings);
            renderer.sharedMaterial = mat;

            JObject tr = plan["trail"] as JObject ?? new JObject();
            var trails = ps.trails;
            trails.enabled = CliArgs.Bool(tr, "enabled", false);
            if (trails.enabled)
            {
                trails.lifetime = Mathf.Max(0.01f, F(tr["lifetime"], 0.3f));
                trails.widthOverTrail = Mathf.Max(0f, F(tr["width"], 0.5f));
                trails.ratio = Mathf.Clamp01(F(tr["ratio"], 1f));
                trails.dieWithParticles = true;
                renderer.trailMaterial = mat;
            }
        }

        // ------------------------------------------------------------------ materials

        static string PipelineName()
        {
            RenderPipelineAsset p = GraphicsSettings.currentRenderPipeline;
            if (p == null) return "builtin";
            string n = p.GetType().Name;
            if (n.Contains("Universal")) return "urp";
            if (n.Contains("HD")) return "hdrp";
            return n;
        }

        static Material MaterialFor(string texture, bool additive, JArray materials, JArray warnings)
        {
            string texName = texture.StartsWith("Assets/", StringComparison.Ordinal) ? Path.GetFileNameWithoutExtension(texture) : texture;
            string path = MaterialsDir + "/VFX_" + texName + "_" + (additive ? "add" : "alpha") + ".mat";
            var existing = AssetDatabase.LoadAssetAtPath<Material>(path);
            if (existing != null)
            {
                if (!materials.Any(x => (string)x == path)) materials.Add(path);
                return existing;
            }
            string texPath = texture.StartsWith("Assets/", StringComparison.Ordinal) ? texture : TexturesDir + "/vfx_" + texture + ".png";
            Texture2D tex = ImportTexture(texPath, warnings);
            string pipeline = PipelineName();
            Shader shader = null;
            if (pipeline == "urp") shader = Shader.Find("Universal Render Pipeline/Particles/Unlit");
            else if (pipeline == "hdrp") shader = Shader.Find("HDRP/Unlit");
            if (shader == null) shader = Shader.Find(additive ? "Legacy Shaders/Particles/Additive" : "Legacy Shaders/Particles/Alpha Blended");
            if (shader == null) shader = Shader.Find("Particles/Standard Unlit");
            if (shader == null) shader = Shader.Find("Sprites/Default");
            if (shader == null) throw new CliException("no particle shader found for the " + pipeline + " render pipeline");
            var m = new Material(shader) { name = Path.GetFileNameWithoutExtension(path) };
            if (shader.name.StartsWith("Universal Render Pipeline/Particles", StringComparison.Ordinal))
            {
                // URP particles: transparent surface, alpha (0) or additive (2) blend — the same
                // properties/keywords URP's material inspector writes
                m.SetFloat("_Surface", 1f);
                m.SetFloat("_Blend", additive ? 2f : 0f);
                m.SetFloat("_SrcBlend", (float)BlendMode.SrcAlpha);
                m.SetFloat("_DstBlend", additive ? (float)BlendMode.One : (float)BlendMode.OneMinusSrcAlpha);
                m.SetFloat("_SrcBlendAlpha", (float)BlendMode.One);
                m.SetFloat("_DstBlendAlpha", additive ? (float)BlendMode.One : (float)BlendMode.OneMinusSrcAlpha);
                m.SetFloat("_ZWrite", 0f);
                m.EnableKeyword("_SURFACE_TYPE_TRANSPARENT");
                m.SetOverrideTag("RenderType", "Transparent");
                m.renderQueue = (int)RenderQueue.Transparent;
                if (tex != null) m.SetTexture("_BaseMap", tex);
            }
            else
            {
                if (pipeline == "hdrp") warnings.Add("HDRP: set the particle material's Surface Type to Transparent in the inspector");
                if (tex != null) m.mainTexture = tex;
            }
            AssetFieldWriter.EnsureParentFolder(path);
            AssetDatabase.CreateAsset(m, path);
            materials.Add(path);
            return m;
        }

        static Texture2D ImportTexture(string path, JArray warnings)
        {
            if (!File.Exists(path))
            {
                warnings.Add("texture " + path + " not found — the material has no texture");
                return null;
            }
            AssetDatabase.ImportAsset(path, ImportAssetOptions.ForceSynchronousImport);
            if (AssetImporter.GetAtPath(path) is TextureImporter ti && path.StartsWith(TexturesDir, StringComparison.Ordinal))
            {
                bool dirty = false;
                if (!ti.alphaIsTransparency) { ti.alphaIsTransparency = true; dirty = true; }
                if (ti.wrapMode != TextureWrapMode.Clamp) { ti.wrapMode = TextureWrapMode.Clamp; dirty = true; }
                if (ti.maxTextureSize > 256) { ti.maxTextureSize = 256; dirty = true; }
                if (dirty) ti.SaveAndReimport();
            }
            return AssetDatabase.LoadAssetAtPath<Texture2D>(path);
        }

        // ------------------------------------------------------------------ preview

        [CliCommand("vfx_preview", Description = "Simulate a particle prefab in a preview scene and render one PNG per requested time.")]
        public static object Preview(JObject args)
        {
            string prefabPath = ProjectPaths.NormalizeAssetPath(CliArgs.RequireStr(args, "prefab"));
            var prefab = AssetDatabase.LoadAssetAtPath<GameObject>(prefabPath);
            if (prefab == null) throw new CliException("prefab not found: " + prefabPath + " (build it with vfx_build)");
            if (prefab.GetComponentInChildren<ParticleSystem>(true) == null) throw new CliException(prefabPath + " has no ParticleSystem");
            var times = new List<float>();
            foreach (JToken t in args["times"] as JArray ?? new JArray { 0.25, 0.5, 1.0 }) times.Add(Mathf.Clamp(t.Value<float>(), 0f, 60f));
            if (times.Count == 0 || times.Count > 64) throw new CliException("times: 1..64 values");
            int size = Mathf.Clamp(CliArgs.Int(args, "size", 384), 64, 1024);
            Color bg = Hex(CliArgs.Str(args, "background", "#14161b"), new Color(0.08f, 0.09f, 0.11f));

            string id = Bridge.CurrentRequestId;
            if (!BridgeRequest.IsSafeId(id)) id = Guid.NewGuid().ToString("N");
            Directory.CreateDirectory(BridgePaths.Shots);
            Scene scene = EditorSceneManager.NewPreviewScene();
            GameObject inst = null, camGo = null;
            Mesh sampleMesh = null;
            var frames = new JArray();
            try
            {
                inst = (GameObject)PrefabUtility.InstantiatePrefab(prefab, scene);
                ParticleSystem[] systems = inst.GetComponentsInChildren<ParticleSystem>(true);
                var renderers = systems.Select(system => system.GetComponent<ParticleSystemRenderer>()).ToArray();
                for (int i = 0; i < systems.Length; i++)
                {
                    var system = systems[i];
                    if (!system.useAutoRandomSeed) continue;
                    // Restart both passes from the same seed without changing the prefab.
                    system.Stop(false, ParticleSystemStopBehavior.StopEmittingAndClear);
                    system.useAutoRandomSeed = false;
                    system.randomSeed = (uint)i + 1;
                }
                var roots = systems.Where(system =>
                {
                    var parent = system.transform.parent;
                    return parent == null || parent.GetComponentInParent<ParticleSystem>(true) == null;
                }).ToArray();
                camGo = EditorUtility.CreateGameObjectWithHideFlags("VfxPreviewCamera", HideFlags.HideAndDontSave, typeof(Camera));
                SceneManager.MoveGameObjectToScene(camGo, scene);
                Camera cam = camGo.GetComponent<Camera>();
                cam.enabled = false;
                cam.scene = scene;
                cam.cameraType = CameraType.Preview;
                cam.clearFlags = CameraClearFlags.SolidColor;
                cam.backgroundColor = bg;
                cam.fieldOfView = 45f;

                // Bake ordinary rendered particles. Renderer.bounds can cover the whole
                // emission volume even when the sampled system has no particles.
                Quaternion view = Quaternion.Euler(15f, -25f, 0f);
                Vector3 origin = inst.transform.position;
                cam.transform.SetPositionAndRotation(origin - view * Vector3.forward * 10f, view);
                sampleMesh = new Mesh { hideFlags = HideFlags.HideAndDontSave };
                Vector3 lower = origin - Vector3.one * 0.25f;
                Vector3 upper = origin + Vector3.one * 0.25f;
                foreach (float time in times)
                {
                    Simulate(roots, time);
                    for (int i = 0; i < systems.Length; i++)
                    {
                        if (!TrySampleBounds(systems[i], renderers[i], cam, sampleMesh, out Bounds sample)) continue;
                        lower = Vector3.Min(lower, sample.min);
                        upper = Vector3.Max(upper, sample.max);
                    }
                }
                Bounds b = new Bounds();
                b.SetMinMax(lower, upper);
                float measuredRadius = b.extents.magnitude;
                const float maxRadius = 30f;
                float radius = Mathf.Clamp(measuredRadius, 0.5f, maxRadius);
                float dist = radius / Mathf.Sin(cam.fieldOfView * 0.5f * Mathf.Deg2Rad) * 1.1f;
                cam.transform.SetPositionAndRotation(b.center - view * Vector3.forward * dist, view);
                cam.nearClipPlane = Mathf.Max(0.01f, dist - radius * 3f);
                cam.farClipPlane = dist + radius * 3f;

                for (int i = 0; i < times.Count; i++)
                {
                    Simulate(roots, times[i]);
                    string outPath = Path.Combine(BridgePaths.Shots, id + "_" + i.ToString("D2") + ".png");
                    AtomicFile.TryDelete(outPath);
                    ScreenshotCommand.RenderToPng(cam, size, size, outPath);
                    frames.Add(new JObject { ["t"] = times[i], ["path"] = outPath.Replace('\\', '/'), ["particles"] = systems.Sum(p => p.particleCount) });
                }
                return new JObject
                {
                    ["prefab"] = prefabPath,
                    ["frames"] = frames,
                    ["size"] = size,
                    ["bounds"] = new JObject
                    {
                        ["center"] = new JArray(b.center.x, b.center.y, b.center.z),
                        ["size"] = new JArray(b.size.x, b.size.y, b.size.z),
                        ["scope"] = "requested_samples",
                        ["radius_limited"] = measuredRadius > maxRadius,
                    },
                    ["textures"] = TextureSizes(inst),
                };
            }
            finally
            {
                if (sampleMesh != null) UnityEngine.Object.DestroyImmediate(sampleMesh);
                if (inst != null) UnityEngine.Object.DestroyImmediate(inst);
                if (camGo != null) UnityEngine.Object.DestroyImmediate(camGo);
                EditorSceneManager.ClosePreviewScene(scene);
            }
        }

        static bool TrySampleBounds(ParticleSystem system, ParticleSystemRenderer renderer,
            Camera camera, Mesh mesh, out Bounds bounds)
        {
            bounds = default;
            if (renderer == null || !renderer.enabled || !renderer.gameObject.activeInHierarchy) return false;
            if (system.trails.enabled || system.particleCount > 8192 ||
                (renderer.renderMode == ParticleSystemRenderMode.Mesh && system.particleCount > 0))
            {
                bounds = renderer.bounds;
                return true;
            }
            if (system.particleCount == 0 || renderer.renderMode == ParticleSystemRenderMode.None) return false;
            mesh.Clear();
            renderer.BakeMesh(mesh, camera, ParticleSystemBakeMeshOptions.BakeRotationAndScale |
                ParticleSystemBakeMeshOptions.BakePosition);
            bounds = mesh.vertexCount > 0 ? mesh.bounds : renderer.bounds;
            return true;
        }

        static void Simulate(ParticleSystem[] roots, float time)
        {
            foreach (var system in roots) system.Simulate(time, true, true, true);
        }

        static JArray TextureSizes(GameObject inst)
        {
            var a = new JArray();
            foreach (var r in inst.GetComponentsInChildren<ParticleSystemRenderer>(true))
            {
                Texture t = r.sharedMaterial != null ? r.sharedMaterial.mainTexture : null;
                if (t != null) a.Add(new JObject { ["system"] = r.gameObject.name, ["texture"] = AssetDatabase.GetAssetPath(t), ["width"] = t.width, ["height"] = t.height });
            }
            return a;
        }
    }
}
