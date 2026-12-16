#if UNITY_EDITOR
using System.Collections;
using System.IO;
using System.Linq;
using NUnit.Framework;
using UnityEditor;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.TestTools;

// One-shot URP proof for the approved weave. Does not modify a saved scene or material.
public class ForgeTexturePlayTests
{
    [UnityTest]
    public IEnumerator RenderTheImportedMaterialAndCompareWithTheEmptyFrame()
    {
        Assert.IsTrue(Application.isPlaying && File.Exists(".mags-disposable"));
        var path = Directory.GetFiles("Assets/_Project/Art/Models/forge", "03Lantern-*.glb")
            .Single().Replace('\\', '/');
        var source = AssetDatabase.LoadAssetAtPath<GameObject>(path);
        Assert.IsNotNull(source);
        var instance = Object.Instantiate(source);
        var rig = new GameObject("Forge capture");
        var sun = new GameObject("Forge key light");
        var target = new RenderTexture(512, 512, 24, RenderTextureFormat.ARGB32, RenderTextureReadWrite.sRGB);
        var pixels = new Texture2D(512, 512, TextureFormat.RGB24, false);
        try
        {
            foreach (Transform t in instance.GetComponentsInChildren<Transform>(true))
                t.gameObject.layer = 30;
            var lamp = instance.GetComponentsInChildren<MeshRenderer>(true).Single();
            var light = sun.AddComponent<Light>();
            light.type = LightType.Directional;
            light.intensity = 3f;
            light.cullingMask = 1 << 30;
            var camera = rig.AddComponent<Camera>();
            camera.enabled = false;
            camera.cullingMask = 1 << 30;
            camera.clearFlags = CameraClearFlags.SolidColor;
            camera.backgroundColor = new Color(.09f, .11f, .15f);
            camera.aspect = 1;
            camera.fieldOfView = 32;
            camera.allowHDR = false;
            var bounds = lamp.bounds;
            rig.transform.position = bounds.center + new Vector3(.55f,.26f,1).normalized * bounds.extents.magnitude * 4;
            rig.transform.LookAt(bounds.center);
            sun.transform.rotation = rig.transform.rotation * Quaternion.Euler(12, -12, 0);
            Assert.IsTrue(target.Create());
            var request = new RenderPipeline.StandardRequest { destination = target };
            yield return null;
            Assert.IsTrue(RenderPipeline.SupportsRenderRequest(camera, request));
            Color32[] Capture()
            {
                var previous = RenderTexture.active;
                try
                {
                    RenderPipeline.SubmitRenderRequest(camera, request);
                    RenderTexture.active = target;
                    pixels.ReadPixels(new Rect(0, 0, target.width, target.height), 0, 0);
                    pixels.Apply();
                    return pixels.GetPixels32();
                }
                finally { RenderTexture.active = previous; }
            }
            lamp.enabled = false;
            var background = Capture();
            lamp.enabled = true;
            var shown = Capture();
            int changed = 0, magenta = 0;
            for (int i = 0; i < shown.Length; i++)
            {
                var c = shown[i];
                var b = background[i];
                if (Mathf.Abs(c.r - b.r) + Mathf.Abs(c.g - b.g) + Mathf.Abs(c.b - b.b) > 16) changed++;
                if (c.r > 245 && c.b > 245 && c.g < 10) magenta++;
            }
            File.WriteAllBytes("Library/MagsTexture.png", pixels.EncodeToPNG());
            Assert.Greater(changed, 5000, "No visible model");
            Assert.Less(magenta, 50, "Fallback shader");
            Debug.Log($"Forge import rendered {changed} changed pixels via {SystemInfo.graphicsDeviceType}.");
        }
        finally
        {
            target.Release();
            Object.Destroy(target);
            Object.Destroy(pixels);
            Object.Destroy(sun);
            Object.Destroy(rig);
            Object.Destroy(instance);
        }
        yield return null;
        Assert.IsTrue(instance == null && rig == null && sun == null);
    }
}
#endif
