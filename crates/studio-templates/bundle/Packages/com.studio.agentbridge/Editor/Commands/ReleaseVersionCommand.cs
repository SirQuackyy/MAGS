using Newtonsoft.Json.Linq;
using UnityEditor;

namespace Studio.AgentBridge
{
    /// <summary>
    /// Release manager (0.10.0): read or set the player version the stores look at —
    /// <c>PlayerSettings.bundleVersion</c>, <c>PlayerSettings.Android.bundleVersionCode</c> and
    /// <c>PlayerSettings.iOS.buildNumber</c>. <c>release_version {action:"get"}</c> returns all three;
    /// <c>{action:"set", version?, androidVersionCode?, iosBuildNumber?}</c> sets the given ones
    /// (missing / null = unchanged) and saves the project settings. Edit Mode only for set.
    /// </summary>
    internal static class ReleaseVersionCommand
    {
        [CliCommand("release_version", Description = "Get or set PlayerSettings bundleVersion, Android bundleVersionCode and iOS build number.")]
        public static object Run(JObject args)
        {
            string action = CliArgs.Str(args, "action", "get");
            if (action == "get") return Current();
            if (action != "set") throw new CliException("action must be get or set");
            if (EditorApplication.isPlayingOrWillChangePlaymode) throw new CliException("release_version set runs in Edit Mode only");

            string version = JUtil.IsNull(args["version"]) ? null : args["version"].ToString();
            if (version != null)
            {
                version = version.Trim();
                if (!ValidVersion(version)) throw new CliException("version must be 1–64 letters, digits or . _ - +");
                PlayerSettings.bundleVersion = version;
            }
            if (!JUtil.IsNull(args["androidVersionCode"]))
            {
                long code = JUtil.Long(args["androidVersionCode"], -1);
                if (code < 1 || code > 2100000000) throw new CliException("androidVersionCode must be between 1 and 2100000000");
                PlayerSettings.Android.bundleVersionCode = (int)code;
            }
            if (!JUtil.IsNull(args["iosBuildNumber"]))
            {
                string build = args["iosBuildNumber"].ToString().Trim();
                if (build.Length == 0 || build.Length > 18 || !OnlyDigitsAndDots(build)) throw new CliException("iosBuildNumber must be digits and dots");
                PlayerSettings.iOS.buildNumber = build;
            }
            AssetDatabase.SaveAssets();
            JObject now = Current();
            now["saved"] = true;
            return now;
        }

        static JObject Current()
        {
            return new JObject
            {
                ["bundleVersion"] = PlayerSettings.bundleVersion,
                ["androidVersionCode"] = PlayerSettings.Android.bundleVersionCode,
                ["iosBuildNumber"] = PlayerSettings.iOS.buildNumber,
            };
        }

        static bool ValidVersion(string v)
        {
            if (v.Length == 0 || v.Length > 64) return false;
            foreach (char c in v)
            {
                if (!(char.IsLetterOrDigit(c) || c == '.' || c == '_' || c == '-' || c == '+')) return false;
            }
            return true;
        }

        static bool OnlyDigitsAndDots(string s)
        {
            foreach (char c in s)
            {
                if (!(char.IsDigit(c) || c == '.')) return false;
            }
            return true;
        }
    }
}
