using System;
using System.Collections.Generic;
using System.IO;
using System.Reflection;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;
#if STUDIO_HAS_CINEMACHINE3
using Unity.Cinemachine;
using Unity.Cinemachine.TargetTracking;
#elif STUDIO_HAS_CINEMACHINE2
using Cinemachine;
#endif

namespace Studio.AgentBridge
{
    /// <summary>
    /// <c>camera_rig_build</c> / <c>camera_rig_live</c> / <c>camera_rig_preview</c> (0.9.0): executes a
    /// camera-rig plan made by the studio (<c>studio-core/src/camera_rig.rs</c> decides every value).
    /// Each rig becomes a child of <c>CameraRig_&lt;set&gt;</c> with the cameras kit's
    /// <c>StudioCameraRig</c> (settings, fallback pose) and — with Cinemachine 3 (Unity.Cinemachine)
    /// or 2.x (Cinemachine) installed — a Cinemachine camera configured from the same settings;
    /// <c>StudioCameraDirector</c> on the root switches states at runtime.
    /// The kit types are looked up by name, so the bridge compiles without the kit.
    /// </summary>
    internal static class CameraRigCommands
    {
        internal const string RigTypeName = "Game.Starter.Cameras.StudioCameraRig";
        internal const string DirectorTypeName = "Game.Starter.Cameras.StudioCameraDirector";
        const string ShakeTypeName = "Game.Starter.Feel.CameraShake";

        static readonly string[] Kinds = { "third-person", "first-person", "top-down", "isometric", "side-scroller", "lock-on", "aim", "cinematic" };
        static readonly string[] Noises = { "none", "handheld", "strong" };
        static readonly string[] Styles = { "cut", "ease-in-out", "ease-in", "ease-out", "linear" };

        internal static string Backend
        {
            get
            {
#if STUDIO_HAS_CINEMACHINE3
                return "cinemachine3";
#elif STUDIO_HAS_CINEMACHINE2
                return "cinemachine2";
#else
                return "fallback";
#endif
            }
        }

        [CliCommand("camera_rig_build",
            Description = "Build a studio camera-rig plan in the open (or given) scene: CameraRig_<set> with one rig per camera state (Cinemachine 3 / 2.x camera or the cameras kit's fallback rig), StudioCameraDirector, blends, optional feel CameraShake.")]
        public static object Build(JObject args)
        {
            if (EditorApplication.isPlayingOrWillChangePlaymode) throw new CliException("exit Play Mode before building camera rigs");
            var plan = args["plan"] as JObject;
            if (plan == null) throw new CliException("missing plan (the studio builds it from Design/cameras/<name>.toml)");
            if (JUtil.Int(plan["version"], 0) != 1) throw new CliException("unsupported camera plan version " + plan["version"]);
            string name = Req(plan, "name");
            if (PlaytestRecorder.SafeName(name) != name) throw new CliException("invalid camera set name: " + name);
            string rootName = Req(plan, "rootName");
            if (rootName != "CameraRig_" + name) throw new CliException("rootName must be CameraRig_" + name);
            if (!(plan["rigs"] is JArray rigs) || rigs.Count == 0) throw new CliException("the plan has no rigs");

            string scenePath = CliArgs.Str(args, "scenePath");
            bool save = CliArgs.Bool(args, "save", true);
            SceneHandle handle = null;
            Scene scene;
            if (!string.IsNullOrEmpty(scenePath))
            {
                scenePath = ProjectPaths.NormalizeAssetPath(scenePath);
                Scene loaded = SceneManager.GetSceneByPath(scenePath);
                if (!(loaded.IsValid() && loaded.isLoaded)) save = true;
                handle = SceneHandle.Open(scenePath);
                scene = handle.Scene;
            }
            else
            {
                scene = SceneManager.GetActiveScene();
            }
            if (!scene.IsValid() || !scene.isLoaded) throw new CliException("no scene is open");
            try
            {
                return BuildIn(scene, plan, rigs, name, rootName, save);
            }
            finally
            {
                handle?.Dispose();
            }
        }

        static JObject BuildIn(Scene scene, JObject plan, JArray rigs, string name, string rootName, bool save)
        {
            Type rigType = RequireKit(RigTypeName);
            Type dirType = RequireKit(DirectorTypeName);
            var warnings = new JArray();
            if (plan["warnings"] is JArray pw)
            {
                foreach (JToken w in pw) warnings.Add(w);
            }
            SceneContainer container = SceneContainer.ForScene(scene);
            GameObject old = container.FindOrNull(rootName);
            if (old != null) Undo.DestroyObjectImmediate(old);

            Camera main = FindMainCamera(scene);
            if (main == null)
            {
                var camGo = new GameObject("Main Camera");
                SceneManager.MoveGameObjectToScene(camGo, scene);
                Undo.RegisterCreatedObjectUndo(camGo, "Build camera rigs");
                camGo.tag = "MainCamera";
                main = camGo.AddComponent<Camera>();
                camGo.AddComponent<AudioListener>();
                warnings.Add("the scene had no MainCamera — created 'Main Camera'");
            }

            var root = new GameObject(rootName);
            SceneManager.MoveGameObjectToScene(root, scene);
            Undo.RegisterCreatedObjectUndo(root, "Build camera rigs");
            string backend = Backend;
            bool cm = backend != "fallback";
            string start = (string)plan["defaultState"] ?? "";
            var built = new JArray();

            foreach (JToken t in rigs)
            {
                if (!(t is JObject r)) continue;
                string id = Req(r, "id");
                string obj = Req(r, "objectName");
                if (obj != "Rig_" + id) throw new CliException("rig object names must be Rig_<id>");
                var go = new GameObject(obj);
                Undo.RegisterCreatedObjectUndo(go, "Build camera rigs");
                go.transform.SetParent(root.transform, false);
                Component rig = Undo.AddComponent(go, rigType);
                string kind = (string)r["kind"] ?? "third-person";
                bool cinematic = kind == "cinematic";
                JsonUtility.FromJsonOverwrite(RigFields(r, cm && !cinematic).ToString(), rig);
                Transform follow = FindRef(container, (string)r["follow"], id + ": follow", warnings);
                Transform look = FindRef(container, (string)r["lookAt"], id + ": look_at", warnings);
                var targets = new List<Transform>();
                if (r["targets"] is JArray ts)
                {
                    foreach (JToken x in ts)
                    {
                        Transform tt = FindRef(container, (string)x, id + ": target", warnings);
                        if (tt != null) targets.Add(tt);
                    }
                }
                SetField(rig, "follow", follow);
                SetField(rig, "lookAt", look);
                SetField(rig, "targets", targets);
                var components = new JArray("StudioCameraRig");
                if (follow != null)
                {
                    // start where the rig will look from, so Scene view and previews make sense
                    Vector3 off = Vec3(r["followOffset"]);
                    go.transform.position = follow.position + (off == Vector3.zero ? new Vector3(0f, 2f, -5f) : off);
                }
                if (r["rotationEuler"] is JArray rot && rot.Count == 3) go.transform.rotation = Quaternion.Euler(Vec3(rot));
                if (cm && !cinematic)
                {
                    int priority = JUtil.Int(r["priority"], 10);
                    ConfigureCinemachine(go, JObject.Parse(JsonUtility.ToJson(rig)), follow, look, targets, priority, true, components, warnings);
                }
                go.SetActive(id == start);
                built.Add(new JObject { ["id"] = id, ["object"] = obj, ["kind"] = kind, ["components"] = components, ["follow"] = follow != null ? StudioRequests.HierarchyPath(follow) : null });
            }

            Component director = Undo.AddComponent(root, dirType);
            var blends = new JArray();
            if (plan["blends"] is JArray bl)
            {
                foreach (JToken b in bl)
                {
                    blends.Add(new JObject
                    {
                        ["from"] = StripRig((string)b["from"]),
                        ["to"] = StripRig((string)b["to"]),
                        ["style"] = Array.IndexOf(Styles, (string)b["style"] ?? "ease-in-out") is int si && si >= 0 ? si : 1,
                        ["time"] = JUtil.Double(b["time"], 0.5),
                    });
                }
            }
            JObject db = plan["defaultBlend"] as JObject ?? new JObject();
            int ds = Array.IndexOf(Styles, (string)db["style"] ?? "ease-in-out");
            var dirFields = new JObject
            {
                ["startState"] = start,
                ["cinemachineDriven"] = cm,
                ["defaultBlend"] = JUtil.Double(db["time"], 0.5),
                ["defaultStyle"] = ds >= 0 ? ds : 1,
                ["blends"] = blends,
            };
            JsonUtility.FromJsonOverwrite(dirFields.ToString(), director);
            SetField(director, "targetCamera", main);

#if STUDIO_HAS_CINEMACHINE3 || STUDIO_HAS_CINEMACHINE2
            ConfigureBrain(main, plan, warnings);
#endif
            if ((string)plan["shake"] == "feel")
            {
                Type shake = KitType(ShakeTypeName);
                if (shake == null) warnings.Add("shake = \"feel\" but the feel starter kit is not installed (unity_starter_kit_install kit=feel) — no CameraShake added");
                else if (main.GetComponent(shake) == null) Undo.AddComponent(main.gameObject, shake);
            }

            EditorSceneManager.MarkSceneDirty(scene);
            bool saved = save && EditorSceneManager.SaveScene(scene);
            return new JObject
            {
                ["root"] = rootName,
                ["scene"] = scene.path,
                ["backend"] = backend,
                ["camera"] = StudioRequests.HierarchyPath(main.transform),
                ["startState"] = start,
                ["rigs"] = built,
                ["warnings"] = warnings,
                ["saved"] = saved,
                ["usage"] = "StudioCameraDirector.Main.SetState(\"<rig id>\") switches cameras at runtime (Game.Starter.Cameras)",
            };
        }

        [CliCommand("camera_rig_live", AllowWhilePlaying = true,
            Description = "Camera rigs in Play Mode (or Edit Mode): status (active state + every rig's tunable values), set {rig, field, value} (rig settings + its Cinemachine camera), state {state} (switch the live camera).")]
        public static object Live(JObject args)
        {
            string action = CliArgs.Str(args, "action", "status");
            string rootName = CliArgs.RequireStr(args, "root");
            GameObject root = FindLoaded(rootName);
            if (root == null) throw new CliException("no '" + rootName + "' in the open scenes — build the camera set first (camera_rig_build)");
            Type rigType = RequireKit(RigTypeName);
            Type dirType = RequireKit(DirectorTypeName);
            Component director = root.GetComponent(dirType);
            switch (action)
            {
                case "status":
                    return Status(root, rigType, director);
                case "state":
                {
                    string state = CliArgs.RequireStr(args, "state");
                    if (director == null) throw new CliException(rootName + " has no StudioCameraDirector");
                    if (!EditorApplication.isPlaying) throw new CliException("switching states needs Play Mode (Edit Mode shows the start state)");
                    MethodInfo m = dirType.GetMethod("SetState", new[] { typeof(string) });
                    bool ok = m != null && (bool)m.Invoke(director, new object[] { state });
                    if (!ok) throw new CliException("no camera state '" + state + "'");
                    return Status(root, rigType, director);
                }
                case "set":
                {
                    string rigName = CliArgs.RequireStr(args, "rig");
                    string field = CliArgs.RequireStr(args, "field");
                    Transform rt = root.transform.Find(rigName);
                    if (rt == null) throw new CliException("no rig '" + rigName + "' under " + rootName);
                    Component rig = rt.GetComponent(rigType);
                    if (rig == null) throw new CliException(rigName + " has no StudioCameraRig");
                    JToken value = args["value"];
                    var patch = new JObject { [field] = ToUnityJson(field, value) };
                    if (!EditorApplication.isPlaying) Undo.RecordObject(rig, "Tune camera rig");
                    JsonUtility.FromJsonOverwrite(patch.ToString(), rig);
#if STUDIO_HAS_CINEMACHINE3 || STUDIO_HAS_CINEMACHINE2
                    JObject f = JObject.Parse(JsonUtility.ToJson(rig));
                    if (f["cinemachineDriven"]?.Value<bool>() == true)
                    {
                        Transform follow = (Transform)GetField(rig, "follow");
                        Transform look = (Transform)GetField(rig, "lookAt");
                        var targets = GetField(rig, "targets") as List<Transform> ?? new List<Transform>();
                        ConfigureCinemachine(rt.gameObject, f, follow, look, targets, -1, false, new JArray(), new JArray());
                    }
#endif
                    if (!EditorApplication.isPlaying) EditorUtility.SetDirty(rig);
                    return Status(root, rigType, director);
                }
                default:
                    throw new CliException("unknown action '" + action + "' (status|set|state)");
            }
        }

        [CliCommand("camera_rig_preview",
            Description = "Render the main camera's view of each rig (or one rig) of a built camera set in Edit Mode; restores which rig is active afterwards.")]
        public static object Preview(JObject args)
        {
            if (EditorApplication.isPlayingOrWillChangePlaymode) throw new CliException("previews render in Edit Mode — exit Play Mode first");
            string rootName = CliArgs.RequireStr(args, "root");
            string only = CliArgs.Str(args, "rig");
            int width = Mathf.Clamp(CliArgs.Int(args, "width", 480), 64, 1920);
            int height = Mathf.Clamp(CliArgs.Int(args, "height", 270), 36, 1080);
            GameObject root = FindLoaded(rootName);
            if (root == null) throw new CliException("no '" + rootName + "' in the open scenes — build the camera set first");
            Type rigType = RequireKit(RigTypeName);
            Camera main = FindMainCamera(root.scene);
            if (main == null) throw new CliException("no main camera to render with");
            var rigObjects = new List<GameObject>();
            foreach (Transform c in root.transform)
            {
                if (c.GetComponent(rigType) != null) rigObjects.Add(c.gameObject);
            }
            var wasActive = new Dictionary<GameObject, bool>();
            foreach (GameObject g in rigObjects) wasActive[g] = g.activeSelf;
            Vector3 camPos = main.transform.position;
            Quaternion camRot = main.transform.rotation;
            float camFov = main.fieldOfView;
            bool camOrtho = main.orthographic;
            float camSize = main.orthographicSize;
            Directory.CreateDirectory(BridgePaths.Shots);
            string reqId = Bridge.CurrentRequestId;
            if (!BridgeRequest.IsSafeId(reqId)) reqId = Guid.NewGuid().ToString("N");
            var frames = new JArray();
            try
            {
                int i = 0;
                foreach (GameObject g in rigObjects)
                {
                    if (!string.IsNullOrEmpty(only) && g.name != only) continue;
                    Component rig = g.GetComponent(rigType);
                    JObject f = JObject.Parse(JsonUtility.ToJson(rig));
                    if ((int?)f["kind"] == Array.IndexOf(Kinds, "cinematic")) continue;
                    foreach (GameObject o in rigObjects) o.SetActive(o == g);
                    PoseCamera(main, g, rig, f);
                    string path = Path.Combine(BridgePaths.Shots, reqId + "_" + i.ToString("00") + ".png");
                    AtomicFile.TryDelete(path);
                    ScreenshotCommand.RenderToPng(main, width, height, path);
                    frames.Add(new JObject { ["rig"] = g.name, ["id"] = (string)f["id"], ["path"] = Path.GetFullPath(path).Replace('\\', '/') });
                    i++;
                }
            }
            finally
            {
                foreach (KeyValuePair<GameObject, bool> kv in wasActive) kv.Key.SetActive(kv.Value);
                main.transform.SetPositionAndRotation(camPos, camRot);
                main.fieldOfView = camFov;
                main.orthographic = camOrtho;
                main.orthographicSize = camSize;
            }
            if (frames.Count == 0) throw new CliException(string.IsNullOrEmpty(only) ? "no previewable rigs (cinematic rigs are skipped)" : "no rig '" + only + "'");
            return new JObject { ["root"] = rootName, ["backend"] = Backend, ["width"] = width, ["height"] = height, ["frames"] = frames };
        }

        // ------------------------------------------------------------------ helpers

        static string Req(JObject o, string key)
        {
            string s = (string)o[key];
            if (string.IsNullOrEmpty(s)) throw new CliException("camera plan is missing '" + key + "'");
            return s;
        }

        static string StripRig(string objectName) => objectName != null && objectName.StartsWith("Rig_", StringComparison.Ordinal) ? objectName.Substring(4) : objectName ?? "";

        internal static Type KitType(string fullName)
        {
            foreach (Type t in TypeCache.GetTypesDerivedFrom<MonoBehaviour>())
            {
                if (t.FullName == fullName) return t;
            }
            return null;
        }

        static Type RequireKit(string fullName)
        {
            Type t = KitType(fullName);
            if (t == null) throw new CliException("the cameras starter kit is not compiled yet (" + fullName + ") — install it (unity_starter_kit_install kit=cameras), let Unity compile, then retry");
            return t;
        }

        static Camera FindMainCamera(Scene scene)
        {
            foreach (GameObject r in scene.GetRootGameObjects())
            {
                foreach (Camera c in r.GetComponentsInChildren<Camera>(true))
                {
                    if (c.CompareTag("MainCamera")) return c;
                }
            }
            return Camera.main;
        }

        static GameObject FindLoaded(string rootName)
        {
            for (int i = 0; i < SceneManager.sceneCount; i++)
            {
                Scene s = SceneManager.GetSceneAt(i);
                if (!s.isLoaded) continue;
                GameObject go = SceneContainer.ForScene(s).FindOrNull(rootName);
                if (go != null) return go;
            }
            return null;
        }

        static Transform FindRef(SceneContainer c, string path, string what, JArray warnings)
        {
            if (string.IsNullOrEmpty(path)) return null;
            GameObject go = c.FindOrNull(path);
            if (go == null) warnings.Add(what + " '" + path + "' not found in the scene — assign it on the rig (StudioCameraRig) or fix the path and rebuild");
            return go != null ? go.transform : null;
        }

        static void SetField(Component c, string field, object value)
        {
            FieldInfo f = c.GetType().GetField(field, BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic);
            if (f != null) f.SetValue(c, value);
        }

        static object GetField(Component c, string field)
        {
            FieldInfo f = c.GetType().GetField(field, BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic);
            return f != null ? f.GetValue(c) : null;
        }

        static Vector3 Vec3(JToken t)
        {
            if (t is JArray a && a.Count == 3) return new Vector3((float)JUtil.Double(a[0], 0), (float)JUtil.Double(a[1], 0), (float)JUtil.Double(a[2], 0));
            if (t is JObject o) return new Vector3((float)JUtil.Double(o["x"], 0), (float)JUtil.Double(o["y"], 0), (float)JUtil.Double(o["z"], 0));
            return Vector3.zero;
        }

        static Vector2 Vec2(JToken t)
        {
            if (t is JArray a && a.Count == 2) return new Vector2((float)JUtil.Double(a[0], 0), (float)JUtil.Double(a[1], 0));
            if (t is JObject o) return new Vector2((float)JUtil.Double(o["x"], 0), (float)JUtil.Double(o["y"], 0));
            return Vector2.zero;
        }

        static JObject V3(JToken t)
        {
            Vector3 v = Vec3(t);
            return new JObject { ["x"] = v.x, ["y"] = v.y, ["z"] = v.z };
        }

        static JObject V2(JToken t)
        {
            Vector2 v = Vec2(t);
            return new JObject { ["x"] = v.x, ["y"] = v.y };
        }

        /// <summary>A live <c>set</c> value in JsonUtility form (arrays → {x,y,z}).</summary>
        static JToken ToUnityJson(string field, JToken value)
        {
            switch (field)
            {
                case "damping":
                case "shoulderOffset":
                    return V3(value);
                case "aimDamping":
                case "deadZone":
                case "softZone":
                    return V2(value);
                case "fov":
                case "orthoSize":
                case "distance":
                case "cameraSide":
                case "lookAhead":
                case "framingSize":
                case "noiseAmplitude":
                    return JUtil.Double(value, 0);
                default:
                    throw new CliException("'" + field + "' cannot be tuned live");
            }
        }

        /// <summary>The StudioCameraRig field values for a plan rig (JsonUtility names).</summary>
        static JObject RigFields(JObject r, bool cinemachineDriven)
        {
            JObject s = r["settings"] as JObject ?? new JObject();
            int kind = Array.IndexOf(Kinds, (string)r["kind"] ?? "third-person");
            int noise = Array.IndexOf(Noises, (string)s["noise"] ?? "none");
            var o = new JObject
            {
                ["id"] = (string)r["id"],
                ["kind"] = kind >= 0 ? kind : 0,
                ["cinemachineDriven"] = cinemachineDriven,
                ["fov"] = JUtil.Double(s["fov"], 60),
                ["orthographic"] = JUtil.Bool(s["orthographic"], false),
                ["orthoSize"] = JUtil.Double(s["orthoSize"], 6),
                ["distance"] = JUtil.Double(s["distance"], 4.5),
                ["height"] = JUtil.Double(s["height"], 1.6),
                ["pitch"] = JUtil.Double(s["pitch"], 0),
                ["yaw"] = JUtil.Double(s["yaw"], 0),
                ["shoulderOffset"] = V3(s["shoulderOffset"]),
                ["verticalArm"] = JUtil.Double(s["verticalArm"], 0.4),
                ["cameraSide"] = JUtil.Double(s["cameraSide"], 1),
                ["orbit"] = JUtil.Bool(s["orbit"], false),
                ["damping"] = V3(s["damping"]),
                ["aimDamping"] = V2(s["aimDamping"]),
                ["collision"] = JUtil.Bool(s["collision"], true),
                ["collisionRadius"] = JUtil.Double(s["collisionRadius"], 0.2),
                ["deadZone"] = V2(s["deadZone"]),
                ["softZone"] = V2(s["softZone"]),
                ["screenPosition"] = V2(s["screenPosition"]),
                ["lookAhead"] = JUtil.Double(s["lookAhead"], 0),
                ["lookAheadSmoothing"] = JUtil.Double(s["lookAheadSmoothing"], 0),
                ["framingSize"] = JUtil.Double(s["framingSize"], 0.8),
                ["noise"] = noise >= 0 ? noise : 0,
                ["noiseAmplitude"] = JUtil.Double(s["noiseAmplitude"], 1),
                ["noiseFrequency"] = JUtil.Double(s["noiseFrequency"], 1),
                ["followOffset"] = V3(r["followOffset"]),
                ["fixedRotation"] = r["rotationEuler"] is JArray,
                ["rotationEuler"] = V3(r["rotationEuler"]),
                ["cutsceneRoot"] = (string)r["cutsceneRoot"] ?? "",
                ["returnTo"] = (string)r["returnTo"] ?? "",
            };
            if (s["bounds"] is JObject b)
            {
                Vector2 min = Vec2(b["min"]);
                Vector2 max = Vec2(b["max"]);
                o["useBounds"] = true;
                o["bounds"] = new JObject { ["x"] = min.x, ["y"] = min.y, ["width"] = max.x - min.x, ["height"] = max.y - min.y };
            }
            else
            {
                o["useBounds"] = false;
            }
            return o;
        }

        static JObject Status(GameObject root, Type rigType, Component director)
        {
            var rigs = new JArray();
            foreach (Transform c in root.transform)
            {
                Component rig = c.GetComponent(rigType);
                if (rig == null) continue;
                JObject f = JObject.Parse(JsonUtility.ToJson(rig));
                int k = JUtil.Int(f["kind"], 0);
                rigs.Add(new JObject
                {
                    ["rig"] = c.name,
                    ["id"] = f["id"],
                    ["kind"] = k >= 0 && k < Kinds.Length ? Kinds[k] : "?",
                    ["active"] = c.gameObject.activeInHierarchy,
                    ["fov"] = f["fov"],
                    ["orthoSize"] = f["orthoSize"],
                    ["distance"] = f["distance"],
                    ["damping"] = Arr3(f["damping"]),
                    ["aimDamping"] = Arr2(f["aimDamping"]),
                    ["shoulderOffset"] = Arr3(f["shoulderOffset"]),
                    ["cameraSide"] = f["cameraSide"],
                    ["deadZone"] = Arr2(f["deadZone"]),
                    ["softZone"] = Arr2(f["softZone"]),
                    ["lookAhead"] = f["lookAhead"],
                    ["framingSize"] = f["framingSize"],
                    ["noiseAmplitude"] = f["noiseAmplitude"],
                });
            }
            string state = null;
            if (director != null)
            {
                PropertyInfo p = director.GetType().GetProperty("CurrentState");
                state = p != null ? p.GetValue(director) as string : null;
            }
            return new JObject
            {
                ["root"] = root.name,
                ["playing"] = EditorApplication.isPlaying,
                ["backend"] = Backend,
                ["state"] = string.IsNullOrEmpty(state) ? null : state,
                ["rigs"] = rigs,
            };
        }

        static JArray Arr3(JToken t)
        {
            Vector3 v = Vec3(t);
            return new JArray(Math.Round(v.x, 3), Math.Round(v.y, 3), Math.Round(v.z, 3));
        }

        static JArray Arr2(JToken t)
        {
            Vector2 v = Vec2(t);
            return new JArray(Math.Round(v.x, 3), Math.Round(v.y, 3));
        }

        /// <summary>Put the main camera where the active rig looks from (Edit Mode preview).</summary>
        static void PoseCamera(Camera main, GameObject g, Component rig, JObject f)
        {
            float fov = (float)JUtil.Double(f["fov"], 60);
            bool ortho = JUtil.Bool(f["orthographic"], false);
            main.orthographic = ortho;
            main.orthographicSize = (float)JUtil.Double(f["orthoSize"], 6);
            main.fieldOfView = fov;
#if STUDIO_HAS_CINEMACHINE3
            CinemachineBrain brain = main.GetComponent<CinemachineBrain>();
            if (brain != null && JUtil.Bool(f["cinemachineDriven"], false))
            {
                CinemachineBrain.UpdateMethods prev = brain.UpdateMethod;
                brain.UpdateMethod = CinemachineBrain.UpdateMethods.ManualUpdate;
                try
                {
                    // two updates: the first activates the camera, the second settles it (no damping in Edit Mode)
                    brain.ManualUpdate(Time.frameCount + 1, -1f);
                    brain.ManualUpdate(Time.frameCount + 2, -1f);
                }
                finally
                {
                    brain.UpdateMethod = prev;
                }
                return;
            }
#elif STUDIO_HAS_CINEMACHINE2
            CinemachineBrain brain = main.GetComponent<CinemachineBrain>();
            if (brain != null && JUtil.Bool(f["cinemachineDriven"], false))
            {
                CinemachineBrain.UpdateMethod prev = brain.m_UpdateMethod;
                brain.m_UpdateMethod = CinemachineBrain.UpdateMethod.ManualUpdate;
                try
                {
                    brain.ManualUpdate();
                    brain.ManualUpdate();
                }
                finally
                {
                    brain.m_UpdateMethod = prev;
                }
                return;
            }
#endif
            // fallback rigs: ask the kit for the pose it wants
            MethodInfo m = rig.GetType().GetMethod("DesiredPose");
            if (m != null)
            {
                object[] a = { main, 0f, Vector3.zero, Quaternion.identity };
                if ((bool)m.Invoke(rig, a))
                {
                    main.transform.SetPositionAndRotation((Vector3)a[2], (Quaternion)a[3]);
                    return;
                }
            }
            main.transform.SetPositionAndRotation(g.transform.position, g.transform.rotation);
        }

        static void SetSerialized(Component c, string path, Action<SerializedProperty> set)
        {
            var so = new SerializedObject(c);
            SerializedProperty p = so.FindProperty(path);
            if (p == null) return;
            set(p);
            so.ApplyModifiedPropertiesWithoutUndo();
        }

        static Component GetOrAdd(GameObject go, Type t, bool create, JArray made)
        {
            if (t == null) return null;
            Component c = go.GetComponent(t);
            if (c == null && create)
            {
                c = Undo.AddComponent(go, t);
                made.Add(t.Name);
            }
            return c;
        }

        static T GetOrAdd<T>(GameObject go, bool create, JArray made) where T : Component => (T)GetOrAdd(go, typeof(T), create, made);

        static Collider2D BoundsCollider(GameObject go, JObject f)
        {
            JObject b = f["bounds"] as JObject;
            if (b == null || !JUtil.Bool(f["useBounds"], false)) return null;
            Transform holder = go.transform.Find("Bounds");
            GameObject h = holder != null ? holder.gameObject : new GameObject("Bounds");
            if (holder == null)
            {
                Undo.RegisterCreatedObjectUndo(h, "Camera bounds");
                h.transform.SetParent(go.transform, false);
            }
            h.transform.SetPositionAndRotation(Vector3.zero, Quaternion.identity);
            h.transform.localScale = Vector3.one;
            var box = h.GetComponent<BoxCollider2D>();
            if (box == null) box = Undo.AddComponent<BoxCollider2D>(h);
            box.isTrigger = true;
            float x = (float)JUtil.Double(b["x"], 0), y = (float)JUtil.Double(b["y"], 0), w = (float)JUtil.Double(b["width"], 1), hh = (float)JUtil.Double(b["height"], 1);
            box.offset = new Vector2(x + w * 0.5f, y + hh * 0.5f);
            box.size = new Vector2(w, hh);
            return box;
        }

        static string NoisePreset(int noise)
        {
            if (noise == 1) return "Packages/com.unity.cinemachine/Presets/Noise/Handheld_normal_mild.asset";
            if (noise == 2) return "Packages/com.unity.cinemachine/Presets/Noise/Handheld_normal_strong.asset";
            return null;
        }

#if STUDIO_HAS_CINEMACHINE3
        static CinemachineBlendDefinition.Styles CmStyle(int s)
        {
            switch (s)
            {
                case 0: return CinemachineBlendDefinition.Styles.Cut;
                case 2: return CinemachineBlendDefinition.Styles.EaseIn;
                case 3: return CinemachineBlendDefinition.Styles.EaseOut;
                case 4: return CinemachineBlendDefinition.Styles.Linear;
                default: return CinemachineBlendDefinition.Styles.EaseInOut;
            }
        }

        static void ConfigureBrain(Camera main, JObject plan, JArray warnings)
        {
            CinemachineBrain brain = main.GetComponent<CinemachineBrain>();
            if (brain == null) brain = Undo.AddComponent<CinemachineBrain>(main.gameObject);
            JObject db = plan["defaultBlend"] as JObject ?? new JObject();
            brain.DefaultBlend = new CinemachineBlendDefinition(CmStyle(Array.IndexOf(Styles, (string)db["style"] ?? "ease-in-out")), (float)JUtil.Double(db["time"], 0.5));
            brain.CustomBlends = BlendsAsset(plan, warnings);
            EditorUtility.SetDirty(brain);
        }

        static CinemachineBlenderSettings BlendsAsset(JObject plan, JArray warnings)
        {
            string path = ProjectPaths.NormalizeAssetPath((string)plan["blendsAsset"] ?? "");
            if (!path.StartsWith("Assets/", StringComparison.Ordinal) || !path.EndsWith(".asset", StringComparison.Ordinal)) return null;
            var list = new List<CinemachineBlenderSettings.CustomBlend>();
            if (plan["blends"] is JArray bl)
            {
                foreach (JToken b in bl)
                {
                    list.Add(new CinemachineBlenderSettings.CustomBlend
                    {
                        From = (string)b["from"],
                        To = (string)b["to"],
                        Blend = new CinemachineBlendDefinition(CmStyle(Array.IndexOf(Styles, (string)b["style"] ?? "ease-in-out")), (float)JUtil.Double(b["time"], 0.5)),
                    });
                }
            }
            var asset = AssetDatabase.LoadAssetAtPath<CinemachineBlenderSettings>(path);
            if (asset == null)
            {
                EnsureFolder(Path.GetDirectoryName(path).Replace('\\', '/'));
                asset = ScriptableObject.CreateInstance<CinemachineBlenderSettings>();
                AssetDatabase.CreateAsset(asset, path);
            }
            asset.CustomBlends = list.ToArray();
            EditorUtility.SetDirty(asset);
            AssetDatabase.SaveAssets();
            return asset;
        }

        /// <summary>Create (or, for live tuning, update) the Cinemachine 3 components of one rig from its StudioCameraRig values.</summary>
        static void ConfigureCinemachine(GameObject go, JObject f, Transform follow, Transform look, List<Transform> targets, int priority, bool create, JArray made, JArray warnings)
        {
            int kind = JUtil.Int(f["kind"], 0);
            string k = kind >= 0 && kind < Kinds.Length ? Kinds[kind] : "third-person";
            var vcam = GetOrAdd<CinemachineCamera>(go, create, made);
            if (vcam == null) return;
            if (priority >= 0) vcam.Priority = priority;
            LensSettings lens = vcam.Lens;
            lens.FieldOfView = (float)JUtil.Double(f["fov"], 60);
            bool ortho = JUtil.Bool(f["orthographic"], false);
            lens.ModeOverride = ortho ? LensSettings.OverrideModes.Orthographic : LensSettings.OverrideModes.Perspective;
            lens.OrthographicSize = (float)JUtil.Double(f["orthoSize"], 6);
            vcam.Lens = lens;
            vcam.Follow = follow;
            Vector3 damping = Vec3(f["damping"]);
            Vector2 aimDamping = Vec2(f["aimDamping"]);
            switch (k)
            {
                case "third-person":
                case "aim":
                    if (k == "third-person" && JUtil.Bool(f["orbit"], false))
                    {
                        var orbit = GetOrAdd<CinemachineOrbitalFollow>(go, create, made);
                        if (orbit != null)
                        {
                            orbit.OrbitStyle = CinemachineOrbitalFollow.OrbitStyles.Sphere;
                            orbit.Radius = (float)JUtil.Double(f["distance"], 4.5);
                            orbit.TargetOffset = new Vector3(0f, (float)JUtil.Double(f["verticalArm"], 0.4) + Vec3(f["shoulderOffset"]).y, 0f);
                            TrackerSettings ts = orbit.TrackerSettings;
                            ts.PositionDamping = damping;
                            orbit.TrackerSettings = ts;
                        }
                        var rc = GetOrAdd<CinemachineRotationComposer>(go, create, made);
                        if (rc != null) rc.Damping = aimDamping;
                        GetOrAdd<CinemachineInputAxisController>(go, create, made);
                        vcam.LookAt = look != null ? look : follow;
                    }
                    else
                    {
                        var tpf = GetOrAdd<CinemachineThirdPersonFollow>(go, create, made);
                        if (tpf != null)
                        {
                            tpf.ShoulderOffset = Vec3(f["shoulderOffset"]);
                            tpf.VerticalArmLength = (float)JUtil.Double(f["verticalArm"], 0.4);
                            tpf.CameraSide = Mathf.Clamp01(((float)JUtil.Double(f["cameraSide"], 1) + 1f) * 0.5f);
                            tpf.CameraDistance = (float)JUtil.Double(f["distance"], 4.5);
                            tpf.Damping = damping;
                            bool collide = JUtil.Bool(f["collision"], true);
                            float radius = (float)JUtil.Double(f["collisionRadius"], 0.2);
                            // obstacle settings only exist when the physics module is present: set them by name
                            SetSerialized(tpf, "AvoidObstacles.Enabled", p => p.boolValue = collide);
                            SetSerialized(tpf, "AvoidObstacles.CameraRadius", p => p.floatValue = radius);
                        }
                    }
                    break;
                case "first-person":
                    var lockT = GetOrAdd<CinemachineHardLockToTarget>(go, create, made);
                    if (lockT != null) lockT.Damping = damping.x;
                    GetOrAdd<CinemachinePanTilt>(go, create, made);
                    GetOrAdd<CinemachineInputAxisController>(go, create, made);
                    break;
                case "top-down":
                case "isometric":
                {
                    var fol = GetOrAdd<CinemachineFollow>(go, create, made);
                    if (fol != null)
                    {
                        fol.FollowOffset = Vec3(f["followOffset"]);
                        TrackerSettings ts = fol.TrackerSettings;
                        ts.BindingMode = BindingMode.WorldSpace;
                        ts.PositionDamping = damping;
                        fol.TrackerSettings = ts;
                    }
                    go.transform.rotation = Quaternion.Euler(Vec3(f["rotationEuler"]));
                    break;
                }
                case "side-scroller":
                {
                    var pc = GetOrAdd<CinemachinePositionComposer>(go, create, made);
                    if (pc != null)
                    {
                        pc.CameraDistance = (float)JUtil.Double(f["distance"], 10);
                        pc.Damping = damping;
                        ScreenComposerSettings comp = pc.Composition;
                        Vector2 sp = Vec2(f["screenPosition"]);
                        // studio: y measured from the bottom; Cinemachine: 0 = centre, +y moves the target down
                        comp.ScreenPosition = new Vector2(sp.x - 0.5f, 0.5f - sp.y);
                        comp.DeadZone.Enabled = true;
                        comp.DeadZone.Size = Vec2(f["deadZone"]);
                        comp.HardLimits.Enabled = true;
                        comp.HardLimits.Size = Vec2(f["softZone"]);
                        pc.Composition = comp;
                        LookaheadSettings la = pc.Lookahead;
                        float time = (float)JUtil.Double(f["lookAhead"], 0);
                        la.Enabled = time > 0f;
                        la.Time = time;
                        la.Smoothing = (float)JUtil.Double(f["lookAheadSmoothing"], 0);
                        pc.Lookahead = la;
                    }
                    go.transform.rotation = Quaternion.identity;
                    Collider2D shape = create ? BoundsCollider(go, f) : null;
                    if (shape != null)
                    {
                        Type conf = Type.GetType("Unity.Cinemachine.CinemachineConfiner2D, Unity.Cinemachine");
                        Component cf = GetOrAdd(go, conf, true, made);
                        if (cf != null) SetSerialized(cf, "BoundingShape2D", p => p.objectReferenceValue = shape);
                        else warnings.Add((string)f["id"] + ": CinemachineConfiner2D unavailable (Physics 2D module disabled?) — bounds are only used by the fallback rig");
                    }
                    break;
                }
                case "lock-on":
                {
                    var fol = GetOrAdd<CinemachineFollow>(go, create, made);
                    if (fol != null)
                    {
                        fol.FollowOffset = Vec3(f["followOffset"]);
                        TrackerSettings ts = fol.TrackerSettings;
                        ts.BindingMode = BindingMode.LockToTargetWithWorldUp;
                        ts.PositionDamping = damping;
                        fol.TrackerSettings = ts;
                    }
                    var rc = GetOrAdd<CinemachineRotationComposer>(go, create, made);
                    if (rc != null) rc.Damping = aimDamping;
                    Transform groupT = go.transform.Find("TargetGroup");
                    CinemachineTargetGroup group = groupT != null ? groupT.GetComponent<CinemachineTargetGroup>() : null;
                    if (group == null && create)
                    {
                        var gg = new GameObject("TargetGroup");
                        Undo.RegisterCreatedObjectUndo(gg, "Camera target group");
                        gg.transform.SetParent(go.transform, false);
                        group = Undo.AddComponent<CinemachineTargetGroup>(gg);
                        made.Add("CinemachineTargetGroup");
                        if (follow != null) group.AddMember(follow, 1f, 1f);
                        foreach (Transform t in targets) group.AddMember(t, 1f, 1f);
                    }
                    if (group != null) vcam.LookAt = group.transform;
                    var gf = GetOrAdd<CinemachineGroupFraming>(go, create, made);
                    if (gf != null) gf.FramingSize = (float)JUtil.Double(f["framingSize"], 0.8);
                    break;
                }
            }
            int noise = JUtil.Int(f["noise"], 0);
            string preset = NoisePreset(noise);
            var perlin = go.GetComponent<CinemachineBasicMultiChannelPerlin>();
            if (preset != null && perlin == null && create) perlin = GetOrAdd<CinemachineBasicMultiChannelPerlin>(go, true, made);
            if (perlin != null)
            {
                if (perlin.NoiseProfile == null && preset != null) perlin.NoiseProfile = AssetDatabase.LoadAssetAtPath<NoiseSettings>(preset);
                perlin.AmplitudeGain = noise == 0 ? 0f : (float)JUtil.Double(f["noiseAmplitude"], 1);
                perlin.FrequencyGain = (float)JUtil.Double(f["noiseFrequency"], 1);
            }
            if (!EditorApplication.isPlaying) EditorUtility.SetDirty(vcam);
        }
#elif STUDIO_HAS_CINEMACHINE2
        static CinemachineBlendDefinition.Style CmStyle(int s)
        {
            switch (s)
            {
                case 0: return CinemachineBlendDefinition.Style.Cut;
                case 2: return CinemachineBlendDefinition.Style.EaseIn;
                case 3: return CinemachineBlendDefinition.Style.EaseOut;
                case 4: return CinemachineBlendDefinition.Style.Linear;
                default: return CinemachineBlendDefinition.Style.EaseInOut;
            }
        }

        static void ConfigureBrain(Camera main, JObject plan, JArray warnings)
        {
            CinemachineBrain brain = main.GetComponent<CinemachineBrain>();
            if (brain == null) brain = Undo.AddComponent<CinemachineBrain>(main.gameObject);
            JObject db = plan["defaultBlend"] as JObject ?? new JObject();
            brain.m_DefaultBlend = new CinemachineBlendDefinition(CmStyle(Array.IndexOf(Styles, (string)db["style"] ?? "ease-in-out")), (float)JUtil.Double(db["time"], 0.5));
            brain.m_CustomBlends = BlendsAsset(plan, warnings);
            EditorUtility.SetDirty(brain);
        }

        static CinemachineBlenderSettings BlendsAsset(JObject plan, JArray warnings)
        {
            string path = ProjectPaths.NormalizeAssetPath((string)plan["blendsAsset"] ?? "");
            if (!path.StartsWith("Assets/", StringComparison.Ordinal) || !path.EndsWith(".asset", StringComparison.Ordinal)) return null;
            var list = new List<CinemachineBlenderSettings.CustomBlend>();
            if (plan["blends"] is JArray bl)
            {
                foreach (JToken b in bl)
                {
                    list.Add(new CinemachineBlenderSettings.CustomBlend
                    {
                        m_From = (string)b["from"],
                        m_To = (string)b["to"],
                        m_Blend = new CinemachineBlendDefinition(CmStyle(Array.IndexOf(Styles, (string)b["style"] ?? "ease-in-out")), (float)JUtil.Double(b["time"], 0.5)),
                    });
                }
            }
            var asset = AssetDatabase.LoadAssetAtPath<CinemachineBlenderSettings>(path);
            if (asset == null)
            {
                EnsureFolder(Path.GetDirectoryName(path).Replace('\\', '/'));
                asset = ScriptableObject.CreateInstance<CinemachineBlenderSettings>();
                AssetDatabase.CreateAsset(asset, path);
            }
            asset.m_CustomBlends = list.ToArray();
            EditorUtility.SetDirty(asset);
            AssetDatabase.SaveAssets();
            return asset;
        }

        /// <summary>Cinemachine 2.x (Unity 2022.3 projects): a virtual camera per rig.</summary>
        static void ConfigureCinemachine(GameObject go, JObject f, Transform follow, Transform look, List<Transform> targets, int priority, bool create, JArray made, JArray warnings)
        {
            int kind = JUtil.Int(f["kind"], 0);
            string k = kind >= 0 && kind < Kinds.Length ? Kinds[kind] : "third-person";
            var vcam = GetOrAdd<CinemachineVirtualCamera>(go, create, made);
            if (vcam == null) return;
            if (priority >= 0) vcam.m_Priority = priority;
            LensSettings lens = vcam.m_Lens;
            lens.FieldOfView = (float)JUtil.Double(f["fov"], 60);
            bool ortho = JUtil.Bool(f["orthographic"], false);
            lens.ModeOverride = ortho ? LensSettings.OverrideModes.Orthographic : LensSettings.OverrideModes.Perspective;
            lens.OrthographicSize = (float)JUtil.Double(f["orthoSize"], 6);
            vcam.m_Lens = lens;
            vcam.m_Follow = follow;
            Vector3 damping = Vec3(f["damping"]);
            Vector2 aimDamping = Vec2(f["aimDamping"]);
            switch (k)
            {
                case "third-person":
                case "aim":
                {
                    if (JUtil.Bool(f["orbit"], false)) warnings.Add((string)f["id"] + ": Cinemachine 2.x builds a shoulder camera (orbit needs Cinemachine 3)");
                    var tpf = vcam.GetCinemachineComponent<Cinemachine3rdPersonFollow>();
                    if (tpf == null && create) { tpf = vcam.AddCinemachineComponent<Cinemachine3rdPersonFollow>(); made.Add("Cinemachine3rdPersonFollow"); }
                    if (tpf != null)
                    {
                        tpf.ShoulderOffset = Vec3(f["shoulderOffset"]);
                        tpf.VerticalArmLength = (float)JUtil.Double(f["verticalArm"], 0.4);
                        tpf.CameraSide = Mathf.Clamp01(((float)JUtil.Double(f["cameraSide"], 1) + 1f) * 0.5f);
                        tpf.CameraDistance = (float)JUtil.Double(f["distance"], 4.5);
                        tpf.Damping = damping;
                        float radius = (float)JUtil.Double(f["collisionRadius"], 0.2);
                        bool collide = JUtil.Bool(f["collision"], true);
                        SetSerialized(tpf, "CameraRadius", p => p.floatValue = collide ? radius : 0.001f);
                    }
                    break;
                }
                case "first-person":
                {
                    var lockT = vcam.GetCinemachineComponent<CinemachineHardLockToTarget>();
                    if (lockT == null && create) { lockT = vcam.AddCinemachineComponent<CinemachineHardLockToTarget>(); made.Add("CinemachineHardLockToTarget"); }
                    if (lockT != null) lockT.m_Damping = damping.x;
                    if (vcam.GetCinemachineComponent<CinemachinePOV>() == null && create) { vcam.AddCinemachineComponent<CinemachinePOV>(); made.Add("CinemachinePOV"); }
                    break;
                }
                case "top-down":
                case "isometric":
                case "lock-on":
                {
                    var tr = vcam.GetCinemachineComponent<CinemachineTransposer>();
                    if (tr == null && create) { tr = vcam.AddCinemachineComponent<CinemachineTransposer>(); made.Add("CinemachineTransposer"); }
                    if (tr != null)
                    {
                        tr.m_FollowOffset = Vec3(f["followOffset"]);
                        tr.m_BindingMode = k == "lock-on" ? CinemachineTransposer.BindingMode.LockToTargetWithWorldUp : CinemachineTransposer.BindingMode.WorldSpace;
                        tr.m_XDamping = damping.x;
                        tr.m_YDamping = damping.y;
                        tr.m_ZDamping = damping.z;
                    }
                    if (k != "lock-on")
                    {
                        go.transform.rotation = Quaternion.Euler(Vec3(f["rotationEuler"]));
                        break;
                    }
                    Transform groupT = go.transform.Find("TargetGroup");
                    CinemachineTargetGroup group = groupT != null ? groupT.GetComponent<CinemachineTargetGroup>() : null;
                    if (group == null && create)
                    {
                        var gg = new GameObject("TargetGroup");
                        Undo.RegisterCreatedObjectUndo(gg, "Camera target group");
                        gg.transform.SetParent(go.transform, false);
                        group = Undo.AddComponent<CinemachineTargetGroup>(gg);
                        made.Add("CinemachineTargetGroup");
                        if (follow != null) group.AddMember(follow, 1f, 1f);
                        foreach (Transform t in targets) group.AddMember(t, 1f, 1f);
                    }
                    if (group != null) vcam.m_LookAt = group.transform;
                    var gc = vcam.GetCinemachineComponent<CinemachineGroupComposer>();
                    if (gc == null && create) { gc = vcam.AddCinemachineComponent<CinemachineGroupComposer>(); made.Add("CinemachineGroupComposer"); }
                    if (gc != null)
                    {
                        gc.m_GroupFramingSize = (float)JUtil.Double(f["framingSize"], 0.8);
                        gc.m_HorizontalDamping = aimDamping.x;
                        gc.m_VerticalDamping = aimDamping.y;
                    }
                    break;
                }
                case "side-scroller":
                {
                    var ft = vcam.GetCinemachineComponent<CinemachineFramingTransposer>();
                    if (ft == null && create) { ft = vcam.AddCinemachineComponent<CinemachineFramingTransposer>(); made.Add("CinemachineFramingTransposer"); }
                    if (ft != null)
                    {
                        Vector2 sp = Vec2(f["screenPosition"]);
                        Vector2 dz = Vec2(f["deadZone"]);
                        Vector2 sz = Vec2(f["softZone"]);
                        ft.m_CameraDistance = (float)JUtil.Double(f["distance"], 10);
                        ft.m_ScreenX = sp.x;
                        ft.m_ScreenY = 1f - sp.y; // Cinemachine 2 measures screen Y from the top
                        ft.m_DeadZoneWidth = dz.x;
                        ft.m_DeadZoneHeight = dz.y;
                        ft.m_SoftZoneWidth = sz.x;
                        ft.m_SoftZoneHeight = sz.y;
                        ft.m_LookaheadTime = (float)JUtil.Double(f["lookAhead"], 0);
                        ft.m_LookaheadSmoothing = (float)JUtil.Double(f["lookAheadSmoothing"], 0);
                        ft.m_XDamping = damping.x;
                        ft.m_YDamping = damping.y;
                        ft.m_ZDamping = damping.z;
                    }
                    go.transform.rotation = Quaternion.identity;
                    Collider2D shape = create ? BoundsCollider(go, f) : null;
                    if (shape != null)
                    {
                        Type conf = Type.GetType("Cinemachine.CinemachineConfiner2D, Cinemachine");
                        Component cf = GetOrAdd(go, conf, true, made);
                        if (cf != null) SetSerialized(cf, "m_BoundingShape2D", p => p.objectReferenceValue = shape);
                        else warnings.Add((string)f["id"] + ": CinemachineConfiner2D unavailable — bounds are only used by the fallback rig");
                    }
                    break;
                }
            }
            int noise = JUtil.Int(f["noise"], 0);
            string preset = NoisePreset(noise);
            var perlin = vcam.GetCinemachineComponent<CinemachineBasicMultiChannelPerlin>();
            if (preset != null && perlin == null && create) { perlin = vcam.AddCinemachineComponent<CinemachineBasicMultiChannelPerlin>(); made.Add("CinemachineBasicMultiChannelPerlin"); }
            if (perlin != null)
            {
                if (perlin.m_NoiseProfile == null && preset != null) perlin.m_NoiseProfile = AssetDatabase.LoadAssetAtPath<NoiseSettings>(preset);
                perlin.m_AmplitudeGain = noise == 0 ? 0f : (float)JUtil.Double(f["noiseAmplitude"], 1);
                perlin.m_FrequencyGain = (float)JUtil.Double(f["noiseFrequency"], 1);
            }
            if (!EditorApplication.isPlaying) EditorUtility.SetDirty(vcam);
        }
#else
        static void ConfigureCinemachine(GameObject go, JObject f, Transform follow, Transform look, List<Transform> targets, int priority, bool create, JArray made, JArray warnings)
        {
            // no Cinemachine: the cameras kit's StudioCameraRig + StudioCameraDirector drive the camera
        }
#endif

        static void EnsureFolder(string assetPath)
        {
            if (string.IsNullOrEmpty(assetPath) || AssetDatabase.IsValidFolder(assetPath)) return;
            string[] parts = assetPath.Split('/');
            string cur = parts[0];
            for (int i = 1; i < parts.Length; i++)
            {
                string next = cur + "/" + parts[i];
                if (!AssetDatabase.IsValidFolder(next)) AssetDatabase.CreateFolder(cur, parts[i]);
                cur = next;
            }
        }
    }
}
