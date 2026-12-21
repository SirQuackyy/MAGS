using System;
using System.IO;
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

            string id = Bridge.CurrentRequestId;
            if (!BridgeRequest.IsSafeId(id)) id = Guid.NewGuid().ToString("N");
            Directory.CreateDirectory(BridgePaths.Shots);
            string path = Path.Combine(BridgePaths.Shots, id + ".png");
            AtomicFile.TryDelete(path);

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
