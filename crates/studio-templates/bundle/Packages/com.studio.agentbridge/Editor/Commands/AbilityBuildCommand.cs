using System;
using System.Collections.Generic;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;

namespace Studio.AgentBridge
{
    /// <summary>
    /// <c>ability_build</c> (0.9.0): the studio writes an ability set's ScriptableObjects as Unity YAML
    /// (<c>studio-core/src/abilities.rs</c>); this imports them, links spawn-effect prefabs by path
    /// and checks that every asset loads as its <c>Game.Starter.Abilities</c> type.
    /// </summary>
    internal static class AbilityBuildCommand
    {
        static readonly Dictionary<string, string> Expected = new Dictionary<string, string>
        {
            { "/Abilities/", "Game.Starter.Abilities.AbilityDefinition" },
            { "/Statuses/", "Game.Starter.Abilities.StatusEffectDefinition" },
            { "/Profiles/", "Game.Starter.Abilities.ResistanceProfile" },
        };

        [CliCommand("ability_build", Exclusive = true,
            Description = "Import the studio-generated ability ScriptableObjects (paths), link spawn prefabs from spawnPrefabPath and verify every asset loads as its abilities-kit type.")]
        public static object Run(JObject args)
        {
            if (EditorApplication.isPlayingOrWillChangePlaymode) throw new CliException("exit Play Mode before building abilities");
            if (!(args["paths"] is JArray paths) || paths.Count == 0) throw new CliException("missing paths (the studio passes the generated assets)");
            if (CameraRigCommands.KitType("Game.Starter.Abilities.AbilityRunner") == null)
                throw new CliException("the abilities starter kit is not compiled yet — install it (unity_starter_kit_install kit=abilities), let Unity compile, then retry");
            var list = new List<string>();
            foreach (JToken t in paths)
            {
                string p = ProjectPaths.NormalizeAssetPath((string)t ?? "");
                if (!p.StartsWith("Assets/", StringComparison.Ordinal) || !p.EndsWith(".asset", StringComparison.Ordinal))
                    throw new CliException("ability assets must be Assets/….asset paths: " + p);
                list.Add(p);
            }
            AssetDatabase.StartAssetEditing();
            try
            {
                foreach (string p in list) AssetDatabase.ImportAsset(p, ImportAssetOptions.ForceUpdate);
            }
            finally
            {
                AssetDatabase.StopAssetEditing();
            }

            var problems = new JArray();
            var linked = new JArray();
            int loaded = 0;
            foreach (string p in list)
            {
                var so = AssetDatabase.LoadAssetAtPath<ScriptableObject>(p);
                if (so == null)
                {
                    problems.Add(p + ": did not load as a ScriptableObject (missing script? let Unity finish compiling the abilities kit)");
                    continue;
                }
                string want = ExpectedType(p);
                string got = so.GetType().FullName;
                if (want != null && got != want)
                {
                    problems.Add(p + ": loaded as " + got + ", expected " + want);
                    continue;
                }
                loaded++;
                if (got == "Game.Starter.Abilities.AbilityDefinition") LinkPrefabs(so, p, linked, problems);
            }
            AssetDatabase.SaveAssets();
            return new JObject
            {
                ["set"] = CliArgs.Str(args, "set", ""),
                ["imported"] = list.Count,
                ["loaded"] = loaded,
                ["prefabsLinked"] = linked,
                ["problems"] = problems,
                ["ok"] = problems.Count == 0,
            };
        }

        static string ExpectedType(string path)
        {
            if (path.EndsWith("_Database.asset", StringComparison.Ordinal)) return "Game.Starter.Abilities.AbilityDatabase";
            foreach (KeyValuePair<string, string> kv in Expected)
            {
                if (path.Contains(kv.Key)) return kv.Value;
            }
            return null;
        }

        static void LinkPrefabs(ScriptableObject asset, string path, JArray linked, JArray problems)
        {
            var so = new SerializedObject(asset);
            SerializedProperty effects = so.FindProperty("effects");
            if (effects == null || !effects.isArray) return;
            bool changed = false;
            for (int i = 0; i < effects.arraySize; i++)
            {
                SerializedProperty e = effects.GetArrayElementAtIndex(i);
                SerializedProperty prefabPath = e.FindPropertyRelative("spawnPrefabPath");
                SerializedProperty prefab = e.FindPropertyRelative("spawnPrefab");
                if (prefabPath == null || prefab == null || string.IsNullOrEmpty(prefabPath.stringValue)) continue;
                var go = AssetDatabase.LoadAssetAtPath<GameObject>(prefabPath.stringValue);
                if (go == null)
                {
                    problems.Add(path + ": spawn prefab " + prefabPath.stringValue + " not found");
                    continue;
                }
                if (prefab.objectReferenceValue == go) continue;
                prefab.objectReferenceValue = go;
                changed = true;
                linked.Add(path + " → " + prefabPath.stringValue);
            }
            if (changed)
            {
                so.ApplyModifiedPropertiesWithoutUndo();
                EditorUtility.SetDirty(asset);
            }
        }
    }
}
