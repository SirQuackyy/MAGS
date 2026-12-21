using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Security.Cryptography;
using System.Text;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;

namespace Studio.AgentBridge
{
    /// <summary>
    /// Balance sheets: every ScriptableObject asset of one type as a CSV table (one row per asset,
    /// key columns <c>guid,path</c>, then one column per serialized primitive / enum / string /
    /// vector / color property path, nested [Serializable] structs flattened as <c>a.b</c>), and
    /// the edited CSV imported back through SerializedObject (Undo-recorded, type-checked per cell).
    /// Arrays, object references and other complex properties are reported as skipped.
    /// </summary>
    internal static class DataTableCommand
    {
        const int MaxAssets = 5000;
        const int MaxChanges = 500;
        static readonly CultureInfo Inv = CultureInfo.InvariantCulture;

        [CliCommand("data_table", Description = "Export ScriptableObjects of one type to CSV (one row per asset) or import an edited CSV back (Undo-recorded, type-checked); action: types|export|import.")]
        public static object Run(JObject args)
        {
            string action = CliArgs.Str(args, "action", "export");
            switch (action)
            {
                case "types":
                    return ListTypes(args);
                case "export":
                    return Export(args);
                case "import":
                    return Import(args);
                default:
                    throw new CliException("action must be types, export or import");
            }
        }

        [CliCommand("data_table_reviewed", Description = "Validate or apply a reviewed Balance draft in the attached Editor.")]
        public static object Reviewed(JObject args)
        {
            if (Application.isBatchMode || EditorApplication.isPlayingOrWillChangePlaymode ||
                EditorApplication.isCompiling || EditorApplication.isUpdating ||
                (string)args["editorEpoch"] != Bridge.Epoch)
                throw new CliException("Balance review requires the attached Editor in Edit Mode.");

            string op = CliArgs.RequireStr(args, "op");
            if (op != "validate" && op != "apply") throw new CliException("Invalid Balance review action.");
            string type = CliArgs.RequireStr(args, "type");
            string candidate = CliArgs.RequireStr(args, "csv");
            if (Encoding.UTF8.GetByteCount(candidate) > 4 * 1024 * 1024)
                throw new CliException("The Balance draft exceeds 4 MiB.");

            var exportArgs = new JObject { ["type"] = type };
            string current = (string)Export(exportArgs)["csv"];
            if (Hash(current) != CliArgs.RequireStr(args, "baseline"))
                throw new CliException("Unity values changed since this table opened. Reopen it before applying.");

            var original = Csv.Read(current);
            var draft = Csv.Read(candidate);
            if (draft.Count != original.Count || !draft[0].SequenceEqual(original[0]) ||
                draft.Skip(1).Any(row => row.Count != original[0].Count) ||
                !draft.Skip(1).Select(row => (row[0], row[1])).OrderBy(row => row.Item1, StringComparer.Ordinal)
                    .SequenceEqual(original.Skip(1).Select(row => (row[0], row[1])).OrderBy(row => row.Item1, StringComparer.Ordinal)))
                throw new CliException("Balance row identities or columns changed.");

            Type expected = TypeResolver.DerivedType(type, typeof(ScriptableObject));
            JObject validation = ImportTable(draft, expected, true, null);
            int changed = (int)validation["changedCells"];
            if (changed > MaxChanges) throw new CliException($"Review at most {MaxChanges} changed cells at a time.");
            string review = Hash(candidate + "\\n" + validation["changes"].ToString(Newtonsoft.Json.Formatting.None));
            bool ready = changed > 0 && !validation["errors"].HasValues;
            if (op == "validate")
            {
                if (ready) validation["review"] = review;
                return validation;
            }
            if (!ready || review != CliArgs.RequireStr(args, "review"))
                throw new CliException("The draft does not match its successful Unity validation. Validate it again.");

            var result = ImportTable(draft, expected, false, expected.Name, save: false);
            result["csv"] = Export(exportArgs)["csv"];
            return result;
        }

        static string Hash(string text)
        {
            using (var sha = SHA256.Create())
                return BitConverter.ToString(sha.ComputeHash(Encoding.UTF8.GetBytes(text))).Replace("-", "").ToLowerInvariant();
        }

        // ------------------------------------------------------------------ discovery

        static string[] Folders(JObject args)
        {
            string folder = CliArgs.Str(args, "folder");
            string type = CliArgs.Str(args, "type");
            if (string.IsNullOrEmpty(folder) && type != null && type.StartsWith("Assets/", StringComparison.Ordinal)) folder = type;
            if (string.IsNullOrEmpty(folder)) return new[] { "Assets" };
            folder = ProjectPaths.NormalizeAssetPath(folder);
            if (!AssetDatabase.IsValidFolder(folder)) throw new CliException("not a folder: " + folder);
            return new[] { folder };
        }

        static bool IsEngineType(Type t)
        {
            string asm = t.Assembly.GetName().Name ?? "";
            return asm.StartsWith("Unity", StringComparison.Ordinal) || asm.StartsWith("UnityEngine", StringComparison.Ordinal) ||
                   asm.StartsWith("UnityEditor", StringComparison.Ordinal) || asm == "Studio.AgentBridge.Editor" ||
                   typeof(EditorWindow).IsAssignableFrom(t) || typeof(Editor).IsAssignableFrom(t);
        }

        /// <summary>(path, type) of ScriptableObject main assets under the folders.</summary>
        static List<KeyValuePair<string, Type>> FindScriptableObjects(string[] folders)
        {
            var list = new List<KeyValuePair<string, Type>>();
            foreach (string guid in AssetDatabase.FindAssets("t:ScriptableObject", folders))
            {
                string path = AssetDatabase.GUIDToAssetPath(guid);
                if (!path.EndsWith(".asset", StringComparison.OrdinalIgnoreCase)) continue;
                Type t = AssetDatabase.GetMainAssetTypeAtPath(path);
                if (t == null || !typeof(ScriptableObject).IsAssignableFrom(t)) continue;
                list.Add(new KeyValuePair<string, Type>(path, t));
                if (list.Count > MaxAssets * 4) break;
            }
            return list;
        }

        static object ListTypes(JObject args)
        {
            bool all = CliArgs.Bool(args, "includeEngineTypes", false);
            var counts = new Dictionary<Type, int>();
            foreach (KeyValuePair<string, Type> kv in FindScriptableObjects(Folders(args)))
            {
                if (!all && IsEngineType(kv.Value)) continue;
                counts.TryGetValue(kv.Value, out int n);
                counts[kv.Value] = n + 1;
            }
            var types = new JArray();
            foreach (KeyValuePair<Type, int> kv in counts.OrderByDescending(k => k.Value).ThenBy(k => k.Key.FullName, StringComparer.Ordinal))
            {
                types.Add(new JObject { ["type"] = kv.Key.FullName, ["name"] = kv.Key.Name, ["assets"] = kv.Value, ["assembly"] = kv.Key.Assembly.GetName().Name });
            }
            return new JObject { ["types"] = types };
        }

        static Type ResolveType(JObject args, string[] folders)
        {
            string name = CliArgs.Str(args, "type");
            if (!string.IsNullOrEmpty(name) && !name.StartsWith("Assets/", StringComparison.Ordinal))
                return TypeResolver.DerivedType(name, typeof(ScriptableObject));
            List<Type> inFolder = FindScriptableObjects(folders).Select(k => k.Value).Where(t => !IsEngineType(t)).Distinct().ToList();
            if (inFolder.Count == 1) return inFolder[0];
            if (inFolder.Count == 0) throw new CliException("no ScriptableObject assets in " + string.Join(", ", folders));
            throw new CliException("the folder has several ScriptableObject types; pass type: " + string.Join(", ", inFolder.Select(t => t.FullName)));
        }

        // ------------------------------------------------------------------ columns

        static bool Supported(SerializedProperty p)
        {
            switch (p.propertyType)
            {
                case SerializedPropertyType.Integer:
                case SerializedPropertyType.Boolean:
                case SerializedPropertyType.Float:
                case SerializedPropertyType.String:
                case SerializedPropertyType.Enum:
                case SerializedPropertyType.Vector2:
                case SerializedPropertyType.Vector3:
                case SerializedPropertyType.Vector4:
                case SerializedPropertyType.Vector2Int:
                case SerializedPropertyType.Vector3Int:
                case SerializedPropertyType.Color:
                case SerializedPropertyType.LayerMask:
                case SerializedPropertyType.Character:
                    return true;
                default:
                    return false;
            }
        }

        static string Kind(SerializedProperty p)
        {
            switch (p.propertyType)
            {
                case SerializedPropertyType.Integer:
                case SerializedPropertyType.LayerMask:
                    return "int";
                case SerializedPropertyType.Float:
                    return p.type == "double" ? "double" : "float";
                case SerializedPropertyType.Boolean:
                    return "bool";
                case SerializedPropertyType.Enum:
                    return "enum";
                case SerializedPropertyType.String:
                case SerializedPropertyType.Character:
                    return "string";
                default:
                    return p.propertyType.ToString().ToLowerInvariant();
            }
        }

        /// <summary>Leaf columns (property paths) of an asset, plus skipped properties with reasons.</summary>
        static void Columns(SerializedObject so, List<JObject> columns, JArray skipped)
        {
            SerializedProperty it = so.GetIterator();
            bool enter = true;
            while (it.NextVisible(enter))
            {
                enter = false;
                if (it.propertyPath == "m_Script") continue;
                if (Supported(it))
                {
                    var col = new JObject { ["name"] = it.propertyPath, ["kind"] = Kind(it) };
                    if (it.propertyType == SerializedPropertyType.Enum) col["enumNames"] = new JArray(it.enumNames.Cast<object>().ToArray());
                    columns.Add(col);
                    continue;
                }
                if (it.propertyType == SerializedPropertyType.Generic && !it.isArray && it.hasVisibleChildren)
                {
                    enter = true; // flatten nested [Serializable] structs/classes
                    continue;
                }
                string reason = it.isArray ? "array/list" : it.propertyType == SerializedPropertyType.ObjectReference ? "object reference" : it.propertyType.ToString();
                skipped.Add(new JObject { ["column"] = it.propertyPath, ["reason"] = reason });
            }
        }

        // ------------------------------------------------------------------ cell format

        static string F(float v) => v.ToString("R", Inv);

        static string Read(SerializedProperty p)
        {
            switch (p.propertyType)
            {
                case SerializedPropertyType.Integer:
                    return p.longValue.ToString(Inv);
                case SerializedPropertyType.LayerMask:
                    return p.intValue.ToString(Inv);
                case SerializedPropertyType.Boolean:
                    return p.boolValue ? "true" : "false";
                case SerializedPropertyType.Float:
                    return p.type == "double" ? p.doubleValue.ToString("R", Inv) : F(p.floatValue);
                case SerializedPropertyType.String:
                    return p.stringValue ?? "";
                case SerializedPropertyType.Character:
                    return ((char)p.intValue).ToString();
                case SerializedPropertyType.Enum:
                {
                    int i = p.enumValueIndex;
                    string[] names = p.enumNames;
                    return i >= 0 && i < names.Length ? names[i] : p.intValue.ToString(Inv);
                }
                case SerializedPropertyType.Vector2:
                    return F(p.vector2Value.x) + ";" + F(p.vector2Value.y);
                case SerializedPropertyType.Vector3:
                {
                    Vector3 v = p.vector3Value;
                    return F(v.x) + ";" + F(v.y) + ";" + F(v.z);
                }
                case SerializedPropertyType.Vector4:
                {
                    Vector4 v = p.vector4Value;
                    return F(v.x) + ";" + F(v.y) + ";" + F(v.z) + ";" + F(v.w);
                }
                case SerializedPropertyType.Vector2Int:
                    return p.vector2IntValue.x.ToString(Inv) + ";" + p.vector2IntValue.y.ToString(Inv);
                case SerializedPropertyType.Vector3Int:
                {
                    Vector3Int v = p.vector3IntValue;
                    return v.x.ToString(Inv) + ";" + v.y.ToString(Inv) + ";" + v.z.ToString(Inv);
                }
                case SerializedPropertyType.Color:
                {
                    Color c = p.colorValue;
                    return F(c.r) + ";" + F(c.g) + ";" + F(c.b) + ";" + F(c.a);
                }
                default:
                    return "";
            }
        }

        static float[] Floats(string s, int n)
        {
            string[] parts = s.Split(';');
            if (parts.Length != n) throw new FormatException($"expected {n} numbers separated by ';'");
            var r = new float[n];
            for (int i = 0; i < n; i++)
            {
                if (!float.TryParse(parts[i].Trim(), NumberStyles.Float, Inv, out r[i])) throw new FormatException($"'{parts[i]}' is not a number");
            }
            return r;
        }

        static int[] Ints(string s, int n)
        {
            string[] parts = s.Split(';');
            if (parts.Length != n) throw new FormatException($"expected {n} whole numbers separated by ';'");
            var r = new int[n];
            for (int i = 0; i < n; i++)
            {
                if (!int.TryParse(parts[i].Trim(), NumberStyles.Integer, Inv, out r[i])) throw new FormatException($"'{parts[i]}' is not a whole number");
            }
            return r;
        }

        /// <summary>Parses <paramref name="s"/> into the property; throws FormatException with a clear message.</summary>
        static void Write(SerializedProperty p, string s)
        {
            string t = s.Trim();
            switch (p.propertyType)
            {
                case SerializedPropertyType.Integer:
                {
                    if (!long.TryParse(t, NumberStyles.Integer, Inv, out long v))
                    {
                        // accept "12.0" from spreadsheets, but not "12.5"
                        if (!double.TryParse(t, NumberStyles.Float, Inv, out double d) || Math.Abs(d - Math.Round(d)) > 1e-9 || Math.Abs(d) > 9e15)
                            throw new FormatException($"'{s}' is not a whole number");
                        v = (long)Math.Round(d);
                    }
                    string type = p.type;
                    if ((type == "int" && (v < int.MinValue || v > int.MaxValue)) || (type == "short" && (v < short.MinValue || v > short.MaxValue)) ||
                        (type == "byte" && (v < 0 || v > 255)) || (type == "uint" && (v < 0 || v > uint.MaxValue)))
                        throw new FormatException($"{v} is out of range for {type}");
                    p.longValue = v;
                    return;
                }
                case SerializedPropertyType.LayerMask:
                    if (!int.TryParse(t, NumberStyles.Integer, Inv, out int mask)) throw new FormatException($"'{s}' is not a layer mask number");
                    p.intValue = mask;
                    return;
                case SerializedPropertyType.Boolean:
                    if (t == "1" || string.Equals(t, "true", StringComparison.OrdinalIgnoreCase) || string.Equals(t, "yes", StringComparison.OrdinalIgnoreCase)) p.boolValue = true;
                    else if (t == "0" || string.Equals(t, "false", StringComparison.OrdinalIgnoreCase) || string.Equals(t, "no", StringComparison.OrdinalIgnoreCase)) p.boolValue = false;
                    else throw new FormatException($"'{s}' is not true/false");
                    return;
                case SerializedPropertyType.Float:
                {
                    if (!double.TryParse(t, NumberStyles.Float, Inv, out double d) || double.IsNaN(d) || double.IsInfinity(d))
                        throw new FormatException($"'{s}' is not a number");
                    if (p.type == "double") p.doubleValue = d;
                    else p.floatValue = (float)d;
                    return;
                }
                case SerializedPropertyType.String:
                    p.stringValue = s; // keep spaces as typed
                    return;
                case SerializedPropertyType.Character:
                    if (s.Length != 1) throw new FormatException("expected a single character");
                    p.intValue = s[0];
                    return;
                case SerializedPropertyType.Enum:
                {
                    string[] names = p.enumNames;
                    int idx = Array.FindIndex(names, n => string.Equals(n, t, StringComparison.OrdinalIgnoreCase));
                    if (idx >= 0)
                    {
                        p.enumValueIndex = idx;
                        return;
                    }
                    if (int.TryParse(t, NumberStyles.Integer, Inv, out int raw))
                    {
                        p.intValue = raw;
                        return;
                    }
                    throw new FormatException($"'{s}' is not one of: {string.Join(", ", names)}");
                }
                case SerializedPropertyType.Vector2:
                {
                    float[] f = Floats(t, 2);
                    p.vector2Value = new Vector2(f[0], f[1]);
                    return;
                }
                case SerializedPropertyType.Vector3:
                {
                    float[] f = Floats(t, 3);
                    p.vector3Value = new Vector3(f[0], f[1], f[2]);
                    return;
                }
                case SerializedPropertyType.Vector4:
                {
                    float[] f = Floats(t, 4);
                    p.vector4Value = new Vector4(f[0], f[1], f[2], f[3]);
                    return;
                }
                case SerializedPropertyType.Vector2Int:
                {
                    int[] v = Ints(t, 2);
                    p.vector2IntValue = new Vector2Int(v[0], v[1]);
                    return;
                }
                case SerializedPropertyType.Vector3Int:
                {
                    int[] v = Ints(t, 3);
                    p.vector3IntValue = new Vector3Int(v[0], v[1], v[2]);
                    return;
                }
                case SerializedPropertyType.Color:
                {
                    if (t.StartsWith("#", StringComparison.Ordinal))
                    {
                        if (!ColorUtility.TryParseHtmlString(t, out Color html)) throw new FormatException($"'{s}' is not a #RRGGBB[AA] colour");
                        p.colorValue = html;
                        return;
                    }
                    float[] f = Floats(t, 4);
                    p.colorValue = new Color(f[0], f[1], f[2], f[3]);
                    return;
                }
                default:
                    throw new FormatException($"{p.propertyType} properties are not editable through data tables");
            }
        }

        // ------------------------------------------------------------------ export

        static JObject Export(JObject args)
        {
            string[] folders = Folders(args);
            Type type = ResolveType(args, folders);
            var assets = FindScriptableObjects(folders).Where(k => k.Value == type).Select(k => k.Key).OrderBy(p => p, StringComparer.Ordinal).ToList();
            if (assets.Count > MaxAssets) throw new CliException($"{assets.Count} assets of {type.Name}; narrow it down with folder (max {MaxAssets})");

            var columns = new List<JObject>();
            var skipped = new JArray();
            var rows = new List<List<string>>();
            List<string> names = null;
            foreach (string path in assets)
            {
                var asset = AssetDatabase.LoadAssetAtPath<ScriptableObject>(path);
                if (asset == null) continue;
                using (var so = new SerializedObject(asset))
                {
                    if (names == null)
                    {
                        Columns(so, columns, skipped);
                        names = columns.Select(c => (string)c["name"]).ToList();
                    }
                    var row = new List<string> { AssetDatabase.AssetPathToGUID(path), path };
                    foreach (string n in names)
                    {
                        SerializedProperty p = so.FindProperty(n);
                        row.Add(p != null ? Read(p) : "");
                    }
                    rows.Add(row);
                }
            }
            if (names == null)
            {
                // no assets yet: columns from a throwaway instance so the sheet still has a header
                ScriptableObject tmp = ScriptableObject.CreateInstance(type);
                try
                {
                    using (var so = new SerializedObject(tmp))
                    {
                        Columns(so, columns, skipped);
                    }
                }
                finally
                {
                    UnityEngine.Object.DestroyImmediate(tmp);
                }
                names = columns.Select(c => (string)c["name"]).ToList();
            }
            var header = new List<string> { "guid", "path" };
            header.AddRange(names);
            string csv = Csv.Write(header, rows);

            var result = new JObject
            {
                ["type"] = type.FullName,
                ["assets"] = rows.Count,
                ["columns"] = new JArray(columns.Cast<object>().ToArray()),
                ["skipped"] = skipped,
            };
            string outPath = CliArgs.Str(args, "path");
            if (!string.IsNullOrEmpty(outPath))
            {
                string full = RequireCsvPath(outPath);
                Directory.CreateDirectory(Path.GetDirectoryName(full));
                File.WriteAllText(full, csv, new UTF8Encoding(false));
                result["path"] = ProjectPaths.ToRelative(full);
            }
            else
            {
                result["csv"] = csv;
            }
            return result;
        }

        static string RequireCsvPath(string path)
        {
            string full = ProjectPaths.FullUnderProject(path);
            if (!full.EndsWith(".csv", StringComparison.OrdinalIgnoreCase)) throw new CliException("path must be a .csv file");
            return full;
        }

        // ------------------------------------------------------------------ import

        static object Import(JObject args)
        {
            string full = RequireCsvPath(CliArgs.RequireStr(args, "path"));
            if (!File.Exists(full)) throw new CliException("CSV not found: " + ProjectPaths.ToRelative(full));
            bool dryRun = CliArgs.Bool(args, "dryRun", false);
            string typeName = CliArgs.Str(args, "type");
            Type expected = !string.IsNullOrEmpty(typeName) && !typeName.StartsWith("Assets/", StringComparison.Ordinal)
                ? TypeResolver.DerivedType(typeName, typeof(ScriptableObject))
                : null;

            return ImportTable(Csv.Read(File.ReadAllText(full)), expected, dryRun, Path.GetFileName(full));
        }

        static JObject ImportTable(List<List<string>> table, Type expected, bool dryRun, string label, bool save = true)
        {
            if (table.Count == 0) throw new CliException("the CSV is empty");
            List<string> header = table[0];
            int guidCol = header.IndexOf("guid");
            int pathCol = header.IndexOf("path");
            if (guidCol < 0 && pathCol < 0) throw new CliException("the CSV needs a guid or path column");

            var errors = new JArray();
            var changes = new JArray();
            int changedCells = 0;
            var changedAssets = new List<string>();
            int group = -1;
            if (!dryRun)
            {
                Undo.IncrementCurrentGroup();
                Undo.SetCurrentGroupName("Studio data table import: " + label);
                group = Undo.GetCurrentGroup();
            }

            for (int r = 1; r < table.Count; r++)
            {
                List<string> row = table[r];
                string guid = guidCol >= 0 && guidCol < row.Count ? row[guidCol].Trim() : "";
                string path = !string.IsNullOrEmpty(guid) ? AssetDatabase.GUIDToAssetPath(guid) : "";
                if (string.IsNullOrEmpty(path) && pathCol >= 0 && pathCol < row.Count) path = row[pathCol].Trim();
                if (string.IsNullOrEmpty(path))
                {
                    errors.Add(Err(r, "guid", guid, "asset not found"));
                    continue;
                }
                var asset = AssetDatabase.LoadAssetAtPath<ScriptableObject>(path);
                if (asset == null)
                {
                    errors.Add(Err(r, "path", path, "no ScriptableObject at this path"));
                    continue;
                }
                if (expected != null && asset.GetType() != expected)
                {
                    errors.Add(Err(r, "path", path, $"is a {asset.GetType().Name}, not a {expected.Name}"));
                    continue;
                }
                int before = changedCells;
                using (var so = new SerializedObject(asset))
                {
                    for (int c = 0; c < header.Count; c++)
                    {
                        if (c == guidCol || c == pathCol) continue;
                        string column = header[c];
                        string value = c < row.Count ? row[c] : "";
                        SerializedProperty p = so.FindProperty(column);
                        if (p == null)
                        {
                            errors.Add(Err(r, column, value, $"{asset.GetType().Name} has no serialized property '{column}'"));
                            continue;
                        }
                        if (!Supported(p))
                        {
                            errors.Add(Err(r, column, value, $"{p.propertyType} properties are read-only in data tables"));
                            continue;
                        }
                        if (!p.editable)
                        {
                            errors.Add(Err(r, column, value, "property is not editable"));
                            continue;
                        }
                        string old = Read(p);
                        bool same = p.propertyType == SerializedPropertyType.String ? old == value : old == value.Trim();
                        if (same) continue;
                        try
                        {
                            Write(p, value);
                        }
                        catch (FormatException e)
                        {
                            errors.Add(Err(r, column, value, e.Message));
                            continue;
                        }
                        string now = Read(p);
                        if (now == old) continue; // e.g. "1.50" vs "1.5"
                        changedCells++;
                        if (changes.Count < MaxChanges) changes.Add(new JObject { ["path"] = path, ["column"] = column, ["old"] = old, ["new"] = now });
                    }
                    if (changedCells > before)
                    {
                        changedAssets.Add(path);
                        if (!dryRun)
                        {
                            so.ApplyModifiedProperties(); // records Undo
                            EditorUtility.SetDirty(asset);
                        }
                    }
                }
            }
            if (!dryRun)
            {
                if (save && changedAssets.Count > 0) AssetDatabase.SaveAssets();
                Undo.CollapseUndoOperations(group);
            }
            return new JObject
            {
                ["rows"] = table.Count - 1,
                ["changedAssets"] = new JArray(changedAssets.Cast<object>().ToArray()),
                ["changedCells"] = changedCells,
                ["changes"] = changes,
                ["errors"] = errors,
                ["dryRun"] = dryRun,
            };
        }

        static JObject Err(int row, string column, string value, string error) =>
            new JObject { ["row"] = row, ["column"] = column, ["value"] = value, ["error"] = error };

        /// <summary>RFC 4180 CSV (quoted fields, doubled quotes, CRLF or LF, UTF-8 BOM tolerated).</summary>
        internal static class Csv
        {
            public static string Write(List<string> header, List<List<string>> rows)
            {
                var sb = new StringBuilder();
                Line(sb, header);
                foreach (List<string> r in rows) Line(sb, r);
                return sb.ToString();
            }

            static void Line(StringBuilder sb, List<string> cells)
            {
                for (int i = 0; i < cells.Count; i++)
                {
                    if (i > 0) sb.Append(',');
                    string c = cells[i] ?? "";
                    bool quote = c.IndexOfAny(new[] { ',', '"', '\n', '\r' }) >= 0 || c.StartsWith(" ", StringComparison.Ordinal) || c.EndsWith(" ", StringComparison.Ordinal);
                    if (quote) sb.Append('"').Append(c.Replace("\"", "\"\"")).Append('"');
                    else sb.Append(c);
                }
                sb.Append('\n');
            }

            public static List<List<string>> Read(string text)
            {
                if (text.Length > 0 && text[0] == '\uFEFF') text = text.Substring(1);
                var rows = new List<List<string>>();
                var row = new List<string>();
                var field = new StringBuilder();
                bool quoted = false, start = true;
                for (int i = 0; i < text.Length; i++)
                {
                    char c = text[i];
                    if (quoted)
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
                                quoted = false;
                            }
                        }
                        else
                        {
                            field.Append(c);
                        }
                        continue;
                    }
                    if (c == '"' && start)
                    {
                        quoted = true;
                        start = false;
                    }
                    else if (c == ',')
                    {
                        row.Add(field.ToString());
                        field.Length = 0;
                        start = true;
                    }
                    else if (c == '\r' && i + 1 < text.Length && text[i + 1] == '\n')
                    {
                    }
                    else if (c == '\n' || c == '\r')
                    {
                        row.Add(field.ToString());
                        field.Length = 0;
                        if (!(row.Count == 1 && row[0].Length == 0)) rows.Add(row);
                        row = new List<string>();
                        start = true;
                    }
                    else
                    {
                        field.Append(c);
                        start = false;
                    }
                }
                if (quoted) throw new CliException("unterminated quoted field in the CSV");
                if (field.Length > 0 || row.Count > 0)
                {
                    row.Add(field.ToString());
                    rows.Add(row);
                }
                return rows;
            }
        }
    }
}
