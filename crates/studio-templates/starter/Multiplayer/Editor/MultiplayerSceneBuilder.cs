using System;
using System.Collections.Generic;
using System.IO;
using Unity.Netcode;
using Unity.Netcode.Transports.UTP;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;
#if GAME_STARTER_MP_TOOLS
using Unity.Multiplayer.Tools.NetworkSimulator.Runtime;
#endif

namespace Game.Starter.Multiplayer.Editor
{
    /// <summary>
    /// Builds the multiplayer starter content: a NetworkPlayer prefab (NetworkObject +
    /// StarterNetworkTransform + NetworkPlayer), a NetworkManager prefab (NetworkManager +
    /// UnityTransport on 127.0.0.1:7777 + NetworkBootstrap + ConnectionUI + NetworkConditions),
    /// a NetworkPrefabsList for spawnable prefabs, and a playable scene. Used by the
    /// <c>Tools/Studio Starter/Build Multiplayer Scene</c> menu and the studio bridge's
    /// <c>multiplayer_scene</c> command.
    /// </summary>
    public static class MultiplayerSceneBuilder
    {
        public const string DefaultScenePath = "Assets/_Project/Scenes/Starter_Multiplayer.unity";
        public const string PrefabFolder = "Assets/_Project/Prefabs/Network";

        [MenuItem("Tools/Studio Starter/Build Multiplayer Scene")]
        static void BuildFromMenu()
        {
            if (!EditorSceneManager.SaveCurrentModifiedScenesIfUserWantsTo()) return;
            bool overwrite = false;
            if (File.Exists(DefaultScenePath))
            {
                overwrite = EditorUtility.DisplayDialog("Build Multiplayer Scene", DefaultScenePath + " exists. Rebuild it?", "Rebuild", "Cancel");
                if (!overwrite) return;
            }
            string[] created = Build(DefaultScenePath, overwrite, true);
            Debug.Log("[Multiplayer] built " + string.Join(", ", created) + " — press Play and click Host (listens on 127.0.0.1 only).");
        }

        /// <summary>
        /// Returns <c>[scenePath, networkManagerPrefab, playerPrefab, prefabsList]</c>.
        /// Throws when the scene exists and <paramref name="overwrite"/> is false.
        /// </summary>
        public static string[] Build(string scenePath, bool overwrite, bool addToBuild)
        {
            if (string.IsNullOrEmpty(scenePath)) scenePath = DefaultScenePath;
            scenePath = scenePath.Replace('\\', '/');
            if (!scenePath.StartsWith("Assets/", StringComparison.Ordinal) || !scenePath.EndsWith(".unity", StringComparison.Ordinal))
                throw new ArgumentException("scenePath must be Assets/…/<Name>.unity");
            if (File.Exists(scenePath) && !overwrite)
                throw new InvalidOperationException(scenePath + " already exists; pass overwrite to rebuild it");

            EnsureFolder(PrefabFolder);
            EnsureFolder(Path.GetDirectoryName(scenePath).Replace('\\', '/'));

            Scene scene = EditorSceneManager.NewScene(NewSceneSetup.DefaultGameObjects, NewSceneMode.Single);

            string playerPath = PrefabFolder + "/NetworkPlayer.prefab";
            GameObject player = AssetDatabase.LoadAssetAtPath<GameObject>(playerPath);
            if (player == null || overwrite) player = CreatePlayerPrefab(playerPath);

            string listPath = PrefabFolder + "/NetworkPrefabs.asset";
            NetworkPrefabsList list = AssetDatabase.LoadAssetAtPath<NetworkPrefabsList>(listPath);
            if (list == null)
            {
                list = ScriptableObject.CreateInstance<NetworkPrefabsList>();
                AssetDatabase.CreateAsset(list, listPath);
            }

            GameObject ground = GameObject.CreatePrimitive(PrimitiveType.Plane);
            ground.name = "Ground";
            ground.transform.localScale = new Vector3(3f, 1f, 3f);

            Camera cam = Camera.main;
            if (cam != null)
            {
                cam.transform.position = new Vector3(0f, 14f, -12f);
                cam.transform.LookAt(Vector3.zero);
            }

            string managerPath = PrefabFolder + "/NetworkManager.prefab";
            var managerGo = new GameObject("NetworkManager");
            UnityTransport transport = managerGo.AddComponent<UnityTransport>();
            NetworkManager manager = managerGo.AddComponent<NetworkManager>();
            if (manager.NetworkConfig == null) manager.NetworkConfig = new NetworkConfig();
            manager.NetworkConfig.NetworkTransport = transport;
            manager.NetworkConfig.PlayerPrefab = player;
            if (!manager.NetworkConfig.Prefabs.NetworkPrefabsLists.Contains(list))
                manager.NetworkConfig.Prefabs.NetworkPrefabsLists.Add(list);
            // Loopback by default: only this machine can connect. NetworkBootstrap re-applies it at start.
            transport.SetConnectionData(NetworkBootstrap.Loopback, 7777, NetworkBootstrap.Loopback);
            managerGo.AddComponent<NetworkBootstrap>();
#if GAME_STARTER_MP_TOOLS
            managerGo.AddComponent<NetworkSimulator>();
#endif
            managerGo.AddComponent<NetworkConditions>();
            managerGo.AddComponent<ConnectionUI>();
            PrefabUtility.SaveAsPrefabAssetAndConnect(managerGo, managerPath, InteractionMode.AutomatedAction);

            EditorSceneManager.MarkSceneDirty(scene);
            if (!EditorSceneManager.SaveScene(scene, scenePath))
                throw new IOException("could not save " + scenePath);
            if (addToBuild) AddToBuildSettings(scenePath);
            AssetDatabase.SaveAssets();
            return new[] { scenePath, managerPath, playerPath, listPath };
        }

        static GameObject CreatePlayerPrefab(string path)
        {
            GameObject go = GameObject.CreatePrimitive(PrimitiveType.Capsule);
            go.name = "NetworkPlayer";
            go.AddComponent<NetworkObject>();
            go.AddComponent<StarterNetworkTransform>();
            go.AddComponent<NetworkPlayer>();
            GameObject asset = PrefabUtility.SaveAsPrefabAsset(go, path);
            UnityEngine.Object.DestroyImmediate(go);
            if (asset == null) throw new IOException("could not save " + path);
            return asset;
        }

        static void AddToBuildSettings(string scenePath)
        {
            var scenes = new List<EditorBuildSettingsScene>(EditorBuildSettings.scenes);
            if (scenes.Exists(s => s.path == scenePath)) return;
            scenes.Add(new EditorBuildSettingsScene(scenePath, true));
            EditorBuildSettings.scenes = scenes.ToArray();
        }

        static void EnsureFolder(string folder)
        {
            if (string.IsNullOrEmpty(folder) || AssetDatabase.IsValidFolder(folder)) return;
            string parent = Path.GetDirectoryName(folder).Replace('\\', '/');
            EnsureFolder(parent);
            AssetDatabase.CreateFolder(parent, Path.GetFileName(folder));
        }
    }
}
