using System.IO;
using System.Linq;
using NUnit.Framework;
using UnityEditor;
using UnityEngine;

// Only install in the disposable, importer-enabled Pier lab, after the GPUI approvals.
public class ForgeImportTests
{
    static string[] Variants(string extension)
    {
        Assert.IsTrue(File.Exists(".mags-disposable"));
        return Directory.GetFiles("Assets/_Project", "*." + extension, SearchOption.AllDirectories)
            .Select(p => p.Replace('\\', '/')).Where(p => p.Contains("/forge/")).ToArray();
    }

    [Test]
    public void ApprovedAudioLoadsInUnity()
    {
        var clip = AssetDatabase.LoadAssetAtPath<AudioClip>(Variants("wav").Single());
        Assert.IsNotNull(clip);
        Assert.AreEqual(3f, clip.length, 0.01f);
        Assert.AreEqual(44100, clip.frequency);
        Assert.AreEqual(132300, clip.samples);
        Assert.AreEqual(1, clip.channels);
    }

    [Test]
    public void SpriteHasCorrectShapeAndPixelDimensions()
    {
        string path = Variants("png").Single();
        var image = AssetDatabase.LoadMainAssetAtPath(path) as Texture2D;
        Assert.IsNotNull(image);
        Assert.AreEqual(1280, image.width);
        Assert.AreEqual(720, image.height);
        var importer = AssetImporter.GetAtPath(path) as TextureImporter;
        Assert.IsNotNull(importer);
        Assert.AreEqual(TextureImporterType.Sprite, importer.textureType);
        Assert.AreEqual(SpriteImportMode.Single, importer.spriteImportMode);
        Assert.IsNotNull(AssetDatabase.LoadAssetAtPath<Sprite>(path));
    }

    [Test]
    public void EveryApprovedLanternHasAnIndependentGuidAndMesh()
    {
        var models = Variants("glb");
        Assert.IsNotEmpty(models);
        var guids = models.Select(p => AssetDatabase.AssetPathToGUID(p, AssetPathToGUIDOptions.OnlyExistingAssets)).ToArray();
        Assert.AreEqual(models.Length, guids.Distinct().Count());
        for (int i = 0; i < models.Length; i++)
        {
            Assert.AreEqual(models[i], AssetDatabase.GUIDToAssetPath(guids[i]));
            var model = AssetDatabase.LoadMainAssetAtPath(models[i]) as GameObject;
            Assert.IsNotNull(model, models[i]);
            var mesh = model.GetComponentsInChildren<MeshFilter>(true).Single().sharedMesh;
            Assert.IsNotNull(mesh);
            Assert.AreEqual(224, Enumerable.Range(0, mesh.subMeshCount).Sum(j => (long)mesh.GetIndexCount(j)) / 3);
        }
    }
}
