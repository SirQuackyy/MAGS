using System;
using System.IO;
using System.Text;
using UnityEditor;
using UnityEngine;

namespace Studio.AgentBridge
{
    /// <summary>Locations of the mailbox folders under <c>Library/AgentBridge</c>.</summary>
    internal static class BridgePaths
    {
        static string s_root;

        public static string Root
        {
            get
            {
                if (s_root == null) s_root = Path.Combine(ProjectPaths.Root, "Library", "AgentBridge");
                return s_root;
            }
        }

        public static string Inbox => Path.Combine(Root, "inbox");
        public static string Outbox => Path.Combine(Root, "outbox");
        public static string Jobs => Path.Combine(Root, "jobs");
        public static string Eval => Path.Combine(Root, "eval");
        public static string Heartbeat => Path.Combine(Root, "heartbeat.json");
        public static string Shots => Path.Combine(Root, "shots");
        public static string ShaderPreviews => Path.Combine(Root, "shader-previews");
        public static string ConsoleFile => Path.Combine(Root, "console.jsonl");
        /// <summary>Unity → Studio requests (Agent Studio window, context menus, bug reports).</summary>
        public static string Requests => Path.Combine(Root, "requests");
        /// <summary>Studio → Unity status snapshot written by the app.</summary>
        public static string StudioStatus => Path.Combine(Root, "studio-status.json");

        public static string OutboxFile(string id) => Path.Combine(Outbox, id + ".json");
        public static string JobFile(string id) => Path.Combine(Jobs, id + ".json");

        public static void EnsureDirectories()
        {
            Directory.CreateDirectory(Inbox);
            Directory.CreateDirectory(Outbox);
            Directory.CreateDirectory(Jobs);
            Directory.CreateDirectory(Eval);
            Directory.CreateDirectory(Shots);
            Directory.CreateDirectory(Requests);
        }

        public static void EnsureDirectoriesSafe()
        {
            try { EnsureDirectories(); }
            catch (Exception) { /* retried next tick */ }
        }
    }

    /// <summary>Write-to-temp-then-rename so readers never observe partial files.</summary>
    internal static class AtomicFile
    {
        internal static readonly UTF8Encoding Utf8NoBom = new UTF8Encoding(false);

        public static bool TryWrite(string path, string content, out string error)
        {
            string tmp = path + ".tmp";
            try
            {
                string dir = Path.GetDirectoryName(path);
                if (!string.IsNullOrEmpty(dir)) Directory.CreateDirectory(dir);
                File.WriteAllText(tmp, content, Utf8NoBom);
                if (File.Exists(path))
                {
                    try
                    {
                        File.Replace(tmp, path, null);
                    }
                    catch (PlatformNotSupportedException)
                    {
                        File.Delete(path);
                        File.Move(tmp, path);
                    }
                }
                else
                {
                    File.Move(tmp, path);
                }
                error = null;
                return true;
            }
            catch (Exception e) when (e is IOException || e is UnauthorizedAccessException)
            {
                error = e.Message;
                TryDelete(tmp);
                return false;
            }
        }

        public static void TryDelete(string path)
        {
            try
            {
                if (File.Exists(path)) File.Delete(path);
            }
            catch (Exception)
            {
                // best effort
            }
        }
    }

    /// <summary>Project-root–relative path helpers with traversal checks.</summary>
    public static class ProjectPaths
    {
        static string s_root;

        /// <summary>Absolute project root (folder containing Assets/), native separators, no trailing separator.</summary>
        public static string Root
        {
            get
            {
                if (s_root == null)
                {
                    s_root = Path.GetFullPath(Path.Combine(Application.dataPath, ".."))
                        .TrimEnd(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar);
                }
                return s_root;
            }
        }

        /// <summary>Project root with forward slashes (as reported in JSON).</summary>
        public static string RootForward => Root.Replace('\\', '/');

        /// <summary>
        /// Normalises a project-relative path: forward slashes, no leading "./", no trailing "/".
        /// Rejects absolute paths and ".." segments.
        /// </summary>
        public static string NormalizeRelative(string path)
        {
            if (string.IsNullOrWhiteSpace(path)) throw new CliException("path must not be empty");
            string s = path.Trim().Replace('\\', '/');
            while (s.StartsWith("./", StringComparison.Ordinal)) s = s.Substring(2);
            s = s.TrimEnd('/');
            if (s.Length == 0) throw new CliException("path must not be empty");
            if (Path.IsPathRooted(s) || s.StartsWith("/", StringComparison.Ordinal) || (s.Length > 1 && s[1] == ':'))
                throw new CliException("expected a project-relative path, got: " + path);
            foreach (string seg in s.Split('/'))
            {
                if (seg == "..") throw new CliException("path must not contain '..': " + path);
            }
            return s;
        }

        /// <summary>Normalises an AssetDatabase path; it must start with Assets/ or Packages/.</summary>
        public static string NormalizeAssetPath(string path)
        {
            string s = NormalizeRelative(path);
            if (!(s == "Assets" || s.StartsWith("Assets/", StringComparison.Ordinal) ||
                  s.StartsWith("Packages/", StringComparison.Ordinal)))
            {
                throw new CliException("asset paths must start with Assets/ or Packages/: " + path);
            }
            return s;
        }

        /// <summary>Absolute path for a (normalised) project-relative path.</summary>
        public static string Full(string relative) => Path.GetFullPath(Path.Combine(Root, relative));

        /// <summary>Resolves an absolute or project-relative path and requires it to be inside the project.</summary>
        public static string FullUnderProject(string path)
        {
            if (string.IsNullOrWhiteSpace(path)) throw new CliException("path must not be empty");
            string full = Path.IsPathRooted(path) ? Path.GetFullPath(path) : Full(NormalizeRelative(path));
            if (!IsUnder(full, Root)) throw new CliException("path must be inside the project: " + path);
            return full;
        }

        public static bool IsUnder(string fullPath, string directory)
        {
            string f = fullPath.Replace('\\', '/').TrimEnd('/');
            string d = directory.Replace('\\', '/').TrimEnd('/');
            return string.Equals(f, d, StringComparison.OrdinalIgnoreCase) ||
                   f.StartsWith(d + "/", StringComparison.OrdinalIgnoreCase);
        }

        /// <summary>Project-relative forward-slash path for an absolute path inside the project.</summary>
        public static string ToRelative(string fullPath)
        {
            string f = Path.GetFullPath(fullPath).Replace('\\', '/');
            string r = RootForward + "/";
            if (f.StartsWith(r, StringComparison.OrdinalIgnoreCase)) return f.Substring(r.Length);
            return f;
        }
    }

    internal static class AssetFolders
    {
        /// <summary>Creates an AssetDatabase folder (and parents) such as "Assets/_Project/Prefabs".</summary>
        public static void Ensure(string folder)
        {
            folder = folder.Replace('\\', '/').TrimEnd('/');
            if (AssetDatabase.IsValidFolder(folder)) return;
            int slash = folder.LastIndexOf('/');
            if (slash <= 0) throw new CliException("invalid asset folder: " + folder);
            string parent = folder.Substring(0, slash);
            Ensure(parent);
            AssetDatabase.CreateFolder(parent, folder.Substring(slash + 1));
        }
    }
}
