using System;
using System.Collections.Generic;
using System.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

namespace Studio.AgentBridge
{
    /// <summary>Opens a scene additively for the duration of a command (closing it again if we opened it).</summary>
    internal sealed class SceneHandle : IDisposable
    {
        public Scene Scene { get; private set; }
        bool _openedByUs;

        public static SceneHandle Open(string scenePath)
        {
            Scene s = SceneManager.GetSceneByPath(scenePath);
            if (s.IsValid() && s.isLoaded) return new SceneHandle { Scene = s };
            if (EditorApplication.isPlayingOrWillChangePlaymode)
                throw new CliException("cannot open scene '" + scenePath + "' while in play mode; only loaded scenes are accessible");
            if (AssetDatabase.LoadAssetAtPath<SceneAsset>(scenePath) == null)
                throw new CliException("scene not found: " + scenePath);
            s = EditorSceneManager.OpenScene(scenePath, OpenSceneMode.Additive);
            if (!s.IsValid()) throw new CliException("failed to open scene " + scenePath);
            return new SceneHandle { Scene = s, _openedByUs = true };
        }

        public void Save()
        {
            EditorSceneManager.MarkSceneDirty(Scene);
            if (!EditorSceneManager.SaveScene(Scene)) throw new CliException("failed to save scene " + Scene.path);
        }

        public void Dispose()
        {
            if (_openedByUs && Scene.IsValid() && Scene.isLoaded && SceneManager.sceneCount > 1)
                EditorSceneManager.CloseScene(Scene, true);
        }
    }

    /// <summary>The set of root objects a command operates on: prefab contents or one scene.</summary>
    internal sealed class SceneContainer
    {
        public GameObject PrefabRoot { get; private set; }
        public Scene Scene { get; private set; }

        public static SceneContainer ForPrefab(GameObject root) => new SceneContainer { PrefabRoot = root, Scene = root.scene };
        public static SceneContainer ForScene(Scene scene) => new SceneContainer { Scene = scene };

        public GameObject[] Roots => PrefabRoot != null ? new[] { PrefabRoot } : Scene.GetRootGameObjects();

        /// <summary>
        /// Resolves a '/'-separated path from the root (e.g. "Player/Model/Hand_R"). For prefabs
        /// the root segment may be omitted; an empty path means the prefab root.
        /// </summary>
        public GameObject Find(string objectPath)
        {
            GameObject go = FindOrNull(objectPath);
            if (go == null)
            {
                string roots = string.Join(", ", Roots.Select(r => r.name));
                throw new CliException($"object '{objectPath}' not found (roots: {roots})");
            }
            return go;
        }

        public GameObject FindOrNull(string objectPath)
        {
            string path = (objectPath ?? "").Trim().Trim('/');
            if (path.Length == 0)
            {
                if (PrefabRoot != null) return PrefabRoot;
                throw new CliException("objectPath is required when editing a scene");
            }
            int slash = path.IndexOf('/');
            string first = slash < 0 ? path : path.Substring(0, slash);
            string rest = slash < 0 ? null : path.Substring(slash + 1);

            if (PrefabRoot != null)
            {
                if (first == PrefabRoot.name)
                {
                    if (rest == null) return PrefabRoot;
                    Transform t = PrefabRoot.transform.Find(rest);
                    if (t != null) return t.gameObject;
                }
                Transform rel = PrefabRoot.transform.Find(path);
                return rel != null ? rel.gameObject : null;
            }

            foreach (GameObject root in Roots)
            {
                if (root.name != first) continue;
                if (rest == null) return root;
                Transform t = root.transform.Find(rest);
                if (t != null) return t.gameObject;
            }
            return null;
        }
    }

    /// <summary>Resolves component / UnityEngine.Object types by short or full name.</summary>
    internal static class TypeResolver
    {
        static readonly Dictionary<string, Type> s_componentCache = new Dictionary<string, Type>(StringComparer.Ordinal);
        static readonly Dictionary<string, Type> s_objectCache = new Dictionary<string, Type>(StringComparer.Ordinal);

        public static Type ComponentType(string name)
        {
            if (s_componentCache.TryGetValue(name, out Type cached)) return cached;
            var candidates = new List<Type>(TypeCache.GetTypesDerivedFrom<Component>()) { typeof(Component) };
            Type t = Pick(name, candidates);
            if (t == null) throw new CliException($"no Component type named '{name}' (use the full name, e.g. UnityEngine.Rigidbody)");
            s_componentCache[name] = t;
            return t;
        }

        /// <summary>Returns null when unknown.</summary>
        public static Type ObjectType(string name)
        {
            if (string.IsNullOrEmpty(name)) return null;
            if (s_objectCache.TryGetValue(name, out Type cached)) return cached;
            var candidates = new List<Type>(TypeCache.GetTypesDerivedFrom<UnityEngine.Object>()) { typeof(UnityEngine.Object) };
            Type t;
            try
            {
                t = Pick(name, candidates);
            }
            catch (CliException)
            {
                t = null; // ambiguous: caller falls back to UnityEngine.Object
            }
            s_objectCache[name] = t;
            return t;
        }

        static readonly Dictionary<string, Type> s_derivedCache = new Dictionary<string, Type>(StringComparer.Ordinal);

        /// <summary>Concrete type named <paramref name="name"/> deriving from <paramref name="baseType"/>; throws when unknown.</summary>
        public static Type DerivedType(string name, Type baseType)
        {
            string key = baseType.FullName + "|" + name;
            if (s_derivedCache.TryGetValue(key, out Type cached)) return cached;
            var candidates = new List<Type>(TypeCache.GetTypesDerivedFrom(baseType)) { baseType };
            Type t = Pick(name, candidates);
            if (t == null) throw new CliException($"no {baseType.Name} type named '{name}' (use the full name, e.g. MyGame.Data.WeaponData)");
            s_derivedCache[key] = t;
            return t;
        }

        static Type Pick(string name, List<Type> candidates)
        {
            Type exact = candidates.FirstOrDefault(t => t.FullName == name);
            if (exact != null) return exact;

            List<Type> byName = candidates.Where(t => t.Name == name).ToList();
            if (byName.Count == 0) byName = candidates.Where(t => string.Equals(t.Name, name, StringComparison.OrdinalIgnoreCase)).ToList();
            if (byName.Count == 1) return byName[0];
            if (byName.Count == 0) return null;

            // Prefer engine types (UnityEngine.Rigidbody over Some.Plugin.Rigidbody), then the shortest namespace.
            List<Type> engine = byName.Where(t => (t.Namespace ?? "").StartsWith("UnityEngine", StringComparison.Ordinal)).ToList();
            if (engine.Count == 1) return engine[0];
            throw new CliException($"type name '{name}' is ambiguous: " + string.Join(", ", byName.Select(t => t.FullName)));
        }
    }

    internal static class ComponentFinder
    {
        public static Component Get(GameObject go, string typeName, int index)
        {
            Type t = TypeResolver.ComponentType(typeName);
            Component[] comps = go.GetComponents(t);
            if (comps.Length == 0) throw new CliException($"'{go.name}' has no {t.Name} component");
            if (index < 0 || index >= comps.Length)
                throw new CliException($"'{go.name}' has {comps.Length} {t.Name} component(s); componentIndex {index} is out of range");
            return comps[index];
        }
    }
}
