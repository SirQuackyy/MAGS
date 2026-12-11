using System;
using System.Collections.Generic;
using System.Linq;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;

namespace Studio.AgentBridge
{
    /// <summary>
    /// Builds the studio's items plan (made from Design/items/*.toml: items, recipes, loot tables)
    /// into the inventory starter kit's ScriptableObjects — ItemDefinition, RecipeDefinition,
    /// LootTable and the ItemDatabase — through SerializedObject (field names are the kit's).
    /// Two passes so references between assets resolve; existing assets are updated in place
    /// (GUIDs and your scene references stay), assets no longer in the plan are reported, never
    /// deleted. Icons are loaded as Sprites; textures not imported as Sprite are switched to
    /// Sprite when <c>fixIconImport</c> (default true).
    /// </summary>
    internal static class ItemsBuildCommand
    {
        const string KitNamespace = "Game.Starter.Items";
        const int MaxEntries = 5000;

        [CliCommand("items_build", Description = "Create/update the inventory kit's item, recipe, loot table and database assets from a studio items plan (Design/items/*.toml).")]
        public static object Run(JObject args)
        {
            if (!(args["plan"] is JObject plan)) throw new CliException("plan is required (the studio builds it from Design/items/*.toml)");
            bool dryRun = CliArgs.Bool(args, "dryRun", false);
            bool fixIcons = CliArgs.Bool(args, "fixIconImport", true);
            Type itemT = Find("ItemDefinition"), recipeT = Find("RecipeDefinition"), tableT = Find("LootTable"), dbT = Find("ItemDatabase");

            JArray items = plan["items"] as JArray ?? new JArray();
            JArray recipes = plan["recipes"] as JArray ?? new JArray();
            JArray tables = plan["tables"] as JArray ?? new JArray();
            if (items.Count + recipes.Count + tables.Count > MaxEntries) throw new CliException($"plan too large (> {MaxEntries} entries)");

            var created = new JArray();
            var updated = new JArray();
            var unchanged = new JArray();
            var warnings = new JArray();
            var missingIcons = new JArray();
            var iconImports = new JArray();

            var itemAssets = new Dictionary<string, ScriptableObject>();
            var recipeAssets = new Dictionary<string, ScriptableObject>();
            var tableAssets = new Dictionary<string, ScriptableObject>();

            // ---------------------------------------------------------------- pass 1: assets
            foreach (JObject e in items.OfType<JObject>()) LoadOrCreate(e, itemT, itemAssets, created, dryRun);
            foreach (JObject e in recipes.OfType<JObject>()) LoadOrCreate(e, recipeT, recipeAssets, created, dryRun);
            foreach (JObject e in tables.OfType<JObject>()) LoadOrCreate(e, tableT, tableAssets, created, dryRun);
            string dbPath = ProjectPaths.NormalizeAssetPath(CliArgs.Str(plan, "database", "Assets/_Project/Data/Items/Resources/ItemDatabase.asset"));

            if (dryRun)
            {
                if (AssetDatabase.LoadAssetAtPath<ScriptableObject>(dbPath) == null) created.Add(dbPath);
                return new JObject
                {
                    ["dryRun"] = true,
                    ["wouldCreate"] = created,
                    ["items"] = items.Count,
                    ["recipes"] = recipes.Count,
                    ["tables"] = tables.Count,
                };
            }

            // ---------------------------------------------------------------- pass 2: fields
            // (no StartAssetEditing: icon re-imports below must finish before the sprites load)
            {
                foreach (JObject e in items.OfType<JObject>())
                {
                    string id = CliArgs.Str(e, "id", "");
                    if (!itemAssets.TryGetValue(id, out ScriptableObject asset)) continue;
                    var so = new SerializedObject(asset);
                    SetString(so, "id", id);
                    SetString(so, "displayName", CliArgs.Str(e, "name", id));
                    SetString(so, "description", CliArgs.Str(e, "description", ""));
                    SetString(so, "category", CliArgs.Str(e, "category", "misc"));
                    SetString(so, "rarity", CliArgs.Str(e, "rarity", "common"));
                    SetInt(so, "maxStack", Math.Max(1, CliArgs.Int(e, "maxStack", 1)));
                    SetFloat(so, "weight", CliArgs.Float(e, "weight", 0f));
                    SetFloat(so, "value", CliArgs.Float(e, "value", 0f));
                    SetString(so, "equipSlot", CliArgs.Str(e, "slot", ""));
                    SetBool(so, "consumable", CliArgs.Bool(e, "consumable", false));
                    SetList(so, "stats", e["stats"] as JArray, (p, x) =>
                    {
                        p.FindPropertyRelative("stat").stringValue = (string)x["stat"] ?? "";
                        p.FindPropertyRelative("value").floatValue = (float?)x["value"] ?? 0f;
                    });
                    SetList(so, "effects", e["effects"] as JArray, (p, x) =>
                    {
                        p.FindPropertyRelative("stat").stringValue = (string)x["stat"] ?? "";
                        p.FindPropertyRelative("amount").floatValue = (float?)x["amount"] ?? 0f;
                        p.FindPropertyRelative("duration").floatValue = (float?)x["duration"] ?? 0f;
                        p.FindPropertyRelative("ability").stringValue = (string)x["ability"] ?? "";
                    });
                    SetList(so, "tags", e["tags"] as JArray, (p, x) => p.stringValue = (string)x ?? "");
                    string icon = (string)e["icon"];
                    Sprite sprite = string.IsNullOrEmpty(icon) ? null : LoadSprite(icon, fixIcons, iconImports, warnings);
                    if (sprite == null) missingIcons.Add(id);
                    SerializedProperty iconProp = so.FindProperty("icon");
                    if (iconProp != null && (sprite != null || iconProp.objectReferenceValue == null)) iconProp.objectReferenceValue = sprite;
                    Track(so, asset, created, updated, unchanged);
                }
                foreach (JObject e in recipes.OfType<JObject>())
                {
                    string id = CliArgs.Str(e, "id", "");
                    if (!recipeAssets.TryGetValue(id, out ScriptableObject asset)) continue;
                    var so = new SerializedObject(asset);
                    SetString(so, "id", id);
                    SetString(so, "displayName", CliArgs.Str(e, "name", id));
                    SetString(so, "station", CliArgs.Str(e, "station", ""));
                    SetFloat(so, "craftSeconds", CliArgs.Float(e, "seconds", 0f));
                    SetString(so, "unlockFlag", CliArgs.Str(e, "unlock", ""));
                    SetList(so, "inputs", e["inputs"] as JArray, (p, x) => SetAmount(p, x, itemAssets, warnings, id));
                    SetList(so, "outputs", e["outputs"] as JArray, (p, x) => SetAmount(p, x, itemAssets, warnings, id));
                    Track(so, asset, created, updated, unchanged);
                }
                foreach (JObject e in tables.OfType<JObject>())
                {
                    string id = CliArgs.Str(e, "id", "");
                    if (!tableAssets.TryGetValue(id, out ScriptableObject asset)) continue;
                    var so = new SerializedObject(asset);
                    SetString(so, "id", id);
                    SetInt(so, "rollsMin", Math.Max(0, CliArgs.Int(e, "rollsMin", 1)));
                    SetInt(so, "rollsMax", Math.Max(0, CliArgs.Int(e, "rollsMax", 1)));
                    SetFloat(so, "emptyWeight", Math.Max(0f, CliArgs.Float(e, "emptyWeight", 0f)));
                    SetString(so, "pityRarity", CliArgs.Str(e, "pityRarity", ""));
                    SetInt(so, "pityAfter", Math.Max(0, CliArgs.Int(e, "pityAfter", 0)));
                    SetList(so, "entries", e["entries"] as JArray, (p, x) =>
                    {
                        string item = (string)x["item"] ?? "";
                        string table = (string)x["table"] ?? "";
                        p.FindPropertyRelative("item").objectReferenceValue = Lookup(itemAssets, item, "item", id, warnings);
                        p.FindPropertyRelative("table").objectReferenceValue = Lookup(tableAssets, table, "table", id, warnings);
                        p.FindPropertyRelative("weight").floatValue = (float?)x["weight"] ?? 1f;
                        p.FindPropertyRelative("min").intValue = (int?)x["min"] ?? 1;
                        p.FindPropertyRelative("max").intValue = (int?)x["max"] ?? 1;
                        p.FindPropertyRelative("rarity").stringValue = (string)x["rarity"] ?? "";
                    });
                    SetList(so, "guaranteed", e["guaranteed"] as JArray, (p, x) => SetAmount(p, x, itemAssets, warnings, id));
                    Track(so, asset, created, updated, unchanged);
                }

                // ---------------------------------------------------------------- database
                ScriptableObject db = AssetDatabase.LoadAssetAtPath(dbPath, dbT) as ScriptableObject;
                bool newDb = db == null;
                if (newDb)
                {
                    AssetFolders.Ensure(dbPath.Substring(0, dbPath.LastIndexOf('/')));
                    db = ScriptableObject.CreateInstance(dbT);
                    AssetDatabase.CreateAsset(db, dbPath);
                    created.Add(dbPath);
                }
                var dbo = new SerializedObject(db);
                SetRefs(dbo, "items", itemAssets.Values);
                SetRefs(dbo, "recipes", recipeAssets.Values);
                SetRefs(dbo, "lootTables", tableAssets.Values);
                if (!newDb) Track(dbo, db, created, updated, unchanged);
                else dbo.ApplyModifiedPropertiesWithoutUndo();
            }
            AssetDatabase.SaveAssets();

            string folder = ProjectPaths.NormalizeAssetPath(CliArgs.Str(plan, "folder", "Assets/_Project/Data/Items"));
            var orphans = new JArray();
            var inPlan = new HashSet<string>(itemAssets.Values.Concat(recipeAssets.Values).Concat(tableAssets.Values).Select(AssetDatabase.GetAssetPath));
            if (AssetDatabase.IsValidFolder(folder))
            {
                foreach (Type t in new[] { itemT, recipeT, tableT })
                {
                    foreach (string guid in AssetDatabase.FindAssets("t:" + t.Name, new[] { folder }))
                    {
                        string p = AssetDatabase.GUIDToAssetPath(guid);
                        if (AssetDatabase.GetMainAssetTypeAtPath(p) == t && !inPlan.Contains(p)) orphans.Add(p);
                    }
                }
            }
            return new JObject
            {
                ["created"] = created,
                ["updated"] = updated,
                ["unchanged"] = unchanged.Count,
                ["database"] = dbPath,
                ["missingIcons"] = missingIcons,
                ["iconImportsFixed"] = iconImports,
                ["orphans"] = orphans,
                ["warnings"] = warnings,
            };
        }

        static Type Find(string name)
        {
            string full = KitNamespace + "." + name;
            Type t = TypeCache.GetTypesDerivedFrom<ScriptableObject>().FirstOrDefault(x => x.FullName == full);
            if (t == null)
                throw new CliException($"the inventory starter kit is not installed or not compiled ({full} missing) — run unity_starter_kit_install kit=inventory, then unity_compile");
            return t;
        }

        static void LoadOrCreate(JObject e, Type type, Dictionary<string, ScriptableObject> into, JArray created, bool dryRun)
        {
            string id = CliArgs.Str(e, "id", "");
            if (string.IsNullOrEmpty(id) || into.ContainsKey(id)) return;
            string path = ProjectPaths.NormalizeAssetPath(CliArgs.Str(e, "asset", ""));
            if (!path.EndsWith(".asset", StringComparison.OrdinalIgnoreCase)) throw new CliException("asset paths must end with .asset: " + path);
            var existing = AssetDatabase.LoadAssetAtPath(path, type) as ScriptableObject;
            if (existing != null)
            {
                into[id] = existing;
                return;
            }
            if (AssetDatabase.LoadAssetAtPath<UnityEngine.Object>(path) != null) throw new CliException($"{path} exists but is not a {type.Name} — move it away first");
            created.Add(path);
            if (dryRun) return;
            AssetFolders.Ensure(path.Substring(0, path.LastIndexOf('/')));
            ScriptableObject so = ScriptableObject.CreateInstance(type);
            AssetDatabase.CreateAsset(so, path);
            into[id] = so;
        }

        static void Track(SerializedObject so, ScriptableObject asset, JArray created, JArray updated, JArray unchanged)
        {
            string path = AssetDatabase.GetAssetPath(asset);
            bool changed = so.ApplyModifiedPropertiesWithoutUndo();
            if (changed) EditorUtility.SetDirty(asset);
            if (created.Any(c => (string)c == path)) return;
            if (changed) updated.Add(path);
            else unchanged.Add(path);
        }

        static UnityEngine.Object Lookup(Dictionary<string, ScriptableObject> assets, string id, string kind, string owner, JArray warnings)
        {
            if (string.IsNullOrEmpty(id)) return null;
            if (assets.TryGetValue(id, out ScriptableObject a)) return a;
            warnings.Add($"{owner}: unknown {kind} `{id}` (fix Design/items and run the check)");
            return null;
        }

        static void SetAmount(SerializedProperty p, JToken x, Dictionary<string, ScriptableObject> items, JArray warnings, string owner)
        {
            p.FindPropertyRelative("item").objectReferenceValue = Lookup(items, (string)x["item"] ?? "", "item", owner, warnings);
            p.FindPropertyRelative("count").intValue = Math.Max(1, (int?)x["count"] ?? 1);
        }

        static Sprite LoadSprite(string path, bool fix, JArray fixedImports, JArray warnings)
        {
            string p = ProjectPaths.NormalizeAssetPath(path);
            Sprite s = AssetDatabase.LoadAssetAtPath<Sprite>(p);
            if (s != null) return s;
            if (!(AssetImporter.GetAtPath(p) is TextureImporter ti))
            {
                warnings.Add($"icon {p} is not an image in the project");
                return null;
            }
            if (!fix)
            {
                warnings.Add($"icon {p} is not imported as a Sprite (Texture Type → Sprite)");
                return null;
            }
            ti.textureType = TextureImporterType.Sprite;
            ti.spriteImportMode = SpriteImportMode.Single;
            ti.SaveAndReimport();
            fixedImports.Add(p);
            return AssetDatabase.LoadAssetAtPath<Sprite>(p);
        }

        static void SetList(SerializedObject so, string field, JArray values, Action<SerializedProperty, JToken> set)
        {
            SerializedProperty list = so.FindProperty(field);
            if (list == null || !list.isArray) return;
            int n = values?.Count ?? 0;
            list.arraySize = n;
            for (int i = 0; i < n; i++) set(list.GetArrayElementAtIndex(i), values[i]);
        }

        static void SetRefs(SerializedObject so, string field, IEnumerable<ScriptableObject> values)
        {
            SerializedProperty list = so.FindProperty(field);
            if (list == null || !list.isArray) return;
            var v = values.Where(x => x != null).OrderBy(AssetDatabase.GetAssetPath, StringComparer.Ordinal).ToList();
            list.arraySize = v.Count;
            for (int i = 0; i < v.Count; i++) list.GetArrayElementAtIndex(i).objectReferenceValue = v[i];
        }

        static void SetString(SerializedObject so, string field, string value)
        {
            SerializedProperty p = so.FindProperty(field);
            if (p != null) p.stringValue = value ?? "";
        }

        static void SetInt(SerializedObject so, string field, int value)
        {
            SerializedProperty p = so.FindProperty(field);
            if (p != null) p.intValue = value;
        }

        static void SetFloat(SerializedObject so, string field, float value)
        {
            SerializedProperty p = so.FindProperty(field);
            if (p != null) p.floatValue = value;
        }

        static void SetBool(SerializedObject so, string field, bool value)
        {
            SerializedProperty p = so.FindProperty(field);
            if (p != null) p.boolValue = value;
        }
    }
}
