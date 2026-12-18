// Copy into Assets/Tests of a marked, throwaway North Pier clone only.
// Exercise the actual Assembly-CSharp MonoBehaviour and AgentBridge by
// reflection, without linking Pier.Tests to either assembly.
using System;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Reflection;
using Newtonsoft.Json.Linq;
using NUnit.Framework;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

public sealed class MagsInspectorProbeTests
{
    const BindingFlags Static = BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic;
    Type read, edit, probe;
    Scene scene;
    GameObject go;
    Component target;
    string key;

    static object Call(Type service, string method, params object[] args) =>
        service.GetMethod(method, Static).Invoke(null, args);

    static void Reject(Action action)
    {
        var error = Assert.Throws<TargetInvocationException>(() => action());
        Assert.AreEqual("CliException", error.InnerException?.GetType().Name, error.ToString());
    }

    void Use(GameObject obj)
    {
        go = obj;
        target = go.GetComponent(probe);
        Assert.IsTrue(target);
        key = (string)Call(read, "Key", target);
    }

    [SetUp]
    public void Setup()
    {
        var root = new DirectoryInfo(Directory.GetCurrentDirectory());
        if (root.Name != "Lab" || Directory.Exists(".git") || File.Exists(".git") ||
            !File.Exists(".mags-disposable") || !File.Exists(".mags-inspector-probe") ||
            !File.Exists("Assets/Editor/PierLab.cs") || !File.Exists("Assets/North Pier.unity") ||
            !File.Exists("Assets/MagsInspectorProbeFields.cs") ||
            !File.Exists("Assets/Tests/MagsInspectorProbeTests.cs"))
            Assert.Ignore("Requires an opted-in disposable North Pier clone.");
        Assert.IsFalse(EditorApplication.isPlayingOrWillChangePlaymode);
        Type Find(string name) => AppDomain.CurrentDomain.GetAssemblies()
            .Select(a => a.GetType(name)).Single(t => t != null);
        read = Find("Studio.AgentBridge.EditorInspector");
        edit = Find("Studio.AgentBridge.EditorInspectorEdit");
        probe = Find("MagsInspectorProbeFields");
        Assert.AreEqual("Assembly-CSharp", probe.Assembly.GetName().Name);
        scene = EditorSceneManager.NewPreviewScene();
        go = new GameObject("MAGS Inspector field probe");
        SceneManager.MoveGameObjectToScene(go, scene);
        go.AddComponent(probe);
        Use(go);
    }

    [TearDown]
    public void Teardown()
    {
        if (target) Undo.ClearUndo(target);
        if (go) Undo.ClearUndo(go);
        if (scene.IsValid()) EditorSceneManager.ClosePreviewScene(scene);
    }

    JObject Row(string path) => Row(path, out _);

    JObject Row(string path, out int fieldPage)
    {
        fieldPage = -1;
        for (int page = 0; page < 8; ++page)
        {
            var panel = (JObject)Call(read, "Read", go, new JObject { ["key"]=key, ["propertyPage"]=page });
            var detail = panel["detail"];
            var row = detail["properties"].OfType<JObject>().SingleOrDefault(v => (string)v["path"] == path);
            if (row != null) { fieldPage = page; return row; }
            if (page + 1 >= (int)detail["pages"]) break;
        }
        Assert.Fail("No visible field " + path);
        return null;
    }

    JObject Request(string path, string kind, JToken value) => new JObject {
        ["op"]="set", ["key"]=key, ["path"]=path, ["kind"]=kind, ["value"]=value,
        ["signature"]=(string)Call(read, "Signature", go, key)
    };

    void Apply(JObject request) => Call(edit, "Apply", go, request);
    object Actual(string path) => probe.GetField(path).GetValue(target);

    [Test]
    public void ScriptHashPreservesExactHexAndUndoesOnce()
    {
        const string path = "contentDigest";
        const string edited = "89abcdef012345670123456789abcdef";
        var before = Row(path, out int page);
        var original = (Hash128)Actual(path);
        Assert.AreEqual("hash128", (string)before["kind"]);
        Assert.IsTrue((bool)before["editable"]);
        Assert.AreEqual(original.ToString(), (string)before["value"]);
        JObject Change(JToken value)
        {
            var request = Request(path, "hash128", value);
            request["page"] = 0;
            request["propertyPage"] = page;
            request["previousHash"] = original.ToString();
            return request;
        }
        var group = Undo.GetCurrentGroup();
        Reject(() => Apply(Change("89abcdef012345670123456789abcdeg")));
        Reject(() => Apply(Change(" " + edited)));
        var unreviewed = Change(edited);
        unreviewed.Remove("propertyPage");
        Reject(() => Apply(unreviewed));
        var staleValue = Change(edited);
        staleValue["previousHash"] = edited;
        Reject(() => Apply(staleValue));
        Assert.AreEqual(group, Undo.GetCurrentGroup());
        Assert.AreEqual(original, Actual(path));
        var valid = Change(edited.ToUpperInvariant());
        Apply(valid);
        Assert.AreEqual(edited, (string)Row(path)["value"]);
        Assert.AreEqual(Hash128.Parse(edited), Actual(path));
        Assert.AreEqual(43, Actual("untouched"));
        Reject(() => Apply(valid));
        Undo.PerformUndo();
        Assert.AreEqual(original, Actual(path));
        Undo.PerformRedo();
        Assert.AreEqual(Hash128.Parse(edited), Actual(path));
    }

    [Test]
    public void ManagedReferencePagesAreReadOnlyAndStopAtAnAncestorAlias()
    {
        var type = probe.GetNestedType("ManagedLink");
        var first = Activator.CreateInstance(type);
        var second = Activator.CreateInstance(type);
        type.GetField("count").SetValue(first, 37);
        type.GetField("count").SetValue(second, 41);
        type.GetField("next").SetValue(first, second);
        type.GetField("alias").SetValue(first, second);
        type.GetField("next").SetValue(second, first);
        probe.GetField("managedRoot").SetValue(target, first);

        Assert.IsNull(Row("emptyReference")["browseChildren"]);
        var root = Row("managedRoot", out int sourcePage);
        Assert.IsTrue((bool)root["browseChildren"]);
        Assert.IsFalse((bool)root["editable"]);
        var panel = (JObject)Call(read, "Read", go, new JObject { ["key"]=key, ["propertyPage"]=sourcePage });
        var origin = (JArray)panel["detail"]["properties"];
        int index = origin.ToList().FindIndex(row => (string)row["path"] == "managedRoot");
        Assert.GreaterOrEqual(index, 0);
        string signature = (string)panel["signature"];

        JObject Browse(params int[] trail)
        {
            var args = new JObject {
                ["key"]=key, ["propertyPage"]=0, ["nested"]=new JObject {
                    ["signature"]=signature, ["sourcePage"]=sourcePage, ["index"]=index, ["trail"]=new JArray(trail),
                }
            };
            return (JObject)((JObject)Call(read, "Read", go, args))["detail"];
        }

        var detail = Browse();
        var rows = ((JArray)detail["properties"]).OfType<JObject>().ToList();
        Assert.IsTrue(rows.All(row => (bool)row["editable"] == false));
        Assert.IsFalse(rows.Any(row => ((string)row["path"]).EndsWith("privateCount")));
        Assert.IsNull(detail["elementEdit"]);
        Assert.AreEqual(37, (int)rows.Single(row => (string)row["path"] == "managedRoot.count")["value"]);
        int next = rows.FindIndex(row => (string)row["path"] == "managedRoot.next");
        int alias = rows.FindIndex(row => (string)row["path"] == "managedRoot.alias");
        Assert.IsTrue((bool)rows[next]["browseChildren"] && (bool)rows[alias]["browseChildren"]);

        var branch = ((JArray)Browse(next)["properties"]).OfType<JObject>().ToList();
        Assert.AreEqual(41, (int)branch.Single(row => (string)row["path"] == "managedRoot.next.count")["value"]);
        int loop = branch.FindIndex(row => (string)row["path"] == "managedRoot.next.next");
        Assert.IsNull(branch[loop]["browseChildren"]);
        StringAssert.Contains("already in this preview", (string)branch[loop]["reason"]);
        Reject(() => Browse(next, loop));
        Reject(() => Apply(Request("managedRoot.count", "int", 90)));
        Assert.AreEqual(37, type.GetField("count").GetValue(first));
        Assert.AreSame(first, type.GetField("next").GetValue(second));
    }

    [Test]
    public void NonSequentialEnumChoiceSkipsIntermediateWritesAndUndoesOnce()
    {
        // The inline preview occupies two pages before the editable sibling.
        // Counting canonical fields alone would place it on the wrong page.
        probe.GetField("identifiers").SetValue(target, new ulong[24]);
        var before = Row("route", out int fieldPage);
        Assert.GreaterOrEqual(fieldPage, 2);
        Assert.AreEqual("enum", (string)before["kind"]);
        Assert.AreEqual(1, (int)before["enumChoice"]);
        Assert.IsTrue((bool)before["editable"]);
        CollectionAssert.AreEqual(new[] { "Start", "First", "Second", "Last" }, before["options"].Values<string>());
        var initial = Actual("route");
        var group = Undo.GetCurrentGroup();
        Reject(() => Apply(Request("route", "enum", 144)));
        Assert.AreEqual(group, Undo.GetCurrentGroup());
        var request = Request("route", "enum", 3);
        request["page"] = 0;
        request["propertyPage"] = fieldPage - 1;
        Reject(() => Apply(request));
        Assert.AreEqual(group, Undo.GetCurrentGroup());
        Assert.AreEqual(initial, Actual("route"));
        request["propertyPage"] = fieldPage;
        Apply(request);
        Assert.AreEqual(144, Convert.ToInt32(Actual("route")));
        Assert.AreEqual(3, (int)Row("route")["value"]);
        Reject(() => Apply(request));
        Undo.PerformUndo();
        Assert.AreEqual(initial, Actual("route"));
        Assert.AreEqual(0, (int)Row("route")["value"]);
    }

    [TestCase("audience", "0x00000001")]
    [TestCase("audiencePair", "0x80000001")]
    public void FlagSetsCannotUseASingleChoiceWriter(string path, string mask)
    {
        var initial = Actual(path);
        var group = Undo.GetCurrentGroup();
        var before = Row(path, out int fieldPage);
        Assert.AreEqual("summary", (string)before["kind"]);
        Assert.IsFalse((bool)before["editable"]);
        StringAssert.Contains(mask, (string)before["value"]);
        Assert.IsNull(before["options"]);
        Assert.IsNull(before["enumChoice"]);
        Reject(() => Apply(Request(path, "enum", 0)));
        Assert.AreEqual(group, Undo.GetCurrentGroup());
        Assert.AreEqual(initial, Actual(path));
        foreach (string unsupported in new[] { "incomplete", "catchAll", "repeated", "duplicate", "narrow", "route" })
            Assert.IsNull(Row(unsupported)["flagEdit"], unsupported);

        var table = (JObject)before["flagEdit"];
        Assert.NotNull(table);
        Assert.AreEqual(1, (int)table["version"]);
        Assert.AreEqual(32, table["slots"].Count());
        Assert.AreEqual("Local", (string)table["slots"][0]);
        Assert.AreEqual("", (string)table["slots"][1]);
        Assert.AreEqual("Remote", (string)table["slots"][2]);
        Assert.AreEqual("High", (string)table["slots"][31]);
        int bits = Convert.ToInt32(initial);
        Assert.AreEqual(bits, (int)table["bits"]);
        var request = Request(path, "ScriptFlags", bits | 4);
        request["page"] = 0;
        request["propertyPage"] = fieldPage;
        request["flagEdit"] = table.DeepClone();
        void Refuse(Action<JObject> change)
        {
            var bad = (JObject)request.DeepClone();
            change(bad);
            Reject(() => Apply(bad));
            Assert.AreEqual(initial, Actual(path));
            Assert.AreEqual(group, Undo.GetCurrentGroup());
        }
        Refuse(q => q.Remove("flagEdit"));
        Refuse(q => q["flagEdit"]["slots"][2] = "Reassigned");
        Refuse(q => q["flagEdit"]["bits"] = bits ^ 1);
        Refuse(q => q["value"] = bits | 2);
        Refuse(q => q["value"] = bits);
        Refuse(q => q["propertyPage"] = fieldPage + 1);
        Refuse(q => q["kind"] = "LayerMask");
        Apply(request);
        Assert.AreEqual(bits | 4, Convert.ToInt32(Actual(path)));
        Assert.AreEqual(bits | 4, (int)Row(path)["flagEdit"]["bits"]);
        Reject(() => Apply(request));
        Undo.PerformUndo();
        Assert.AreEqual(initial, Actual(path));
        Assert.AreEqual(43, Actual("untouched"));
    }

    [TestCase("composite", 3, 0, "Both")]
    [TestCase("mixed", int.MinValue | 9, int.MinValue | 13, "HighPair")]
    public void FlagGroupIsAReviewedCombinationOfNamedBitsAndUndoesOnce(
        string path, int initial, int next, string lastName)
    {
        var group = Undo.GetCurrentGroup();
        var before = Row(path, out int page);
        Assert.AreEqual("summary", (string)before["kind"]);
        Assert.IsFalse((bool)before["editable"]);
        Assert.IsNull(before["options"]);
        var table = (JObject)before["flagEdit"];
        Assert.NotNull(table);
        Assert.AreEqual(2, (int)table["version"]);
        Assert.AreEqual(initial, (int)table["bits"]);
        Assert.AreEqual("None", (string)table["zero"]);
        Assert.AreEqual("First", (string)table["slots"][0]);
        Assert.AreEqual("Second", (string)table["slots"][path == "mixed" ? 2 : 1]);
        var combos = (JArray)table["groups"];
        Assert.AreEqual(path == "mixed" ? 2 : 1, combos.Count);
        Assert.AreEqual("Both", (string)combos[0]["name"]);
        Assert.AreEqual(path == "mixed" ? 5 : 3, (int)combos[0]["bits"]);
        Assert.AreEqual(lastName, (string)combos.Last["name"]);
        Assert.AreEqual(path == "mixed" ? (int.MinValue | 4) : 3, (int)combos.Last["bits"]);
        var request = Request(path, "ScriptFlags", next);
        request["page"] = 0;
        request["propertyPage"] = page;
        request["flagEdit"] = table.DeepClone();
        void Refuse(Action<JObject> change)
        {
            var bad = (JObject)request.DeepClone();
            change(bad);
            Reject(() => Apply(bad));
            Assert.AreEqual(initial, Convert.ToInt32(Actual(path)));
            Assert.AreEqual(group, Undo.GetCurrentGroup());
        }
        Refuse(q => q["flagEdit"]["groups"][0]["name"] = "Changed");
        Refuse(q => q["flagEdit"]["groups"][0]["bits"] = 1);
        Refuse(q => q["flagEdit"]["zero"] = "");
        Refuse(q => q["flagEdit"]["version"] = 1);
        Refuse(q => q["kind"] = "enum");
        Refuse(q => q["value"] = next ^ 8);
        Refuse(q => q["propertyPage"] = page + 1);
        Apply(request);
        Assert.AreEqual(next, Convert.ToInt32(Actual(path)));
        Assert.AreEqual(next, (int)Row(path)["flagEdit"]["bits"]);
        Reject(() => Apply(request));
        Undo.PerformUndo();
        Assert.AreEqual(initial, Convert.ToInt32(Actual(path)));
        Assert.IsTrue(JToken.DeepEquals(table, Row(path)["flagEdit"]));
        Assert.AreEqual(43, Actual("untouched"));
    }

    [TestCase("signedByte", "Int8", "-128", "-129")]
    [TestCase("channel", "UInt8", "255", "256")]
    [TestCase("altitude", "Int16", "-32768", "-32769")]
    [TestCase("count", "UInt16", "65535", "65536")]
    [TestCase("serial", "UInt32", "4294967295", "4294967296")]
    [TestCase("score", "Int64", "-9223372036854775808", "-9223372036854775809")]
    [TestCase("identifier", "UInt64", "18446744073709551615", "18446744073709551616")]
    [TestCase("seconds", "Double", "1.125", "1e-500")]
    public void ExactScriptNumberIsOneNativeUndo(string path, string kind, string text, string invalid)
    {
        var original = Actual(path);
        var row = Row(path);
        Assert.AreEqual(kind, (string)row["numberEdit"]);
        Assert.AreEqual("summary", (string)row["kind"]);
        Assert.IsFalse((bool)row["editable"]);
        Assert.AreEqual(Convert.ToString(original, CultureInfo.InvariantCulture), (string)row["value"]);
        var group = Undo.GetCurrentGroup();
        Reject(() => Apply(Request(path, kind, invalid)));
        Reject(() => Apply(Request(path, kind, 1)));
        Reject(() => Apply(Request(path, "int", text)));
        var exact = Request(path, kind, text);
        if (kind == "Double")
        {
            Reject(() => Apply(exact));
            exact["numberBits"] = "3ff2000000000001";
            Reject(() => Apply(exact));
            exact["numberBits"] = "3ff2000000000000";
        }
        Assert.AreEqual(group, Undo.GetCurrentGroup());
        Assert.AreEqual(original, Actual(path));
        Apply(exact);
        Assert.AreEqual(text, Convert.ToString(Actual(path), CultureInfo.InvariantCulture));
        Assert.AreEqual(text, (string)Row(path)["value"]);
        Reject(() => Apply(exact));
        Undo.PerformUndo();
        Assert.AreEqual(original, Actual(path));
        Assert.AreEqual(43, Actual("untouched"));
    }

    [Test]
    public void DrawerHiddenAndArrayFieldsStayProtectedAndSiblingEditsExpireTheRequest()
    {
        Assert.IsNull(Row("limited")["numberEdit"]);
        var group = Undo.GetCurrentGroup();
        Reject(() => Apply(Request("limited", "Int64", "9")));
        Reject(() => Apply(Request("identifiers.Array.data[0]", "UInt64", "9")));
        Reject(() => Apply(Request("hidden", "UInt64", "9")));
        var stale = Request("serial", "UInt32", "99");
        probe.GetField("untouched").SetValue(target, 44);
        Reject(() => Apply(stale));
        Assert.AreEqual(group, Undo.GetCurrentGroup());
        Assert.AreEqual(37u, Actual("serial"));
        Assert.AreEqual(7UL, Actual("hidden"));
        Assert.AreEqual(7UL, ((ulong[])Actual("identifiers"))[0]);
        Assert.AreEqual(7L, Actual("limited"));
    }

    [Test]
    public void UnitRotationNeedsTheExactFieldPageAndSignedValueAndUndoesOnce()
    {
        const string path = "facing";
        var row = Row(path, out int page);
        Assert.Greater(page, 0);
        Assert.AreEqual("summary", (string)row["kind"]);
        Assert.AreEqual("Quaternion", (string)row["coordinateEdit"]);
        Assert.IsFalse((bool)row["editable"], "A legacy peer must see a read-only summary.");
        Assert.IsNull(Row("poses.Array.data[0]")["coordinateEdit"]);
        Assert.IsNull(Row("zeroFacing")["coordinateEdit"]);
        var before = row["displayValues"];
        var request = Request(path, "Quaternion", new JArray(-.5f, .5f, -.5f, .5f));
        request["page"] = 0;
        request["propertyPage"] = page;
        request["previousRotation"] = before;
        int group = Undo.GetCurrentGroup();
        void Refuse(string field, JToken value)
        {
            var invalid = (JObject)request.DeepClone();
            if (value == null) invalid.Remove(field); else invalid[field] = value;
            Reject(() => Apply(invalid));
        }
        foreach (string key in new[] {"page", "propertyPage", "previousRotation", "kind"})
            Refuse(key, null);
        Refuse("path", "hiddenFacing");
        Refuse("path", "poses.Array.data[0]");
        Refuse("path", "zeroFacing");
        Refuse("path", "unrelated");
        Refuse("kind", "vector4");
        Refuse("propertyPage", page - 1);
        Refuse("previousRotation", new JArray(0, 0, 0, -1));
        Refuse("value", new JArray(0, 0, 0, 0));
        Refuse("value", new JArray(1, 0, 0, 1));
        Refuse("value", new JArray(1.0001, 0, 0, 0));
        Refuse("value", new JArray(0, 0, "1", 0));
        Refuse("value", new JArray(1, 0, 0));
        Refuse("value", new JArray(0, 0, 0, 1));
        Assert.AreEqual(Quaternion.identity, Actual(path));
        Assert.AreEqual(group, Undo.GetCurrentGroup());
        Apply(request);
        var actual = (Quaternion)Actual(path);
        Assert.AreEqual(new Quaternion(-.5f, .5f, -.5f, .5f), actual);
        Assert.IsTrue(JToken.DeepEquals(request["value"], Row(path)["displayValues"]));
        Reject(() => Apply(request));
        Undo.PerformUndo();
        Assert.AreEqual(Quaternion.identity, Actual(path));
        Assert.IsTrue(JToken.DeepEquals(before, Row(path)["displayValues"]));
        Assert.AreEqual(Quaternion.identity, Actual("hiddenFacing"));
        Assert.AreEqual(Quaternion.identity, ((Quaternion[])Actual("poses"))[0]);
        Assert.AreEqual(new Vector4(0, 0, 0, 1), Actual("unrelated"));
        Assert.AreEqual(Quaternion.identity, go.transform.localRotation);
    }

#if UNITY_6000_0_OR_NEWER
    [Test]
    public void RenderingMaskReviewCannotCrossAnEqualScriptFieldAndUndoesOnce()
    {
        const string path = "effects";
        const uint before = 0x80000001u, after = before ^ 1u;
        var row = Row(path, out int page);
        Assert.Greater(page, 0);
        Assert.AreEqual("summary", (string)row["kind"]);
        Assert.AreEqual("RenderingLayerMask", (string)row["value"]);
        Assert.IsFalse((bool)row["editable"]);
        Assert.AreEqual(1, (int?)row["renderingMaskEdit"]);
        var preview = row["renderingMaskPreview"];
        Assert.AreEqual(before, (uint)preview["mask"]);
        Assert.AreEqual(path, (string)preview["scriptField"]);
        Assert.IsNotEmpty((string)preview["slots"][0]);
        Assert.AreEqual("lighting", (string)Row("lighting")["renderingMaskPreview"]["scriptField"]);
        Assert.IsNull(Row("specialEffects")["renderingMaskEdit"]);
        Assert.IsNull(Row("passes.Array.data[0]")["renderingMaskEdit"]);
        var request = Request(path, "RenderingLayerMask", after);
        request["page"] = 0;
        request["propertyPage"] = page;
        request["renderingReview"] = preview.DeepClone();
        int group = Undo.GetCurrentGroup();
        foreach (string other in new[] {"lighting", "specialEffects", "passes.Array.data[0]", "hiddenEffects", "serial"})
        {
            var changed = (JObject)request.DeepClone();
            changed["path"] = other;
            if (other != "hiddenEffects")
            {
                Row(other, out int otherPage);
                changed["propertyPage"] = otherPage;
            }
            Reject(() => Apply(changed));
        }
        var wrong = (JObject)request.DeepClone();
        wrong["renderingReview"]["scriptField"] = "lighting";
        Reject(() => Apply(wrong));
        wrong = (JObject)request.DeepClone();
        ((JObject)wrong["renderingReview"]).Remove("scriptField");
        Reject(() => Apply(wrong));
        Assert.AreEqual(group, Undo.GetCurrentGroup());
        Assert.AreEqual(before, (uint)(RenderingLayerMask)Actual(path));
        // Native JSON arrives as Int64 for these unsigned high-bit values.
        // Test the serialized round trip, not just a boxed UInt32 in memory.
        Apply(JObject.Parse(request.ToString()));
        Assert.AreEqual(after, (uint)(RenderingLayerMask)Actual(path));
        Assert.AreEqual(after, (uint)Row(path)["renderingMaskPreview"]["mask"]);
        Assert.AreEqual(before, (uint)(RenderingLayerMask)Actual("lighting"));
        Assert.AreEqual(before, (uint)(RenderingLayerMask)Actual("hiddenEffects"));
        Assert.AreEqual(before, (uint)(RenderingLayerMask)Actual("specialEffects"));
        Assert.AreEqual(before, (uint)((RenderingLayerMask[])Actual("passes"))[0]);
        Assert.AreEqual(37u, Actual("serial"));
        Reject(() => Apply(request));
        Undo.PerformUndo();
        Assert.AreEqual(before, (uint)(RenderingLayerMask)Actual(path));
        Assert.IsTrue(JToken.DeepEquals(preview, Row(path)["renderingMaskPreview"]));
    }
#endif

    [TestCase("facing", "Quaternion")]
    [TestCase("cells", "BoundsInt")]
    [TestCase("identifier", "UInt64")]
    public void ReviewedRevertUsesRealSourceValuesAndPreservesThePrefab(string path, string kind)
    {
        var name = "Assets/MagsInspectorProbe_" + Guid.NewGuid().ToString("N") + ".prefab";
        Assert.IsFalse(File.Exists(name) || File.Exists(name + ".meta"));
        Assert.IsEmpty(AssetDatabase.AssetPathToGUID(name));
        string guid = null;
        try
        {
            var prefab = PrefabUtility.SaveAsPrefabAsset(go, name, out bool created);
            Assert.IsTrue(created && prefab);
            guid = AssetDatabase.AssetPathToGUID(name);
            Assert.IsNotEmpty(guid);
            var bytes = File.ReadAllBytes(name);
            Use((GameObject)PrefabUtility.InstantiatePrefab(prefab, scene));
            var original = Actual(path);
            var before = Row(path, out int page);
            var prior = before["displayValues"] ?? before["value"];
            JToken replacement = kind == "Quaternion" ? (JToken)new JArray(.5f, -.5f, .5f, .5f) :
                kind == "BoundsInt" ?
                (JToken)new JArray(-3, 2, 1, 7, 8, 9) : new JValue("9007199254740995");
            var patch = Request(path, kind, replacement);
            if (kind == "Quaternion")
            {
                patch["page"] = 0;
                patch["propertyPage"] = page;
                patch["previousRotation"] = prior;
            }
            Apply(patch);
            var edited = Actual(path);
            Assert.AreNotEqual(original, edited);
            var row = Row(path);
            Assert.AreEqual("override", (string)row["prefabOrigin"]);
            Assert.IsTrue(JToken.DeepEquals(replacement, row["displayValues"] ?? row["value"]));
            Assert.IsTrue(JToken.DeepEquals(prior, row["revert"]?["value"]));
            var request = new JObject {
                ["op"]="revert", ["path"]=path, ["key"]=key, ["proof"]=row["revert"]["proof"],
                ["signature"]=(string)Call(read, "Signature", go, key)
            };
            Apply(request);
            Assert.AreEqual(original, Actual(path));
            Assert.AreEqual("inherited", (string)Row(path)["prefabOrigin"]);
            Reject(() => Apply(request));
            Undo.PerformUndo();
            Assert.AreEqual(edited, Actual(path));
            Undo.PerformUndo();
            Assert.AreEqual(original, Actual(path));
            Assert.AreEqual(original, probe.GetField(path).GetValue(prefab.GetComponent(probe)));
            CollectionAssert.AreEqual(bytes, File.ReadAllBytes(name));
        }
        finally
        {
            if (target) Undo.ClearUndo(target);
            if (go) Undo.ClearUndo(go);
            if (scene.IsValid()) EditorSceneManager.ClosePreviewScene(scene);
            scene = default;
            if (!string.IsNullOrEmpty(guid) && AssetDatabase.GUIDToAssetPath(guid) == name)
                Assert.IsTrue(AssetDatabase.DeleteAsset(name), "Could not remove owned fixture prefab.");
        }
    }

    JObject Browse(string path, int index, int componentPage=0)
    {
        for (int page=0; page<80; page++)
        {
            var panel=(JObject)Call(read,"Read",go,new JObject {
                ["key"]=key,["page"]=componentPage,["propertyPage"]=page
            });
            var detail=panel["detail"];
            var fields=(JArray)detail["properties"];
            for (int i=0; i<fields.Count; i++)
            {
                if ((string)fields[i]["path"]!=path) continue;
                Assert.AreEqual(true,(bool?)fields[i]["browseChildren"],path);
                var route=new JObject { ["signature"]=panel["signature"], ["sourcePage"]=page,
                    ["index"]=i, ["trail"]=new JArray() };
                return (JObject)Call(read,"Read",go,new JObject {
                    ["key"]=key,["page"]=componentPage,["propertyPage"]=index/12,["nested"]=route
                });
            }
            if (page+1>=(int)detail["pages"]) break;
        }
        Assert.Fail("No visible collection "+path);
        return null;
    }

    JObject Item(JObject panel,int index,JToken value)
    {
        var detail=panel["detail"];
        var row=detail["properties"][index%12];
        Assert.AreEqual(false,(bool?)row["editable"],"Legacy readers require a read-only row.");
        Assert.AreEqual(index,(int?)row["elementIndex"]);
        Assert.AreEqual(1,(int?)detail["elementEdit"]?["version"]);
        return new JObject {
            ["op"]="setElement", ["key"]=key, ["kind"]=row["kind"], ["path"]=row["path"], ["value"]=value,
            ["signature"]=panel["signature"], ["page"]=panel["page"], ["propertyPage"]=detail["page"],
            ["nested"]=detail["nested"], ["elementEdit"]=detail["elementEdit"], ["elementIndex"]=index
        };
    }

    [TestCase("checkpoints",13,"int","-23")]
    [TestCase("gains",0,"float","0.125")]
    [TestCase("gates",1,"bool","false")]
    [TestCase("offsets",0,"vector2","[1.5,-2.5]")]
    [TestCase("waypoints",1,"vector3","[4.5,0.25,-1.5]")]
    [TestCase("weights",0,"vector4","[2.5,1.25,-3.5,0.5]")]
    public void PlainScriptItemRetainsItsRouteAndUndoesExactlyOnce(string path,int index,string kind,string literal)
    {
        var panel=Browse(path,index);
        var before=panel["detail"];
        var request=Item(panel,index,JToken.Parse(literal));
        Assert.AreEqual(kind,(string)request["kind"]);
        Assert.AreEqual(2,(int)request["elementEdit"]["slot"]);
        if (path=="gains")
        {
            // A FormerlySerializedAs value is a migration hint. It is never
            // an alternate target, even for the same [SerializeField] slot.
            Assert.AreEqual("gains",(string)request["elementEdit"]["parent"]);
            Assert.AreEqual("gains.Array.data[0]",(string)request["path"]);
            int group=Undo.GetCurrentGroup();
            var alias=(JObject)request.DeepClone();
            alias["path"]="oldGains.Array.data[0]";
            Reject(()=>Apply(alias));
            alias["elementEdit"]["parent"]="oldGains";
            Reject(()=>Apply(alias));
            Assert.AreEqual(group,Undo.GetCurrentGroup());
        }
        Apply(JObject.Parse(request.ToString()));
        var result=(JObject)Call(read,"ReadEditedElement",go,request);
        var detail=result["detail"];
        Assert.AreEqual(index/12,(int)detail["page"]);
        Assert.AreEqual(before["nested"]["sourcePage"],detail["nested"]["sourcePage"]);
        Assert.AreEqual(before["elementCount"],detail["elementCount"]);
        Assert.AreEqual(result["signature"],detail["nested"]["signature"]);
        Assert.AreNotEqual(panel["signature"],result["signature"]);
        Assert.AreNotEqual(before["elementEdit"]["digest"],detail["elementEdit"]["digest"]);
        Assert.IsTrue(JToken.DeepEquals(request["value"],detail["properties"][index%12]["value"]));
        Assert.AreEqual(43,Actual("untouched"));
        Reject(()=>Apply(request));
        Undo.PerformUndo();
        var restored=Browse(path,index);
        Assert.AreEqual(before["elementEdit"]["digest"],restored["detail"]["elementEdit"]["digest"]);
        Assert.AreEqual(panel["signature"],restored["signature"]);
    }

    [Test]
    public void PagedCollectionRejectsReordersForgedRoutesAndLateSiblingChanges()
    {
        var request=Item(Browse("checkpoints",13),13,73);
        int group=Undo.GetCurrentGroup();
        void Refuse(string name,JToken value)
        {
            var wrong=(JObject)request.DeepClone();
            if (value==null) wrong.Remove(name); else wrong[name]=value;
            Reject(()=>Apply(wrong));
        }
        foreach (var name in new[]{"nested","elementEdit","elementIndex","signature","propertyPage","page","kind"})
            Refuse(name,null);
        Refuse("page",1);
        Refuse("propertyPage",0);
        Refuse("elementIndex",12);
        Refuse("path","checkpoints.Array.data[12]");
        Refuse("path","secretItems.Array.data[1]");
        Refuse("kind","float");
        Refuse("value",13);
        Refuse("value",1.75);
        Refuse("op","set");
        Refuse("expectedSlots","extra");
        foreach (string field in new[]{"slot","count","parent","key","digest","version"})
        {
            var wrong=(JObject)request.DeepClone();
            wrong["elementEdit"][field]=999;
            Reject(()=>Apply(wrong));
        }
        foreach (string field in new[]{"index","sourcePage","trail"})
        {
            var wrong=(JObject)request.DeepClone();
            wrong["nested"][field]=999;
            Reject(()=>Apply(wrong));
        }
        Assert.AreEqual(group,Undo.GetCurrentGroup());
        int[] values=(int[])Actual("checkpoints");
        (values[0],values[1])=(values[1],values[0]);
        Reject(()=>Apply(request));
        var fresh=Browse("checkpoints",13);
        request["signature"]=fresh["signature"];
        request["nested"]=fresh["detail"]["nested"];
        Reject(()=>Apply(request)); // A newer signature alone cannot authorize the old array.
        var current=Item(fresh,13,73);
        bool raced=false;
        Reject(()=>Call(edit,"ApplyGuarded",go,current,(Action)(()=>{
            raced=true;
            ((int[])Actual("checkpoints"))[0]=93;
        })));
        Assert.IsTrue(raced);
        Assert.AreEqual(93,((int[])Actual("checkpoints"))[0]);
        Assert.AreEqual(13,((int[])Actual("checkpoints"))[13]);
        Assert.AreEqual(7,((int[])Actual("secretItems"))[1]);
    }

    [Test]
    public void CollectionEditingExcludesDrawersLargeArraysAndUnsupportedDeclarations()
    {
        foreach (var path in new[]{"specialItems","identifiers","poses"})
            Assert.IsNull(Browse(path,0)["detail"]["elementEdit"],path);
        var request=Item(Browse("checkpoints",13),13,73);
        probe.GetField("checkpoints").SetValue(target,new int[257]);
        var large=Browse("checkpoints",256);
        Assert.AreEqual(257,(int)large["detail"]["elementCount"]);
        Assert.IsNull(large["detail"]["elementEdit"]);
        Reject(()=>Apply(request));
        Reject(()=>Apply(Request("checkpoints.Array.data[0]","int",7)));
        Assert.AreEqual(0,((int[])Actual("checkpoints"))[0]);
    }

    [Test]
    public void NinthSlotArrayCannotBeRedirectedToTheIdenticalFirstScript()
    {
        var original=target;
        string firstKey=key;
        for (int i=0;i<6;i++) go.AddComponent<BoxCollider>();
        target=go.AddComponent(probe);
        key=(string)Call(read,"Key",target);
        var request=Item(Browse("checkpoints",13,1),13,43);
        Assert.AreEqual(9,(int)request["elementEdit"]["slot"]);
        var wrong=(JObject)request.DeepClone();
        wrong["key"]=firstKey;
        wrong["page"]=0;
        wrong["signature"]=(string)Call(read,"Signature",go,firstKey);
        wrong["nested"]["signature"]=wrong["signature"];
        Reject(()=>Apply(wrong));
        Apply(request);
        Assert.AreEqual(43,((int[])Actual("checkpoints"))[13]);
        Assert.AreEqual(13,((int[])probe.GetField("checkpoints").GetValue(original))[13]);
        Undo.PerformUndo();
        Assert.AreEqual(13,((int[])Actual("checkpoints"))[13]);
    }

    [Test]
    public void PrefabArrayEditStaysOnOneInstanceAndPreservesSourceBytes()
    {
        var name="Assets/MagsInspectorItems_"+Guid.NewGuid().ToString("N")+".prefab";
        Assert.IsFalse(File.Exists(name) || File.Exists(name+".meta"));
        Assert.IsEmpty(AssetDatabase.AssetPathToGUID(name));
        string guid=null;
        try
        {
            var prefab=PrefabUtility.SaveAsPrefabAsset(go,name,out bool created);
            Assert.IsTrue(created && prefab);
            guid=AssetDatabase.AssetPathToGUID(name);
            Assert.IsNotEmpty(guid);
            var bytes=File.ReadAllBytes(name);
            Use((GameObject)PrefabUtility.InstantiatePrefab(prefab,scene));
            var before=Browse("checkpoints",13);
            Assert.AreEqual("inherited",(string)before["detail"]["properties"][1]["prefabOrigin"]);
            Apply(Item(before,13,81));
            var after=Browse("checkpoints",13);
            Assert.AreEqual("override",(string)after["detail"]["properties"][1]["prefabOrigin"]);
            Assert.AreEqual("inherited",(string)after["detail"]["properties"][0]["prefabOrigin"]);
            Assert.AreEqual(81,((int[])Actual("checkpoints"))[13]);
            Assert.AreEqual(13,((int[])probe.GetField("checkpoints").GetValue(prefab.GetComponent(probe)))[13]);
            Undo.PerformUndo();
            Assert.AreEqual("inherited",(string)Browse("checkpoints",13)["detail"]["properties"][1]["prefabOrigin"]);
            Assert.AreEqual(13,((int[])Actual("checkpoints"))[13]);
            CollectionAssert.AreEqual(bytes,File.ReadAllBytes(name));
        }
        finally
        {
            if (target) Undo.ClearUndo(target);
            if (go) Undo.ClearUndo(go);
            if (scene.IsValid()) EditorSceneManager.ClosePreviewScene(scene);
            scene=default;
            if (!string.IsNullOrEmpty(guid) && AssetDatabase.GUIDToAssetPath(guid)==name)
                Assert.IsTrue(AssetDatabase.DeleteAsset(name),"Could not remove owned probe prefab.");
        }
    }
}
