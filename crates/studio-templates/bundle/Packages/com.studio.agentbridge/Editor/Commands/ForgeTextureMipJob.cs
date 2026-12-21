using System;
using System.Collections.Generic;
using System.IO;
using System.Security.Cryptography;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;
using UnityEngine.Experimental.Rendering;
using UnityEngine.Rendering;

namespace Studio.AgentBridge
{
    // Only the dedicated graphics scratch Editor uses this job. It never changes
    // the importer to make the texture readable or substitutes a different LOD.
    internal sealed class ForgeTextureMipJob : ICliJob
    {
        internal const int MaxEdge = 256;
        const int MaxMips = 9;
        const int MaxBytes = 384 * 1024;
        const string ShaderPath = "Packages/com.studio.agentbridge/Editor/Resources/ForgeImportedMip.shader";
        const string RelativeOutput = "Library/MagsForgeMipPreview";

        sealed class Capture
        {
            public Texture2D Texture;
            public Material Material;
            public GraphicsFormat Format;
            public RenderTexture Target;
            public int Mip;
            public AsyncGPUReadbackRequest Request;
            public readonly JArray Frames = new JArray();
        }

        // GPU handles never survive reload. The bridge refuses to resume rather
        // than replaying any capture whose previous result is uncertain.
        static readonly Dictionary<string, Capture> s_captures = new();

        public void Tick(CliJobContext job)
        {
            if (job.ResumedAfterReload)
            {
                job.Fail("Unity reloaded while capturing the imported texture.");
                return;
            }
            if (job.Phase == "init")
            {
                Start(job);
                return;
            }
            if (!s_captures.TryGetValue(job.Id, out var capture))
                throw new CliException("The capture no longer belongs to this Unity process.");
            if (!capture.Request.done) return;

            try { SaveFrame(capture); }
            finally
            {
                RenderTexture.ReleaseTemporary(capture.Target);
                capture.Target = null;
            }
            if (++capture.Mip < capture.Texture.mipmapCount)
            {
                Submit(capture);
                return;
            }
            var receipt = (JObject)job.State["receipt"];
            EditorAssets.CheckScratchMipIdentity(job.Args, receipt);
            receipt["mipCaptures"] = capture.Frames;
            receipt["captureColorSpace"] = QualitySettings.activeColorSpace.ToString();
            receipt["captureGraphics"] = SystemInfo.graphicsDeviceType.ToString();
            Finish(job);
            job.Complete(receipt);
        }

        static void Start(CliJobContext job)
        {
            var receipt = (JObject)job.State["receipt"];
            var texture = EditorAssets.CheckScratchMipIdentity(job.Args, receipt);
            var shader = AssetDatabase.LoadAssetAtPath<Shader>(ShaderPath);
            if (!SystemInfo.supportsAsyncGPUReadback || !shader || !shader.isSupported)
                throw new CliException("Unity graphics could not read this imported texture.");
            if (texture.activeMipmapLimit != 0 || texture.streamingMipmaps)
                throw new CliException("The imported texture uses mip limits or streaming. Exact levels are unavailable.");

            int mip = 0;
            for (; mip < texture.mipmapCount; mip++)
                if (Math.Max(1, texture.width >> mip) <= MaxEdge &&
                    Math.Max(1, texture.height >> mip) <= MaxEdge)
                    break;
            if (texture.mipmapCount - mip is < 1 or > MaxMips)
                throw new CliException("The imported texture has no supported mip levels for preview.");

            var format = GraphicsFormatUtility.IsSRGBFormat(texture.graphicsFormat)
                ? GraphicsFormat.R8G8B8A8_SRGB
                : GraphicsFormat.R8G8B8A8_UNorm;
            var directory = ProjectPaths.Full(RelativeOutput);
            CheckOutputParent("Library");
            if (Directory.Exists(directory) || File.Exists(directory))
                throw new CliException("The scratch capture folder is already occupied.");
            Directory.CreateDirectory(directory);
            var capture = new Capture { Texture = texture, Material = new Material(shader), Format = format, Mip = mip };
            s_captures.Add(job.Id, capture);
            job.Phase = "capturing";
            job.Save();
            Submit(capture);
        }

        static void Submit(Capture capture)
        {
            int width = Math.Max(1, capture.Texture.width >> capture.Mip);
            int height = Math.Max(1, capture.Texture.height >> capture.Mip);
            var target = RenderTexture.GetTemporary(width, height, 0, capture.Format);
            var previous = RenderTexture.active;
            bool previousSrgb = GL.sRGBWrite;
            try
            {
                GL.sRGBWrite = QualitySettings.activeColorSpace == ColorSpace.Linear &&
                    GraphicsFormatUtility.IsSRGBFormat(capture.Format);
                capture.Material.SetFloat("_Mip", capture.Mip);
                Graphics.Blit(capture.Texture, target, capture.Material);
                capture.Request = AsyncGPUReadback.Request(target, 0, capture.Format);
                capture.Target = target;
                capture.Request.forcePlayerLoopUpdate = true;
            }
            catch
            {
                if (!capture.Target)
                    RenderTexture.ReleaseTemporary(target);
                throw;
            }
            finally
            {
                GL.sRGBWrite = previousSrgb;
                RenderTexture.active = previous;
            }
        }

        static void SaveFrame(Capture capture)
        {
            var target = capture.Target;
            var reply = capture.Request;
            if (reply.hasError || reply.width != target.width || reply.height != target.height)
                throw new CliException("Unity did not return the requested imported mip dimensions.");
            var pixels = reply.GetData<byte>();
            if (pixels.Length != target.width * target.height * 4)
                throw new CliException("Unity did not return four channels for each imported texel.");
            var png = ImageConversion.EncodeNativeArrayToPNG(
                pixels, capture.Format, (uint)target.width, (uint)target.height);
            try
            {
                if (png.Length is < 32 or > MaxBytes)
                    throw new CliException("Unity returned an invalid mip preview size.");
                var bytes = png.ToArray();
                var name = $"mip-{capture.Mip}.png";
                CheckOutputParent("Library");
                CheckOutputParent(RelativeOutput);
                using (var file = File.Open(ProjectPaths.Full($"{RelativeOutput}/{name}"), FileMode.CreateNew))
                    file.Write(bytes, 0, bytes.Length);
                using var sha = SHA256.Create();
                capture.Frames.Add(new JObject {
                    ["level"] = capture.Mip, ["width"] = target.width, ["height"] = target.height,
                    ["bytes"] = bytes.Length,
                    ["sha256"] = BitConverter.ToString(sha.ComputeHash(bytes)).Replace("-", "").ToLowerInvariant()
                });
            }
            finally { png.Dispose(); }
        }

        static void CheckOutputParent(string relative)
        {
            var attributes = File.GetAttributes(ProjectPaths.Full(relative));
            if ((attributes & (FileAttributes.Directory | FileAttributes.ReparsePoint)) != FileAttributes.Directory)
                throw new CliException("The scratch output folder changed.");
        }

        public void Abort(CliJobContext job, string reason) => Finish(job);

        static void Finish(CliJobContext job)
        {
            if (!s_captures.Remove(job.Id, out var capture)) return;
            if (capture.Target && capture.Request.done)
                RenderTexture.ReleaseTemporary(capture.Target);
            // If the deadline fired with a GPU transfer in flight, retain its
            // target until this dedicated batch process exits rather than free
            // storage that the GPU could still be reading.
            if (!capture.Target || capture.Request.done)
                UnityEngine.Object.DestroyImmediate(capture.Material);
        }
    }
}
