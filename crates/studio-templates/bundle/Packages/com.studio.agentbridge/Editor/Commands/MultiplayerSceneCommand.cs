using System;
using System.Reflection;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine.SceneManagement;

namespace Studio.AgentBridge
{
    /// <summary>
    /// <c>multiplayer_scene</c> (0.6.0): builds the Netcode for GameObjects starter content by
    /// calling <c>Game.Starter.Multiplayer.Editor.MultiplayerSceneBuilder.Build</c> from the
    /// "multiplayer" starter kit. The kit compiles only when com.unity.netcode.gameobjects is
    /// installed, so the bridge finds it by name at run time (no compile-time dependency).
    /// The NetworkManager it creates listens on 127.0.0.1 (this machine only).
    /// </summary>
    internal static class MultiplayerSceneCommand
    {
        const string BuilderType = "Game.Starter.Multiplayer.Editor.MultiplayerSceneBuilder";

        [CliCommand("multiplayer_scene", Description = "Build the multiplayer starter scene (NetworkManager on 127.0.0.1, player prefab, host/client UI). Needs the multiplayer starter kit + Netcode for GameObjects.")]
        public static object Run(JObject args)
        {
            if (EditorApplication.isPlayingOrWillChangePlaymode) throw new CliException("exit Play Mode first");
            Type builder = FindBuilder();
            if (builder == null)
            {
                throw new CliException("multiplayer starter kit not compiled: install starter kit 'multiplayer' and the package com.unity.netcode.gameobjects " +
                                       "(the kit's assemblies compile only when Netcode for GameObjects is present), let Unity compile, then retry.");
            }
            MethodInfo build = builder.GetMethod("Build", BindingFlags.Public | BindingFlags.Static, null, new[] { typeof(string), typeof(bool), typeof(bool) }, null);
            if (build == null) throw new CliException(BuilderType + ".Build(string, bool, bool) not found — reinstall the multiplayer starter kit");

            string scenePath = ProjectPaths.NormalizeAssetPath(CliArgs.Str(args, "scenePath", "Assets/_Project/Scenes/Starter_Multiplayer.unity"));
            if (!scenePath.EndsWith(".unity", StringComparison.Ordinal)) throw new CliException("scenePath must end with .unity");
            bool overwrite = CliArgs.Bool(args, "overwrite", false);
            bool addToBuild = CliArgs.Bool(args, "addToBuild", true);
            for (int i = 0; i < SceneManager.sceneCount; i++)
            {
                Scene open = SceneManager.GetSceneAt(i);
                if (open.isDirty && !CliArgs.Bool(args, "force", false))
                    throw new CliException($"scene '{(string.IsNullOrEmpty(open.path) ? open.name : open.path)}' has unsaved changes; save it first or pass force:true to discard them");
            }

            string[] created;
            try
            {
                created = (string[])build.Invoke(null, new object[] { scenePath, overwrite, addToBuild });
            }
            catch (TargetInvocationException e)
            {
                throw new CliException((e.InnerException ?? e).Message);
            }
            if (created == null || created.Length < 4) throw new CliException("multiplayer scene builder returned no result");
            return new JObject
            {
                ["scene"] = created[0],
                ["networkManagerPrefab"] = created[1],
                ["playerPrefab"] = created[2],
                ["prefabsList"] = created[3],
                ["listenAddress"] = "127.0.0.1",
                ["port"] = 7777,
                ["notes"] = new JArray(
                    "The host/server listens on 127.0.0.1: only this machine can connect (NetworkBootstrap > Allow remote connections widens it to 0.0.0.0).",
                    "Register every spawnable prefab (NetworkObject at its root) in " + created[3] + "; the player prefab is registered automatically."),
                ["next"] = "Press Play and click Host; run netcode_check after adding networked scripts. Test several players with Multiplayer Play Mode (Unity 6) or the studio's Launch instances action on a standalone build.",
            };
        }

        static Type FindBuilder()
        {
            foreach (Assembly asm in AppDomain.CurrentDomain.GetAssemblies())
            {
                if (asm.GetName().Name != "Game.Starter.Multiplayer.Editor") continue;
                Type t = asm.GetType(BuilderType, false);
                if (t != null) return t;
            }
            return null;
        }
    }
}
