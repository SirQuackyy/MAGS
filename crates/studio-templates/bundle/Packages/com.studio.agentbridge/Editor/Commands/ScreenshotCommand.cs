using System;
using System.IO;
using System.Linq;
using UnityEditor.SceneManagement;
using UnityEngine.SceneManagement;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;

namespace Studio.AgentBridge
{
    internal static class ScreenshotCommand
    {
        [CliCommand("screenshot", AllowWhilePlaying = true,
            Description = "Capture the Game view (play mode), a camera, or the Scene view camera to a PNG.")]
        public static object Run(JObject args)
        {
            string view = CliArgs.Str(args, "view", "game");
            if (view != "game" && view != "scene" && view != "camera")
                throw new CliException("view must be game, scene or camera");
            int width = Math.Max(16, Math.Min(8192, CliArgs.Int(args, "width", 1280)));
            int height = Math.Max(16, Math.Min(8192, CliArgs.Int(args, "height", 720)));

            string scenePath = CliArgs.Str(args, "scenePath");
            if (args["captures"] != null && (string.IsNullOrEmpty(scenePath) || view != "camera" ||
                !Application.isBatchMode || !BatchEntry.HasArg("-agentbridgeRequest")))
                throw new CliException("captures requires a camera, a saved scene and a one-shot batch");
            if (SystemInfo.graphicsDeviceType == UnityEngine.Rendering.GraphicsDeviceType.Null)
                throw new CliException("screenshot needs a graphics device. Use a graphics-enabled Editor.");

            string id = Bridge.CurrentRequestId;
            if (!BridgeRequest.IsSafeId(id)) id = Guid.NewGuid().ToString("N");
            Directory.CreateDirectory(BridgePaths.Shots);
            string path = Path.Combine(BridgePaths.Shots, id + ".png");
            AtomicFile.TryDelete(path);

            if (!string.IsNullOrEmpty(scenePath))
            {
                if (view == "scene" || EditorApplication.isPlayingOrWillChangePlaymode)
                    throw new CliException("scenePath captures an Edit Mode camera. Omit it for a live Scene or Game view.");
                Camera selected = SceneCamera(scenePath, CliArgs.Str(args, "cameraPath"));
                if (args["captures"] != null)
                    return new JObject {
                        ["scenePath"] = selected.gameObject.scene.path, ["cameraPath"] = Hierarchy(selected.transform),
                        ["captures"] = CaptureSequence(selected, args["captures"], width, height, Path.Combine(BridgePaths.Shots, id))
                    };
                RenderToPng(selected, width, height, path);
                var result = Result(path, width, height, view);
                result["scenePath"] = selected.gameObject.scene.path;
                result["cameraPath"] = Hierarchy(selected.transform);
                return result;
            }

            if (view == "game" && EditorApplication.isPlaying)
            {
                // Written by Unity at the end of the frame (Game view resolution; width/height are ignored).
                ScreenCapture.CaptureScreenshot(path);
                return CliAsync.Start<ScreenshotJob>(new JObject { ["phase"] = "waiting", ["path"] = path, ["view"] = view });
            }

            Camera camera;
            if (view == "scene")
            {
                SceneView sceneView = SceneView.lastActiveSceneView;
                camera = sceneView != null ? sceneView.camera : null;
                if (camera == null) throw new CliException("no Scene view is open");
            }
            else
            {
                camera = ResolveCamera(CliArgs.Str(args, "cameraPath"));
            }
            RenderToPng(camera, width, height, path);
            return Result(path, width, height, view);
        }

        internal static JObject Result(string path, int width, int height, string view)
        {
            return new JObject
            {
                ["path"] = Path.GetFullPath(path).Replace('\\', '/'),
                ["width"] = width,
                ["height"] = height,
                ["view"] = view,
            };
        }

        static string Hierarchy(Transform t)
        {
            string name = t.name;
            while ((t = t.parent) != null) name = t.name + "/" + name;
            return name;
        }

        static Camera SceneCamera(string scenePath, string cameraPath)
        {
            if (!scenePath.StartsWith("Assets/", StringComparison.Ordinal) ||
                !scenePath.EndsWith(".unity", StringComparison.OrdinalIgnoreCase) ||
                scenePath.Contains("\\") || scenePath.Contains(":") ||
                scenePath.Split('/').Any(part => part == "." || part == ".." || part.Length == 0))
                throw new CliException("scenePath must be a project-relative Assets/...unity path");

            // Only the one-shot batch process may replace its startup scene. Never
            // switch the scene in a user's Editor or a persistent worker.
            Scene scene = SceneManager.GetActiveScene();
            if (Application.isBatchMode && BatchEntry.HasArg("-agentbridgeRequest"))
            {
                if (AssetDatabase.LoadAssetAtPath<SceneAsset>(scenePath) == null)
                    throw new CliException("scene not found: " + scenePath);
                scene = EditorSceneManager.OpenScene(scenePath, OpenSceneMode.Single);
            }
            if (!scene.IsValid() || !scene.isLoaded || scene.path != scenePath ||
                scene.isDirty || SceneManager.sceneCount != 1)
                throw new CliException("scenePath requires this single saved, unchanged scene in Edit Mode: " + scenePath);

            var cameras = scene.GetRootGameObjects().SelectMany(root => root.GetComponentsInChildren<Camera>());
            bool named = !string.IsNullOrEmpty(cameraPath);
            var matches = cameras.Where(c => c.gameObject.activeInHierarchy &&
                (named ? Hierarchy(c.transform) == cameraPath.TrimStart('/') :
                    c.isActiveAndEnabled && c.CompareTag("MainCamera"))).Take(2).ToArray();
            if (matches.Length != 1)
                throw new CliException("expected one active " + (named ? cameraPath : "MainCamera") +
                    " in " + scenePath + ". Supply an unambiguous cameraPath from the scene root.");
            return matches[0];
        }

        // Pose previews are available only in a disposable, graphics-enabled
        // batch. Keep the saved camera and transforms intact for every shot.
        sealed class Frame
        {
            public string Id;
            public Vector3 Position;
            public Quaternion Rotation;
            public float Fov;
            public readonly System.Collections.Generic.List<(Transform root, Vector3 move, Quaternion turn)> Moves =
                new System.Collections.Generic.List<(Transform, Vector3, Quaternion)>();
        }

        static float Scalar(JToken token, float limit)
        {
            if (token == null || (token.Type != JTokenType.Float && token.Type != JTokenType.Integer))
                throw new CliException("capture coordinates must be numeric");
            float f = (float)token;
            if (float.IsNaN(f) || float.IsInfinity(f) || Mathf.Abs(f) > limit)
                throw new CliException("capture coordinate outside limits");
            return f;
        }

        static Vector3 Triple(JToken token)
        {
            if (!(token is JArray v) || v.Count != 3) throw new CliException("expected a three-component vector");
            return new Vector3(Scalar(v[0], 100000), Scalar(v[1], 100000), Scalar(v[2], 100000));
        }

        static JArray Components(Vector3 v) => new JArray(v.x, v.y, v.z);

        static JArray CaptureSequence(Camera camera, JToken request, int width, int height, string prefix)
        {
            if (!(request is JArray entries) || entries.Count < 1 || entries.Count > 80 ||
                (long)width * height * entries.Count > 180000000 || width > 4096 || height > 4096)
                throw new CliException("expected 1-80 captures within 180 million pixels and 4096 pixels per side");
            var ids = new System.Collections.Generic.HashSet<string>(StringComparer.OrdinalIgnoreCase);
            var frames = new System.Collections.Generic.List<Frame>();
            var roots = camera.gameObject.scene.GetRootGameObjects();
            var savedPosition = camera.transform.position;
            var savedRotation = camera.transform.rotation;
            float savedFov = camera.fieldOfView;
            foreach (JToken entry in entries)
            {
                if (!(entry is JObject obj) || obj["id"]?.Type != JTokenType.String)
                    throw new CliException("capture requires an id");
                string label = (string)obj["id"];
                if (label.Length < 1 || label.Length > 96 || label.Any(c => !(c >= 'A' && c <= 'Z' ||
                    c >= 'a' && c <= 'z' || c >= '0' && c <= '9' || c == '_' || c == '-' || c == '+')) || !ids.Add(label))
                    throw new CliException("capture ids must be unique with ASCII letters, digits, +, - or _");
                var frame = new Frame { Id = label, Position = savedPosition, Rotation = savedRotation, Fov = savedFov };
                frames.Add(frame);
                if (obj.Count == 1) continue;
                if (obj.Count != (obj["roots"] == null ? 5 : 6) || camera.orthographic || camera.usePhysicalProperties)
                    throw new CliException("provide id alone or a complete pose for a perspective camera");
                frame.Position = Triple(obj["position"]);
                Vector3 forward = Triple(obj["forward"]), up = Triple(obj["up"]);
                if (Mathf.Abs(forward.sqrMagnitude - 1) > 0.001f || Mathf.Abs(up.sqrMagnitude - 1) > 0.001f ||
                    Mathf.Abs(Vector3.Dot(forward, up)) > 0.001f)
                    throw new CliException("expected orthonormal forward and up vectors");
                frame.Rotation = Quaternion.LookRotation(forward, up);
                frame.Fov = Scalar(obj["verticalFov"], 170);
                if (frame.Fov < 1) throw new CliException("verticalFov must be 1-170 degrees");
                if (obj["roots"] == null) continue;
                if (!(obj["roots"] is JObject moves) || moves.Count > 16)
                    throw new CliException("use at most 16 scene roots per capture");
                foreach (var e in moves.Properties())
                {
                    var matched = roots.Where(go => go.name == e.Name).Take(2).ToArray();
                    if (string.IsNullOrEmpty(e.Name) || matched.Length != 1 || matched[0].transform == camera.transform.root ||
                        !(e.Value is JObject move) || move.Count != 2)
                        throw new CliException("expected a unique non-camera root with translation and yaw");
                    frame.Moves.Add((matched[0].transform, Triple(move["translation"]),
                        Quaternion.Euler(0, Scalar(move["yaw"], 360), 0)));
                }
            }

            var files = new JArray();
            try
            {
                foreach (var frame in frames)
                {
                    var prior = frame.Moves.Select(x => (x.root, position: x.root.position, rotation: x.root.rotation)).ToArray();
                    string png = prefix + "-" + files.Count.ToString("D2") + ".png";
                    try
                    {
                        foreach (var m in frame.Moves)
                            m.root.SetPositionAndRotation(m.move + m.turn * m.root.position, m.turn * m.root.rotation);
                        camera.transform.SetPositionAndRotation(frame.Position, frame.Rotation);
                        camera.fieldOfView = frame.Fov;
                        RenderToPng(camera, width, height, png);
                        var item = Result(png, width, height, "camera");
                        item["id"] = frame.Id;
                        item["position"] = Components(camera.transform.position);
                        item["forward"] = Components(camera.transform.forward);
                        item["up"] = Components(camera.transform.up);
                        item["verticalFov"] = camera.fieldOfView;
                        item["roots"] = new JObject(prior.Select(o => new JProperty(o.root.name, new JObject {
                            ["position"] = Components(o.root.position), ["forward"] = Components(o.root.forward)
                        })));
                        files.Add(item);
                    }
                    finally
                    {
                        camera.fieldOfView = savedFov;
                        camera.transform.SetPositionAndRotation(savedPosition, savedRotation);
                        foreach (var p in prior) p.root.SetPositionAndRotation(p.position, p.rotation);
                    }
                }
                return files;
            }
            catch
            {
                foreach (var f in files) AtomicFile.TryDelete((string)f["path"]);
                throw;
            }
        }

        static Camera ResolveCamera(string cameraPath)
        {
            if (!string.IsNullOrEmpty(cameraPath))
            {
                GameObject go = GameObject.Find(cameraPath);
                if (go == null) throw new CliException("camera object not found (must be active): " + cameraPath);
                var cam = go.GetComponent<Camera>();
                if (cam == null) throw new CliException("'" + cameraPath + "' has no Camera component");
                return cam;
            }
            Camera main = Camera.main;
            if (main != null) return main;
            if (Camera.allCamerasCount > 0) return Camera.allCameras[0];
            throw new CliException("no camera found: tag one MainCamera or pass cameraPath");
        }

        internal static void RenderToPng(Camera camera, int width, int height, string path)
        {
            RenderTexture rt = RenderTexture.GetTemporary(width, height, 24, RenderTextureFormat.ARGB32, RenderTextureReadWrite.sRGB);
            RenderTexture previousTarget = camera.targetTexture;
            RenderTexture previousActive = RenderTexture.active;
            var texture = new Texture2D(width, height, TextureFormat.RGBA32, false);
            try
            {
                camera.targetTexture = rt;
                camera.Render();
                RenderTexture.active = rt;
                texture.ReadPixels(new Rect(0, 0, width, height), 0, 0);
                texture.Apply(false);
                byte[] png = texture.EncodeToPNG();
                string tmp = path + ".tmp";
                File.WriteAllBytes(tmp, png);
                File.Move(tmp, path);
            }
            finally
            {
                camera.targetTexture = previousTarget;
                RenderTexture.active = previousActive;
                RenderTexture.ReleaseTemporary(rt);
                UnityEngine.Object.DestroyImmediate(texture);
            }
        }

        /// <summary>Reads width/height from a PNG IHDR chunk; false while the file is incomplete.</summary>
        internal static bool TryReadPngSize(string path, out int width, out int height)
        {
            width = height = 0;
            try
            {
                using (var fs = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite))
                {
                    if (fs.Length < 33) return false;
                    var header = new byte[24];
                    if (fs.Read(header, 0, 24) != 24) return false;
                    if (header[0] != 0x89 || header[1] != 0x50 || header[2] != 0x4E || header[3] != 0x47) return false;
                    width = (header[16] << 24) | (header[17] << 16) | (header[18] << 8) | header[19];
                    height = (header[20] << 24) | (header[21] << 16) | (header[22] << 8) | header[23];
                    return width > 0 && height > 0;
                }
            }
            catch (Exception)
            {
                return false;
            }
        }

        /// <summary>Deletes screenshots older than a day (the studio copies what it keeps).</summary>
        internal static void PurgeOldShots()
        {
            try
            {
                var cutoff = DateTime.UtcNow.AddDays(-1);
                foreach (string directory in new[] { BridgePaths.Shots, BridgePaths.ShaderPreviews })
                {
                    if (!Directory.Exists(directory)) continue;
                    foreach (string file in Directory.EnumerateFiles(directory))
                    {
                        if (File.GetLastWriteTimeUtc(file) < cutoff) AtomicFile.TryDelete(file);
                    }
                }
            }
            catch (Exception)
            {
                // best effort
            }
        }
    }

    internal sealed class ScreenshotJob : ICliJob
    {
        const long TimeoutMs = 10000;

        public void Tick(CliJobContext job)
        {
            string path = (string)job.State["path"];
            if (File.Exists(path) && ScreenshotCommand.TryReadPngSize(path, out int width, out int height))
            {
                long size = new FileInfo(path).Length;
                // Require the size to be stable across two ticks so the PNG is fully written.
                if (JUtil.Long(job.State["lastSize"], -1) == size)
                {
                    job.Complete(ScreenshotCommand.Result(path, width, height, (string)job.State["view"]));
                    return;
                }
                job.State["lastSize"] = size;
                return;
            }
            if (!EditorApplication.isPlaying)
            {
                job.Fail("play mode ended before the screenshot was written");
                return;
            }
            if (job.ElapsedMs > TimeoutMs)
                job.Fail("the screenshot was not written within 10 s (is a Game view open and rendering?)");
        }

        public void Abort(CliJobContext job, string reason)
        {
        }
    }
}
