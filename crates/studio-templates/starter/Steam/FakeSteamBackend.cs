using System;
using System.Collections.Generic;
using System.IO;
using UnityEngine;

namespace Game.Starter.Steam
{
    /// <summary>
    /// Local test backend: the game runs without Steam. Unlocks, stats and rich presence are
    /// logged ("[Steam test] …") and kept in <c>persistentDataPath/steam-fake.json</c> — the
    /// studio's Ship → Steamworks panel lists them. "Cloud" files go to
    /// <c>persistentDataPath/steam-fake-cloud/</c> so cloud-save code can be tested too.
    /// </summary>
    public sealed class FakeSteamBackend : ISteamBackend
    {
        public const string StateFile = "steam-fake.json";
        public const string CloudFolder = "steam-fake-cloud";

        [Serializable]
        sealed class Unlock
        {
            public string id = "";
            public long unlockedAt;
        }

        [Serializable]
        sealed class StatValue
        {
            public string id = "";
            public bool isFloat;
            public int i;
            public float f;
        }

        [Serializable]
        sealed class KeyValue
        {
            public string key = "";
            public string value = "";
        }

        [Serializable]
        sealed class State
        {
            public List<Unlock> achievements = new List<Unlock>();
            public List<StatValue> stats = new List<StatValue>();
            public List<KeyValue> richPresence = new List<KeyValue>();
        }

        readonly string folder;
        readonly State state;
        readonly FakeCloud cloud;

        public FakeSteamBackend(uint appId, string folder = null)
        {
            AppId = appId;
            this.folder = folder ?? Application.persistentDataPath;
            state = Load(Path.Combine(this.folder, StateFile));
            cloud = new FakeCloud(Path.Combine(this.folder, CloudFolder));
        }

        public string Name => "Test (no Steam)";
        public bool IsSteam => false;
        public uint AppId { get; }
        public string UserName => "Test Player";
        public ISteamCloud Cloud => cloud;

        public void Tick() { }

        public void Shutdown() => StoreStats();

        static State Load(string path)
        {
            try
            {
                if (File.Exists(path))
                {
                    var s = JsonUtility.FromJson<State>(File.ReadAllText(path));
                    if (s != null) return s;
                }
            }
            catch (Exception e)
            {
                Debug.LogWarning($"[Steam test] could not read {path}: {e.Message} — starting fresh");
            }
            return new State();
        }

        public bool SetAchievement(string apiName)
        {
            if (string.IsNullOrEmpty(apiName)) return false;
            if (state.achievements.Exists(a => a.id == apiName)) return true;
            state.achievements.Add(new Unlock { id = apiName, unlockedAt = DateTimeOffset.UtcNow.ToUnixTimeSeconds() });
            Debug.Log($"[Steam test] Achievement unlocked: {apiName}");
            return true;
        }

        public bool GetAchievement(string apiName, out bool achieved)
        {
            achieved = state.achievements.Exists(a => a.id == apiName);
            return !string.IsNullOrEmpty(apiName);
        }

        public bool ClearAchievement(string apiName)
        {
            state.achievements.RemoveAll(a => a.id == apiName);
            Debug.Log($"[Steam test] Achievement cleared: {apiName}");
            return true;
        }

        public bool IndicateAchievementProgress(string apiName, uint current, uint max)
        {
            Debug.Log($"[Steam test] Progress {apiName}: {current}/{max}");
            return true;
        }

        StatValue Stat(string id, bool isFloat)
        {
            var s = state.stats.Find(x => x.id == id);
            if (s == null)
            {
                s = new StatValue { id = id, isFloat = isFloat };
                state.stats.Add(s);
            }
            return s;
        }

        public bool GetStat(string apiName, out int value)
        {
            var s = state.stats.Find(x => x.id == apiName);
            value = s == null ? 0 : s.isFloat ? (int)s.f : s.i;
            return !string.IsNullOrEmpty(apiName);
        }

        public bool GetStat(string apiName, out float value)
        {
            var s = state.stats.Find(x => x.id == apiName);
            value = s == null ? 0f : s.isFloat ? s.f : s.i;
            return !string.IsNullOrEmpty(apiName);
        }

        public bool SetStat(string apiName, int value)
        {
            if (string.IsNullOrEmpty(apiName)) return false;
            Stat(apiName, false).i = value;
            return true;
        }

        public bool SetStat(string apiName, float value)
        {
            if (string.IsNullOrEmpty(apiName)) return false;
            Stat(apiName, true).f = value;
            return true;
        }

        public bool StoreStats()
        {
            try
            {
                Directory.CreateDirectory(folder);
                var path = Path.Combine(folder, StateFile);
                var tmp = path + ".tmp";
                File.WriteAllText(tmp, JsonUtility.ToJson(state, true));
                if (File.Exists(path)) File.Delete(path);
                File.Move(tmp, path);
                return true;
            }
            catch (Exception e)
            {
                Debug.LogWarning($"[Steam test] could not save {StateFile}: {e.Message}");
                return false;
            }
        }

        public bool SetRichPresence(string key, string value)
        {
            var kv = state.richPresence.Find(x => x.key == key);
            if (kv == null) state.richPresence.Add(new KeyValue { key = key, value = value ?? "" });
            else kv.value = value ?? "";
            Debug.Log($"[Steam test] Rich presence {key} = {value}");
            return true;
        }

        public void ClearRichPresence() => state.richPresence.Clear();

        /// <summary>Cloud files as plain files in a folder.</summary>
        sealed class FakeCloud : ISteamCloud
        {
            readonly string dir;

            public FakeCloud(string dir)
            {
                this.dir = dir;
            }

            static bool SafeName(string name) =>
                !string.IsNullOrEmpty(name) && name.IndexOf("..", StringComparison.Ordinal) < 0 && !Path.IsPathRooted(name) && name.IndexOf('\\') < 0;

            string PathOf(string name) => Path.Combine(dir, name.Replace('/', Path.DirectorySeparatorChar));

            string[] Files()
            {
                if (!Directory.Exists(dir)) return Array.Empty<string>();
                var all = Directory.GetFiles(dir, "*", SearchOption.AllDirectories);
                Array.Sort(all, StringComparer.Ordinal);
                return all;
            }

            public bool Enabled => true;
            public int FileCount => Files().Length;

            public string GetFileName(int index, out int sizeBytes)
            {
                var files = Files();
                sizeBytes = 0;
                if (index < 0 || index >= files.Length) return null;
                sizeBytes = (int)new FileInfo(files[index]).Length;
                return files[index].Substring(dir.Length + 1).Replace(Path.DirectorySeparatorChar, '/');
            }

            public bool Exists(string name) => SafeName(name) && File.Exists(PathOf(name));

            public long GetTimestamp(string name) =>
                Exists(name) ? new DateTimeOffset(File.GetLastWriteTimeUtc(PathOf(name))).ToUnixTimeSeconds() : 0;

            public byte[] Read(string name) => Exists(name) ? File.ReadAllBytes(PathOf(name)) : null;

            public bool Write(string name, byte[] data)
            {
                if (!SafeName(name) || data == null) return false;
                var p = PathOf(name);
                Directory.CreateDirectory(Path.GetDirectoryName(p));
                File.WriteAllBytes(p, data);
                return true;
            }

            public bool Delete(string name)
            {
                if (!Exists(name)) return false;
                File.Delete(PathOf(name));
                return true;
            }
        }
    }
}
