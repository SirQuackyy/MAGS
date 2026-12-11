using System;
using System.IO;
using System.Text;
using UnityEngine;

namespace Game.Starter
{
    /// <summary>
    /// JSON save slots under <c>Application.persistentDataPath/saves</c>.
    /// <list type="bullet">
    /// <item>Atomic: written to a temp file, then swapped in (a crash never leaves a half file).</item>
    /// <item>Versioned: each slot stores your data version; register <see cref="Migrate"/> to upgrade old saves.</item>
    /// <item>Uses <see cref="JsonUtility"/>: save plain [Serializable] classes (public fields or [SerializeField]).</item>
    /// </list>
    /// </summary>
    public static class SaveSystem
    {
        /// <summary>Envelope format version (not your data version).</summary>
        public const int FormatVersion = 1;

        /// <summary>
        /// Upgrades the JSON of an older save: (fromDataVersion, json) → json at the current version.
        /// Called by <see cref="TryLoad{T}(string, out T, int)"/> when the stored version is lower.
        /// </summary>
        public static Func<int, string, string> Migrate;

        [Serializable]
        sealed class Envelope
        {
            public int format = FormatVersion;
            public int dataVersion = 1;
            public string savedAtUtc = "";
            public string payload = "";
        }

        static readonly UTF8Encoding Utf8 = new UTF8Encoding(false);

        public static string Folder => Path.Combine(Application.persistentDataPath, "saves");

        public static string PathFor(string slot)
        {
            if (string.IsNullOrEmpty(slot)) throw new ArgumentException("slot must not be empty", nameof(slot));
            var sb = new StringBuilder(slot.Length);
            foreach (char c in slot) sb.Append(char.IsLetterOrDigit(c) || c == '-' || c == '_' ? c : '_');
            return Path.Combine(Folder, sb + ".json");
        }

        public static bool Exists(string slot) => File.Exists(PathFor(slot));

        public static void Save<T>(string slot, T data, int dataVersion = 1)
        {
            var env = new Envelope
            {
                dataVersion = dataVersion,
                savedAtUtc = DateTime.UtcNow.ToString("o"),
                payload = JsonUtility.ToJson(data),
            };
            string path = PathFor(slot);
            Directory.CreateDirectory(Folder);
            string tmp = path + ".tmp";
            File.WriteAllText(tmp, JsonUtility.ToJson(env, true), Utf8);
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

        /// <summary>Loads a slot; falls back to the previous save (.bak) if the latest one is unreadable.</summary>
        public static bool TryLoad<T>(string slot, out T data, int currentDataVersion = 1)
        {
            string path = PathFor(slot);
            if (TryRead(path, currentDataVersion, out data)) return true;
            return TryRead(path + ".bak", currentDataVersion, out data);
        }

        static bool TryRead<T>(string path, int currentDataVersion, out T data)
        {
            data = default(T);
            if (!File.Exists(path)) return false;
            try
            {
                var env = JsonUtility.FromJson<Envelope>(File.ReadAllText(path, Utf8));
                if (env == null || string.IsNullOrEmpty(env.payload)) return false;
                string json = env.payload;
                if (env.dataVersion < currentDataVersion && Migrate != null) json = Migrate(env.dataVersion, json);
                data = JsonUtility.FromJson<T>(json);
                return data != null;
            }
            catch (Exception e)
            {
                Debug.LogWarning($"[SaveSystem] could not read {path}: {e.Message}");
                return false;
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
