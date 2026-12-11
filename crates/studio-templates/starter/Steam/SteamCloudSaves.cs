using System;
using System.IO;
using UnityEngine;

namespace Game.Starter.Steam
{
    /// <summary>
    /// Keeps the save folder (<c>persistentDataPath/saves</c>, the starter SaveSystem's folder) in
    /// Steam Cloud through the Remote Storage API: call <see cref="Pull"/> before loading and
    /// <see cref="Push"/> after saving. The newer copy wins; local files are never deleted. With
    /// the test backend the "cloud" is a local folder; without cloud it does nothing.
    /// Alternative without code: Steam Auto-Cloud (Steamworks → Cloud) syncing the same folder.
    /// </summary>
    public static class SteamCloudSaves
    {
        public const string DefaultPrefix = "saves/";
        /// <summary>Steam's per-file limit (k_unMaxCloudFileChunkSize).</summary>
        public const int MaxFileBytes = 100 * 1024 * 1024;

        public static string DefaultFolder => Path.Combine(Application.persistentDataPath, "saves");

        static ISteamCloud Cloud()
        {
            var c = SteamManager.Backend.Cloud;
            return c != null && c.Enabled ? c : null;
        }

        public static bool Available => Cloud() != null;

        static long LocalTime(string path) => new DateTimeOffset(File.GetLastWriteTimeUtc(path)).ToUnixTimeSeconds();

        static bool PlainName(string name) =>
            !string.IsNullOrEmpty(name) && name == Path.GetFileName(name) && name != "." && name != ".." && name.IndexOfAny(Path.GetInvalidFileNameChars()) < 0;

        static bool Same(byte[] a, byte[] b)
        {
            if (a == null || b == null || a.Length != b.Length) return false;
            for (int i = 0; i < a.Length; i++)
            {
                if (a[i] != b[i]) return false;
            }
            return true;
        }

        /// <summary>Download cloud files that are newer than the local copy. Returns files written.</summary>
        public static int Pull(string folder = null, string prefix = DefaultPrefix)
        {
            var cloud = Cloud();
            if (cloud == null) return 0;
            folder ??= DefaultFolder;
            Directory.CreateDirectory(folder);
            int written = 0;
            for (int i = 0; i < cloud.FileCount; i++)
            {
                string name = cloud.GetFileName(i, out int size);
                if (name == null || !name.StartsWith(prefix, StringComparison.Ordinal) || size > MaxFileBytes) continue;
                string file = name.Substring(prefix.Length);
                if (!PlainName(file)) continue;
                string local = Path.Combine(folder, file);
                long cloudTime = cloud.GetTimestamp(name);
                if (File.Exists(local) && LocalTime(local) >= cloudTime) continue;
                var data = cloud.Read(name);
                if (data == null) continue;
                if (File.Exists(local) && Same(File.ReadAllBytes(local), data)) continue;
                var tmp = local + ".cloud.tmp";
                File.WriteAllBytes(tmp, data);
                if (File.Exists(local)) File.Delete(local);
                File.Move(tmp, local);
                File.SetLastWriteTimeUtc(local, DateTimeOffset.FromUnixTimeSeconds(cloudTime).UtcDateTime);
                written++;
            }
            return written;
        }

        /// <summary>Upload local files that are newer than (or missing from) the cloud. Returns files uploaded.</summary>
        public static int Push(string folder = null, string prefix = DefaultPrefix)
        {
            var cloud = Cloud();
            folder ??= DefaultFolder;
            if (cloud == null || !Directory.Exists(folder)) return 0;
            int uploaded = 0;
            foreach (var local in Directory.GetFiles(folder))
            {
                string file = Path.GetFileName(local);
                if (file.EndsWith(".tmp", StringComparison.OrdinalIgnoreCase)) continue;
                string name = prefix + file;
                var info = new FileInfo(local);
                if (info.Length > MaxFileBytes)
                {
                    Debug.LogWarning($"[Steam] {file} is larger than Steam Cloud's {MaxFileBytes / (1024 * 1024)} MB per-file limit — not uploaded");
                    continue;
                }
                if (cloud.Exists(name) && cloud.GetTimestamp(name) >= LocalTime(local)) continue;
                var data = File.ReadAllBytes(local);
                if (cloud.Exists(name) && Same(cloud.Read(name), data)) continue;
                if (cloud.Write(name, data)) uploaded++;
                else Debug.LogWarning($"[Steam] cloud upload of {file} failed (quota?)");
            }
            return uploaded;
        }
    }
}
