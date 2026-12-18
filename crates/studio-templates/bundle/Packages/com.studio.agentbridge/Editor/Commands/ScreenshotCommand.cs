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
                if (!Directory.Exists(BridgePaths.Shots)) return;
                foreach (string f in Directory.GetFiles(BridgePaths.Shots))
                {
                    if (DateTime.UtcNow - File.GetLastWriteTimeUtc(f) > TimeSpan.FromDays(1)) AtomicFile.TryDelete(f);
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
