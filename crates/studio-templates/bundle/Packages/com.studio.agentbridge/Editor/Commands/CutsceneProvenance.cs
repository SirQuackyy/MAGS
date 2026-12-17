#if STUDIO_HAS_TIMELINE
using System;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Security.Cryptography;
using System.Text;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine.Timeline;

namespace Studio.AgentBridge
{
    // The exact playable bytes include the tracks, clips and markers. Keep
    // their checksum in importer metadata, outside the file being measured.
    // This is change detection for generated content, not a signature.
    internal static class CutsceneProvenance
    {
        const string Tag = "mags.timeline/1:";
        static bool Valid(string s) => s != null && s.Length == 64 &&
            s.All(c => c >= '0' && c <= '9' || c >= 'a' && c <= 'f');

        // The Studio planner supplies this identifier. Reformatting JObject
        // in the Editor would not reproduce the original compact Rust bytes.
        internal static string Plan(JObject args, bool required = false)
        {
            var token = args?["planSha256"];
            if (token == null && !required) return null;
            if (token?.Type != JTokenType.String || !Valid((string)token))
                throw new CliException("Provide the current cutscene planSha256 as a lowercase SHA-256 digest.");
            return (string)token;
        }

        static CliException Conflict(string reason) => new CliException(
            "Timeline conflict: " + reason + " Keep the original and build under a different cutscene name.");

        static string Digest(Stream input)
        {
            using var sha = SHA256.Create();
            return BitConverter.ToString(sha.ComputeHash(input)).Replace("-", "").ToLowerInvariant();
        }

        static bool Present(string file)
        {
            try
            {
                if ((File.GetAttributes(file) & FileAttributes.ReparsePoint) != 0)
                    throw Conflict("Linked files and folders cannot be verified.");
                return true;
            }
            catch (FileNotFoundException) { return false; }
            catch (DirectoryNotFoundException) { return false; }
        }

        static string Prefix(TimelineAsset timeline, string path, string root, out AssetImporter importer)
        {
            importer = AssetImporter.GetAtPath(path);
            if (!timeline || AssetDatabase.GetAssetPath(timeline) != path || !importer || importer.assetPath != path ||
                !AssetDatabase.TryGetGUIDAndLocalFileIdentifier(timeline, out string guid, out long localId) ||
                string.IsNullOrEmpty(guid) || localId == 0 || guid != AssetDatabase.AssetPathToGUID(path) ||
                AssetDatabase.GUIDToAssetPath(guid) != path)
                throw Conflict("The generated playable identity changed.");
            if (EditorUtility.IsDirty(timeline) || EditorUtility.IsDirty(importer) ||
                AssetDatabase.LoadAllAssetsAtPath(path).Any(part => !part || EditorUtility.IsDirty(part)))
                throw Conflict("The playable or one of its tracks, clips, markers or import settings has unsaved edits.");
            if (AssetDatabase.GetLabels(timeline).Length != 0 || !string.IsNullOrEmpty(importer.assetBundleName) ||
                !string.IsNullOrEmpty(importer.assetBundleVariant) || importer.GetExternalObjectMap().Count != 0)
                throw Conflict("The playable has custom import metadata.");
            using var identity = new MemoryStream(Encoding.UTF8.GetBytes(path + "\0" + root));
            using var bytes = File.OpenRead(ProjectPaths.Full(path));
            if (bytes.Length == 0 || bytes.Length > 128L * 1024 * 1024)
                throw Conflict("The playable is empty or too large to verify.");
            return Tag + guid + ":" + localId.ToString(CultureInfo.InvariantCulture) + ":" +
                Digest(identity) + ":" + Digest(bytes) + ":";
        }

        // Returns null exclusively for a completely vacant destination.
        internal static TimelineAsset Check(string path, string root, string expectedPlan = null)
        {
            try
            {
                if (!path.StartsWith("Assets/", StringComparison.Ordinal) ||
                    !path.EndsWith(".playable", StringComparison.Ordinal) ||
                    path.Split('/').Any(p => string.IsNullOrWhiteSpace(p) || p == "." || p == ".."))
                    throw Conflict("Choose a playable inside Assets.");
                string current = ProjectPaths.Root;
                foreach (string segment in path.Split('/'))
                {
                    current = Path.Combine(current, segment);
                    if (!Present(current)) break;
                }
                string destination = ProjectPaths.Full(path);
                bool file = Present(destination) && File.Exists(destination);
                bool meta = Present(destination + ".meta");
                var main = AssetDatabase.LoadMainAssetAtPath(path);
                if (!main && !file && !meta && !Directory.Exists(destination) && expectedPlan == null)
                    return null;
                if (!file || !meta || !(main is TimelineAsset timeline))
                    throw Conflict("The playable, its metadata or its import is missing.");
                string prefix = Prefix(timeline, path, root, out var importer);
                var data = importer.userData;
                if (string.IsNullOrEmpty(data) || !data.StartsWith(Tag, StringComparison.Ordinal))
                    throw Conflict("No generated ownership proof was found for this legacy or custom asset.");
                if (!data.StartsWith(prefix, StringComparison.Ordinal))
                    throw Conflict("The playable changed since it was generated.");
                string stored = data.Substring(prefix.Length);
                if (stored != "-" && !Valid(stored)) throw Conflict("Unrecognized ownership metadata.");
                if (expectedPlan != null && stored != expectedPlan)
                    throw new CliException("This Timeline was built from a different or unverified script. Build the current script before previewing.");
                return timeline;
            }
            catch (CliException) { throw; }
            catch (Exception) { throw Conflict("The generated playable could not be checked."); }
        }

        // A failed metadata write is not a failed build. Report that the
        // created output is unverified instead of inviting a second write.
        internal static bool Record(TimelineAsset timeline, string path, string root, string plan)
        {
            AssetImporter importer = null;
            string stamp = null;
            try
            {
                stamp = Prefix(timeline, path, root, out importer) + (plan ?? "-");
                if (!string.IsNullOrEmpty(importer.userData)) return false;
                importer.userData = stamp;
                if (AssetDatabase.WriteImportSettingsIfDirty(path) && Check(path, root, plan) == timeline) return true;
            }
            catch (Exception) { /* Never replace someone else's importer data. */ }
            // A cached, unpersisted marker must not authorize a later rebuild.
            if (importer && stamp != null && importer.userData == stamp) importer.userData = "";
            return false;
        }
    }
}
#endif
