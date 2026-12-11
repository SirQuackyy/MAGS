using System;
using System.IO;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;
using UnityEngine.SceneManagement;

namespace Studio.AgentBridge
{
    /// <summary>
    /// <c>level_topdown_capture</c> (0.7.0): an orthographic render of a whole level for playtest
    /// heatmaps. 3D scenes are seen from above (world X right, world Z up in the image); 2D scenes
    /// from the front (X right, Y up). Returns the PNG and the exact world→pixel transform. A
    /// temporary hidden camera is used and destroyed; the scene is not modified.
    /// </summary>
    internal static class TopdownCaptureCommand
    {
        [CliCommand("level_topdown_capture",
            Description = "Orthographic top-down (3D) / front (2D) render of a scene's renderers to a PNG plus the world→pixel transform, for playtest heatmaps.")]
        public static object Run(JObject args)
        {
            if (EditorApplication.isPlayingOrWillChangePlaymode) throw new CliException("exit Play Mode before capturing a level map");
            int res = Math.Max(128, Math.Min(4096, CliArgs.Int(args, "resolution", 1024)));
            string planeArg = CliArgs.Str(args, "plane", "auto");
            if (planeArg != "auto" && planeArg != "xz" && planeArg != "xy") throw new CliException("plane must be auto, xz (3D top-down) or xy (2D)");
            string scenePath = CliArgs.Str(args, "scene");
            SceneHandle handle = string.IsNullOrEmpty(scenePath) ? null : SceneHandle.Open(ProjectPaths.NormalizeAssetPath(scenePath));
            try
            {
                Scene scene = handle != null ? handle.Scene : SceneManager.GetActiveScene();
                return Capture(scene, res, planeArg, args["bounds"] as JObject);
            }
            finally
            {
                handle?.Dispose();
            }
        }

        static bool Skip(Renderer r)
        {
            if (!r.enabled || !r.gameObject.activeInHierarchy) return true;
            if (r is ParticleSystemRenderer || r is TrailRenderer || r is LineRenderer || r is BillboardRenderer) return true;
            return r.bounds.size.sqrMagnitude <= 0f;
        }

        static JObject Capture(Scene scene, int res, string planeArg, JObject boundsArg)
        {
            var b = new Bounds();
            bool any = false;
            int renderers = 0;
            int flat = 0;
            foreach (GameObject root in scene.GetRootGameObjects())
            {
                foreach (Renderer r in root.GetComponentsInChildren<Renderer>(false))
                {
                    if (Skip(r)) continue;
                    renderers++;
                    if (r is SpriteRenderer || r.GetType().Name == "TilemapRenderer" || r.GetType().Name == "SpriteShapeRenderer") flat++;
                    if (!any)
                    {
                        b = r.bounds;
                        any = true;
                    }
                    else
                    {
                        b.Encapsulate(r.bounds);
                    }
                }
            }
            if (!any) throw new CliException("scene '" + scene.path + "' has no visible renderers to frame");
            bool xy = planeArg == "xy" || (planeArg == "auto" && flat * 2 > renderers);

            float minA = b.min.x, maxA = b.max.x;
            float minB = xy ? b.min.y : b.min.z, maxB = xy ? b.max.y : b.max.z;
            if (boundsArg != null && boundsArg["min"] is JArray bmin && bmin.Count == 2 && boundsArg["max"] is JArray bmax && bmax.Count == 2)
            {
                minA = (float)JUtil.Double(bmin[0], minA);
                minB = (float)JUtil.Double(bmin[1], minB);
                maxA = (float)JUtil.Double(bmax[0], maxA);
                maxB = (float)JUtil.Double(bmax[1], maxB);
                if (maxA <= minA || maxB <= minB) throw new CliException("bounds.max must be greater than bounds.min");
            }
            else
            {
                float pad = Math.Max(maxA - minA, maxB - minB) * 0.03f;
                minA -= pad;
                maxA += pad;
                minB -= pad;
                maxB += pad;
            }
            float spanA = Math.Max(0.5f, maxA - minA), spanB = Math.Max(0.5f, maxB - minB);
            int width, height;
            if (spanA >= spanB)
            {
                width = res;
                height = Math.Max(16, (int)Math.Round(res * spanB / spanA));
            }
            else
            {
                height = res;
                width = Math.Max(16, (int)Math.Round(res * spanA / spanB));
            }
            // grow the shorter side so the bounds match the pixel aspect exactly
            float aspect = (float)width / height;
            float cA = (minA + maxA) * 0.5f, cB = (minB + maxB) * 0.5f;
            if (spanA / spanB > aspect) spanB = spanA / aspect;
            else spanA = spanB * aspect;
            minA = cA - spanA * 0.5f;
            maxA = cA + spanA * 0.5f;
            minB = cB - spanB * 0.5f;
            maxB = cB + spanB * 0.5f;

            var go = new GameObject("__StudioTopdownCapture") { hideFlags = HideFlags.HideAndDontSave };
            try
            {
                Camera cam = go.AddComponent<Camera>();
                cam.enabled = false;
                cam.orthographic = true;
                cam.orthographicSize = spanB * 0.5f;
                cam.aspect = aspect;
                cam.clearFlags = CameraClearFlags.SolidColor;
                cam.backgroundColor = new Color(0.09f, 0.1f, 0.12f, 1f);
                if (xy)
                {
                    go.transform.SetPositionAndRotation(new Vector3(cA, cB, b.min.z - 10f), Quaternion.identity);
                    cam.nearClipPlane = 0.01f;
                    cam.farClipPlane = b.size.z + 20f;
                }
                else
                {
                    // looking straight down: image right = +X, image up = +Z
                    go.transform.SetPositionAndRotation(new Vector3(cA, b.max.y + 10f, cB), Quaternion.Euler(90f, 0f, 0f));
                    cam.nearClipPlane = 0.01f;
                    cam.farClipPlane = b.size.y + 20f;
                }
                // only this scene when several are open
                if (SceneManager.sceneCount > 1) cam.scene = scene;

                Directory.CreateDirectory(BridgePaths.Shots);
                string id = Bridge.CurrentRequestId;
                if (!BridgeRequest.IsSafeId(id)) id = Guid.NewGuid().ToString("N");
                string path = Path.Combine(BridgePaths.Shots, id + "_topdown.png");
                AtomicFile.TryDelete(path);
                ScreenshotCommand.RenderToPng(cam, width, height, path);
                string plane = xy ? "xy" : "xz";
                return new JObject
                {
                    ["path"] = Path.GetFullPath(path).Replace('\\', '/'),
                    ["width"] = width,
                    ["height"] = height,
                    ["scene"] = scene.path,
                    ["renderers"] = renderers,
                    ["plane"] = plane,
                    ["transform"] = new JObject
                    {
                        ["plane"] = plane,
                        ["min"] = new JArray(Math.Round(minA, 4), Math.Round(minB, 4)),
                        ["max"] = new JArray(Math.Round(maxA, 4), Math.Round(maxB, 4)),
                        ["width"] = width,
                        ["height"] = height,
                    },
                };
            }
            finally
            {
                UnityEngine.Object.DestroyImmediate(go);
            }
        }
    }
}
