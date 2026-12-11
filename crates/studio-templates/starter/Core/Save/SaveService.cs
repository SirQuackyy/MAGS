using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;
using UnityEngine;

namespace Game.Starter
{
    public enum SaveLoadStatus
    {
        /// <summary>No save in this slot: a fresh <see cref="SaveData"/>.</summary>
        NewGame,
        /// <summary>Loaded at the current version.</summary>
        Loaded,
        /// <summary>Loaded an older version through the migration chain.</summary>
        Migrated,
        /// <summary>The latest file was unreadable; the previous save (.bak) was loaded.</summary>
        RecoveredFromBackup,
        /// <summary>Nothing readable (the bad file was kept aside): a fresh <see cref="SaveData"/>.</summary>
        Unreadable,
    }

    public struct SaveLoadResult
    {
        public SaveLoadStatus status;
        /// <summary>Version stored in the file that was loaded (0 for a new game).</summary>
        public int fromVersion;
        public string message;
        /// <summary>Where an unreadable file was moved (kept for support/debugging), or null.</summary>
        public string quarantinedPath;
    }

    public sealed class SaveFormatException : Exception
    {
        public SaveFormatException(string message, Exception inner = null) : base(message, inner)
        {
        }
    }

    /// <summary>
    /// Versioned save slots for <see cref="SaveData"/> under <c>Application.persistentDataPath/saves</c>.
    /// <list type="bullet">
    /// <item>Atomic: written to <c>.tmp</c>, then swapped in; the previous save is kept as <c>.bak</c>.</item>
    /// <item>Migrated: older versions go through <see cref="SaveMigrations"/> (vN → vN+1 …) on load.</item>
    /// <item>Corruption-safe: a truncated/garbled/oversized/newer-version file never throws — it is moved
    /// aside (<c>.unreadable-&lt;time&gt;</c>), the backup is tried, else a new game starts.</item>
    /// </list>
    /// </summary>
    public static class SaveService
    {
        public const string DefaultSlot = "slot0";
        public const string Extension = ".sav";
        /// <summary>Larger files are treated as corrupt (keeps a bad file from exhausting memory).</summary>
        public const long MaxFileBytes = 16L * 1024 * 1024;

        /// <summary>Redirects the save folder (tests, multiple profiles). Null = persistentDataPath/saves.</summary>
        public static string FolderOverride;

        static readonly UTF8Encoding Utf8 = new UTF8Encoding(false);

        public static string Folder => FolderOverride ?? Path.Combine(Application.persistentDataPath, "saves");

        public static string PathFor(string slot)
        {
            if (string.IsNullOrEmpty(slot)) throw new ArgumentException("slot must not be empty", nameof(slot));
            var sb = new StringBuilder(slot.Length);
            foreach (char c in slot) sb.Append(char.IsLetterOrDigit(c) || c == '-' || c == '_' ? c : '_');
            return Path.Combine(Folder, sb + Extension);
        }

        public static bool Exists(string slot) => File.Exists(PathFor(slot)) || File.Exists(PathFor(slot) + ".bak");

        /// <summary>Slot names that have a save, sorted.</summary>
        public static string[] Slots()
        {
            if (!Directory.Exists(Folder)) return new string[0];
            var list = new List<string>();
            foreach (string f in Directory.GetFiles(Folder, "*" + Extension)) list.Add(Path.GetFileNameWithoutExtension(f));
            list.Sort(StringComparer.Ordinal);
            return list.ToArray();
        }

        public static string ToJson(SaveData data) => JsonUtility.ToJson(data, true);

        public static void Save(SaveData data, string slot = DefaultSlot)
        {
            if (data == null) throw new ArgumentNullException(nameof(data));
            data.version = SaveData.CurrentVersion;
            data.savedAtUtc = DateTime.UtcNow.ToString("o", CultureInfo.InvariantCulture);
            string path = PathFor(slot);
            Directory.CreateDirectory(Folder);
            string tmp = path + ".tmp";
            File.WriteAllText(tmp, ToJson(data), Utf8);
            if (File.Exists(path))
            {
                try
                {
                    File.Replace(tmp, path, path + ".bak");
                    return;
                }
                catch (PlatformNotSupportedException)
                {
                }
                catch (IOException)
                {
                }
                File.Copy(path, path + ".bak", true);
                File.Delete(path);
            }
            File.Move(tmp, path);
        }

        public static SaveData Load(string slot = DefaultSlot) => Load(slot, out _);

        /// <summary>Loads a slot. Never throws for bad save files; see <see cref="SaveLoadResult.status"/>.</summary>
        public static SaveData Load(string slot, out SaveLoadResult result)
        {
            string path = PathFor(slot);
            string bak = path + ".bak";
            result = new SaveLoadResult { status = SaveLoadStatus.NewGame };
            if (!File.Exists(path) && !File.Exists(bak)) return New();

            string error = null;
            if (File.Exists(path))
            {
                if (TryRead(path, out SaveData data, out int from, out error))
                {
                    result.status = from < SaveData.CurrentVersion ? SaveLoadStatus.Migrated : SaveLoadStatus.Loaded;
                    result.fromVersion = from;
                    return data;
                }
                result.quarantinedPath = Quarantine(path);
                Debug.LogWarning($"[SaveService] {Path.GetFileName(path)} is unreadable ({error}); kept as {Path.GetFileName(result.quarantinedPath ?? path)}");
            }
            if (File.Exists(bak))
            {
                if (TryRead(bak, out SaveData backup, out int bakFrom, out string bakError))
                {
                    result.status = SaveLoadStatus.RecoveredFromBackup;
                    result.fromVersion = bakFrom;
                    result.message = error;
                    return backup;
                }
                error = error == null ? bakError : error + "; backup: " + bakError;
            }
            result.status = SaveLoadStatus.Unreadable;
            result.message = error;
            return New();
        }

        static SaveData New()
        {
            var d = new SaveData();
            d.Sanitize();
            return d;
        }

        static bool TryRead(string path, out SaveData data, out int fromVersion, out string error)
        {
            data = null;
            fromVersion = 0;
            error = null;
            try
            {
                var info = new FileInfo(path);
                if (info.Length > MaxFileBytes) throw new SaveFormatException($"file is {info.Length} bytes (max {MaxFileBytes})");
                data = FromJson(File.ReadAllText(path, Utf8), out fromVersion);
                return true;
            }
            catch (Exception e) when (!(e is OutOfMemoryException))
            {
                // a bad save (or a migration tripping over one) must never crash the game
                error = e.Message;
                data = null;
                return false;
            }
        }

        /// <summary>
        /// Parses a save (any supported version), runs the migration chain and returns it at
        /// <see cref="SaveData.CurrentVersion"/>. Throws <see cref="SaveFormatException"/> when it cannot.
        /// </summary>
        public static SaveData FromJson(string json, out int fromVersion)
        {
            string migrated = Migrate(json, out fromVersion);
            SaveData data;
            try
            {
                data = JsonUtility.FromJson<SaveData>(migrated);
            }
            catch (ArgumentException e)
            {
                throw new SaveFormatException("JsonUtility could not read the save: " + e.Message, e);
            }
            if (data == null) throw new SaveFormatException("the save is empty");
            data.version = SaveData.CurrentVersion;
            data.Sanitize();
            return data;
        }

        /// <summary>Returns the save's JSON upgraded to the current version (for tools and tests).</summary>
        public static string Migrate(string json, out int fromVersion)
        {
            SaveJson.Obj root;
            try
            {
                root = SaveJson.ParseObject(json);
            }
            catch (FormatException e)
            {
                throw new SaveFormatException("not a save file: " + e.Message, e);
            }
            fromVersion = ReadVersion(root);
            if (fromVersion > SaveData.CurrentVersion)
                throw new SaveFormatException($"the save is from a newer game version (v{fromVersion}, this build reads up to v{SaveData.CurrentVersion})");
            for (int v = fromVersion; v < SaveData.CurrentVersion; v++)
            {
                ISaveMigration m = SaveMigrations.From(v);
                if (m == null) throw new SaveFormatException($"no migration from save version {v} to {v + 1}");
                try
                {
                    m.Migrate(root);
                }
                catch (Exception e) when (!(e is SaveFormatException) && !(e is OutOfMemoryException))
                {
                    throw new SaveFormatException($"{m.GetType().Name} failed: {e.Message}", e);
                }
                root["version"] = (long)(v + 1);
            }
            return SaveJson.Write(root);
        }

        static int ReadVersion(SaveJson.Obj root)
        {
            if (!root.TryGetValue("version", out object v)) return 1; // saves written before versioning
            if (v is long l && l >= 1 && l <= int.MaxValue) return (int)l;
            if (v is double d && d >= 1 && d <= int.MaxValue && Math.Abs(d - Math.Round(d)) < 1e-9) return (int)d;
            throw new SaveFormatException("the save's version is not a positive whole number");
        }

        /// <summary>Moves an unreadable file aside so the next save cannot overwrite the evidence.</summary>
        static string Quarantine(string path)
        {
            try
            {
                string target = path + ".unreadable-" + DateTime.UtcNow.ToString("yyyyMMddHHmmssfff", CultureInfo.InvariantCulture);
                File.Move(path, target);
                return target;
            }
            catch (IOException)
            {
                return null;
            }
            catch (UnauthorizedAccessException)
            {
                return null;
            }
        }

        public static void Delete(string slot)
        {
            string path = PathFor(slot);
            if (File.Exists(path)) File.Delete(path);
            if (File.Exists(path + ".bak")) File.Delete(path + ".bak");
        }
    }
}
