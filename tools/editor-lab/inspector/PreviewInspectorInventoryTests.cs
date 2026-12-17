// Disposable North Pier EditMode only. Compare the picker with independently
// exported public classes, without constructing any discovered component.
using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Security.Cryptography;
using System.Text;
using Newtonsoft.Json.Linq;
using NUnit.Framework;
using UnityEditor;
using UnityEditor.Compilation;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

public sealed class PreviewInspectorInventoryTests
{
    const string Source = "Assets/Tests/PreviewInspectorInventoryTests.cs";
    const string Bridge = "Packages/com.studio.agentbridge/Editor/Commands/";
    const BindingFlags Static = BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic;
    const int PageSize = 8;

    static string Digest(string file)
    {
        using (var sha = SHA256.Create())
            return BitConverter.ToString(sha.ComputeHash(File.ReadAllBytes(file))).Replace("-", "").ToLowerInvariant();
    }

    static string Policy(Type t, HashSet<string> editorOnly, bool indexed)
    {
        if (t.IsAbstract) return "abstract";
        if (t.ContainsGenericParameters) return "open-generic";
        if (t.IsDefined(typeof(ObsoleteAttribute), true)) return "obsolete";
        var name = t.Assembly.GetName().Name;
        if (editorOnly.Contains(name) || name.StartsWith("UnityEditor", StringComparison.Ordinal)
            || name.EndsWith(".Editor", StringComparison.Ordinal)) return "editor-only";
        var menu = t.GetCustomAttribute<AddComponentMenu>(false);
        if (menu != null && string.IsNullOrWhiteSpace(menu.componentMenu)) return "hidden-menu";
        return indexed ? "catalog" : "not-indexed";
    }

    static List<JObject> ReadPages(GameObject target, Type service, out int pages)
    {
        var method = service.GetMethod("Page", Static);
        JObject Page(int page) => (JObject)method.Invoke(null, new object[] {
            target, new JObject { ["query"] = "", ["page"] = page }
        });
        var first = Page(0);
        int count = (int)first["count"];
        Assert.Greater(count, PageSize);
        pages = (count + PageSize - 1) / PageSize;
        string signature = (string)first["signature"];
        Assert.IsNotEmpty(signature);
        var rows = new List<JObject>(count);
        for (int n = 0; n < pages; n++)
        {
            var page = n == 0 ? first : Page(n);
            Assert.AreEqual(n, (int)page["page"]);
            Assert.AreEqual(pages, (int)page["pages"]);
            Assert.AreEqual(count, (int)page["count"]);
            Assert.AreEqual("", (string)page["query"]);
            Assert.AreEqual(signature, (string)page["signature"]);
            var items = (JArray)page["items"];
            Assert.AreEqual(Math.Min(PageSize, count - n * PageSize), items.Count);
            foreach (JObject row in items)
            {
                Assert.IsNotEmpty((string)row["name"]);
                Assert.IsNotEmpty((string)row["menu"]);
                Assert.IsNotEmpty((string)row["type"]);
                Assert.AreEqual(JTokenType.String, row["reason"].Type);
                rows.Add(row);
            }
        }
        Assert.AreEqual(count, rows.Select(row => (string)row["type"]).Distinct().Count());
        Assert.IsTrue(JToken.DeepEquals(first, Page(0)), "Opening later pages changed the first page");
        return rows;
    }

    [Test]
    public void EveryInstalledPublicComponentHasAnAccountedPickerOutcome()
    {
        var root = new DirectoryInfo(Directory.GetCurrentDirectory());
        if (root.Name != "Lab" || Directory.Exists(".git") || File.Exists(".git") ||
            !File.Exists(".mags-disposable") || !File.Exists(".mags-inspector-probe") ||
            !File.Exists("Assets/North Pier.unity") || !File.Exists("Assets/Editor/PierLab.cs") ||
            !File.Exists("Assets/MagsInspectorProbeFields.cs") || !File.Exists(Source))
            Assert.Ignore("Requires the opted-in North Pier Inspector fixture.");
        Assert.IsFalse(EditorApplication.isPlayingOrWillChangePlaymode);
        Assert.IsTrue(Directory.Exists("Library"));
        Assert.IsFalse((File.GetAttributes("Library") & FileAttributes.ReparsePoint) != 0);
        var selection = Selection.objects;
        var active = SceneManager.GetActiveScene();
        bool dirty = active.isDirty;
        var scene = EditorSceneManager.NewPreviewScene();
        JObject receipt;
        try
        {
            var go = new GameObject("MAGS Inspector inventory");
            SceneManager.MoveGameObjectToScene(go, scene);
            var undo = Undo.GetCurrentGroup();
            var original = go.GetComponents<Component>();
            var service = AppDomain.CurrentDomain.GetAssemblies()
                .Select(a => a.GetType("Studio.AgentBridge.InspectorCatalog")).Single(t => t != null);
            var rows = ReadPages(go, service, out var pages);
            var slots = rows.Select((row, i) => new { id = (string)row["type"], slot = i + 1 })
                .ToDictionary(pair => pair.id, pair => pair.slot, StringComparer.Ordinal);
            var editorOnly = new HashSet<string>(CompilationPipeline.GetAssemblies()
                .Where(a => (a.flags & UnityEditor.Compilation.AssemblyFlags.EditorAssembly) != 0)
                .Select(a => a.name), StringComparer.Ordinal);

            // Do not take the picker's own TypeCache list as the universe. All
            // public subclasses in the loaded, non-dynamic assemblies count.
            // Unresolvable exported types fail the test rather than shrinking it.
            var assemblies = AppDomain.CurrentDomain.GetAssemblies();
            var exported = new HashSet<Type>(assemblies.Where(a => !a.IsDynamic)
                .SelectMany(a => a.GetExportedTypes()).Where(t => t.IsClass && t.IsVisible &&
                    t.IsSubclassOf(typeof(Component))));
            var indexed = new HashSet<Type>(TypeCache.GetTypesDerivedFrom<Component>());
            Assert.IsTrue(indexed.Where(t => t.IsVisible && !t.Assembly.IsDynamic).All(exported.Contains),
                "A public Unity component was absent from the exported type inventory");
            var expected = exported.Concat(indexed.Where(t => !t.IsVisible && !t.Assembly.IsDynamic))
                .Where(t => Policy(t, editorOnly, indexed.Contains(t)) == "catalog")
                .OrderBy(t => ObjectNames.NicifyVariableName(t.Name), StringComparer.OrdinalIgnoreCase)
                .ThenBy(t => t.AssemblyQualifiedName, StringComparer.Ordinal).ToList();
            CollectionAssert.AreEqual(expected.Select(t => t.AssemblyQualifiedName),
                rows.Select(r => (string)r["type"]), "Unexpected picker membership, order or page boundary");

            var outcomes = new JArray();
            foreach (var t in exported.Concat(expected.Where(t => !t.IsVisible))
                .OrderBy(t => t.AssemblyQualifiedName, StringComparer.Ordinal))
            {
                bool cached = indexed.Contains(t);
                var classification = Policy(t, editorOnly, cached);
                bool listed = slots.TryGetValue(t.AssemblyQualifiedName, out int slot);
                Assert.AreEqual(classification == "catalog", listed, t.FullName);
                string reason = listed ? (string)rows[slot - 1]["reason"] : "";
                outcomes.Add(new JObject {
                    ["type"] = t.FullName, ["assembly"] = t.Assembly.GetName().Name,
                    ["public"] = t.IsVisible, ["indexed"] = cached, ["slot"] = slot,
                    ["outcome"] = listed ? (reason == "" ? "offered" : "blocked") : classification,
                    ["reason"] = reason
                });
            }
            // Eligible means the picker offers a review on this empty object.
            // It is not evidence of adding, editing or rendering a native drawer.
            foreach (var t in new[] { typeof(BoxCollider), typeof(Rigidbody), typeof(Rigidbody2D),
                exported.Single(t => t.FullName == "MagsInspectorProbeFields" &&
                    t.Assembly.GetName().Name == "Assembly-CSharp") })
                Assert.AreEqual("", (string)rows[slots[t.AssemblyQualifiedName] - 1]["reason"], t.Name);
            Assert.IsNotEmpty((string)rows[slots[typeof(MeshRenderer).AssemblyQualifiedName] - 1]["reason"]);
            CollectionAssert.AreEqual(original, go.GetComponents<Component>());
            Assert.AreEqual(undo, Undo.GetCurrentGroup());
            receipt = new JObject {
                ["schema"] = 1, ["unityVersion"] = Application.unityVersion,
                ["scope"] = "loaded-public-components-empty-object", ["testSha256"] = Digest(Source),
                ["catalogSha256"] = Digest(Bridge + "InspectorCatalog.cs"),
                ["editSha256"] = Digest(Bridge + "EditorInspectorEdit.cs"),
                ["assemblies"] = assemblies.Count(a => !a.IsDynamic),
                ["dynamicSkipped"] = assemblies.Count(a => a.IsDynamic),
                ["publicComponents"] = exported.Count, ["count"] = rows.Count, ["pages"] = pages,
                ["pageSize"] = PageSize, ["outcomes"] = outcomes
            };
        }
        finally
        {
            EditorSceneManager.ClosePreviewScene(scene);
        }
        CollectionAssert.AreEqual(selection, Selection.objects);
        Assert.AreEqual(active, SceneManager.GetActiveScene());
        Assert.AreEqual(dirty, active.isDirty);
        string output = "Library/MagsInspectorInventory-" + Guid.NewGuid().ToString("N") + ".json";
        using (var stream = new FileStream(output, FileMode.CreateNew, FileAccess.Write, FileShare.None))
        using (var writer = new StreamWriter(stream, new UTF8Encoding(false)))
            writer.Write(receipt.ToString(Newtonsoft.Json.Formatting.None));
    }
}
