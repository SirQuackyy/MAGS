using System;
using System.Collections.Generic;
using System.IO;
using UnityEngine;

namespace Game.Starter.Steam
{
    /// <summary><c>mod.json</c> at the root of a mod folder.</summary>
    [Serializable]
    public sealed class ModManifest
    {
        public string id = "";
        public string title = "";
        public string version = "";
        /// <summary>Game version the mod was made for (informational).</summary>
        public string gameVersion = "";
        /// <summary>Data files relative to the mod folder (.json / .txt / .csv).</summary>
        public string[] data = Array.Empty<string>();
        /// <summary>Unity AssetBundles relative to the mod folder.</summary>
        public string[] bundles = Array.Empty<string>();
    }

    public sealed class LoadedMod
    {
        public string Folder;
        public ModManifest Manifest;
        public readonly List<AssetBundle> Bundles = new List<AssetBundle>();
        public readonly List<string> Warnings = new List<string>();
        public string Id => Manifest != null && !string.IsNullOrEmpty(Manifest.id) ? Manifest.id : Path.GetFileName(Folder);
    }

    /// <summary>
    /// Loads mods from <c>persistentDataPath/Mods/&lt;mod&gt;/</c> and subscribed Workshop items.
    /// Sandboxed by design: a mod is **data only** — JSON/text/CSV files handed to your game via
    /// <see cref="DataFileLoaded"/>, and AssetBundles (assets and prefabs that can only use scripts
    /// already compiled into the game). Code files (.dll, .so, .exe, scripts …) are never loaded and
    /// are reported as warnings; paths in mod.json must stay inside the mod folder.
    /// </summary>
    public static class ModLoader
    {
        public const string ManifestName = "mod.json";
        public const long MaxDataFileBytes = 8L * 1024 * 1024;
        public const long MaxBundleBytes = 1024L * 1024 * 1024;

        static readonly string[] DataExtensions = { ".json", ".txt", ".csv" };
        static readonly string[] CodeExtensions = { ".dll", ".exe", ".so", ".dylib", ".cs", ".js", ".lua", ".py", ".bat", ".cmd", ".sh", ".ps1", ".jar", ".apk" };

        /// <summary>Turn off to load data files only.</summary>
        public static bool LoadAssetBundles = true;

        /// <summary>(mod, path relative to the mod folder, file text) for every data file.</summary>
        public static event Action<LoadedMod, string, string> DataFileLoaded;

        static readonly List<LoadedMod> Loaded = new List<LoadedMod>();
        public static IReadOnlyList<LoadedMod> Mods => Loaded;

        [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.SubsystemRegistration)]
        static void ResetStatics()
        {
            DataFileLoaded = null;
            Loaded.Clear();
        }

        public static string LocalModsFolder => Path.Combine(Application.persistentDataPath, "Mods");

        /// <summary>Every mod folder: local Mods/ subfolders, then subscribed Workshop items.</summary>
        public static List<string> ModFolders()
        {
            var folders = new List<string>();
            if (Directory.Exists(LocalModsFolder))
            {
                var local = Directory.GetDirectories(LocalModsFolder);
                Array.Sort(local, StringComparer.OrdinalIgnoreCase);
                folders.AddRange(local);
            }
            folders.AddRange(SteamWorkshop.InstalledItemFolders());
            return folders;
        }

        /// <summary>Unload everything, then load every mod folder. Returns the loaded mods.</summary>
        public static IReadOnlyList<LoadedMod> LoadAll()
        {
            UnloadAll(false);
            foreach (var f in ModFolders())
            {
                var m = Load(f);
                if (m != null) Loaded.Add(m);
            }
            return Loaded;
        }

        /// <summary>Resolve a manifest path; false when it is absolute, escapes the folder or is odd.</summary>
        public static bool TryResolve(string modFolder, string relative, out string fullPath)
        {
            fullPath = null;
            if (string.IsNullOrWhiteSpace(relative) || Path.IsPathRooted(relative) || relative.IndexOf(':') >= 0) return false;
            foreach (var part in relative.Split('/', '\\'))
            {
                if (part == "..") return false;
            }
            string root = Path.GetFullPath(modFolder).TrimEnd(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar) + Path.DirectorySeparatorChar;
            string full = Path.GetFullPath(Path.Combine(root, relative));
            if (!full.StartsWith(root, StringComparison.Ordinal)) return false;
            fullPath = full;
            return true;
        }

        static bool HasExtension(string path, string[] list)
        {
            string ext = Path.GetExtension(path);
            foreach (var e in list)
            {
                if (string.Equals(ext, e, StringComparison.OrdinalIgnoreCase)) return true;
            }
            return false;
        }

        public static LoadedMod Load(string folder)
        {
            var mod = new LoadedMod { Folder = folder };
            string manifestPath = Path.Combine(folder, ManifestName);
            if (!File.Exists(manifestPath))
            {
                Debug.LogWarning($"[Mods] {folder}: no {ManifestName} — skipped");
                return null;
            }
            try
            {
                mod.Manifest = JsonUtility.FromJson<ModManifest>(File.ReadAllText(manifestPath)) ?? new ModManifest();
            }
            catch (Exception e)
            {
                Debug.LogWarning($"[Mods] {folder}: {ManifestName} is not valid JSON ({e.Message}) — skipped");
                return null;
            }
            foreach (var f in Directory.GetFiles(folder, "*", SearchOption.AllDirectories))
            {
                if (HasExtension(f, CodeExtensions)) mod.Warnings.Add($"ignored code file {f.Substring(folder.Length).TrimStart('/', '\\')} (mods are data only)");
            }
            foreach (var rel in mod.Manifest.data ?? Array.Empty<string>())
            {
                if (!TryResolve(folder, rel, out string path) || !HasExtension(path, DataExtensions) || !File.Exists(path))
                {
                    mod.Warnings.Add($"data file \"{rel}\" skipped (missing, outside the mod folder, or not .json/.txt/.csv)");
                    continue;
                }
                if (new FileInfo(path).Length > MaxDataFileBytes)
                {
                    mod.Warnings.Add($"data file \"{rel}\" is larger than {MaxDataFileBytes / (1024 * 1024)} MB — skipped");
                    continue;
                }
                try
                {
                    DataFileLoaded?.Invoke(mod, rel.Replace('\\', '/'), File.ReadAllText(path));
                }
                catch (Exception e)
                {
                    mod.Warnings.Add($"data file \"{rel}\": {e.Message}");
                }
            }
            if (LoadAssetBundles)
            {
                foreach (var rel in mod.Manifest.bundles ?? Array.Empty<string>())
                {
                    if (!TryResolve(folder, rel, out string path) || !File.Exists(path) || HasExtension(path, CodeExtensions))
                    {
                        mod.Warnings.Add($"bundle \"{rel}\" skipped (missing or outside the mod folder)");
                        continue;
                    }
                    if (new FileInfo(path).Length > MaxBundleBytes)
                    {
                        mod.Warnings.Add($"bundle \"{rel}\" is too large — skipped");
                        continue;
                    }
                    var bundle = AssetBundle.LoadFromFile(path);
                    if (bundle != null) mod.Bundles.Add(bundle);
                    else mod.Warnings.Add($"bundle \"{rel}\" could not be loaded (built for another Unity version or platform?)");
                }
            }
            foreach (var w in mod.Warnings) Debug.LogWarning($"[Mods] {mod.Id}: {w}");
            Debug.Log($"[Mods] loaded {mod.Id} {mod.Manifest.version} ({mod.Bundles.Count} bundle(s))");
            return mod;
        }

        public static void UnloadAll(bool unloadAllLoadedObjects)
        {
            foreach (var m in Loaded)
            {
                foreach (var b in m.Bundles)
                {
                    if (b != null) b.Unload(unloadAllLoadedObjects);
                }
            }
            Loaded.Clear();
        }
    }
}
