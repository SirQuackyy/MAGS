#if UNITY_EDITOR
using System.Collections;
using System.IO;
using System.Linq;
using NUnit.Framework;
using UnityEditor;
using UnityEngine;
using UnityEngine.TestTools;

public class ForgePlayTests
{
    [UnityTest]
    public IEnumerator InstantiateApprovedLanterns()
    {
        Assert.IsTrue(Application.isPlaying && File.Exists(".mags-disposable"));
        var paths = Directory.GetFiles("Assets/_Project/Art/Models/forge", "*.glb");
        Assert.IsNotEmpty(paths);
        foreach (string raw in paths)
        {
            var source = AssetDatabase.LoadAssetAtPath<GameObject>(raw.Replace('\\', '/'));
            Assert.IsNotNull(source);
            var instance = Object.Instantiate(source);
            try
            {
                yield return null;
                var renderer = instance.GetComponentsInChildren<MeshRenderer>().Single();
                Assert.IsTrue(renderer.enabled);
                Assert.IsTrue(renderer.bounds.size.sqrMagnitude > 0);
                Assert.IsNotNull(renderer.sharedMaterial);
                Assert.IsTrue(renderer.sharedMaterial.shader.isSupported);
            }
            finally
            {
                Object.Destroy(instance);
            }
            yield return null;
            Assert.IsTrue(instance == null);
        }
    }
}
#endif
