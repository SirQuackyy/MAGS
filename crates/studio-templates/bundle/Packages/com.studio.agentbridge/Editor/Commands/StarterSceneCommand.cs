using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

namespace Studio.AgentBridge
{
    /// <summary>
    /// <c>starter_scene</c>: builds a playable scene for an installed GameDev Agent Studio starter
    /// kit (Assets/_Project/Scripts/Starter/…): greybox level, player with the kit's controller,
    /// camera rig and a Systems object (AudioManager, SceneLoader, PauseMenu). Starter types are
    /// resolved by name at run time; the bridge has no compile-time dependency on them.
    /// </summary>
    internal static class StarterSceneCommand
    {
        const string Core = "Game.Starter.";

        sealed class Kit
        {
            public string Id;
            public string Title;
            public bool Is2D;
            public string[] Grid;
            public float CellSize;
            public float WallHeight;
            public string[] RequiredTypes;
        }

        static readonly Kit[] Kits =
        {
            new Kit
            {
                Id = "third-person", Title = "ThirdPerson", CellSize = 2f, WallHeight = 3f,
                RequiredTypes = new[] { "Game.Starter.ThirdPerson.ThirdPersonController", "Game.Starter.ThirdPerson.ThirdPersonCamera" },
                Grid = Arena3D(),
            },
            new Kit
            {
                Id = "first-person", Title = "FirstPerson", CellSize = 2f, WallHeight = 3f,
                RequiredTypes = new[] { "Game.Starter.FirstPerson.FirstPersonController" },
                Grid = Arena3D(),
            },
            new Kit
            {
                Id = "top-down-3d", Title = "TopDown3D", CellSize = 2f, WallHeight = 1.5f,
                RequiredTypes = new[] { "Game.Starter.TopDown.TopDownController3D", "Game.Starter.TopDown.TopDownCamera" },
                Grid = Arena3D(),
            },
            new Kit
            {
                Id = "platformer-2d", Title = "Platformer2D", Is2D = true, CellSize = 1f,
                RequiredTypes = new[] { "Game.Starter.Platformer2D.PlatformerController2D", Core + "CameraFollow2D" },
                Grid = new[]
                {
                    "                                        ",
                    "                                   G    ",
                    "                         ====    ####   ",
                    "               C     ===                ",
                    "   S          ===               C       ",
                    "             ===         E              ",
                    "#########         ##############  ######",
                    "#########~~~~~~~~~##############~~######",
                },
            },
            new Kit
            {
                Id = "top-down-2d", Title = "TopDown2D", Is2D = true, CellSize = 1f,
                RequiredTypes = new[] { "Game.Starter.TopDown.TopDownController2D", Core + "CameraFollow2D" },
                Grid = new[]
                {
                    "########################",
                    "#                      #",
                    "#  S        C          #",
                    "#      ####     E      #",
                    "#      #               #",
                    "#      #     ######    #",
                    "#   C        #    #  G #",
                    "#                      #",
                    "########################",
                },
            },
        };

        static string[] Arena3D()
        {
            return new[]
            {
                "################",
                "#..............#",
                "#..S.......P...#",
                "#.....==.......#",
                "#.....==....E..#",
                "#..............#",
                "#...P.....##...#",
                "#.........##.G.#",
                "################",
            };
        }

        [CliCommand("starter_scene", Description = "Build a playable scene for an installed starter kit (level greybox, player, camera rig, systems).")]
        public static object Run(JObject args)
        {
            if (EditorApplication.isPlayingOrWillChangePlaymode) throw new CliException("exit Play Mode first");
            string id = CliArgs.RequireStr(args, "kit").Trim().ToLowerInvariant();
            if (id == "multiplayer") return MultiplayerSceneCommand.Run(args);
            Kit kit = Kits.FirstOrDefault(k => k.Id == id);
            if (kit == null) throw new CliException("kit must be one of: " + string.Join(", ", Kits.Select(k => k.Id)) + ", multiplayer");

            string scenePath = ProjectPaths.NormalizeAssetPath(CliArgs.Str(args, "scenePath", "Assets/_Project/Scenes/Starter_" + kit.Title + ".unity"));
            if (!scenePath.EndsWith(".unity", StringComparison.Ordinal)) throw new CliException("scenePath must end with .unity");
            if (File.Exists(ProjectPaths.Full(scenePath)) && !CliArgs.Bool(args, "overwrite", false))
                throw new CliException(scenePath + " already exists; pass overwrite:true to rebuild it");

            var types = new Dictionary<string, Type>();
            var missing = new List<string>();
            foreach (string name in kit.RequiredTypes.Concat(new[] { Core + "AudioManager", Core + "SceneLoader", Core + "PauseMenu" }))
            {
                Type t = FindType(name);
                if (t == null) missing.Add(name);
                else types[name] = t;
            }
            if (missing.Count > 0)
            {
                throw new CliException("starter kit '" + kit.Id + "' is not installed (missing " + string.Join(", ", missing) +
                                       "). Install it from the studio (Starter kits) and let Unity compile, then retry.");
            }

            for (int i = 0; i < SceneManager.sceneCount; i++)
            {
                Scene open = SceneManager.GetSceneAt(i);
                if (open.isDirty && !CliArgs.Bool(args, "force", false))
                    throw new CliException($"scene '{(string.IsNullOrEmpty(open.path) ? open.name : open.path)}' has unsaved changes; save it first or pass force:true to discard them");
            }

            var notes = new JArray();
            Scene scene = EditorSceneManager.NewScene(NewSceneSetup.DefaultGameObjects, NewSceneMode.Single);
            var settings = new BlockoutBuilder.Settings
            {
                CellSize = kit.CellSize,
                WallHeight = kit.WallHeight > 0 ? kit.WallHeight : 3f,
                Mode2D = kit.Is2D,
                RootName = "Level",
            };
            BlockoutBuilder.Result level = BlockoutBuilder.Build(kit.Grid, settings);
            Vector3 spawn = level.Spawn ?? new Vector3(2, 0, 2);

            Camera cam = Camera.main;
            if (cam == null)
            {
                var camGo = new GameObject("Main Camera") { tag = "MainCamera" };
                cam = camGo.AddComponent<Camera>();
                camGo.AddComponent<AudioListener>();
            }

            GameObject player;
            switch (kit.Id)
            {
                case "third-person":
                    player = CharacterPlayer(spawn, true);
                    player.AddComponent(types[kit.RequiredTypes[0]]);
                    SetRef(cam.gameObject.AddComponent(types[kit.RequiredTypes[1]]), "target", player.transform, notes);
                    cam.transform.position = spawn + new Vector3(0, 3, -5);
                    break;
                case "first-person":
                {
                    player = CharacterPlayer(spawn, false);
                    var root = new GameObject("CameraRoot");
                    root.transform.SetParent(player.transform, false);
                    root.transform.localPosition = new Vector3(0, 1.65f, 0);
                    cam.transform.SetParent(root.transform, false);
                    cam.transform.localPosition = Vector3.zero;
                    cam.transform.localRotation = Quaternion.identity;
                    cam.nearClipPlane = 0.05f;
                    SetRef(player.AddComponent(types[kit.RequiredTypes[0]]), "cameraRoot", root.transform, notes);
                    break;
                }
                case "top-down-3d":
                    player = CharacterPlayer(spawn, true);
                    player.AddComponent(types[kit.RequiredTypes[0]]);
                    SetRef(cam.gameObject.AddComponent(types[kit.RequiredTypes[1]]), "target", player.transform, notes);
                    cam.transform.position = spawn + new Vector3(0, 12, -8);
                    cam.transform.LookAt(spawn);
                    break;
                default: // 2D kits
                {
                    bool platformer = kit.Id == "platformer-2d";
                    player = BlockoutBuilder.Sprite2D(null, "Player", spawn, platformer ? new Vector3(0.8f, 0.95f, 1) : new Vector3(0.8f, 0.8f, 1),
                        new Color(0.24f, 0.7f, 0.44f));
                    player.tag = "Player";
                    player.GetComponent<SpriteRenderer>().sortingOrder = 10;
                    var body = player.AddComponent<Rigidbody2D>();
                    body.freezeRotation = true;
                    body.interpolation = RigidbodyInterpolation2D.Interpolate;
                    body.collisionDetectionMode = CollisionDetectionMode2D.Continuous;
                    body.gravityScale = platformer ? 3f : 0f;
                    if (platformer) player.AddComponent<BoxCollider2D>();
                    else player.AddComponent<CircleCollider2D>();
                    player.AddComponent(types[kit.RequiredTypes[0]]);
                    cam.orthographic = true;
                    cam.orthographicSize = platformer ? 6f : 7f;
                    cam.transform.position = new Vector3(spawn.x, spawn.y, -10);
                    cam.transform.rotation = Quaternion.identity;
                    cam.clearFlags = CameraClearFlags.SolidColor;
                    cam.backgroundColor = new Color(0.16f, 0.18f, 0.22f);
                    SetRef(cam.gameObject.AddComponent(types[kit.RequiredTypes[1]]), "target", player.transform, notes);
                    if (!platformer)
                    {
                        // Top-down floor: a background sprite without a collider.
                        GameObject floor = BlockoutBuilder.Sprite2D(level.Root.transform, "FloorBackground",
                            new Vector3(level.Size.x / 2, level.Size.y / 2, 1), new Vector3(level.Size.x, level.Size.y, 1), new Color(0.33f, 0.35f, 0.38f));
                        floor.GetComponent<SpriteRenderer>().sortingOrder = -10;
                    }
                    break;
                }
            }

            var systems = new GameObject("Systems");
            systems.AddComponent(types[Core + "AudioManager"]);
            systems.AddComponent(types[Core + "SceneLoader"]);
            systems.AddComponent(types[Core + "PauseMenu"]);

            AssetFolders.Ensure(Path.GetDirectoryName(scenePath).Replace('\\', '/'));
            if (!EditorSceneManager.SaveScene(scene, scenePath)) throw new CliException("failed to save " + scenePath);

            if (CliArgs.Bool(args, "addToBuild", true))
            {
                List<EditorBuildSettingsScene> scenes = EditorBuildSettings.scenes.ToList();
                if (!scenes.Any(s => s.path == scenePath))
                {
                    scenes.Add(new EditorBuildSettingsScene(scenePath, true));
                    EditorBuildSettings.scenes = scenes.ToArray();
                    notes.Add("added to Build Settings");
                }
            }

            return new JObject
            {
                ["scene"] = scenePath,
                ["kit"] = kit.Id,
                ["player"] = StudioRequests.HierarchyPath(player.transform),
                ["levelObjects"] = level.Objects,
                ["spawn"] = new JArray(spawn.x, spawn.y, spawn.z),
                ["notes"] = notes,
                ["next"] = "Press Play. Controls: WASD/left stick move, mouse/right stick look, Space/A jump, Shift sprint, Esc/Start pause.",
            };
        }

        static GameObject CharacterPlayer(Vector3 spawn, bool visual)
        {
            var player = new GameObject("Player") { tag = "Player" };
            player.transform.position = spawn + new Vector3(0, 0.05f, 0);
            var cc = player.AddComponent<CharacterController>();
            cc.height = 1.8f;
            cc.radius = 0.35f;
            cc.center = new Vector3(0, 0.9f, 0);
            if (visual)
            {
                GameObject body = GameObject.CreatePrimitive(PrimitiveType.Capsule);
                body.name = "Body";
                UnityEngine.Object.DestroyImmediate(body.GetComponent<Collider>());
                body.transform.SetParent(player.transform, false);
                body.transform.localPosition = new Vector3(0, 0.9f, 0);
                body.transform.localScale = new Vector3(0.7f, 0.9f, 0.7f);
                GameObject nose = GameObject.CreatePrimitive(PrimitiveType.Cube);
                nose.name = "Facing";
                UnityEngine.Object.DestroyImmediate(nose.GetComponent<Collider>());
                nose.transform.SetParent(player.transform, false);
                nose.transform.localPosition = new Vector3(0, 1.45f, 0.33f);
                nose.transform.localScale = new Vector3(0.25f, 0.12f, 0.12f);
            }
            return player;
        }

        static Type FindType(string fullName)
        {
            foreach (Type t in TypeCache.GetTypesDerivedFrom<MonoBehaviour>())
            {
                if (t.FullName == fullName) return t;
            }
            return null;
        }

        static void SetRef(Component component, string field, UnityEngine.Object value, JArray notes)
        {
            var so = new SerializedObject(component);
            SerializedProperty p = so.FindProperty(field);
            if (p == null || p.propertyType != SerializedPropertyType.ObjectReference)
            {
                notes.Add($"{component.GetType().Name}.{field} not found; assign it in the Inspector");
                return;
            }
            p.objectReferenceValue = value;
            so.ApplyModifiedPropertiesWithoutUndo();
        }
    }
}
