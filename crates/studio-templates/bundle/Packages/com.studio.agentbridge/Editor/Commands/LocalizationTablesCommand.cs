using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using Newtonsoft.Json;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;
#if STUDIO_HAS_LOCALIZATION
using UnityEditor.Localization;
using UnityEngine.Localization;
using UnityEngine.Localization.Tables;
#endif

namespace Studio.AgentBridge
{
    /// <summary>
    /// <c>localization_tables</c>: whole-project string table exchange for the studio's
    /// localization autopilot. <c>export</c> returns every String Table Collection with every
    /// locale's value per key; <c>import</c> writes translations back (creating missing locales
    /// and tables). JSON shape: <c>{collections:[{name, locales:[…], entries:[{key, id, smart,
    /// values:{code: text}}]}]}</c> — see docs/agentbridge-protocol.md.
    /// </summary>
    internal static class LocalizationTablesCommand
    {
        [CliCommand("localization_tables",
            Description = "Export all string tables (every locale) as JSON, or import translations (creates missing locales/tables).")]
        public static object Run(JObject args)
        {
            string action = CliArgs.Str(args, "action", "export");
            if (action != "export" && action != "import") throw new CliException("action must be export or import");
#if STUDIO_HAS_LOCALIZATION
            if (LocalizationEditorSettings.ActiveLocalizationSettings == null)
                throw new CliException("no active Localization Settings asset; create one in Project Settings > Localization first");
            return action == "export" ? Export(args) : Import(args);
#else
            return new JObject
            {
                ["available"] = false,
                ["reason"] = "com.unity.localization is not installed",
                ["collections"] = new JArray(),
            };
#endif
        }

#if STUDIO_HAS_LOCALIZATION
        static object Export(JObject args)
        {
            string only = CliArgs.Str(args, "collection");
            var collections = new JArray();
            int entries = 0;
            foreach (StringTableCollection c in LocalizationEditorSettings.GetStringTableCollections())
            {
                if (c == null || c.SharedData == null) continue;
                if (!string.IsNullOrEmpty(only) && c.TableCollectionName != only) continue;
                List<StringTable> tables = c.StringTables.Where(t => t != null).ToList();
                var rows = new JArray();
                foreach (SharedTableData.SharedTableEntry shared in c.SharedData.Entries)
                {
                    var values = new JObject();
                    bool smart = false;
                    foreach (StringTable t in tables)
                    {
                        StringTableEntry e = t.GetEntry(shared.Id);
                        if (e == null || e.Value == null) continue;
                        values[t.LocaleIdentifier.Code] = e.Value;
                        smart |= e.IsSmart;
                    }
                    rows.Add(new JObject
                    {
                        ["key"] = shared.Key,
                        ["id"] = shared.Id,
                        ["smart"] = smart,
                        ["values"] = values,
                    });
                    entries++;
                }
                collections.Add(new JObject
                {
                    ["name"] = c.TableCollectionName,
                    ["locales"] = new JArray(tables.Select(t => t.LocaleIdentifier.Code).ToArray()),
                    ["entries"] = rows,
                });
            }
            var result = new JObject
            {
                ["available"] = true,
                ["locales"] = new JArray(LocalizationEditorSettings.GetLocales().Where(l => l != null).Select(l => l.Identifier.Code).ToArray()),
                ["collections"] = collections,
            };

            string path = CliArgs.Str(args, "path");
            if (string.IsNullOrEmpty(path)) return result;
            string full = ProjectPaths.FullUnderProject(path);
            if (!AtomicFile.TryWrite(full, result.ToString(Formatting.Indented), out string error))
                throw new CliException("could not write " + path + ": " + error);
            return new JObject
            {
                ["available"] = true,
                ["path"] = ProjectPaths.ToRelative(full),
                ["collections"] = collections.Count,
                ["entries"] = entries,
                ["locales"] = result["locales"],
            };
        }

        static object Import(JObject args)
        {
            JObject data = args["data"] as JObject;
            string path = CliArgs.Str(args, "path");
            if (data == null && !string.IsNullOrEmpty(path))
            {
                string full = ProjectPaths.FullUnderProject(path);
                if (!File.Exists(full)) throw new CliException("file not found: " + path);
                try
                {
                    data = JObject.Parse(File.ReadAllText(full));
                }
                catch (JsonException e)
                {
                    throw new CliException("import file is not valid JSON: " + e.Message);
                }
            }
            if (data == null || !(data["collections"] is JArray collections))
                throw new CliException("pass data {collections:[{name, entries:[{key, values:{code: text}}]}]} or path to such a file");

            bool createLocales = CliArgs.Bool(args, "createLocales", true);
            bool createCollections = CliArgs.Bool(args, "createCollections", false);
            string assetDir = ProjectPaths.NormalizeAssetPath(CliArgs.Str(args, "assetDirectory", "Assets/_Project/Localization"));

            int added = 0, updated = 0, unchanged = 0;
            var createdLocales = new JArray();
            var createdTables = new JArray();
            var skipped = new JArray();
            var touched = new HashSet<UnityEngine.Object>();

            foreach (JToken ct in collections)
            {
                string name = (string)ct["name"];
                if (string.IsNullOrEmpty(name) || !(ct["entries"] is JArray rows)) continue;
                StringTableCollection collection = LocalizationEditorSettings.GetStringTableCollection(name);
                if (collection == null)
                {
                    if (!createCollections)
                    {
                        skipped.Add(new JObject { ["collection"] = name, ["reason"] = "no such String Table Collection" });
                        continue;
                    }
                    AssetFolders.Ensure(assetDir);
                    collection = LocalizationEditorSettings.CreateStringTableCollection(name, assetDir);
                }

                var tables = new Dictionary<string, StringTable>();
                foreach (JToken row in rows)
                {
                    string key = (string)row["key"];
                    if (string.IsNullOrEmpty(key) || !(row["values"] is JObject values)) continue;
                    bool smart = JUtil.Bool(row["smart"], false) || IsSmartAnywhere(collection, key);
                    foreach (KeyValuePair<string, JToken> kv in values)
                    {
                        string code = kv.Key;
                        string text = kv.Value != null && kv.Value.Type == JTokenType.String ? (string)kv.Value : null;
                        if (string.IsNullOrEmpty(code) || text == null) continue;
                        if (!tables.TryGetValue(code, out StringTable table))
                        {
                            Locale locale = EnsureLocale(code, createLocales, assetDir, createdLocales);
                            if (locale == null)
                            {
                                skipped.Add(new JObject { ["collection"] = name, ["locale"] = code, ["reason"] = "locale does not exist (createLocales is false)" });
                                tables[code] = null;
                                continue;
                            }
                            table = collection.GetTable(locale.Identifier) as StringTable;
                            if (table == null)
                            {
                                table = collection.AddNewTable(locale.Identifier) as StringTable;
                                if (table != null) createdTables.Add(name + "/" + code);
                            }
                            tables[code] = table;
                        }
                        if (table == null) continue;

                        StringTableEntry entry = table.GetEntry(key);
                        if (entry == null)
                        {
                            entry = table.AddEntry(key, text);
                            if (smart) entry.IsSmart = true;
                            added++;
                        }
                        else if (entry.Value != text)
                        {
                            entry.Value = text;
                            if (smart) entry.IsSmart = true;
                            updated++;
                        }
                        else
                        {
                            unchanged++;
                            continue;
                        }
                        touched.Add(table);
                        touched.Add(table.SharedData);
                    }
                }
            }
            foreach (UnityEngine.Object o in touched) EditorUtility.SetDirty(o);
            AssetDatabase.SaveAssets();

            return new JObject
            {
                ["available"] = true,
                ["added"] = added,
                ["updated"] = updated,
                ["unchanged"] = unchanged,
                ["createdLocales"] = createdLocales,
                ["createdTables"] = createdTables,
                ["skipped"] = skipped,
            };
        }

        static bool IsSmartAnywhere(StringTableCollection collection, string key)
        {
            foreach (StringTable t in collection.StringTables)
            {
                if (t == null) continue;
                StringTableEntry e = t.GetEntry(key);
                if (e != null && e.IsSmart) return true;
            }
            return false;
        }

        static Locale EnsureLocale(string code, bool create, string assetDir, JArray created)
        {
            Locale loc = LocalizationEditorSettings.GetLocales().FirstOrDefault(l => l != null && l.Identifier.Code == code);
            if (loc != null || !create) return loc;
            AssetFolders.Ensure(assetDir + "/Locales");
            loc = Locale.CreateLocale(code);
            AssetDatabase.CreateAsset(loc, $"{assetDir}/Locales/{code}.asset");
            LocalizationEditorSettings.AddLocale(loc);
            created.Add(code);
            return loc;
        }
#endif
    }
}
