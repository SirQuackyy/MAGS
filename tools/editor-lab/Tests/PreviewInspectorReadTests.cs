using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using Newtonsoft.Json.Linq;
using NUnit.Framework;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

// Reflection keeps the disposable EditMode suite independent of the internal
// bridge assembly. None of these tests changes Selection or saves a scene.
public sealed class PreviewInspectorReadTests
{
    const BindingFlags Internal = BindingFlags.Static | BindingFlags.NonPublic;
    Type inspector;
    Scene preview, active;
    bool dirty;
    UnityEngine.Object selection;
    GameObject go;

    [Serializable]
    public class Settings
    {
        public int samples = 42;
    }

    public class Fields : ScriptableObject
    {
        public bool enabledForTest = true;
        public int count = -3;
        public long big = 1L << 40;
        public float strength = 2.25f;
        public string title = "Lantern";
        public string longText = new string('x', 300);
        public Vector2 uv = new Vector2(0.125f, 0.75f);
        public Vector3 offset = new Vector3(0, -1, 4);
        public Vector4 data = new Vector4(1, 2, 3, 4);
        public Color tint = new Color(1, 0.5f, 0.25f, 0.125f);
        public LightShadows shadows = LightShadows.Soft;
        public GameObject link;
        public Settings settings = new Settings();
        public int[] entries = new int[4096];
        [HideInInspector] public int hidden = 7;
    }

    [Serializable]
    public class Cue
    {
        public Settings settings = new Settings();
        public float[] levels = { 0.25f, 0.75f };
        [HideInInspector] public int hidden = 7;
    }

    [Serializable] public class Voice { public Cue cue = new Cue(); }
    [Serializable] public class Track { public Voice voice = new Voice(); }
    [Serializable] public class Score { public Track track = new Track(); }

    public class CollectionFields : ScriptableObject
    {
        public List<Cue> cues = new List<Cue> { new Cue(), new Cue() };
        public string[] labels = { "Door", "Lantern" };
        public int[] empty = Array.Empty<int>();
        public Score score = new Score();
        [SerializeReference] public Cue managed = new Cue();
        public int after = 83;
    }

    public class BaseScriptFields : ScriptableObject
    {
        [SerializeField] Settings inheritedSettings = new Settings();
        [HideInInspector] public int inheritedSecret = 19;
        [NonSerialized] public int getterCalls;
        public int CustomAccessor { get { getterCalls++; return inheritedSettings.samples; } }
    }

    public class ScriptFields : BaseScriptFields
    {
        public int ordinary = 28;
    }

    public class ManyCollections : ScriptableObject
    {
        public int[] a = new int[24], b = new int[24], c = new int[24], d = new int[24];
        public int[] e = new int[24], f = new int[24], g = new int[24], h = new int[24];
        public int[] overflow = new int[6];
        public bool after = true;
    }

    [SetUp]
    public void SetUp()
    {
        if (!File.Exists(".mags-disposable")) Assert.Ignore("Disposable projects only");
        inspector = AppDomain.CurrentDomain.GetAssemblies()
            .Select(assembly => assembly.GetType("Studio.AgentBridge.EditorInspector"))
            .FirstOrDefault(type => type != null);
        Assert.That(inspector, Is.Not.Null, "Install the Inspector bridge in the lab");
        active = SceneManager.GetActiveScene();
        dirty = active.isDirty;
        selection = Selection.activeObject;
        preview = EditorSceneManager.NewPreviewScene();
        go = new GameObject("Inspector read fixture");
        SceneManager.MoveGameObjectToScene(go, preview);
    }

    [TearDown]
    public void TearDown()
    {
        if (preview.IsValid() && preview.isLoaded) EditorSceneManager.ClosePreviewScene(preview);
        if (!active.IsValid()) return;
        Assert.That(SceneManager.GetActiveScene(), Is.EqualTo(active));
        Assert.That(active.isDirty, Is.EqualTo(dirty));
        Assert.That(Selection.activeObject, Is.EqualTo(selection));
    }

    object Call(string name, params object[] args) => inspector.GetMethod(name, Internal).Invoke(null, args);
    string Key(Component component) => (string)Call("Key", component);
    string Signature(string key = "") => (string)Call("Signature", go, key);
    JObject Read(string key = "", int page = 0, int fields = 0) =>
        (JObject)Call("Read", go, new JObject { ["page"]=page, ["key"]=key, ["propertyPage"]=fields });

    void Refused(Action action)
    {
        var exception = Assert.Throws<TargetInvocationException>(() => action());
        Assert.That(exception.InnerException.GetType().Name, Is.EqualTo("CliException"));
    }

    [Test]
    public void ComponentPagesKeepDuplicateTypesInOrderAndDoNotRunTheCustomInspector()
    {
        var boxes = Enumerable.Range(0, 9).Select(_ => go.AddComponent<BoxCollider>()).ToArray();
        boxes[0].enabled = false;
        boxes[7].hideFlags = HideFlags.HideInInspector;
        var camera = go.AddComponent<Camera>();
        var before = go.GetComponents<Component>();
        var undo = Undo.GetCurrentGroup();
        var wasDirty = preview.isDirty;
        var first = Read();
        var last = Read(page: 1);
        Assert.That((int)first["count"], Is.EqualTo(before.Length));
        Assert.That((int)first["pages"], Is.EqualTo(2));
        Assert.That((int)last["page"], Is.EqualTo(1));
        Assert.That((string)first["signature"], Is.EqualTo((string)last["signature"]));
        Assert.That((string)first["signature"], Is.EqualTo(Signature()));
        var rows = first["components"].Concat(last["components"]).ToArray();
        Assert.That(first["components"].Count(), Is.EqualTo(8));
        CollectionAssert.AreEqual(before.Select(Key).ToArray(), rows.Select(r => (string)r["key"]).ToArray());
        Assert.That(rows.Select(r => (string)r["key"]).Distinct().Count(), Is.EqualTo(rows.Length));
        Assert.That((bool)rows[0]["removable"], Is.False);
        Assert.That(rows[0]["enabled"].Type, Is.EqualTo(JTokenType.Null));
        Assert.That((bool)rows[1]["enabled"], Is.False);
        Assert.That((bool)rows[8]["hidden"], Is.True);
        Assert.That((bool)rows[8]["removable"], Is.False);
        Assert.That((bool)rows[8]["toggleable"], Is.False);
        Assert.That(first["detail"], Is.Null);
        Refused(() => Read(Key(boxes[7])));
        Refused(() => Read(page: -1));
        Refused(() => Read(page: 2));
        // URP may add data to a camera when Unity creates its native Inspector.
        // Reading the serialized representation must never trigger that path.
        var detail = Read(Key(camera), 1);
        Assert.That((string)detail["detail"]["key"], Is.EqualTo(Key(camera)));
        CollectionAssert.AreEqual(before, go.GetComponents<Component>());
        Assert.That(Undo.GetCurrentGroup(), Is.EqualTo(undo));
        Assert.That(preview.isDirty, Is.EqualTo(wasDirty));
    }

    [Test]
    public void AllPropertyPagesShareOneSignatureAndOffPageChangesInvalidateIt()
    {
        var camera = go.AddComponent<Camera>();
        var key = Key(camera);
        var first = Read(key);
        var signature = (string)first["signature"];
        Assert.That(signature, Is.EqualTo(Signature(key)));
        Assert.That(signature.Length, Is.EqualTo(64));
        int pages = (int)first["detail"]["pages"];
        Assert.That(pages, Is.GreaterThan(1));
        var seen = new HashSet<string>();
        for (int i = 0; i < pages; ++i)
        {
            var response = Read(key, fields: i);
            Assert.That((string)response["signature"], Is.EqualTo(signature));
            var fields = (JArray)response["detail"]["properties"];
            Assert.That(fields.Count, Is.InRange(1, 12));
            foreach (var field in fields)
                Assert.That(seen.Add((string)field["path"]), Is.True);
        }
        Refused(() => Read(key, fields: pages));
        camera.nearClipPlane = 0.87f;
        Assert.That((string)Read(key, fields: pages - 1)["signature"], Is.Not.EqualTo(signature));
    }

    [Test]
    public void MembershipAndEnabledStateAreCheckedEvenForIdenticalComponentTypes()
    {
        var a = go.AddComponent<BoxCollider>();
        var b = go.AddComponent<BoxCollider>();
        var key = Key(b);
        var membership = Signature();
        var signature = Signature(key);
        Assert.That(Call("Resolve", go, key), Is.EqualTo(b));
        a.enabled = false;
        Assert.That(Signature(), Is.Not.EqualTo(membership));
        Assert.That(Signature(key), Is.Not.EqualTo(signature));
        var changed = Signature(key);
        b.size = Vector3.one * 1.000001f;
        Assert.That(Signature(key), Is.Not.EqualTo(changed));
        var before = Signature();
        UnityEngine.Object.DestroyImmediate(b);
        go.AddComponent<BoxCollider>();
        Assert.That(Signature(), Is.Not.EqualTo(before));
        Refused(() => Call("Resolve", go, key));
        Refused(() => Read(key));
    }

    [Test]
    public void MissingSlotCarriesNoEditIdentityOrToggle()
    {
        // Model the null slot returned by GetComponents for a missing script.
        // Never create a broken script or write a scene file in the test lab.
        var row = (JObject)Call("Row", null, 5, null);
        Assert.That((bool)row["missing"], Is.True);
        Assert.That((bool)row["removable"], Is.False);
        Assert.That(row["enabled"].Type, Is.EqualTo(JTokenType.Null));
        Assert.That((string)row["reason"], Is.Not.Empty);
        Refused(() => Call("Resolve", go, (string)row["key"]));
    }

    [Test]
    public void TypedValuesAreExactAndCollectionsAndHiddenChildrenStayReadOnly()
    {
        var sample = ScriptableObject.CreateInstance<Fields>();
        try
        {
            sample.link = go;
            using (var so = new SerializedObject(sample))
            {
                JObject Field(string path) => (JObject)Call("Property", so.FindProperty(path));
                bool Visible(string path) => (bool)Call("Visible", so, path);
                foreach (var entry in new Dictionary<string, string> {
                    ["enabledForTest"]="bool", ["count"]="int", ["strength"]="float",
                    ["title"]="string", ["shadows"]="enum", ["uv"]="vector2",
                    ["offset"]="vector3", ["data"]="vector4", ["tint"]="color",
                    ["settings.samples"]="int" })
                {
                    Assert.That(Visible(entry.Key), Is.True, entry.Key);
                    var field = Field(entry.Key);
                    Assert.That((string)field["kind"], Is.EqualTo(entry.Value), entry.Key);
                    Assert.That((bool)field["editable"], Is.True, entry.Key);
                    Assert.That((string)field["path"], Is.EqualTo(entry.Key));
                }
                Assert.That((int)Field("count")["value"], Is.EqualTo(-3));
                Assert.That((double)Field("strength")["value"], Is.EqualTo(2.25));
                Assert.That((double)Field("tint")["value"][3], Is.EqualTo(0.125));
                Assert.That((int)Field("settings.samples")["depth"], Is.EqualTo(1));
                var mode = Field("shadows");
                int index = (int)mode["value"];
                Assert.That((string)mode["options"][index], Is.EqualTo("Soft"));
                foreach (var path in new[] { "big", "longText", "entries", "link", "m_Script" })
                {
                    var field = Field(path);
                    Assert.That((bool)field["editable"], Is.False, path);
                    Assert.That((string)field["reason"], Is.Not.Empty, path);
                }
                Assert.That((string)Field("entries")["kind"], Is.EqualTo("array"));
                Assert.That((string)Field("link")["kind"], Is.EqualTo("reference"));
                Assert.That(Visible("entries.Array.data[0]"), Is.False);
                Assert.That(Visible("hidden"), Is.False);
                Assert.That(Visible("offset.x"), Is.False);
                Assert.That(Visible("settings.missing"), Is.False);
                Assert.That(so.hasModifiedProperties, Is.False);
            }
        }
        finally { UnityEngine.Object.DestroyImmediate(sample); }
    }

    public class DisplayFields : ScriptableObject
    {
        public Vector2Int tile = new Vector2Int(-7, 19);
        public Vector3Int cell = new Vector3Int(int.MinValue, 0, int.MaxValue);
        public Quaternion facing = new Quaternion(-.5f, .5f, -.5f, .5f);
        public Rect viewport = new Rect(-.25f, .5f, .75f, 1f);
        public RectInt pixels = new RectInt(-16, 8, 1920, 1080);
        public Bounds volume = new Bounds(new Vector3(1, 2, 3), new Vector3(4, 6, 8));
        public BoundsInt grid = new BoundsInt(new Vector3Int(-5, 6, 7), new Vector3Int(1, 3, 5));
        public LayerMask mixed = int.MinValue | 1;
        public LayerMask all = -1;
        public LayerMask none = 0;
        public Vector2Int[] offsets = { new Vector2Int(-8, 4) };
    }

    [Test]
    public void IntegerGeometryRotationAndLayerMasksAddReadOnlyPagePreviewsWithoutChangingTheirWireTypes()
    {
        var sample = ScriptableObject.CreateInstance<DisplayFields>();
        try
        {
            var group = Undo.GetCurrentGroup();
            using var so = new SerializedObject(sample);
            var rows = Pages(so, false);
            void Check(string path, string type, params double[] expected)
            {
                var row = rows[path];
                Assert.That((string)row["kind"], Is.EqualTo("summary"), path);
                Assert.That((string)row["value"], Is.EqualTo(type), path);
                Assert.That((bool)row["editable"], Is.False, path);
                Assert.That((string)row["reason"], Is.Not.Empty, path);
                Assert.That(row["displayValues"].Select(n => (double)n).ToArray(), Is.EqualTo(expected), path);
            }
            Check("tile", "Vector2Int", -7, 19);
            Check("cell", "Vector3Int", int.MinValue, 0, int.MaxValue);
            Check("facing", "Quaternion", -.5, .5, -.5, .5);
            Check("viewport", "Rect", -.25, .5, .75, 1);
            Check("pixels", "RectInt", -16, 8, 1920, 1080);
            Check("volume", "Bounds", 1, 2, 3, 4, 6, 8);
            Check("grid", "BoundsInt", -5, 6, 7, 1, 3, 5);
            Check("mixed", "LayerMask", int.MinValue | 1);
            Check("all", "LayerMask", -1);
            Check("none", "LayerMask", 0);
            CollectionAssert.AreEqual(new[] { LayerMask.LayerToName(0) ?? "", LayerMask.LayerToName(31) ?? "" },
                rows["mixed"]["layerNames"].Select(n => (string)n).ToArray());
            Assert.That(rows["all"]["layerNames"], Is.Null);
            Assert.That(rows["none"]["layerNames"], Is.Null);
            var nested = Browse(so, BrowseRoute(so, "offsets"))["properties"].Single();
            Assert.That((bool)nested["editable"], Is.False);
            CollectionAssert.AreEqual(new[] { -8, 4 }, nested["displayValues"].Select(n => (int)n).ToArray());
            Assert.That(so.hasModifiedProperties, Is.False);
            Assert.That(Undo.GetCurrentGroup(), Is.EqualTo(group));
        }
        finally { UnityEngine.Object.DestroyImmediate(sample); }
    }

#if UNITY_6000_5_OR_NEWER
    public class GradientFields : ScriptableObject
    {
        public Gradient sky = new Gradient();
        public Gradient[] accents = { new Gradient() };
    }

    [TestCase(GradientMode.Blend)]
    [TestCase(GradientMode.Fixed)]
    [TestCase(GradientMode.PerceptualBlend)]
    public void GradientStopsAndSamplesFollowSerializedUnityEvaluationWithoutEditing(GradientMode mode)
    {
        var sample = ScriptableObject.CreateInstance<GradientFields>();
        try
        {
            sample.sky.SetKeys(new[] {
                new GradientColorKey(new Color(.125f, .25f, .75f), 0f),
                new GradientColorKey(new Color(1.5f, .6f, .1f), .375f),
                new GradientColorKey(Color.red, 1f)
            }, new[] { new GradientAlphaKey(.25f, 0f), new GradientAlphaKey(.75f, 1f) });
            sample.sky.mode = mode;
            using var so = new SerializedObject(sample);
            using var p = so.FindProperty("sky");
            var original = p.contentHash;
            int undo = Undo.GetCurrentGroup();
            var row = Pages(so, false)["sky"];
            Assert.That((string)row["kind"], Is.EqualTo("summary"));
            Assert.That((string)row["value"], Is.EqualTo("Gradient"));
            Assert.That((bool)row["editable"], Is.False);
            Assert.That(row["numberEdit"], Is.Null);
            Assert.That(row["coordinateEdit"], Is.Null);
            var info = row["gradientPreview"];
            var real = p.gradientValue;
            Assert.That((int)info["version"], Is.EqualTo(1));
            Assert.That((string)info["mode"], Is.EqualTo(mode.ToString()));
            Assert.That((string)info["space"], Is.EqualTo(real.colorSpace.ToString()));
            var colors = real.colorKeys;
            Assert.That(info["colorKeys"].Count(), Is.EqualTo(3));
            Assert.That((float)info["colorKeys"][1][1], Is.GreaterThan(1f));
            for (int i = 0; i < colors.Length; i++)
                CollectionAssert.AreEqual(new[] { colors[i].time, colors[i].color.r, colors[i].color.g, colors[i].color.b },
                    info["colorKeys"][i].Select(x => (float)x).ToArray());
            var alphas = real.alphaKeys;
            Assert.That(info["alphaKeys"].Count(), Is.EqualTo(2));
            for (int i = 0; i < alphas.Length; i++)
                CollectionAssert.AreEqual(new[] { alphas[i].time, alphas[i].alpha },
                    info["alphaKeys"][i].Select(x => (float)x).ToArray());
            Assert.That(info["samples"].Count(), Is.EqualTo(17));
            for (int i = 0; i <= 16; i++)
            {
                var c = real.Evaluate(i / 16f);
                CollectionAssert.AreEqual(new[] { c.r, c.g, c.b, c.a },
                    info["samples"][i].Select(x => (float)x).ToArray());
            }
            var nested = Browse(so, BrowseRoute(so, "accents"))["properties"].Single();
            Assert.That((bool)nested["editable"], Is.False);
            Assert.That(nested["gradientPreview"]["samples"].Count(), Is.EqualTo(17));
            Assert.That(nested["gradientPreview"]["colorKeys"].Count(), Is.EqualTo(2));
            Assert.That(so.hasModifiedProperties, Is.False);
            Assert.That(p.contentHash, Is.EqualTo(original));
            Assert.That(Undo.GetCurrentGroup(), Is.EqualTo(undo));
        }
        finally { UnityEngine.Object.DestroyImmediate(sample); }
    }
#endif

#if UNITY_6000_0_OR_NEWER
    public class RenderingMaskFields : ScriptableObject
    {
        public RenderingLayerMask effects = 0x80000001u;
        public RenderingLayerMask[] lights = { 0u, uint.MaxValue };
        public LayerMask ordinary = 1;
        public uint m_RenderingLayerMask = 7u;
    }

    static void CheckRenderingMask(JToken row, uint expected)
    {
        Assert.That((string)row["kind"], Is.EqualTo("summary"));
        Assert.That((bool)row["editable"], Is.False);
        Assert.That(row["layerMaskEdit"], Is.Null);
        Assert.That(row["layerTable"], Is.Null);
        Assert.That(row["displayValues"], Is.Null);
        Assert.That(row["numberEdit"], Is.Null);
        var data = row["renderingMaskPreview"];
        Assert.That((int)data["version"], Is.EqualTo(1));
        Assert.That((uint)data["mask"], Is.EqualTo(expected));
        var slots = data["slots"];
        Assert.That(slots.Count(), Is.EqualTo(32));
        string[] names = RenderingLayerMask.GetDefinedRenderingLayerNames();
        int[] values = RenderingLayerMask.GetDefinedRenderingLayerValues();
        for (int i = 0; i < 32; i++)
        {
            int slot = Array.IndexOf(values, 1 << i);
            Assert.That((string)slots[i], Is.EqualTo(slot < 0 ? "" : names[slot]));
        }
    }

    [Test]
    public void RenderingLayerMasksUseUnsignedBitsAndTheRenderingTableEvenInCollections()
    {
        var sample = ScriptableObject.CreateInstance<RenderingMaskFields>();
        try
        {
            using var so = new SerializedObject(sample);
            using var p = so.FindProperty("effects");
            var original = p.contentHash;
            int undo = Undo.GetCurrentGroup();
            var rows = Pages(so, false);
            Assert.That(p.propertyType, Is.EqualTo(SerializedPropertyType.RenderingLayerMask));
            CheckRenderingMask(rows["effects"], 0x80000001u);
            var nested = Browse(so, BrowseRoute(so, "lights"))["properties"];
            CheckRenderingMask(nested[0], 0u);
            CheckRenderingMask(nested[1], uint.MaxValue);
            Assert.That(rows["ordinary"]["renderingMaskPreview"], Is.Null);
            Assert.That(rows["m_RenderingLayerMask"]["renderingMaskPreview"], Is.Null);
            Assert.That(so.hasModifiedProperties, Is.False);
            Assert.That(p.contentHash, Is.EqualTo(original));
            Assert.That(Undo.GetCurrentGroup(), Is.EqualTo(undo));
        }
        finally { UnityEngine.Object.DestroyImmediate(sample); }
    }

    [Test]
    public void NativeMeshRendererReportsItsActualRenderingMaskWithoutChangingTheComponent()
    {
        var renderer = go.AddComponent<MeshRenderer>();
        var key = Key(renderer);
        string signature = Signature(key);
        bool wasDirty = preview.isDirty;
        int undo = Undo.GetCurrentGroup();
        using var so = new SerializedObject(renderer);
        using var p = so.FindProperty("m_RenderingLayerMask");
        Assert.That(p, Is.Not.Null);
        Assert.That(p.uintValue, Is.EqualTo(renderer.renderingLayerMask));
        var field = (JObject)Call("Property", p);
        CheckRenderingMask(field, renderer.renderingLayerMask);
        Assert.That(so.hasModifiedProperties, Is.False);
        Assert.That(Signature(key), Is.EqualTo(signature));
        Assert.That(preview.isDirty, Is.EqualTo(wasDirty));
        Assert.That(Undo.GetCurrentGroup(), Is.EqualTo(undo));
    }
#endif

    public class CurveFields : ScriptableObject
    {
        public AnimationCurve trajectory = new AnimationCurve();
        public AnimationCurve[] channels = { new AnimationCurve(new Keyframe(-2f, 4f)) };
    }

    [Test]
    public void WeightedCurveKeepsNativeSamplesAndExactKeysWithoutAnEdit()
    {
        var sample = ScriptableObject.CreateInstance<CurveFields>();
        try
        {
            sample.trajectory = new AnimationCurve(
                new Keyframe(-1f, 2f, 0f, 3f) { outWeight = .25f, weightedMode = WeightedMode.Out },
                new Keyframe(.25f, -1f, -2f, 0f) { inWeight = .5f, weightedMode = WeightedMode.In },
                new Keyframe(3f, 8f, 0f, 0f))
                { preWrapMode = WrapMode.Loop, postWrapMode = WrapMode.PingPong };
            using var so = new SerializedObject(sample);
            using var p = so.FindProperty("trajectory");
            var original = p.contentHash;
            int undo = Undo.GetCurrentGroup();
            var row = Pages(so, false)["trajectory"];
            Assert.That((string)row["kind"], Is.EqualTo("summary"));
            Assert.That((string)row["value"], Is.EqualTo("AnimationCurve"));
            Assert.That((bool)row["editable"], Is.False);
            Assert.That(row["coordinateEdit"], Is.Null);
            Assert.That(row["numberEdit"], Is.Null);
            var info = row["curvePreview"];
            Assert.That((int)info["version"], Is.EqualTo(1));
            Assert.That((int)info["count"], Is.EqualTo(3));
            Assert.That((string)info["pre"], Is.EqualTo("Loop"));
            Assert.That((string)info["post"], Is.EqualTo("PingPong"));
            var real = p.animationCurveValue;
            var keys = info["keys"];
            Assert.That(keys.Count(), Is.EqualTo(real.length));
            for (int i = 0; i < real.length; i++)
            {
                var native = real[i];
                Assert.That((float)keys[i]["t"], Is.EqualTo(native.time));
                Assert.That((float)keys[i]["value"], Is.EqualTo(native.value));
                Assert.That((float)keys[i]["in"], Is.EqualTo(native.inTangent));
                Assert.That((float)keys[i]["out"], Is.EqualTo(native.outTangent));
            }
            Assert.That((float)keys[0]["outWeight"], Is.EqualTo(.25f));
            Assert.That((float)keys[1]["inWeight"], Is.EqualTo(.5f));
            Assert.That(keys[1]["outWeight"], Is.Null);
            Assert.That(info["samples"].Count(), Is.EqualTo(33));
            for (int i = 0; i <= 32; i++)
            {
                float time = -1f + i / 8f;
                Assert.That((float)info["samples"][i][0], Is.EqualTo(time));
                Assert.That((float)info["samples"][i][1], Is.EqualTo(real.Evaluate(time)));
            }
            Assert.That(so.hasModifiedProperties, Is.False);
            Assert.That(p.contentHash, Is.EqualTo(original));
            Assert.That(Undo.GetCurrentGroup(), Is.EqualTo(undo));
        }
        finally { UnityEngine.Object.DestroyImmediate(sample); }
    }

    [Test]
    public void EmptyAndOversizedCurvesReportOnlyCountsWhileNestedSingletonShowsItsKey()
    {
        var sample = ScriptableObject.CreateInstance<CurveFields>();
        try
        {
            using (var so = new SerializedObject(sample))
            {
                var empty = Pages(so, false)["trajectory"]["curvePreview"];
                Assert.That((int)empty["count"], Is.Zero);
                Assert.That(empty["keys"], Is.Null);
                Assert.That(empty["samples"], Is.Null);
                var child = Browse(so, BrowseRoute(so, "channels"))["properties"].Single();
                Assert.That((bool)child["editable"], Is.False);
                var nested = child["curvePreview"];
                Assert.That((int)nested["count"], Is.EqualTo(1));
                Assert.That(nested["keys"].Count(), Is.EqualTo(1));
                CollectionAssert.AreEqual(new[] { -2f, 4f }, nested["samples"].Single().Select(x => (float)x).ToArray());
                Assert.That(so.hasModifiedProperties, Is.False);
            }
            sample.trajectory = new AnimationCurve(Enumerable.Range(0, 33).Select(i => new Keyframe(i, i)).ToArray());
            using var oversized = new SerializedObject(sample);
            var row = Pages(oversized, false)["trajectory"];
            Assert.That((bool)row["editable"], Is.False);
            var large = row["curvePreview"];
            Assert.That((int)large["count"], Is.EqualTo(33));
            Assert.That(large["keys"], Is.Null);
            Assert.That(large["samples"], Is.Null);
        }
        finally { UnityEngine.Object.DestroyImmediate(sample); }
    }

    [Test]
    public void SteppedCurveUsesARealDiscontinuityAndFiniteSamples()
    {
        var sample = ScriptableObject.CreateInstance<CurveFields>();
        try
        {
            sample.trajectory = new AnimationCurve(new Keyframe(0f, 1f, 0f, float.PositiveInfinity),
                new Keyframe(2f, 4f, float.PositiveInfinity, 0f));
            using var so = new SerializedObject(sample);
            var row = Pages(so, false)["trajectory"];
            Assert.That((bool)row["editable"], Is.False);
            var data = row["curvePreview"];
            Assert.That((string)data["keys"][0]["out"], Is.EqualTo("step"));
            Assert.That((string)data["keys"][1]["in"], Is.EqualTo("step"));
            Assert.That((float)data["samples"][31][1], Is.EqualTo(1f));
            Assert.That((float)data["samples"][32][1], Is.EqualTo(4f));
            Assert.That(so.hasModifiedProperties, Is.False);
        }
        finally { UnityEngine.Object.DestroyImmediate(sample); }
    }

    Dictionary<string, JToken> Pages(SerializedObject so, bool truncated)
    {
        JObject At(int page) => (JObject)Call("Detail", so, "test-key", page);
        var first = At(0);
        int pages = (int)first["pages"];
        Assert.That(pages, Is.InRange(1, 80));
        var rows = new Dictionary<string, JToken>();
        for (int i = 0; i < pages; i++)
        {
            var detail = i == 0 ? first : At(i);
            Assert.That((int)detail["page"], Is.EqualTo(i));
            Assert.That((int)detail["pages"], Is.EqualTo(pages));
            Assert.That((bool)detail["truncated"], Is.EqualTo(truncated));
            Assert.That(string.IsNullOrEmpty((string)detail["reason"]), Is.EqualTo(!truncated));
            if (i + 1 < pages)
            {
                Assert.That((int)detail["nextPage"], Is.EqualTo(i + 1));
                Assert.That(detail["properties"].Count(), Is.EqualTo(12));
            }
            else
            {
                Assert.That(detail["nextPage"].Type, Is.EqualTo(JTokenType.Null));
                Assert.That(detail["properties"].Count(), Is.InRange(1, 12));
            }
            foreach (var row in detail["properties"]) rows.Add((string)row["path"], row);
        }
        Refused(() => At(pages));
        Refused(() => At(int.MaxValue));
        Assert.That(so.hasModifiedProperties, Is.False);
        return rows;
    }

    JObject BrowseRoute(SerializedObject so, string path, string signature = "test-revision")
    {
        for (int page = 0; ; page++)
        {
            var detail = (JObject)Call("Detail", so, "test-key", page);
            var rows = (JArray)detail["properties"];
            for (int i = 0; i < rows.Count; i++)
            {
                if ((string)rows[i]["path"] != path) continue;
                Assert.That((bool?)rows[i]["browseChildren"], Is.True, path);
                return new JObject { ["signature"]=signature, ["sourcePage"]=page, ["index"]=i, ["trail"]=new JArray() };
            }
            if (page + 1 >= (int)detail["pages"]) throw new AssertionException("No visible row for " + path);
        }
    }

    JObject Browse(SerializedObject so, JObject route, int page = 0) =>
        (JObject)Call("NestedDetail", so, "test-key", "test-revision", route, page);

    [Test]
    public void CollectionBrowserReachesLastItemAfterExhaustedInlineBudgetWithoutAuthorizingWrites()
    {
        var sample = ScriptableObject.CreateInstance<ManyCollections>();
        try
        {
            sample.overflow = Enumerable.Range(0, 4096).ToArray();
            using var so = new SerializedObject(sample);
            var route = BrowseRoute(so, "overflow");
            Assert.That((int)route["sourcePage"], Is.GreaterThan(0));
            var first = Browse(so, route);
            Assert.That((int)first["pages"], Is.EqualTo(342));
            Assert.That((int)first["elementCount"], Is.EqualTo(4096));
            Assert.That(first["properties"].Count(), Is.EqualTo(12));
            Assert.That((int)first["nextPage"], Is.EqualTo(1));
            var last = Browse(so, route, 341);
            Assert.That(last["properties"].Count(), Is.EqualTo(4));
            Assert.That(last["nextPage"].Type, Is.EqualTo(JTokenType.Null));
            Assert.That(JToken.DeepEquals(route, last["nested"]), Is.True);
            var item = last["properties"].Last;
            Assert.That((int)item["value"], Is.EqualTo(4095));
            Assert.That((string)item["path"], Is.EqualTo("overflow.Array.data[4095]"));
            Assert.That((bool)item["editable"], Is.False);
            Assert.That((bool)Call("Visible", so, (string)item["path"]), Is.False);
            Refused(() => Browse(so, route, 342));
            Refused(() => Browse(so, route, int.MaxValue));
            Refused(() => Browse(so, route, -1));
            Assert.That(so.hasModifiedProperties, Is.False);
        }
        finally { UnityEngine.Object.DestroyImmediate(sample); }
    }

    [Test]
    public void ChildPagesFollowVisibleOrdinalsAndKeepManagedFieldsReadOnly()
    {
        var sample = ScriptableObject.CreateInstance<CollectionFields>();
        try
        {
            sample.cues = Enumerable.Range(0, 51).Select(_ => new Cue()).ToList();
            sample.cues[50].settings.samples = 957;
            using var so = new SerializedObject(sample);
            var route = BrowseRoute(so, "cues");
            var tail = Browse(so, route, 4);
            Assert.That((bool)tail["properties"][2]["browseChildren"], Is.True);
            route["trail"] = new JArray(50);
            var group = Browse(so, route);
            Assert.That((string)group["parentPath"], Is.EqualTo("cues.Array.data[50]"));
            var fields = (JArray)group["properties"];
            CollectionAssert.AreEqual(new[] { "cues.Array.data[50].settings", "cues.Array.data[50].levels" },
                fields.Select(field => (string)field["path"]));
            Assert.That(fields.All(field => (bool)field["browseChildren"] && !(bool)field["editable"]), Is.True);
            route["trail"] = new JArray(50, 0);
            var samples = Browse(so, route)["properties"].Single();
            Assert.That((int)samples["value"], Is.EqualTo(957));
            Assert.That((bool)samples["editable"], Is.False);
            route["trail"] = new JArray(50, 1);
            Assert.That((double)Browse(so, route)["properties"][1]["value"], Is.EqualTo(0.75));
            foreach (var invalid in new[] { new JArray(51), new JArray(50, 2), new JArray(50, 0, 0),
                new JArray(-1), new JArray(int.MaxValue), new JArray("50"), new JArray(0.0), new JArray(Enumerable.Repeat(0, 12)) })
            {
                route["trail"] = invalid;
                Refused(() => Browse(so, route));
            }
            var rows = Pages(so, true);
            Assert.That((bool?)rows["managed"]["browseChildren"], Is.True);
            Assert.That((bool)rows["managed"]["editable"], Is.False);
            var managed = BrowseRoute(so, "managed");
            var managedChildren = Browse(so, managed)["properties"];
            CollectionAssert.AreEqual(new[] { "managed.settings", "managed.levels" },
                managedChildren.Select(field => (string)field["path"]));
            Assert.That(managedChildren.All(field => !(bool)field["editable"]), Is.True);
            managed["trail"] = new JArray(0);
            var managedSamples = Browse(so, managed)["properties"].Single();
            Assert.That((string)managedSamples["path"], Is.EqualTo("managed.settings.samples"));
            Assert.That((int)managedSamples["value"], Is.EqualTo(sample.managed.settings.samples));
            Assert.That((bool)managedSamples["editable"], Is.False);
            Assert.That((bool)Call("Visible", so, "managed.settings.samples"), Is.False);
            Assert.That(rows["empty"]["browseChildren"], Is.Null);
            Assert.That(rows.Keys.Any(path => path.EndsWith(".hidden", StringComparison.Ordinal)), Is.False);
            Assert.That(so.hasModifiedProperties, Is.False);
        }
        finally { UnityEngine.Object.DestroyImmediate(sample); }
    }

    [Test]
    public void FieldFinderUsesExactVisibleOrdinalsAndNeverTurnsPreviewValuesIntoEdits()
    {
        for (int i = 0; i < 8; i++) go.AddComponent<BoxCollider>();
        var renderer = go.AddComponent<MeshRenderer>();
        renderer.sharedMaterials = new Material[40];
        string key = Key(renderer);
        var before = Read(key, 1);
        int undo = Undo.GetCurrentGroup();
        bool wasDirty = preview.isDirty;
        Assert.That((int)before["detail"]["fieldFindVersion"], Is.EqualTo(1));
        JObject Find(string query, int hit = 0)
        {
            var request = new JObject { ["query"]=query, ["hit"]=hit, ["signature"]=before["signature"] };
            var result = (JObject)Call("Read", go, new JObject {
                ["page"]=1, ["propertyPage"]=0, ["key"]=key, ["fieldFind"]=request
            });
            Assert.That(JToken.DeepEquals(result["detail"]["fieldFind"]["request"], request), Is.True);
            Assert.That((string)result["signature"], Is.EqualTo((string)before["signature"]));
            return (JObject)result["detail"];
        }
        var match = Find("m_MATERIALS.Array.data[", 18);
        Assert.That((int)match["fieldFind"]["count"], Is.EqualTo(24));
        Assert.That((int)match["page"], Is.GreaterThan(0));
        int index = (int)match["fieldFind"]["index"];
        var field = match["properties"][index];
        Assert.That((string)field["path"], Is.EqualTo("m_Materials.Array.data[18]"));
        Assert.That((bool)field["editable"], Is.False);
        var ordinary = Read(key, 1, (int)match["page"])["detail"];
        Assert.That(JToken.DeepEquals(ordinary["properties"], match["properties"]), Is.True);
        var byLabel = Find((string)field["label"]);
        Assert.That((string)byLabel["properties"][(int)byLabel["fieldFind"]["index"]]["path"],
            Is.EqualTo("m_Materials.Array.data[18]"));
        // These addresses exist in the object, but they are not visible rows.
        foreach (string query in new[] { "m_Materials.Array.data[39]", "m_GameObject" })
        {
            var empty = Find(query);
            Assert.That((int)empty["fieldFind"]["count"], Is.Zero);
            Assert.That(empty["fieldFind"]["index"].Type, Is.EqualTo(JTokenType.Null));
            Assert.That((int)empty["page"], Is.Zero);
        }
        Refused(() => Find("m_Materials.Array.data[", 24));
        Assert.That(preview.isDirty, Is.EqualTo(wasDirty));
        Assert.That(Undo.GetCurrentGroup(), Is.EqualTo(undo));
    }

    [Test]
    public void FieldFinderRejectsStaleOrInjectedRoutesBeforeAnyWriteOrUndoGroup()
    {
        var box = go.AddComponent<BoxCollider>();
        string key = Key(box);
        var find = new JObject { ["query"]="center", ["hit"]=0, ["signature"]=Signature(key) };
        var request = new JObject { ["key"]=key, ["page"]=0, ["propertyPage"]=0, ["fieldFind"]=find };
        void Check(JObject args) => Call("Read", go, args);
        int undo = Undo.GetCurrentGroup();
        var wasDirty = preview.isDirty;
        Check(request);
        foreach (string name in new[] { "path", "owner", "value" })
        {
            var extra = (JObject)request.DeepClone();
            extra["fieldFind"][name] = "m_GameObject";
            Refused(() => Check(extra));
        }
        foreach (string name in new[] { "nested", "browse", "expectedSlots", "focusSlot" })
        {
            var mixed = (JObject)request.DeepClone();
            mixed[name] = new JObject();
            Refused(() => Check(mixed));
        }
        foreach (var change in new[] {
            new JObject { ["query"]="" }, new JObject { ["query"]=new string('x', 97) },
            new JObject { ["query"]="line\nbreak" }, new JObject { ["hit"]="0" },
            new JObject { ["hit"]=-1 }, new JObject { ["hit"]=960 }, new JObject { ["signature"]="stale" }
        })
        {
            var args = (JObject)request.DeepClone();
            ((JObject)args["fieldFind"]).Merge(change);
            Refused(() => Check(args));
        }
        var edit = inspector.Assembly.GetType("Studio.AgentBridge.EditorInspectorEdit", true);
        var toggle = (JObject)request.DeepClone();
        toggle["op"]="toggle";
        toggle["signature"]=find["signature"];
        toggle["value"]=false;
        Refused(() => edit.GetMethod("Apply", Internal).Invoke(null, new object[] { go, toggle }));
        Assert.That(box.enabled, Is.True);
        Assert.That(preview.isDirty, Is.EqualTo(wasDirty));
        Assert.That(Undo.GetCurrentGroup(), Is.EqualTo(undo));
        box.center = Vector3.left;
        Refused(() => Check(request));
        Assert.That(box.center, Is.EqualTo(Vector3.left));
    }

    [Test]
    public void AttachedCollectionReadsRejectMovedSlotsStaleContentsAndCallerPaths()
    {
        for (int i = 0; i < 8; i++) go.AddComponent<BoxCollider>();
        var renderer = go.AddComponent<MeshRenderer>();
        renderer.sharedMaterials = new Material[40];
        string key = Key(renderer);
        using var so = new SerializedObject(renderer);
        var route = BrowseRoute(so, "m_Materials", Signature(key));
        var args = new JObject { ["key"]=key, ["page"]=1, ["propertyPage"]=3, ["nested"]=route };
        JObject ReadRoute() => (JObject)Call("Read", go, args);
        int undo = Undo.GetCurrentGroup();
        bool before = preview.isDirty;
        var detail = ReadRoute()["detail"];
        Assert.That((int)detail["elementCount"], Is.EqualTo(40));
        Assert.That((string)detail["properties"].Last["path"], Is.EqualTo("m_Materials.Array.data[39]"));
        Assert.That(detail["properties"].All(r => !(bool)r["editable"] && r["targetId"] == null), Is.True);
        args["page"] = 0;
        Refused(() => ReadRoute());
        args["page"] = 1;
        args["nested"]["path"] = "m_GameObject";
        Refused(() => ReadRoute());
        ((JObject)args["nested"]).Remove("path");
        args["nested"]["index"] = "0";
        Refused(() => ReadRoute());
        args["nested"] = BrowseRoute(so, "m_Materials", Signature(key));
        Assert.That(preview.isDirty, Is.EqualTo(before));
        Assert.That(Undo.GetCurrentGroup(), Is.EqualTo(undo));
        renderer.sharedMaterials = new Material[41];
        Refused(() => ReadRoute());
    }

    [Test]
    public void InheritedPrivateFieldsAreVisibleWithoutAccessorsOrNestedEditControls()
    {
        var sample = ScriptableObject.CreateInstance<ScriptFields>();
        try
        {
            using var so = new SerializedObject(sample);
            var rows = Pages(so, false);
            Assert.That((int)rows["ordinary"]["value"], Is.EqualTo(28));
            Assert.That(rows.ContainsKey("inheritedSecret"), Is.False);
            Assert.That(rows.ContainsKey("getterCalls"), Is.False);
            Assert.That(rows.ContainsKey("CustomAccessor"), Is.False);
            Assert.That((bool)rows["inheritedSettings.samples"]["editable"], Is.True);
            var previewRow = Browse(so, BrowseRoute(so, "inheritedSettings"))["properties"].Single();
            Assert.That((string)previewRow["path"], Is.EqualTo("inheritedSettings.samples"));
            Assert.That((int)previewRow["value"], Is.EqualTo(42));
            Assert.That((bool)previewRow["editable"], Is.False);
            Assert.That(sample.getterCalls, Is.Zero);
            Assert.That(so.hasModifiedProperties, Is.False);
        }
        finally { UnityEngine.Object.DestroyImmediate(sample); }
    }

    static Type PierWalkType()
    {
        if (!File.Exists("Assets/PierWalk.cs")) Assert.Ignore("Requires the North Pier runtime fixture");
        var script = AssetDatabase.LoadAssetAtPath<MonoScript>("Assets/PierWalk.cs");
        Assert.That(script, Is.Not.Null);
        var type = script.GetClass();
        Assert.That(type?.FullName, Is.EqualTo("PierWalk"));
        Assert.That(typeof(MonoBehaviour).IsAssignableFrom(type), Is.True);
        return type;
    }

    [Test]
    public void InactiveCustomBehaviourShowsReadOnlyScriptIdentityWithoutRunningItsEditor()
    {
        var type = PierWalkType();
        go.SetActive(false);
        var behaviour = (MonoBehaviour)go.AddComponent(type);
        behaviour.enabled = false;
        int undo = Undo.GetCurrentGroup();
        bool before = preview.isDirty;
        var snapshot = Read(Key(behaviour));
        var card = snapshot["components"].Single(row => (string)row["key"] == Key(behaviour));
        Assert.That((string)card["type"], Is.EqualTo(type.FullName));
        Assert.That((bool)card["enabled"], Is.False);
        var fields = snapshot["detail"]["properties"];
        var field = fields.Single(row => (string)row["path"] == "m_Script");
        Assert.That((string)field["referenceStatus"], Is.EqualTo("asset"));
        Assert.That((string)field["value"], Does.Contain("PierWalk"));
        Assert.That((bool)field["editable"], Is.False);
        Assert.That(field["targetId"], Is.Null);
        Assert.That(fields.Any(row => (string)row["path"] == "RunId"), Is.False);
        Assert.That(go.activeSelf || behaviour.enabled, Is.False);
        Assert.That(preview.isDirty, Is.EqualTo(before));
        Assert.That(Undo.GetCurrentGroup(), Is.EqualTo(undo));
    }

    [Test]
    public void ProtectedValuesRemainReadableAndDoNotAdvertiseWrites()
    {
        var box = go.AddComponent<BoxCollider>();
        using var so = new SerializedObject(box);
        using var size = so.FindProperty("m_Size");
        Assert.That(size, Is.Not.Null);
        JObject Inspect() => (JObject)Call("Property", size);
        var original = Inspect();
        Assert.That((bool)original["editable"], Is.True);
        void Protected()
        {
            var row = Inspect();
            Assert.That((bool)row["editable"], Is.False);
            Assert.That((string)row["reason"], Is.Not.Empty);
            Assert.That(JToken.DeepEquals(row["value"], original["value"]), Is.True);
        }
        box.hideFlags |= HideFlags.DontSaveInEditor;
        Protected();
        box.hideFlags &= ~HideFlags.DontSaveInEditor;
        go.transform.hideFlags |= HideFlags.NotEditable;
        Protected();
        go.transform.hideFlags &= ~HideFlags.NotEditable;
        go.hideFlags |= HideFlags.HideInInspector;
        Protected();
        Assert.That(so.hasModifiedProperties, Is.False);
    }

    [Test]
    public void LargeCollectionsHaveBoundedReadOnlyWindowsAndRetainFollowingFields()
    {
        var sample = ScriptableObject.CreateInstance<CollectionFields>();
        try
        {
            sample.empty = Enumerable.Range(0, 4096).ToArray();
            using var so = new SerializedObject(sample);
            var rows = Pages(so, true);
            var header = rows["empty"];
            Assert.That((int)header["elementCount"], Is.EqualTo(4096));
            Assert.That((int)header["shown"], Is.EqualTo(24));
            Assert.That((int)header["remaining"], Is.EqualTo(4072));
            Assert.That((string)header["reason"], Does.Contain("4072"));
            var last = rows["empty.Array.data[23]"];
            Assert.That((int)last["value"], Is.EqualTo(23));
            Assert.That((string)last["label"], Does.Contain("[23]"));
            Assert.That(rows.ContainsKey("empty.Array.data[24]"), Is.False);
            Assert.That(rows.ContainsKey("empty.Array.size"), Is.False);
            Assert.That((int)rows["after"]["value"], Is.EqualTo(83));
            Assert.That((bool)rows["after"]["editable"], Is.True);
            Assert.That((bool)Call("Visible", so, "after"), Is.True);
            foreach (string path in new[] { "empty", "empty.Array.size", "empty.Array.data[0]", "empty.Array.data[4095]" })
            {
                Assert.That((bool)Call("Visible", so, path), Is.False, path);
                using var raw = so.FindProperty(path);
                Assert.That((bool)((JObject)Call("Property", raw))["editable"], Is.False, path);
            }
        }
        finally { UnityEngine.Object.DestroyImmediate(sample); }
    }

    [Test]
    public void ExhaustedPreviewBudgetDoesNotHideOrdinarySiblings()
    {
        var sample = ScriptableObject.CreateInstance<ManyCollections>();
        try
        {
            using var so = new SerializedObject(sample);
            var rows = Pages(so, true);
            Assert.That(rows.Keys.Count(path => path.Contains(".Array.data[")), Is.EqualTo(192));
            Assert.That((int)rows["overflow"]["shown"], Is.Zero);
            Assert.That((int)rows["overflow"]["remaining"], Is.EqualTo(6));
            Assert.That((bool)rows["after"]["editable"], Is.True);
            Assert.That((bool)Call("Visible", so, "after"), Is.True);
        }
        finally { UnityEngine.Object.DestroyImmediate(sample); }
    }

    [Test]
    public void NestedListsAndDeepCustomFieldsShowTypedValuesWithoutGrantingWrites()
    {
        var sample = ScriptableObject.CreateInstance<CollectionFields>();
        try
        {
            sample.cues[1].settings.samples = 73;
            using var so = new SerializedObject(sample);
            var rows = Pages(so, false);
            Assert.That((int)rows["empty"]["shown"], Is.Zero);
            Assert.That((int)rows["empty"]["remaining"], Is.Zero);
            Assert.That((int)rows["cues"]["shown"], Is.EqualTo(2));
            Assert.That((string)rows["labels.Array.data[1]"]["value"], Is.EqualTo("Lantern"));
            const string second = "cues.Array.data[1]";
            Assert.That((int)rows[second + ".settings.samples"]["value"], Is.EqualTo(73));
            Assert.That((string)rows[second + ".settings.samples"]["label"], Does.Contain("[1]"));
            Assert.That((double)rows[second + ".levels.Array.data[1]"]["value"], Is.EqualTo(0.75));
            Assert.That(rows.ContainsKey(second + ".hidden"), Is.False);
            Assert.That((string)rows["managed"]["value"], Does.Contain("Cue"));
            Assert.That((bool)rows["managed"]["editable"], Is.False);
            Assert.That(rows.Keys.Any(k => k.StartsWith("managed.", StringComparison.Ordinal)), Is.False);
            Assert.That((bool)Call("Visible", so, "managed.settings.samples"), Is.False);
            const string deep = "score.track.voice.cue.settings.samples";
            Assert.That((int)rows[deep]["value"], Is.EqualTo(42));
            foreach (var path in rows.Keys.Where(k => k.Contains(".Array.") || k == deep))
            {
                Assert.That((bool)rows[path]["editable"], Is.False, path);
                Assert.That((string)rows[path]["reason"], Is.Not.Empty, path);
                Assert.That((bool)Call("Visible", so, path), Is.False, path);
                using var raw = so.FindProperty(path);
                Assert.That((bool)((JObject)Call("Property", raw))["editable"], Is.False, path);
            }
        }
        finally { UnityEngine.Object.DestroyImmediate(sample); }
    }

    [Test]
    public void MissingProbeAnchorDoesNotResolveToAnEmptyFieldOrSameNamedPeer()
    {
        // Real serialized PPtr on a scratch component, not a mocked "missing"
        // flag. Only the temporary target is destroyed, never a project asset.
        const string path = "m_ProbeAnchor";
        go.AddComponent<MeshFilter>();
        var owner = go.AddComponent<MeshRenderer>();
        var target = new GameObject("Anchor");
        SceneManager.MoveGameObjectToScene(target, preview);
        var twin = new GameObject("Anchor");
        SceneManager.MoveGameObjectToScene(twin, preview);
        Assert.That(target.scene, Is.EqualTo(preview));
        Assert.That(EditorUtility.IsPersistent(target), Is.False);
        JToken Field() => PrefabPage(owner, path)["detail"]["properties"]
            .Single(row => (string)row["path"] == path);
        Assert.That((string)Field()["referenceStatus"], Is.EqualTo("empty"));
        owner.probeAnchor = target.transform;
        Assert.That((string)Field()["referenceStatus"], Is.EqualTo("unsaved"));
#if UNITY_6000_5_OR_NEWER
        var targetId = target.transform.GetEntityId();
#else
        var targetId = target.transform.GetInstanceID();
#endif
        UnityEngine.Object.DestroyImmediate(target);
        int group = Undo.GetCurrentGroup();
        bool wasDirty = preview.isDirty;
        var ownerKey = Key(owner);
        var signature = Signature(ownerKey);
        using var source = new SerializedObject(owner);
        using var link = source.FindProperty(path);
        Assert.That(link.objectReferenceValue == null, Is.True);
#if UNITY_6000_5_OR_NEWER
        Assert.That(link.objectReferenceEntityIdValue, Is.EqualTo(targetId));
#else
        Assert.That(link.objectReferenceInstanceIDValue, Is.EqualTo(targetId));
#endif
        var missing = Field();
        Assert.That((string)missing["kind"], Is.EqualTo("reference"));
        Assert.That((string)missing["referenceStatus"], Is.EqualTo("missing"));
        Assert.That((string)missing["value"], Is.EqualTo("Missing reference"));
        Assert.That((bool)missing["editable"], Is.False);
        Assert.That(missing["targetId"], Is.Null);
        Assert.That(missing["revert"], Is.Null);
        Assert.That(twin != null && owner.probeAnchor == null, Is.True);
        Assert.That(Signature(ownerKey), Is.EqualTo(signature));
        Assert.That(source.hasModifiedProperties, Is.False);
        Assert.That(Undo.GetCurrentGroup(), Is.EqualTo(group));
        Assert.That(preview.isDirty, Is.EqualTo(wasDirty));
        Assert.That(Selection.activeObject, Is.EqualTo(selection));
    }

    [Test]
    public void ReferencePreviewsOnlyOfferFindForSavedTargetsInTheSameScene()
    {
        var source = go.transform;
        var otherScene = EditorSceneManager.NewPreviewScene();
        try
        {
            var target = new GameObject("Twin");
            SceneManager.MoveGameObjectToScene(target, preview);
            var sibling = new GameObject("Twin");
            SceneManager.MoveGameObjectToScene(sibling, otherScene);
            var before = Undo.GetCurrentGroup();
            var wasDirty = preview.isDirty;

            void Fallback(UnityEngine.Object value, bool missing, string status)
            {
                var result = (JObject)Call("Reference", source, value, missing);
                Assert.That((string)result["status"], Is.EqualTo(status));
                Assert.That((string)result["reason"], Is.Not.Empty);
                Assert.That(result["id"], Is.Null);
                Assert.That(result.ToString(), Does.Not.Contain("Assets/"));
            }
            Fallback(null, false, "empty");
            Fallback(null, true, "missing");
            Fallback(source, false, "self");
            Fallback(target, false, "unsaved");
            Fallback(target.transform, false, "unsaved");
            Fallback(sibling, false, "external");
            Fallback(sibling.transform, false, "external");
            Assert.That(Undo.GetCurrentGroup(), Is.EqualTo(before));
            Assert.That(preview.isDirty, Is.EqualTo(wasDirty));
        }
        finally { EditorSceneManager.ClosePreviewScene(otherScene); }
    }

    GameObject PrefabInstance(out GameObject asset)
    {
        asset = null;
        if (!File.Exists("Assets/Editor/PierLab.cs") || !File.Exists("Assets/North Pier.unity"))
            Assert.Ignore("Requires the marked North Pier prefab fixture");
        asset = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Lantern.prefab");
        Assert.That(asset, Is.Not.Null);
        return (GameObject)PrefabUtility.InstantiatePrefab(asset, preview);
    }

    JObject PrefabPage(Component component, string path)
    {
        for (int page = 0; ; page++)
        {
            var panel = (JObject)Call("Read", component.gameObject,
                new JObject { ["key"]=Key(component), ["page"]=0, ["propertyPage"]=page });
            var detail = panel["detail"];
            if (detail["properties"].Any(row => (string)row["path"] == path)) return panel;
            if (page + 1 >= (int)detail["pages"]) throw new AssertionException("No visible row for " + path);
        }
    }

    [Test]
    public void PrefabInspectorSeparatesInheritedOverriddenAndInstanceAddedDataOnTheExactComponent()
    {
        var instance = PrefabInstance(out var asset);
        var light = instance.GetComponent<Light>();
        float original = asset.GetComponent<Light>().intensity;
        JToken Card(JObject panel, Component target) => panel["components"].Single(r => (string)r["key"] == Key(target));
        JToken Field(JObject panel, string name) => panel["detail"]["properties"].Single(r => (string)r["path"] == name);
        var inherited = PrefabPage(light, "m_Intensity");
        var inheritedCard = Card(inherited, light);
        Assert.That((string)inheritedCard["prefabOrigin"], Is.EqualTo("source"));
        Assert.That((string)Field(inherited, "m_Intensity")["prefabOrigin"], Is.EqualTo("inherited"));
        Assert.That((bool)inheritedCard["removable"], Is.False);
        Assert.That((string)inheritedCard["removeReason"], Does.Contain("prefab"));
        Assert.That((string)inheritedCard["toggleReason"], Is.Empty);
        light.intensity = original + 0.375f;
        PrefabUtility.RecordPrefabInstancePropertyModifications(light);
        var updated = PrefabPage(light, "m_Intensity");
        Assert.That((string)updated["signature"], Is.Not.EqualTo((string)inherited["signature"]));
        Assert.That((bool)Card(updated, light)["override"], Is.True);
        Assert.That((string)Card(updated, light)["prefabOrigin"], Is.EqualTo("source"));
        Assert.That((string)Field(updated, "m_Intensity")["prefabOrigin"], Is.EqualTo("override"));
        var added = instance.AddComponent<BoxCollider>();
        Assert.That(PrefabUtility.IsAddedComponentOverride(added), Is.True);
        int undo = Undo.GetCurrentGroup();
        bool dirtyBefore = preview.isDirty;
        var additions = PrefabPage(added, "m_Size");
        Assert.That((string)Card(additions, added)["prefabOrigin"], Is.EqualTo("addedComponent"));
        Assert.That((bool)Card(additions, added)["override"], Is.True);
        Assert.That((string)Field(additions, "m_Size")["prefabOrigin"], Is.EqualTo("instance"));
        Assert.That((string)Card(additions, light)["prefabOrigin"], Is.EqualTo("source"));
        Assert.That(Undo.GetCurrentGroup(), Is.EqualTo(undo));
        Assert.That(preview.isDirty, Is.EqualTo(dirtyBefore));
        Assert.That(asset.GetComponent<Light>().intensity, Is.EqualTo(original));
        Assert.That(asset.GetComponent<BoxCollider>(), Is.Null);
    }

    [Test]
    public void NestedPrefabMaterialRetainsUnityOverrideMetadataWithoutExposingASourceTarget()
    {
        var instance = PrefabInstance(out var asset);
        var renderer = instance.GetComponent<MeshRenderer>();
        var original = asset.GetComponent<MeshRenderer>().sharedMaterial;
        var oak = AssetDatabase.LoadAssetAtPath<Material>("Assets/Oak.mat");
        Assert.That(oak, Is.Not.Null);
        Assert.That(oak, Is.Not.EqualTo(original));
        JObject Inspect()
        {
            using var so = new SerializedObject(renderer);
            var signature = (string)Call("Signature", instance, Key(renderer));
            var route = BrowseRoute(so, "m_Materials", signature);
            var panel = (JObject)Call("Read", instance, new JObject { ["key"]=Key(renderer), ["nested"]=route });
            return (JObject)panel["detail"]["properties"].Single();
        }
        var before = Inspect();
        Assert.That((string)before["prefabOrigin"], Is.EqualTo("inherited"));
        renderer.sharedMaterial = oak;
        PrefabUtility.RecordPrefabInstancePropertyModifications(renderer);
        using var changed = new SerializedObject(renderer);
        using var slot = changed.FindProperty("m_Materials.Array.data[0]");
        Assert.That(slot.prefabOverride, Is.True);
        var after = Inspect();
        Assert.That((string)after["prefabOrigin"], Is.EqualTo("override"));
        Assert.That((bool)after["editable"], Is.False);
        Assert.That((string)after["value"], Does.Contain("Oak"));
        Assert.That(after["targetId"], Is.Null);
        Assert.That(after.ToString(), Does.Not.Contain("Assets/"));
        Assert.That(asset.GetComponent<MeshRenderer>().sharedMaterial, Is.EqualTo(original));
        Assert.That(changed.hasModifiedProperties, Is.False);
    }

    [Test]
    public void RootTransformDefaultOverridesAreMarkedSeparatelyFromOrdinaryOverrides()
    {
        var instance = PrefabInstance(out var asset);
        var original = asset.transform.localPosition;
        instance.transform.localPosition = new Vector3(3, 2, 1);
        PrefabUtility.RecordPrefabInstancePropertyModifications(instance.transform);
        using var so = new SerializedObject(instance.transform);
        using var position = so.FindProperty("m_LocalPosition.x");
        Assert.That(position.prefabOverride && position.isDefaultOverride, Is.True);
        var field = (JObject)Call("Property", position);
        Assert.That((bool)field["defaultOverride"], Is.True);
        var page = PrefabPage(instance.transform, "m_LocalPosition");
        var card = page["components"].Single(row => (string)row["key"] == Key(instance.transform));
        Assert.That((bool)card["override"], Is.False);
        Assert.That(asset.transform.localPosition, Is.EqualTo(original));
    }

    [Test]
    public void PrefabReferencesStayReadOnlyAndDoNotExposeAssetPaths()
    {
        if (!File.Exists("Assets/Editor/PierLab.cs") || !File.Exists("Assets/North Pier.unity"))
            Assert.Ignore("Requires the disposable North Pier prefab");
        var prefab = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Lantern.prefab");
        Assert.That(prefab, Is.Not.Null);
        var sample = ScriptableObject.CreateInstance<Fields>();
        try
        {
            sample.link = prefab;
            using var so = new SerializedObject(sample);
            using var property = so.FindProperty("link");
            var info = (JObject)Call("Property", property);
            Assert.That((string)info["kind"], Is.EqualTo("reference"));
            Assert.That((string)info["referenceStatus"], Is.EqualTo("asset"));
            Assert.That((string)info["value"], Does.Contain("Asset"));
            Assert.That(info["targetId"], Is.Null);
            Assert.That(info.ToString(), Does.Not.Contain("Assets/"));
            Assert.That((bool)info["editable"], Is.False);
            Assert.That(so.hasModifiedProperties, Is.False);
        }
        finally { UnityEngine.Object.DestroyImmediate(sample); }
    }

    [Test]
    public void FindRequiresTheSameSignedComponentPageAndExactTarget()
    {
        var row = new JObject { ["kind"]="reference", ["referenceStatus"]="scene", ["targetId"]="second" };
        var panel = new JObject {
            ["signature"]="original",
            ["detail"]=new JObject { ["key"]="source-component", ["page"]=1, ["properties"]=new JArray(row) }
        };
        var from = new JObject {
            ["signature"]="original", ["key"]="source-component", ["propertyPage"]=1, ["index"]=0
        };
        bool Matches(JObject request, string target) => (bool)Call("MatchesReference", panel, request, target);
        Assert.That(Matches(from, "second"), Is.True);
        Assert.That(Matches(from, "first"), Is.False);
        foreach (string field in new[] { "index", "propertyPage", "signature", "key" })
        {
            var changed = (JObject)from.DeepClone();
            changed[field] = JValue.CreateNull();
            Assert.That(Matches(changed, "second"), Is.False, field);
        }
        from["index"] = 12;
        Assert.That(Matches(from, "second"), Is.False);
        from["index"] = 0;
        row["referenceStatus"] = "external";
        Assert.That(Matches(from, "second"), Is.False);
    }

    static JObject Search(string filter = "all", string query = "", int page = 0) =>
        new JObject { ["browse"]=new JObject { ["filter"]=filter, ["query"]=query, ["page"]=page } };

    [Test]
    public void AttachedSearchScansAllPagesAndRevealsOnlyTheReviewedDisabledTwin()
    {
        var boxes = Enumerable.Range(0, 18).Select(_ => go.AddComponent<BoxCollider>()).ToArray();
        boxes[0].enabled = boxes[14].enabled = false;
        boxes[6].hideFlags = HideFlags.HideInInspector;
        var undo = Undo.GetCurrentGroup();
        var before = Read();
        JObject Browse(JObject options) => (JObject)Call("Read", go, options);
        Assert.That((int)before["slotSummary"]["disabled"], Is.EqualTo(2));
        Assert.That((int)before["slotSummary"]["missing"], Is.Zero);
        Assert.That(before["browse"], Is.Null);
        var filtered = Browse(Search("disabled"));
        Assert.That((string)filtered["signature"], Is.EqualTo((string)before["signature"]));
        var off = filtered["browse"]["items"].ToArray();
        CollectionAssert.AreEqual(new[] { 2, 16 }, off.Select(i => (int)i["slot"]).ToArray());
        Assert.That((string)off[1]["key"], Is.EqualTo(Key(boxes[14])));
        var typed = Browse(Search(query: "unityengine.boxcollider", page: 2))["browse"];
        Assert.That((int)typed["pages"], Is.EqualTo(3));
        Assert.That((int)typed["count"], Is.EqualTo(18));
        Assert.That(typed["items"].Count(), Is.EqualTo(2));
        Assert.That((int)typed["items"][0]["slot"], Is.EqualTo(18));
        var hidden = Browse(Search(query: "#8"))["browse"]["items"].Single();
        Assert.That((bool)hidden["hidden"], Is.True);
        Assert.That((string)hidden["key"], Is.Empty);
        Assert.That((int)Browse(Search(query: "Box Collider"))["browse"]["count"], Is.EqualTo(18));
        Assert.That((int)Browse(Search(query: "not-on-object"))["browse"]["count"], Is.Zero);

        var open = new JObject {
            ["page"]=1, ["key"]=off[1]["key"], ["focusSlot"]=16, ["expectedSlots"]=filtered["signature"]
        };
        var selected = Browse(open);
        Assert.That((int)selected["focusSlot"], Is.EqualTo(16));
        Assert.That((string)selected["detail"]["key"], Is.EqualTo(Key(boxes[14])));
        Assert.That((bool)selected["components"][7]["enabled"], Is.False);
        Assert.That(Undo.GetCurrentGroup(), Is.EqualTo(undo));
        Assert.That(boxes[14].enabled, Is.False);
        open["key"] = Key(boxes[13]);
        Refused(() => Browse(open));
        open["key"] = Key(boxes[14]);
        open["page"] = 0;
        Refused(() => Browse(open));
        open["page"] = 1;
        boxes[0].enabled = true;
        Refused(() => Browse(open));
        Refused(() => Browse(Search("all", "", 3)));
        Refused(() => Browse(Search("remove")));
        Refused(() => Browse(Search(query: new string('x', 97))));
    }

    [Test]
    public void ScriptFilterUsesLiveTypesAndPreservesExactSlotsAcrossMissingAndHiddenTwins()
    {
        var type = PierWalkType();
        string assembly = type.Assembly.GetName().Name;
        go.SetActive(false);
        go.AddComponent<BoxCollider>();
        var scripts = Enumerable.Range(0, 9).Select(_ => (MonoBehaviour)go.AddComponent(type)).ToArray();
        scripts[0].enabled = false;
        scripts[1].hideFlags = HideFlags.HideInInspector;
        var undo = Undo.GetCurrentGroup();
        var wasDirty = preview.isDirty;
        // Keep Unity's real components intact. Model a missing slot before
        // the first script without creating or damaging a project script.
        var slots = go.GetComponents<Component>().ToList();
        slots.Insert(2, null);
        JObject Browse(JObject args) => (JObject)Call("ReadSlots", go, slots.ToArray(), args);
        var first = Browse(Search("scripts"));
        Assert.That((int)first["slotSummary"]["scripts"], Is.EqualTo(9));
        Assert.That((int)first["slotSummary"]["missing"], Is.EqualTo(1));
        Assert.That((int)first["browse"]["pages"], Is.EqualTo(2));
        var hits = first["browse"]["items"].ToArray();
        CollectionAssert.AreEqual(Enumerable.Range(4, 8).ToArray(), hits.Select(r => (int)r["slot"]).ToArray());
        Assert.That(hits.All(r => (string)r["scriptAssembly"] == assembly && !(bool)r["missing"]), Is.True);
        Assert.That((bool)hits[0]["enabled"], Is.False);
        Assert.That((bool)hits[1]["hidden"], Is.True);
        Assert.That((string)hits[1]["key"], Is.Empty);
        Assert.That((int)Browse(Search("scripts", "#3"))["browse"]["count"], Is.Zero);
        Assert.That((int)Browse(Search("missing"))["browse"]["items"].Single()["slot"], Is.EqualTo(3));
        Assert.That((int)Browse(Search(query: assembly.ToLowerInvariant()))["browse"]["count"], Is.EqualTo(9));
        var next = Search("scripts", type.FullName + ", " + assembly, 1);
        next["expectedSlots"] = first["signature"];
        var second = Browse(next);
        var hit = second["browse"]["items"].Single();
        Assert.That((int)hit["slot"], Is.EqualTo(12));
        Assert.That((string)hit["key"], Is.EqualTo(Key(scripts[8])));
        var open = new JObject { ["focusSlot"]=12, ["key"]=hit["key"], ["page"]=1,
                                 ["expectedSlots"]=first["signature"] };
        var detail = Browse(open);
        Assert.That((string)detail["detail"]["key"], Is.EqualTo(Key(scripts[8])));
        Assert.That((string)detail["components"][3]["scriptAssembly"], Is.EqualTo(assembly));
        Assert.That(JToken.DeepEquals(second, Browse(next)), Is.True);
        // Even with the target unchanged, a reordered sibling invalidates the page.
        var twin = slots[5];
        slots[5] = slots[6];
        slots[6] = twin;
        Refused(() => Browse(open));
        Refused(() => Browse(next));
        Assert.That(preview.isDirty, Is.EqualTo(wasDirty));
        Assert.That(Undo.GetCurrentGroup(), Is.EqualTo(undo));
    }

    [Test]
    public void InstalledSearchFindsClassAndAssemblyWithoutAcceptingAnAlternateAddIdentity()
    {
        var type = PierWalkType();
        string assembly = type.Assembly.GetName().Name;
        string identity = type.FullName + ", " + assembly;
        var catalog = inspector.Assembly.GetType("Studio.AgentBridge.InspectorCatalog", true);
        JObject Page(string query) => (JObject)catalog.GetMethod("Page", Internal)
            .Invoke(null, new object[] { go, new JObject { ["query"]=query } });
        var before = Signature();
        int undo = Undo.GetCurrentGroup();
        var found = Page(identity.ToLowerInvariant());
        Assert.That((bool)found["assemblySearch"], Is.True);
        Assert.That((string)found["items"].Single()["type"], Is.EqualTo(type.AssemblyQualifiedName));
        Assert.That((int)Page(type.FullName + ", Other.Runtime")["count"], Is.Zero);
        Assert.That(Page(assembly)["items"].Any(row => (string)row["type"] == type.AssemblyQualifiedName), Is.True);
        Refused(() => catalog.GetMethod("CheckType", Internal).Invoke(null, new object[] { identity }));
        Assert.That(Signature(), Is.EqualTo(before));
        Assert.That(Undo.GetCurrentGroup(), Is.EqualTo(undo));
    }

    [Test]
    public void MissingScriptOnAnotherPageHasAReadOnlyLocationAndNoMutationIdentity()
    {
        // Model Unity's null slot without breaking a script in an imported project.
        var slots = new Component[] { go.transform }.Concat(
            Enumerable.Range(0, 7).Select(_ => (Component)go.AddComponent<BoxCollider>()))
            .Concat(new Component[] { null }).ToArray();
        JObject ReadFixture(JObject options) => (JObject)Call("ReadSlots", go, slots, options);
        var index = ReadFixture(Search("missing"));
        Assert.That((int)index["slotSummary"]["missing"], Is.EqualTo(1));
        Assert.That(index["components"].Any(i => (bool)i["missing"]), Is.False);
        var missing = index["browse"]["items"].Single();
        Assert.That((int)missing["slot"], Is.EqualTo(9));
        Assert.That((string)missing["key"], Is.Empty);
        var open = new JObject { ["focusSlot"]=9, ["page"]=1, ["expectedSlots"]=index["signature"] };
        var page = ReadFixture(open);
        Assert.That((int)page["focusSlot"], Is.EqualTo(9));
        Assert.That(page["detail"], Is.Null);
        var row = page["components"].Single();
        Assert.That((bool)row["missing"], Is.True);
        Assert.That((bool)row["removable"], Is.False);
        Assert.That((bool)row["toggleable"], Is.False);
        open["key"] = row["key"];
        Refused(() => ReadFixture(open));
        open.Remove("key");
        slots[8] = go.AddComponent<BoxCollider>();
        Refused(() => ReadFixture(open));
    }
}
