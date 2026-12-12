using System;
using System.Linq;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

namespace Studio.AgentBridge
{
    /// <summary>
    /// Adds a system kit's components (settings menu, save slots, pause menu, main menu, photo
    /// mode, inventory) to the open scene: on a <c>Systems</c> GameObject (created if missing)
    /// or on the <c>Player</c>-tagged object. Companion screens a kit opens (the pause menu's
    /// settings and save slots) are added when the scene has none. Undo-recorded; the scene is
    /// saved when it has a path (<c>save</c> = true).
    /// </summary>
    internal static class SystemKitHookupCommand
    {
        [CliCommand("system_kit_hookup", Description = "Add a starter system kit (settings, save slots, pause, main menu, photo mode, inventory) to the open scene.")]
        public static object Run(JObject args)
        {
            string kit = CliArgs.RequireStr(args, "kit");
            string[] components = CliArgs.StrArray(args, "components");
            string[] companions = CliArgs.StrArray(args, "companions");
            if (components == null || components.Length == 0) throw new CliException("components is required (the studio sends the kit's component types)");
            string target = CliArgs.Str(args, "target", "systems");
            bool save = CliArgs.Bool(args, "save", true);
            var warnings = new JArray();

            Scene scene = SceneManager.GetActiveScene();
            string wanted = CliArgs.Str(args, "scene");
            if (!string.IsNullOrEmpty(wanted))
            {
                wanted = ProjectPaths.NormalizeAssetPath(wanted);
                if (scene.path != wanted)
                {
                    if (scene.isDirty) throw new CliException($"the open scene {scene.path} has unsaved changes — save it first, then hook up {kit}");
                    scene = EditorSceneManager.OpenScene(wanted, OpenSceneMode.Single);
                }
            }
            if (!scene.IsValid()) throw new CliException("no open scene");

            Type[] types = components.Select(Resolve).ToArray();
            GameObject host = target == "player" ? FindPlayer(scene, warnings) : null;
            if (host == null) host = SystemsObject(scene);

            var added = new JArray();
            var existing = new JArray();
            foreach (Type t in types)
            {
                if (host.GetComponent(t) != null)
                {
                    existing.Add(t.FullName);
                    continue;
                }
                Undo.AddComponent(host, t);
                added.Add(t.FullName);
            }
            if (companions != null)
            {
                foreach (string c in companions)
                {
                    Type t = TypeCache.GetTypesDerivedFrom<MonoBehaviour>().FirstOrDefault(x => x.FullName == c);
                    if (t == null)
                    {
                        warnings.Add($"{c} is not compiled (install its kit) — the {kit} hides that button");
                        continue;
                    }
                    if (UnityEngine.Object.FindAnyObjectByType(t) != null)
                    {
                        existing.Add(t.FullName);
                        continue;
                    }
                    GameObject systems = SystemsObject(scene);
                    Undo.AddComponent(systems, t);
                    added.Add(t.FullName);
                }
            }
            EditorSceneManager.MarkSceneDirty(scene);
            bool saved = false;
            if (save && !string.IsNullOrEmpty(scene.path)) saved = EditorSceneManager.SaveScene(scene);
            else if (save) warnings.Add("the scene has never been saved — save it to keep the hookup");
            return new JObject
            {
                ["kit"] = kit,
                ["scene"] = scene.path,
                ["gameObject"] = host.name,
                ["added"] = added,
                ["existing"] = existing,
                ["saved"] = saved,
                ["warnings"] = warnings,
            };
        }

        static Type Resolve(string fullName)
        {
            Type t = TypeCache.GetTypesDerivedFrom<MonoBehaviour>().FirstOrDefault(x => x.FullName == fullName);
            if (t == null)
                throw new CliException($"{fullName} is not compiled — install the kit first (unity_starter_kit_install), then unity_compile");
            return t;
        }

        static GameObject FindPlayer(Scene scene, JArray warnings)
        {
            try
            {
                GameObject p = GameObject.FindWithTag("Player");
                if (p != null && p.scene == scene) return p;
            }
            catch (UnityException)
            {
                // the Player tag is not defined in this project
            }
            warnings.Add("no Player-tagged object in the scene — added to Systems instead (move the components to your player)");
            return null;
        }

        static GameObject SystemsObject(Scene scene)
        {
            GameObject go = scene.GetRootGameObjects().FirstOrDefault(g => g.name == "Systems");
            if (go != null) return go;
            go = new GameObject("Systems");
            SceneManager.MoveGameObjectToScene(go, scene);
            Undo.RegisterCreatedObjectUndo(go, "Add Systems");
            return go;
        }
    }
}
