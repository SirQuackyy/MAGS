using System;
using System.IO;
using System.Security.Cryptography;
using System.Text;
using UnityEditor;
using UnityEngine;

namespace Studio.AgentBridge
{
    internal sealed class GeneratedModelTextureDefaults : AssetPostprocessor
    {
        void OnPreprocessTexture()
        {
            if (!assetPath.StartsWith("Assets/_Project/Art/Models/", StringComparison.Ordinal)
                || !(assetImporter is TextureImporter texture)
                || texture.textureShape == TextureImporterShape.Texture2D)
                return;

            string extension = Path.GetExtension(assetPath);
            if (!extension.Equals(".png", StringComparison.OrdinalIgnoreCase)
                && !extension.Equals(".jpg", StringComparison.OrdinalIgnoreCase)
                && !extension.Equals(".jpeg", StringComparison.OrdinalIgnoreCase))
                return;

            // A GUID-only sidecar reserves the identity without configuring the
            // importer. Any serialized importer settings belong to the project.
            if (HasGeneratedSidecar(assetPath))
                texture.textureShape = TextureImporterShape.Texture2D;
        }

        static bool HasGeneratedSidecar(string path)
        {
            string guid;
            using (var sha = SHA256.Create())
            {
                var digest = sha.ComputeHash(Encoding.UTF8.GetBytes("gamedev-studio:" + path));
                guid = BitConverter.ToString(digest, 0, 16).Replace("-", "").ToLowerInvariant();
            }
            string expected = $"fileFormatVersion: 2\nguid: {guid}\n";
            string metaPath = Path.Combine(Application.dataPath, "..", path + ".meta");
            try
            {
                // Also accept a Git checkout with CRLF line endings.
                var info = new FileInfo(metaPath);
                return info.Exists && (info.Length == expected.Length || info.Length == expected.Length + 2)
                    && File.ReadAllText(metaPath).Replace("\r\n", "\n") == expected;
            }
            catch (IOException)
            {
                return false;
            }
            catch (UnauthorizedAccessException)
            {
                return false;
            }
        }
    }
}
