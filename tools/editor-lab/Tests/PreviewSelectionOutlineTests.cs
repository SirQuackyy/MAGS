#if UNITY_6000_0_OR_NEWER && (UNITY_EDITOR_OSX || UNITY_EDITOR_LINUX)
using System;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Threading;
using NUnit.Framework;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;
using Object = UnityEngine.Object;

// No saved scene edits, socket, camera render or fabricated hit test. This
// checks only the projected metadata produced for an attached Scene frame.
public sealed class PreviewSelectionOutlineTests
{
    const int Offset = 140, Size = 1164;
    const BindingFlags Instance = BindingFlags.NonPublic | BindingFlags.Instance;
    const long Stamp = 0x11223344556677L;
    readonly byte[] packet = new byte[Offset + Size + 1];
    object outline;
    MethodInfo capture;
    Scene scene;
    Camera lens;
    GameObject root, child;
    Mesh mesh;
    MeshRenderer part;
    Material material;

    static Type Find(string name) => AppDomain.CurrentDomain.GetAssemblies()
        .Select(a => a.GetType("Studio.AgentBridge." + name)).Single(t => t != null);

    GameObject Node(string name)
    {
        var go = new GameObject(name);
        SceneManager.MoveGameObjectToScene(go, scene);
        return go;
    }

    [SetUp]
    public void SetUp()
    {
        if (!File.Exists(".mags-disposable") || !File.Exists("Assets/Editor/PierLab.cs"))
            Assert.Ignore("Disposable North Pier projects only");
        var type = Find("PreviewSelectionOutline");
        outline = Activator.CreateInstance(type, true);
        capture = type.GetMethod("Capture", Instance);
        Assert.IsNotNull(capture);
        var shader = Shader.Find("Universal Render Pipeline/Lit");
        Assert.IsTrue(shader);
        material = new Material(shader);
        material.SetFloat("_Surface", 0);
        material.SetFloat("_Cull", 2);
        material.SetFloat("_AlphaClip", 0);
        scene = EditorSceneManager.NewPreviewScene();
        lens = Node("Outline lens").AddComponent<Camera>();
        lens.enabled = false;
        lens.orthographic = true;
        lens.orthographicSize = 2;
        lens.aspect = 1;
        lens.nearClipPlane = .1f;
        lens.farClipPlane = 20;
        root = Node("Selected");
        root.transform.position = new Vector3(0, 0, 3);
        child = Node("Opaque triangle");
        child.transform.SetParent(root.transform, false);
        mesh = new Mesh();
        mesh.vertices = new[] { new Vector3(-.5f,-.5f,0), new Vector3(0,.5f,0), new Vector3(.5f,-.5f,0) };
        mesh.triangles = new[] { 0,1,2 };
        child.AddComponent<MeshFilter>().sharedMesh = mesh;
        part = child.AddComponent<MeshRenderer>();
        part.sharedMaterial = material;
        Array.Fill(packet, (byte)0xcc);
    }

    [TearDown]
    public void TearDown()
    {
        if (scene.IsValid()) EditorSceneManager.ClosePreviewScene(scene);
        if (mesh) Object.DestroyImmediate(mesh);
        if (material) Object.DestroyImmediate(material);
    }

    bool Capture(Transform surrogate = null, long projection = Stamp) => (bool)capture.Invoke(
        outline, new object[] { lens, root, surrogate, projection, packet, Offset });

    void Cleared()
    {
        Assert.AreEqual(0xcc, packet[Offset - 1]);
        Assert.AreEqual(0xcc, packet[Offset + Size]);
        Assert.IsTrue(packet.Skip(Offset).Take(Size).All(v => v == 0));
    }

    void CheckCoordinates(Transform transform)
    {
        Assert.AreEqual(Stamp, BitConverter.ToInt64(packet, Offset));
        Assert.AreEqual(1, BitConverter.ToUInt16(packet, Offset + 8));
        for (int i = 0; i < 3; ++i)
        {
            var expected = lens.WorldToViewportPoint(transform.TransformPoint(mesh.vertices[i]));
            Assert.AreEqual(expected.x, BitConverter.ToUInt16(packet, Offset + 12 + 4*i) / 65535f, .00002f);
            Assert.AreEqual(1-expected.y, BitConverter.ToUInt16(packet, Offset + 14 + 4*i) / 65535f, .00002f);
        }
        Assert.AreEqual(0xcc, packet[Offset - 1]);
        Assert.AreEqual(0xcc, packet[Offset + Size]);
        Assert.IsTrue(packet.Skip(Offset + 24).Take(Size - 24).All(v => v == 0));
    }

    [TestCase(true)]
    [TestCase(false)]
    public void RotatedNestedMeshUsesTheExactLensWithoutTouchingSelectionOrUndo(bool orthographic)
    {
        lens.orthographic = orthographic;
        root.transform.localScale = new Vector3(1.35f,.75f,1.5f);
        child.transform.localRotation = Quaternion.Euler(15, 25, 12);
        var selection = Selection.activeObject;
        int group = Undo.GetCurrentGroup();
        bool dirty = scene.isDirty;
        Assert.IsTrue(Capture());
        CheckCoordinates(child.transform);
        Assert.AreEqual(selection, Selection.activeObject);
        Assert.AreEqual(group, Undo.GetCurrentGroup());
        Assert.AreEqual(dirty, scene.isDirty);
    }

    [TestCase("near")]
    [TestCase("far")]
    [TestCase("clipped")]
    [TestCase("masked")]
    [TestCase("hidden")]
    [TestCase("off")]
    [TestCase("alpha")]
    [TestCase("over-budget")]
    [TestCase("wrong-viewport")]
    [TestCase("degenerate")]
    public void MissingOrUnsupportedSelectionClearsTheWholeOldOutline(string issue)
    {
        Assert.IsTrue(Capture());
        switch (issue)
        {
            case "near": root.transform.position = Vector3.forward * .05f; break;
            case "far": root.transform.position = Vector3.forward * 25; break;
            case "clipped": child.transform.localPosition = Vector3.right * 1.8f; break;
            case "masked": lens.cullingMask = 0; break;
            case "hidden": child.hideFlags |= HideFlags.HideInHierarchy; break;
            case "off": part.forceRenderingOff = true; break;
            case "alpha": material.SetFloat("_AlphaClip",1); break;
            case "over-budget":
                for (int i=0;i<32;i++) Node("Additional").transform.SetParent(root.transform,false);
                break;
            case "wrong-viewport": lens.rect = new Rect(0,0,.5f,.5f); break;
            case "degenerate": child.transform.localScale = new Vector3(1,0,1); break;
        }
        Assert.IsFalse(Capture());
        Cleared();
    }

    [Test]
    public void MissingStampAndWorkerThreadNeverCaptureOrRetainGeometry()
    {
        Assert.IsTrue(Capture());
        Assert.IsFalse(Capture(null, 0));
        Cleared();
        Assert.IsTrue(Capture());
        Exception error=null;
        bool accepted=true;
        var worker = new Thread(() => {
            try { accepted=Capture(); } catch (Exception e) { error=e; }
        });
        worker.Start();
        Assert.IsTrue(worker.Join(2000));
        Assert.IsNull(error);
        Assert.IsFalse(accepted);
        Cleared();
    }

    [Test]
    public void DragOutlineUsesTheRenderedSurrogateWithoutMovingTheSource()
    {
        var type = Find("EditorTransformPreview");
        var initial = root.transform.position;
        using var copy = (IDisposable)Activator.CreateInstance(type, root, "test", 1L);
        var pivot = (Transform)type.GetProperty("Handle", Instance).GetValue(copy);
        pivot.position += Vector3.right * .25f;
        try
        {
            Assert.IsTrue((bool)type.GetMethod("Show").Invoke(copy, null));
            Assert.IsTrue(Capture(pivot));
            CheckCoordinates(pivot.GetChild(0));
            Assert.AreEqual(initial, root.transform.position);
        }
        finally { type.GetMethod("Hide").Invoke(copy, null); }
        Assert.IsFalse(part.forceRenderingOff);
        Assert.IsTrue(Capture());
        CheckCoordinates(child.transform);
    }
}
#endif
