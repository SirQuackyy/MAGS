#if UNITY_EDITOR
using System;
using System.IO;
using System.Linq;
using System.Security.Cryptography;
using NUnit.Framework;
using UnityEditor;
using UnityEngine;

// Install only in the isolated EditMode test assembly with the reviewed SHA in Library.
public class ForgeTextureTests
{
    [Test]
    public void ApprovedWeaveUsesTheReviewedModelAndEmbeddedMap()
    {
        Assert.IsTrue(File.Exists(".mags-disposable"));
        string path = Directory.GetFiles("Assets/_Project/Art/Models/forge", "03Lantern-*.glb")
            .Single().Replace('\\', '/');
        using (var hash = SHA256.Create())
            Assert.AreEqual(File.ReadAllText("Library/MagsTexture.sha256").Trim(),
                BitConverter.ToString(hash.ComputeHash(File.ReadAllBytes(path))).Replace("-", "").ToLowerInvariant());
        var root = AssetDatabase.LoadAssetAtPath<GameObject>(path);
        Assert.IsNotNull(root);
        var mesh = root.GetComponentsInChildren<MeshFilter>(true).Single().sharedMesh;
        Assert.AreEqual(672, mesh.vertexCount);
        Assert.AreEqual(224, mesh.triangles.Length / 3);
        Assert.AreEqual(672, mesh.uv.Length);
        Assert.AreEqual(672, mesh.uv2.Length);
        Assert.IsFalse(mesh.uv.SequenceEqual(mesh.uv2));
        var mat = root.GetComponentsInChildren<MeshRenderer>(true).Single().sharedMaterial;
        Assert.IsNotNull(mat);
        Assert.IsTrue(mat.shader.isSupported);
        var bound = mat.GetTexturePropertyNames().Select(n => mat.GetTexture(n)).OfType<Texture2D>()
            .Where(t => t.width == 256 && t.height == 224).Distinct().ToList();
        Assert.AreEqual(1, bound.Count, "Embedded 256 x 224 map missing from imported material");
        Assert.AreEqual(path, AssetDatabase.GetAssetPath(bound.Single()));
    }
}
#endif
