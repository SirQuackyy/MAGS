using System;
using System.Reflection;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

namespace Studio.AgentBridge
{
    /// <summary>
    /// <c>vehicle_profile_apply {path, profile, assignTo?}</c> (0.10.0): create or update a
    /// <c>Game.Starter.Vehicles.VehicleProfile</c> (the <c>vehicles</c> starter kit) from the studio's
    /// Vehicles tab — the profile is the asset's JsonUtility layout (enums as ints, torqueCurve as
    /// {x, y} points). <c>assignTo</c> (a scene object path) puts the profile on its Car/Boat/Hover
    /// controller. Looked up by name, so the bridge compiles without the kit.
    /// </summary>
    internal static class VehicleCommands
    {
        const string ProfileType = "Game.Starter.Vehicles.VehicleProfile";

        [CliCommand("vehicle_profile_apply",
            Description = "Create/update a VehicleProfile asset (vehicles starter kit) from the studio's vehicle tuner and optionally assign it to a scene vehicle's controller.")]
        public static object Apply(JObject args)
        {
            if (EditorApplication.isPlayingOrWillChangePlaymode) throw new CliException("vehicle_profile_apply runs in Edit Mode only — tune live values with tweak_set while playing");
            string path = AssetFieldWriter.RequireAssetPath(args, "path", ".asset");
            if (!(args["profile"] is JObject profile)) throw new CliException("profile {…} is required");
            Type t;
            try
            {
                t = TypeResolver.DerivedType(ProfileType, typeof(ScriptableObject));
            }
            catch (CliException)
            {
                throw new CliException("VehicleProfile not found — install the vehicles starter kit (unity_starter_kit_install kit=vehicles) and let Unity compile first");
            }
            bool created = false;
            ScriptableObject asset = AssetDatabase.LoadAssetAtPath<ScriptableObject>(path);
            if (asset != null && asset.GetType() != t) throw new CliException(path + " exists but is a " + asset.GetType().Name);
            if (asset == null)
            {
                AssetFieldWriter.EnsureParentFolder(path);
                asset = ScriptableObject.CreateInstance(t);
                AssetDatabase.CreateAsset(asset, path);
                created = true;
            }
            Undo.RecordObject(asset, "Apply vehicle profile");
            JsonUtility.FromJsonOverwrite(profile.ToString(), asset);
            EditorUtility.SetDirty(asset);
            AssetDatabase.SaveAssets();

            // report fields the asset doesn't know (kit older than the studio)
            JObject after = JObject.Parse(JsonUtility.ToJson(asset));
            var unknown = new JArray();
            foreach (JProperty p in profile.Properties())
            {
                if (after[p.Name] == null) unknown.Add(p.Name);
            }

            JObject assigned = null;
            string target = CliArgs.Str(args, "assignTo", null);
            if (!string.IsNullOrEmpty(target)) assigned = Assign(target, asset);
            return new JObject
            {
                ["path"] = path,
                ["created"] = created,
                ["unknown"] = unknown,
                ["assigned"] = assigned,
                ["written"] = new JArray(path),
                ["next"] = "Drive it in Play Mode; tune live from the Tweak panel (every VehicleProfile value is [Tweakable]).",
            };
        }

        static JObject Assign(string objectPath, ScriptableObject profile)
        {
            GameObject go = null;
            for (int i = 0; i < SceneManager.sceneCount && go == null; i++)
            {
                Scene s = SceneManager.GetSceneAt(i);
                if (s.isLoaded) go = SceneContainer.ForScene(s).FindOrNull(objectPath);
            }
            if (go == null) throw new CliException("assignTo: no '" + objectPath + "' in the open scenes");
            foreach (MonoBehaviour mb in go.GetComponents<MonoBehaviour>())
            {
                if (mb == null) continue;
                FieldInfo f = mb.GetType().GetField("profile", BindingFlags.Public | BindingFlags.Instance);
                if (f == null || !f.FieldType.IsInstanceOfType(profile)) continue;
                Undo.RecordObject(mb, "Assign vehicle profile");
                f.SetValue(mb, profile);
                EditorUtility.SetDirty(mb);
                EditorSceneManager.MarkSceneDirty(go.scene);
                return new JObject { ["object"] = objectPath, ["component"] = mb.GetType().Name };
            }
            throw new CliException(objectPath + " has no Car/Boat/Hover controller with a VehicleProfile field");
        }
    }
}
