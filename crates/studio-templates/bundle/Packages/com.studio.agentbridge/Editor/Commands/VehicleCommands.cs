using System;
using System.Collections.Generic;
using System.IO;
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
            string target = CliArgs.Str(args, "assignTo", null);
            MonoBehaviour controller = string.IsNullOrEmpty(target) ? null : ResolveAssignment(target, t);
            var existing = AssetDatabase.LoadMainAssetAtPath(path);
            var asset = existing as ScriptableObject;
            if (existing != null && existing.GetType() != t)
                throw new CliException(path + " exists but is a " + existing.GetType().Name);
            bool created = asset == null;
            if (created)
            {
                AssetFieldWriter.EnsureParentFolder(path);
                if (File.Exists(ProjectPaths.Full(path)) || Directory.Exists(ProjectPaths.Full(path)))
                    throw new CliException(path + " already exists. Refresh Unity and review the destination.");
                asset = ScriptableObject.CreateInstance(t);
                AssetDatabase.CreateAsset(asset, path);
            }
            Undo.RecordObject(asset, "Apply vehicle profile");
            JsonUtility.FromJsonOverwrite(profile.ToString(), asset);
            EditorUtility.SetDirty(asset);
            AssetDatabase.SaveAssetIfDirty(asset);

            // report fields the asset doesn't know (kit older than the studio)
            JObject after = JObject.Parse(JsonUtility.ToJson(asset));
            var unknown = new JArray();
            foreach (JProperty p in profile.Properties())
            {
                if (after[p.Name] == null) unknown.Add(p.Name);
            }

            JObject assigned = null;
            if (controller != null)
            {
                using var serialized = new SerializedObject(controller);
                serialized.FindProperty("profile").objectReferenceValue = asset;
                if (serialized.ApplyModifiedProperties())
                    EditorSceneManager.MarkSceneDirty(controller.gameObject.scene);
                assigned = new JObject { ["object"] = target, ["component"] = controller.GetType().Name };
            }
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

        static MonoBehaviour ResolveAssignment(string objectPath, Type profileType)
        {
            string[] parts = objectPath.Trim().Trim('/').Split('/');
            var matches = new List<Transform>();
            for (int i = 0; i < SceneManager.sceneCount; i++)
            {
                Scene scene = SceneManager.GetSceneAt(i);
                if (!scene.isLoaded) continue;
                foreach (GameObject root in scene.GetRootGameObjects())
                    if (root.name == parts[0]) matches.Add(root.transform);
            }
            for (int i = 1; i < parts.Length; i++)
            {
                var children = new List<Transform>();
                foreach (Transform parent in matches)
                    foreach (Transform child in parent)
                        if (child.name == parts[i]) children.Add(child);
                matches = children;
            }
            if (matches.Count == 0) throw new CliException("assignTo: no '" + objectPath + "' in the open scenes");
            if (matches.Count > 1) throw new CliException("assignTo: '" + objectPath + "' matches multiple objects. Use a unique hierarchy path.");

            MonoBehaviour controller = null;
            foreach (MonoBehaviour component in matches[0].GetComponents<MonoBehaviour>())
            {
                if (component == null) continue;
                FieldInfo field = component.GetType().GetField("profile", BindingFlags.Public | BindingFlags.Instance);
                if (field == null || !field.FieldType.IsAssignableFrom(profileType)) continue;
                using var serialized = new SerializedObject(component);
                if (serialized.FindProperty("profile")?.propertyType != SerializedPropertyType.ObjectReference) continue;
                if (controller != null)
                    throw new CliException(objectPath + " has multiple controllers with a VehicleProfile field");
                controller = component;
            }
            return controller ?? throw new CliException(objectPath + " has no Car/Boat/Hover controller with a VehicleProfile field");
        }
    }
}
