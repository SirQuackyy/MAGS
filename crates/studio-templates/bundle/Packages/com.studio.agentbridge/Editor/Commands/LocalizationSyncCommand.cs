using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text;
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
    /// Imports a CSV produced by the studio's localization_string_extractor
    /// (header <c>Key,English(en)</c>; an optional <c>Id</c> column is ignored) into a
    /// Unity Localization string table collection.
    /// </summary>
    internal static class LocalizationSyncCommand
    {
        [CliCommand("localization_sync", Description = "Add/update string table entries from a Key,<Locale> CSV.")]
        public static object Run(JObject args)
        {
            string csvFull = ProjectPaths.FullUnderProject(CliArgs.RequireStr(args, "csvPath"));
            string tableName = CliArgs.RequireStr(args, "tableCollection");
            string locale = CliArgs.Str(args, "locale", "en");
            if (!File.Exists(csvFull)) throw new CliException("CSV not found: " + csvFull);
#if STUDIO_HAS_LOCALIZATION
            List<KeyValuePair<string, string>> rows = ReadRows(File.ReadAllText(csvFull), locale);
            string assetDir = ProjectPaths.NormalizeAssetPath(CliArgs.Str(args, "assetDirectory", "Assets/_Project/Localization"));

            if (LocalizationEditorSettings.ActiveLocalizationSettings == null)
                throw new CliException("no active Localization Settings asset; create one in Project Settings > Localization first");

            Locale loc = LocalizationEditorSettings.GetLocales().FirstOrDefault(l => l.Identifier.Code == locale);
            bool createdLocale = false;
            if (loc == null)
            {
                AssetFolders.Ensure(assetDir + "/Locales");
                loc = Locale.CreateLocale(locale);
                AssetDatabase.CreateAsset(loc, $"{assetDir}/Locales/{locale}.asset");
                LocalizationEditorSettings.AddLocale(loc);
                createdLocale = true;
            }

            StringTableCollection collection = LocalizationEditorSettings.GetStringTableCollection(tableName);
            bool createdCollection = false;
            if (collection == null)
            {
                AssetFolders.Ensure(assetDir);
                collection = LocalizationEditorSettings.CreateStringTableCollection(tableName, assetDir);
                createdCollection = true;
            }

            var table = collection.GetTable(loc.Identifier) as StringTable;
            if (table == null) table = collection.AddNewTable(loc.Identifier) as StringTable;
            if (table == null) throw new CliException($"could not get or create the '{locale}' table of '{tableName}'");

            int added = 0, updated = 0;
            foreach (KeyValuePair<string, string> row in rows)
            {
                StringTableEntry entry = table.GetEntry(row.Key);
                if (entry == null)
                {
                    table.AddEntry(row.Key, row.Value);
                    added++;
                }
                else if (entry.Value != row.Value)
                {
                    entry.Value = row.Value;
                    updated++;
                }
            }
            EditorUtility.SetDirty(table);
            EditorUtility.SetDirty(table.SharedData);
            AssetDatabase.SaveAssets();

            return new JObject
            {
                ["added"] = added,
                ["updated"] = updated,
                ["available"] = true,
                ["table"] = tableName,
                ["locale"] = locale,
                ["createdCollection"] = createdCollection,
                ["createdLocale"] = createdLocale,
            };
#else
            return new JObject
            {
                ["added"] = 0,
                ["updated"] = 0,
                ["available"] = false,
                ["reason"] = "com.unity.localization is not installed",
            };
#endif
        }

        /// <summary>Returns (key, text) pairs from the column matching <paramref name="locale"/>.</summary>
        internal static List<KeyValuePair<string, string>> ReadRows(string csv, string locale)
        {
            List<List<string>> records = Csv.Parse(csv);
            if (records.Count == 0) throw new CliException("CSV is empty");
            List<string> header = records[0];
            int keyCol = header.FindIndex(h => string.Equals(h.Trim(), "Key", StringComparison.OrdinalIgnoreCase));
            if (keyCol < 0) throw new CliException("CSV header must contain a 'Key' column");
            int valueCol = header.FindIndex(h =>
            {
                string s = h.Trim();
                return string.Equals(s, locale, StringComparison.OrdinalIgnoreCase) ||
                       s.EndsWith("(" + locale + ")", StringComparison.OrdinalIgnoreCase);
            });
            if (valueCol < 0)
            {
                var candidates = Enumerable.Range(0, header.Count)
                    .Where(i => i != keyCol && !string.Equals(header[i].Trim(), "Id", StringComparison.OrdinalIgnoreCase)).ToList();
                if (candidates.Count == 1) valueCol = candidates[0];
                else throw new CliException($"CSV has no column for locale '{locale}' (expected e.g. 'English({locale})')");
            }

            var rows = new List<KeyValuePair<string, string>>();
            for (int r = 1; r < records.Count; r++)
            {
                List<string> rec = records[r];
                if (rec.Count <= keyCol) continue;
                string key = rec[keyCol].Trim();
                if (key.Length == 0) continue;
                string value = valueCol < rec.Count ? rec[valueCol] : "";
                rows.Add(new KeyValuePair<string, string>(key, value));
            }
            return rows;
        }
    }

    /// <summary>Minimal RFC 4180 CSV reader (quoted fields, escaped quotes, embedded newlines).</summary>
    internal static class Csv
    {
        public static List<List<string>> Parse(string text)
        {
            var records = new List<List<string>>();
            var record = new List<string>();
            var field = new StringBuilder();
            bool inQuotes = false;
            bool fieldStarted = false;
            int i = 0;
            if (text.Length > 0 && text[0] == '\uFEFF') i = 1; // BOM

            for (; i < text.Length; i++)
            {
                char c = text[i];
                if (inQuotes)
                {
                    if (c == '"')
                    {
                        if (i + 1 < text.Length && text[i + 1] == '"')
                        {
                            field.Append('"');
                            i++;
                        }
                        else
                        {
                            inQuotes = false;
                        }
                    }
                    else
                    {
                        field.Append(c);
                    }
                    continue;
                }
                switch (c)
                {
                    case '"':
                        inQuotes = true;
                        fieldStarted = true;
                        break;
                    case ',':
                        record.Add(field.ToString());
                        field.Length = 0;
                        fieldStarted = true;
                        break;
                    case '\r':
                        break;
                    case '\n':
                        record.Add(field.ToString());
                        field.Length = 0;
                        if (record.Count > 1 || record[0].Length > 0) records.Add(record);
                        record = new List<string>();
                        fieldStarted = false;
                        break;
                    default:
                        field.Append(c);
                        fieldStarted = true;
                        break;
                }
            }
            if (fieldStarted || field.Length > 0 || record.Count > 0)
            {
                record.Add(field.ToString());
                if (record.Count > 1 || record[0].Length > 0) records.Add(record);
            }
            return records;
        }
    }
}
