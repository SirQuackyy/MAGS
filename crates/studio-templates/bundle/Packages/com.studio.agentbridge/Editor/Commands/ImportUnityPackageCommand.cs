using System;
using System.Collections.Generic;
using System.IO;
using System.IO.Compression;
using System.Text;
using Newtonsoft.Json;
using Newtonsoft.Json.Linq;
using UnityEditor;

namespace Studio.AgentBridge
{
    /// <summary>
    /// <c>import_unitypackage</c>: non-interactive <see cref="AssetDatabase.ImportPackage"/> of a
    /// .unitypackage inside the project (normally staged under <c>_Staging/</c>). The package's
    /// own manifest (the <c>&lt;guid&gt;/pathname</c> entries of the gzipped tar) is read first so
    /// the result lists exactly which asset paths the package brings in.
    /// </summary>
    internal static class ImportUnityPackageCommand
    {
        const string SessionKey = "Studio.AgentBridge.PackageImports";
        const long MaxListedBytes = 2L * 1024 * 1024 * 1024;
        const int MaxListedPaths = 5000;

        [InitializeOnLoadMethod]
        static void Hook()
        {
            // Import callbacks can fire in a fresh domain after a script reload, so results go
            // through SessionState (survives reloads within the Editor session).
            AssetDatabase.importPackageStarted += name => Record(name, "started", null);
            AssetDatabase.importPackageCompleted += name => Record(name, "completed", null);
            AssetDatabase.importPackageCancelled += name => Record(name, "cancelled", null);
            AssetDatabase.importPackageFailed += (name, error) => Record(name, "failed", error);
        }

        static void Record(string name, string state, string error)
        {
            JObject all = Records();
            all[name ?? ""] = new JObject { ["state"] = state, ["error"] = error, ["utcMs"] = Bridge.UtcNowMs() };
            SessionState.SetString(SessionKey, all.ToString(Formatting.None));
        }

        internal static JObject Records()
        {
            try
            {
                return JObject.Parse(SessionState.GetString(SessionKey, "{}"));
            }
            catch (Exception)
            {
                return new JObject();
            }
        }

        [CliCommand("import_unitypackage", Exclusive = true,
            Description = "Import a .unitypackage (inside the project, e.g. _Staging/) without the import dialog; returns the asset paths it contains.")]
        public static object Run(JObject args)
        {
            string full = ProjectPaths.FullUnderProject(CliArgs.RequireStr(args, "path"));
            if (!full.EndsWith(".unitypackage", StringComparison.OrdinalIgnoreCase))
                throw new CliException("path must be a .unitypackage file");
            if (!File.Exists(full)) throw new CliException("not found: " + ProjectPaths.ToRelative(full));
            if (EditorApplication.isPlayingOrWillChangePlaymode) throw new CliException("exit Play Mode before importing a package");

            var paths = new JArray();
            bool truncated = false;
            string listError = null;
            try
            {
                if (new FileInfo(full).Length <= MaxListedBytes)
                {
                    foreach (string p in ListPackagePaths(full))
                    {
                        if (paths.Count >= MaxListedPaths)
                        {
                            truncated = true;
                            break;
                        }
                        paths.Add(p);
                    }
                }
                else
                {
                    truncated = true;
                }
            }
            catch (Exception e)
            {
                listError = e.Message;
            }

            var existing = new JArray();
            foreach (JToken p in paths)
            {
                string rel = (string)p;
                if (File.Exists(ProjectPaths.Full(rel))) existing.Add(rel);
            }

            return CliAsync.Start<ImportUnityPackageJob>(new JObject
            {
                ["phase"] = "init",
                ["path"] = full,
                ["name"] = Path.GetFileNameWithoutExtension(full),
                ["paths"] = paths,
                ["existing"] = existing,
                ["truncated"] = truncated,
                ["listError"] = listError,
            });
        }

        /// <summary>Asset paths in a .unitypackage (gzipped tar of &lt;guid&gt;/{asset,asset.meta,pathname}).</summary>
        internal static List<string> ListPackagePaths(string packagePath)
        {
            var result = new List<string>();
            using (FileStream fs = File.OpenRead(packagePath))
            using (var gz = new GZipStream(fs, CompressionMode.Decompress))
            {
                var header = new byte[512];
                string longName = null;
                while (ReadExactly(gz, header, 512))
                {
                    if (IsZeroBlock(header)) break;
                    string name = longName ?? CString(header, 0, 100);
                    longName = null;
                    string prefix = CString(header, 345, 155);
                    if (!string.IsNullOrEmpty(prefix)) name = prefix + "/" + name;
                    long size = Octal(header, 124, 12);
                    char type = (char)header[156];
                    long padded = (size + 511) / 512 * 512;

                    bool wantBody = type == 'L' || ((type == '0' || type == '\0') && name.EndsWith("/pathname", StringComparison.Ordinal) && size < 64 * 1024);
                    if (wantBody)
                    {
                        var body = new byte[padded];
                        if (!ReadExactly(gz, body, (int)padded)) break;
                        string text = Encoding.UTF8.GetString(body, 0, (int)size);
                        if (type == 'L')
                        {
                            longName = text.TrimEnd('\0');
                            continue;
                        }
                        // The first line is the path; Unity appends "\n00" on some versions.
                        string line = text.Split('\n')[0].Trim().Replace('\\', '/');
                        if (line.Length > 0 && !line.Contains("..")) result.Add(line);
                    }
                    else if (!Skip(gz, padded))
                    {
                        break;
                    }
                }
            }
            result.Sort(StringComparer.Ordinal);
            return result;
        }

        static bool ReadExactly(Stream s, byte[] buffer, int count)
        {
            int read = 0;
            while (read < count)
            {
                int n = s.Read(buffer, read, count - read);
                if (n <= 0) return false;
                read += n;
            }
            return true;
        }

        static bool Skip(Stream s, long count)
        {
            var scratch = new byte[81920];
            while (count > 0)
            {
                int n = s.Read(scratch, 0, (int)Math.Min(scratch.Length, count));
                if (n <= 0) return false;
                count -= n;
            }
            return true;
        }

        static bool IsZeroBlock(byte[] b)
        {
            for (int i = 0; i < b.Length; i++)
            {
                if (b[i] != 0) return false;
            }
            return true;
        }

        static string CString(byte[] b, int offset, int length)
        {
            int end = offset;
            while (end < offset + length && b[end] != 0) end++;
            return Encoding.UTF8.GetString(b, offset, end - offset);
        }

        static long Octal(byte[] b, int offset, int length)
        {
            long v = 0;
            for (int i = offset; i < offset + length; i++)
            {
                byte c = b[i];
                if (c == 0 || c == (byte)' ') continue;
                if (c < (byte)'0' || c > (byte)'7') break;
                v = v * 8 + (c - (byte)'0');
            }
            return v;
        }
    }

    internal sealed class ImportUnityPackageJob : ICliJob
    {
        public void Tick(CliJobContext job)
        {
            string name = (string)job.State["name"];
            switch (job.Phase)
            {
                case "init":
                    job.State["startedUtcMs"] = Bridge.UtcNowMs();
                    job.Phase = "importing";
                    job.Save(); // scripts in the package trigger a domain reload
#if UNITY_6000_7_OR_NEWER
                    // AssetDatabase.ImportPackage is obsolete from 6000.7
                    UnityEditor.AssetPackage.Package.Import((string)job.State["path"], false);
#else
                    AssetDatabase.ImportPackage((string)job.State["path"], false);
#endif
                    return;

                case "importing":
                {
                    long started = JUtil.Long(job.State["startedUtcMs"], 0);
                    JObject record = ImportUnityPackageCommand.Records()[name] as JObject;
                    string state = record != null && JUtil.Long(record["utcMs"], 0) >= started ? (string)record["state"] : null;
                    if (state == "failed")
                    {
                        job.Fail("import failed: " + ((string)record["error"] ?? "unknown error"));
                        return;
                    }
                    if (state == "cancelled")
                    {
                        job.Fail("import was cancelled");
                        return;
                    }
                    if (state == "completed")
                    {
                        job.Phase = "settling";
                        job.Save();
                    }
                    return;
                }

                case "settling":
                    if (EditorApplication.isCompiling || EditorApplication.isUpdating) return;
                    job.Complete(new JObject
                    {
                        ["imported"] = job.State["paths"],
                        ["overwritten"] = job.State["existing"],
                        ["listTruncated"] = job.State["truncated"],
                        ["listError"] = job.State["listError"],
                        ["package"] = ProjectPaths.ToRelative((string)job.State["path"]),
                    });
                    return;

                default:
                    job.Fail("unexpected phase " + job.Phase);
                    return;
            }
        }

        public void Abort(CliJobContext job, string reason)
        {
        }
    }
}
