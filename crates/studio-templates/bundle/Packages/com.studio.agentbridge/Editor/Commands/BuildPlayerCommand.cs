using System;
using System.IO;
using System.Linq;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.Build.Reporting;
using UnityEngine;

namespace Studio.AgentBridge
{
    internal static class BuildPlayerCommand
    {
        internal const string KeystorePassEnv = "STUDIO_ANDROID_KEYSTORE_PASS";
        internal const string KeyaliasPassEnv = "STUDIO_ANDROID_KEYALIAS_PASS";

        static readonly string[] Targets = { "windows64", "macos", "linux64", "android", "ios", "webgl" };

        // Invoked by Bridge.OnUpdate on the Editor thread. This check does not
        // switch targets, import scenes, read signing credentials or start a job.
        [CliCommand("build_preflight", Description = "Inspect installed player support and enabled scene order in this attached Editor.")]
        public static object Preflight(JObject args)
        {
            if (Application.isBatchMode || (string)args["editorEpoch"] != Bridge.Epoch ||
                EditorApplication.isCompiling || EditorApplication.isUpdating ||
                EditorApplication.isPlayingOrWillChangePlaymode || JobStore.ExclusiveJob != null)
                throw new CliException("Attach an idle Editor in Edit Mode.");
            string target = CliArgs.RequireStr(args, "target");
            if (Array.IndexOf(Targets, target) < 0) throw new CliException("Unknown player target.");
            BuildTarget bt = ToBuildTarget(target);
            var settings = EditorBuildSettings.scenes;
            var enabled = settings.Where(s => s.enabled).ToArray();
            if (enabled.Length > 256) throw new CliException("Inspect large scene lists in Unity Build Profiles.");
            var scenes = new JArray();
            foreach (var entry in enabled)
            {
                var path = entry.path ?? "";
                if (path.Length > 1024 || path.Contains("..") || path.Contains("\\") || path.Contains(":")
                    || !(path.StartsWith("Assets/", StringComparison.Ordinal) || path.StartsWith("Packages/", StringComparison.Ordinal))
                    || !path.EndsWith(".unity", StringComparison.Ordinal))
                    path = "";
                bool exists = path.Length != 0 && AssetDatabase.LoadAssetAtPath<SceneAsset>(path) != null;
                var loaded = exists ? UnityEngine.SceneManagement.SceneManager.GetSceneByPath(path) : default;
                scenes.Add(new JObject {
                    ["index"] = scenes.Count, ["path"] = path, ["found"] = exists,
                    ["dirty"] = loaded.IsValid() && loaded.isLoaded && loaded.isDirty
                });
            }
            return new JObject {
                ["schema"] = 1, ["epoch"] = Bridge.Epoch, ["target"] = target,
                ["module"] = BuildPipeline.IsBuildTargetSupported(BuildPipeline.GetBuildTargetGroup(bt), bt),
                ["host"] = target != "ios" || Application.platform == RuntimePlatform.OSXEditor,
                ["orderStamp"] = OrderStamp(settings),
                ["sceneInventory"] = BuildSceneInclusion.Read(settings, target),
                ["disabled"] = settings.Length - enabled.Length, ["scenes"] = scenes
            };
        }

        // Only the shared list is editable. Profile overrides are kept
        // read-only so changing a target cannot edit another profile asset.
        static string OrderStamp(EditorBuildSettingsScene[] settings)
        {
#if UNITY_6000_0_OR_NEWER
            var profile = UnityEditor.Build.Profile.BuildProfile.GetActiveBuildProfile();
            if (profile != null && profile.overrideGlobalScenes) return null;
            if (settings.Length > 512 || settings.Count(x => x.enabled) < 2) return null;
            var rows = new JArray { Bridge.Epoch, profile == null ? "" : AssetDatabase.GetAssetPath(profile) };
            var seen = new System.Collections.Generic.HashSet<string>(StringComparer.OrdinalIgnoreCase);
            foreach (var entry in settings)
            {
                if (entry == null || string.IsNullOrEmpty(entry.path)) return null;
                string guid = AssetDatabase.AssetPathToGUID(entry.path);
                if (entry.enabled && (guid.Length != 32 || !seen.Add(guid) ||
                    !entry.path.StartsWith("Assets/", StringComparison.Ordinal))) return null;
                rows.Add(new JArray { entry.enabled, entry.path, guid, entry.guid.ToString() });
            }
            using (var sha = System.Security.Cryptography.SHA256.Create())
                return BitConverter.ToString(sha.ComputeHash(System.Text.Encoding.UTF8.GetBytes(
                    rows.ToString(Newtonsoft.Json.Formatting.None)))).Replace("-", "").ToLowerInvariant();
#else
            return null;
#endif
        }

        [CliCommand("build_scene_order", Description = "Review required. Apply one adjacent swap or inclusion change to the shared Unity scene list.")]
        public static object Reorder(JObject args)
        {
            if (args["op"] != null) return BuildSceneInclusion.Apply(args);
            if (args.Count != 5 || args["from"]?.Type != JTokenType.Integer ||
                args["to"]?.Type != JTokenType.Integer || args["stamp"]?.Type != JTokenType.String)
                throw new CliException("Review two adjacent scenes before changing their order.");
            var before = (JObject)Preflight(args);
            int from = (int)args["from"], to = (int)args["to"];
            var enabled = (JArray)before["scenes"];
            if (from < 0 || to < 0 || from >= enabled.Count || to >= enabled.Count ||
                Math.Abs(from - to) != 1 || enabled.Any(x => !(bool)x["found"] || (bool)x["dirty"]))
                throw new CliException("Check enabled scenes and save any changes before reordering.");
            for (var i=0; i<UnityEngine.SceneManagement.SceneManager.sceneCount; ++i)
                if (UnityEngine.SceneManagement.SceneManager.GetSceneAt(i).isDirty)
                    throw new CliException("Save open scenes before reordering.");
            var stamp = (string)args["stamp"];
            var settings = EditorBuildSettings.scenes;
            if (string.IsNullOrEmpty(stamp) || stamp != (string)before["orderStamp"] || stamp != OrderStamp(settings))
                throw new CliException("The Unity scene list changed. Review the current order.");
            int[] slots = Enumerable.Range(0, settings.Length).Where(i => settings[i].enabled).ToArray();
            var previous = settings[slots[from]];
            settings[slots[from]] = settings[slots[to]];
            settings[slots[to]] = previous;
            string expected = OrderStamp(settings);
            if (expected == null || expected == stamp) throw new CliException("No verified scene change.");
            EditorBuildSettings.scenes = settings;
            var after = (JObject)Preflight(args);
            if ((string)after["orderStamp"] != expected)
                throw new CliException("Scene order unconfirmed. Check Unity before continuing.");
            return after;
        }

        [CliCommand("build_player", Exclusive = true, Description = "Build a player: target windows64 (.exe), macos (.app), linux64 (.x86_64), android (.apk/.aab), ios (Xcode project folder, Mac only) or webgl (folder); Development by default.")]
        public static object Run(JObject args)
        {
            string output = CliArgs.RequireStr(args, "outputPath");
            string target = CliArgs.Str(args, "target") ?? (Application.platform == RuntimePlatform.OSXEditor ? "macos" : "windows64");
            if (Array.IndexOf(Targets, target) < 0)
                throw new CliException("target must be one of " + string.Join(", ", Targets));
            if (target == "ios" && Application.platform != RuntimePlatform.OSXEditor)
                throw new CliException("iOS builds need the Unity Editor on a Mac (the result is an Xcode project)");

            BuildTarget bt = ToBuildTarget(target);
            BuildTargetGroup group = BuildPipeline.GetBuildTargetGroup(bt);
            if (!BuildPipeline.IsBuildTargetSupported(group, bt))
                throw new CliException("the " + target + " Build Support module is not installed for this Editor - install it from the studio (Build target > Install module) or Unity Hub");

            JObject android = args["android"] as JObject ?? new JObject();
            bool appBundle = CliArgs.Bool(android, "appBundle", false);
            string full = Path.IsPathRooted(output) ? Path.GetFullPath(output) : ProjectPaths.Full(ProjectPaths.NormalizeRelative(output));
            string ext = Extension(target, appBundle);
            if (ext != null && !full.EndsWith(ext, StringComparison.OrdinalIgnoreCase))
                full = Path.Combine(full, SanitizeFileName(PlayerSettings.productName) + ext);
            foreach (string forbidden in new[] { "Assets", "Library", "ProjectSettings", "Packages", "_Staging" })
            {
                if (ProjectPaths.IsUnder(full, Path.Combine(ProjectPaths.Root, forbidden)) || PathEquals(full, Path.Combine(ProjectPaths.Root, forbidden)))
                    throw new CliException("outputPath must not be inside " + forbidden + "/ (Unity would import or overwrite it)");
            }
            if (PathEquals(full, ProjectPaths.Root))
                throw new CliException("outputPath must not be the project folder itself");

            string keystore = CliArgs.Str(android, "keystore");
            string keyAlias = CliArgs.Str(android, "keyAlias");
            if (target == "android" && !string.IsNullOrEmpty(keystore))
            {
                if (string.IsNullOrEmpty(keyAlias))
                    throw new CliException("android.keyAlias is required with android.keystore");
                string ks = Path.IsPathRooted(keystore) ? keystore : Path.Combine(ProjectPaths.Root, keystore);
                if (!File.Exists(ks)) throw new CliException("keystore not found: " + ks);
                // Passwords are only ever passed as environment variables of a batch-mode Editor.
                if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable(KeystorePassEnv)) || string.IsNullOrEmpty(Environment.GetEnvironmentVariable(KeyaliasPassEnv)))
                    throw new CliException("signed Android builds need " + KeystorePassEnv + " and " + KeyaliasPassEnv + " (the studio passes them from its secret store to a batch-mode build; close the Editor and build from the studio)");
                keystore = ks;
            }

            string[] scenes = CliArgs.StrArray(args, "scenes");
            if (scenes == null || scenes.Length == 0)
                scenes = EditorBuildSettings.scenes.Where(s => s.enabled).Select(s => s.path).ToArray();
            else
                scenes = scenes.Select(ProjectPaths.NormalizeAssetPath).ToArray();
            if (scenes.Length == 0) throw new CliException("no scenes to build: add scenes to Build Settings or pass 'scenes'");
            foreach (string s in scenes)
            {
                if (AssetDatabase.LoadAssetAtPath<SceneAsset>(s) == null) throw new CliException("scene not found: " + s);
            }

            var scenesJson = new JArray();
            foreach (string s in scenes) scenesJson.Add(s);
            return CliAsync.Start<BuildPlayerJob>(new JObject
            {
                ["phase"] = "init",
                ["outputFull"] = full,
                ["scenes"] = scenesJson,
                ["development"] = CliArgs.Bool(args, "development", true),
                ["target"] = target,
                ["appBundle"] = appBundle,
                ["keystore"] = keystore ?? "",
                ["keyAlias"] = keyAlias ?? "",
            });
        }

        internal static BuildTarget ToBuildTarget(string target)
        {
            switch (target)
            {
                case "macos": return BuildTarget.StandaloneOSX;
                case "linux64": return BuildTarget.StandaloneLinux64;
                case "android": return BuildTarget.Android;
                case "ios": return BuildTarget.iOS;
                case "webgl": return BuildTarget.WebGL;
                default: return BuildTarget.StandaloneWindows64;
            }
        }

        /// <summary>File extension of the build output, or null for folder outputs (iOS Xcode project, WebGL site).</summary>
        internal static string Extension(string target, bool appBundle)
        {
            switch (target)
            {
                case "macos": return ".app";
                case "linux64": return ".x86_64";
                case "android": return appBundle ? ".aab" : ".apk";
                case "ios":
                case "webgl": return null;
                default: return ".exe";
            }
        }

        static bool PathEquals(string a, string b)
        {
            return string.Equals(Path.GetFullPath(a).TrimEnd('/', '\\'), Path.GetFullPath(b).TrimEnd('/', '\\'), StringComparison.OrdinalIgnoreCase);
        }

        static string SanitizeFileName(string name)
        {
            if (string.IsNullOrWhiteSpace(name)) return "Game";
            foreach (char c in Path.GetInvalidFileNameChars()) name = name.Replace(c, '_');
            return name.Trim();
        }
    }

    internal sealed class BuildPlayerJob : ICliJob
    {
        public void Tick(CliJobContext job)
        {
            string output = (string)job.State["outputFull"];
            if (job.Phase == "building")
            {
                // We were reloaded in the middle of BuildPlayer; the report object is gone.
                job.Complete(new JObject
                {
                    ["result"] = "Unknown",
                    ["outputPath"] = output.Replace('\\', '/'),
                    ["totalSizeBytes"] = File.Exists(output) ? new FileInfo(output).Length : 0,
                    ["durationS"] = Math.Round(job.ElapsedMs / 1000.0, 1),
                    ["errors"] = new JArray { "the Editor reloaded during the build; check the Editor log" },
                });
                return;
            }

            string target = (string)job.State["target"] ?? "windows64";
            bool folderOutput = BuildPlayerCommand.Extension(target, false) == null;
            string dir = folderOutput ? output : Path.GetDirectoryName(output);
            if (!string.IsNullOrEmpty(dir)) Directory.CreateDirectory(dir);
            var scenes = ((JArray)job.State["scenes"]).Select(t => (string)t).ToArray();
            bool development = JUtil.Bool(job.State["development"], true);

            job.Phase = "building";
            job.Save();

            BuildTarget bt = BuildPlayerCommand.ToBuildTarget(target);
            var options = new BuildPlayerOptions
            {
                scenes = scenes,
                locationPathName = output,
                target = bt,
                targetGroup = BuildPipeline.GetBuildTargetGroup(bt),
                options = development ? BuildOptions.Development : BuildOptions.None,
            };

            // Per-build platform settings, restored afterwards so the project's files are unchanged.
            var restore = new PlatformSettingsScope(target, development, JUtil.Bool(job.State["appBundle"], false),
                (string)job.State["keystore"], (string)job.State["keyAlias"]);
            BuildReport report;
            try
            {
                restore.Apply();
                report = BuildPipeline.BuildPlayer(options);
            }
            finally
            {
                restore.Restore();
            }
            BuildSummary summary = report.summary;
            string sizeReport = BuildSizeReportWriter.TryWrite(report, target); // per-asset sizes for the studio's Size panel

            var errors = new JArray();
            foreach (BuildStep step in report.steps)
            {
                foreach (BuildStepMessage message in step.messages)
                {
                    if ((message.type == LogType.Error || message.type == LogType.Exception) && errors.Count < 100)
                        errors.Add(message.content);
                }
            }

            job.Complete(new JObject
            {
                ["result"] = summary.result.ToString(),
                ["totalSizeBytes"] = (long)summary.totalSize,
                ["durationS"] = Math.Round(summary.totalTime.TotalSeconds, 1),
                ["outputPath"] = output.Replace('\\', '/'),
                ["target"] = target,
                ["development"] = development,
                ["webglCompression"] = target == "webgl" ? restore.WebGLCompressionUsed : null,
                ["totalErrors"] = summary.totalErrors,
                ["totalWarnings"] = summary.totalWarnings,
                ["errors"] = errors,
                ["sizeReport"] = sizeReport,
            });
        }

        public void Abort(CliJobContext job, string reason)
        {
            // BuildPipeline.BuildPlayer is synchronous; nothing to undo.
        }
    }

    /// <summary>
    /// Settings a build needs for one target, applied before <c>BuildPlayer</c> and restored after:
    /// WebGL compression (Disabled for development builds, Gzip with decompression fallback
    /// otherwise, so any plain static server - including the studio's loopback preview and itch.io -
    /// can host the build), Android App Bundle and an optional custom keystore whose passwords come
    /// from environment variables of a batch-mode Editor (never from the mailbox).
    /// </summary>
    internal sealed class PlatformSettingsScope
    {
        readonly string _target;
        readonly bool _development;
        readonly bool _appBundle;
        readonly string _keystore;
        readonly string _keyAlias;

        WebGLCompressionFormat _webglCompression;
        bool _webglFallback;
        bool _buildAppBundle;
        bool _useCustomKeystore;
        string _keystoreName;
        string _keyaliasName;
        bool _applied;

        public string WebGLCompressionUsed { get; private set; }

        public PlatformSettingsScope(string target, bool development, bool appBundle, string keystore, string keyAlias)
        {
            _target = target;
            _development = development;
            _appBundle = appBundle;
            _keystore = keystore ?? "";
            _keyAlias = keyAlias ?? "";
        }

        public void Apply()
        {
            if (_target == "webgl")
            {
                _webglCompression = PlayerSettings.WebGL.compressionFormat;
                _webglFallback = PlayerSettings.WebGL.decompressionFallback;
                if (_development)
                {
                    PlayerSettings.WebGL.compressionFormat = WebGLCompressionFormat.Disabled;
                    WebGLCompressionUsed = "Disabled";
                }
                else
                {
                    PlayerSettings.WebGL.compressionFormat = WebGLCompressionFormat.Gzip;
                    PlayerSettings.WebGL.decompressionFallback = true;
                    WebGLCompressionUsed = "Gzip (decompression fallback)";
                }
            }
            else if (_target == "android")
            {
                _buildAppBundle = EditorUserBuildSettings.buildAppBundle;
                _useCustomKeystore = PlayerSettings.Android.useCustomKeystore;
                _keystoreName = PlayerSettings.Android.keystoreName;
                _keyaliasName = PlayerSettings.Android.keyaliasName;
                EditorUserBuildSettings.buildAppBundle = _appBundle;
                if (_keystore.Length > 0)
                {
                    PlayerSettings.Android.useCustomKeystore = true;
                    PlayerSettings.Android.keystoreName = _keystore;
                    PlayerSettings.Android.keyaliasName = _keyAlias;
                    PlayerSettings.Android.keystorePass = Environment.GetEnvironmentVariable(BuildPlayerCommand.KeystorePassEnv);
                    PlayerSettings.Android.keyaliasPass = Environment.GetEnvironmentVariable(BuildPlayerCommand.KeyaliasPassEnv);
                }
            }
            _applied = true;
        }

        public void Restore()
        {
            if (!_applied) return;
            if (_target == "webgl")
            {
                PlayerSettings.WebGL.compressionFormat = _webglCompression;
                PlayerSettings.WebGL.decompressionFallback = _webglFallback;
            }
            else if (_target == "android")
            {
                EditorUserBuildSettings.buildAppBundle = _buildAppBundle;
                if (_keystore.Length > 0)
                {
                    PlayerSettings.Android.useCustomKeystore = _useCustomKeystore;
                    PlayerSettings.Android.keystoreName = _keystoreName;
                    PlayerSettings.Android.keyaliasName = _keyaliasName;
                    PlayerSettings.Android.keystorePass = "";
                    PlayerSettings.Android.keyaliasPass = "";
                }
            }
        }
    }
}
