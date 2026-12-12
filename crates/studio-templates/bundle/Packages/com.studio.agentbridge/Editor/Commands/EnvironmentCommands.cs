using System;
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
    /// The <c>environment</c> starter kit (weather, day/night &amp; water), 0.10.0.
    /// <c>environment_build</c> writes the EnvironmentProfile from the studio's plan
    /// (JsonUtility layout), assigns weather particle prefabs / ambient loops, writes the water shader
    /// + material and sets up <c>Environment_&lt;name&gt;</c> in the open scene; <c>environment_live</c>
    /// drives the clock and the weather in Play Mode (or previews an hour in Edit Mode). The kit's
    /// types are looked up by name, so the bridge compiles without it.
    /// </summary>
    internal static class EnvironmentCommands
    {
        const string Ns = "Game.Starter.Environment.";
        const string KitHint = "install the environment starter kit (unity_starter_kit_install kit=environment) and let Unity compile first";

        static Type KitType(string name, Type baseType)
        {
            try
            {
                return TypeResolver.DerivedType(Ns + name, baseType);
            }
            catch (CliException)
            {
                throw new CliException(name + " not found — " + KitHint);
            }
        }

        [CliCommand("environment_build",
            Description = "Create/update an EnvironmentProfile (environment starter kit) from a studio plan, assign weather particles/ambient loops, write the water shader + material and set up Environment_<name> (TimeOfDay, WeatherSystem, water, music link) in the open scene.")]
        public static object Build(JObject args)
        {
            if (EditorApplication.isPlayingOrWillChangePlaymode) throw new CliException("environment_build runs in Edit Mode only — use environment_live while playing");
            string path = AssetFieldWriter.RequireAssetPath(args, "path", ".asset");
            if (!(args["profile"] is JObject profile)) throw new CliException("profile {…} is required");
            string name = CliArgs.Str(args, "name", "Environment");
            bool force = CliArgs.Bool(args, "force", false);
            Type profileType = KitType("EnvironmentProfile", typeof(ScriptableObject));
            var written = new JArray();
            var warnings = new JArray();

            bool created = false;
            ScriptableObject asset = AssetDatabase.LoadAssetAtPath<ScriptableObject>(path);
            if (asset != null && asset.GetType() != profileType) throw new CliException(path + " exists but is a " + asset.GetType().Name);
            if (asset == null)
            {
                AssetFieldWriter.EnsureParentFolder(path);
                asset = ScriptableObject.CreateInstance(profileType);
                AssetDatabase.CreateAsset(asset, path);
                created = true;
            }
            Undo.RecordObject(asset, "Build environment profile");
            JsonUtility.FromJsonOverwrite(profile.ToString(), asset);

            // object references: weather particles + ambient loops (JsonUtility can't carry them)
            var so = new SerializedObject(asset);
            SerializedProperty weather = so.FindProperty("weather");
            if (args["weatherRefs"] is JArray refs && weather != null && weather.isArray)
            {
                foreach (JToken r in refs)
                {
                    int i = JUtil.Int(r["index"], -1);
                    if (i < 0 || i >= weather.arraySize) continue;
                    SerializedProperty el = weather.GetArrayElementAtIndex(i);
                    string prefab = r["particles"]?.Type == JTokenType.String ? (string)r["particles"] : null;
                    string clip = r["ambientLoop"]?.Type == JTokenType.String ? (string)r["ambientLoop"] : null;
                    el.FindPropertyRelative("particles").objectReferenceValue = Load<GameObject>(prefab, "weather " + r["id"] + " particles", warnings);
                    el.FindPropertyRelative("ambientLoop").objectReferenceValue = Load<AudioClip>(clip, "weather " + r["id"] + " ambient loop", warnings);
                }
            }

            Material waterMat = null;
            if (args["water"] is JObject water)
            {
                waterMat = BuildWater(water, force, written, warnings);
                SerializedProperty wm = so.FindProperty("waterMaterial");
                if (wm != null) wm.objectReferenceValue = waterMat;
            }
            so.ApplyModifiedProperties();
            EditorUtility.SetDirty(asset);
            AssetDatabase.SaveAssets();
            written.Add(path);

            JObject scene = null;
            if (CliArgs.Bool(args, "setupScene", true)) scene = SetupScene(name, asset, args["water"] as JObject, waterMat, CliArgs.Bool(args, "saveScene", false), warnings);
            return new JObject
            {
                ["path"] = path,
                ["created"] = created,
                ["scene"] = scene,
                ["written"] = written,
                ["warnings"] = warnings,
                ["next"] = "Enter Play Mode to watch the day pass; environment_live set_time / set_weather to preview. Freeze it for golden images (environment_live freeze).",
            };
        }

        static T Load<T>(string assetPath, string what, JArray warnings) where T : UnityEngine.Object
        {
            if (string.IsNullOrEmpty(assetPath)) return null;
            T obj = AssetDatabase.LoadAssetAtPath<T>(ProjectPaths.NormalizeAssetPath(assetPath));
            if (obj == null) warnings.Add(what + ": '" + assetPath + "' not found (build it first, e.g. vfx_build)");
            return obj;
        }

        static Material BuildWater(JObject water, bool force, JArray written, JArray warnings)
        {
            string shaderPath = ProjectPaths.NormalizeAssetPath(CliArgs.RequireStr(water, "shaderPath"));
            string matPath = ProjectPaths.NormalizeAssetPath(CliArgs.RequireStr(water, "materialPath"));
            if (!shaderPath.StartsWith("Assets/", StringComparison.Ordinal) || !shaderPath.EndsWith(".shader", StringComparison.Ordinal) || shaderPath.Contains(".."))
                throw new CliException("water.shaderPath must be Assets/….shader");
            if (!matPath.StartsWith("Assets/", StringComparison.Ordinal) || !matPath.EndsWith(".mat", StringComparison.Ordinal) || matPath.Contains(".."))
                throw new CliException("water.materialPath must be Assets/….mat");
            string source = CliArgs.RequireStr(water, "shaderSource");
            string full = Path.Combine(Directory.GetCurrentDirectory(), shaderPath);
            bool exists = File.Exists(full);
            if (!exists || force)
            {
                AssetFieldWriter.EnsureParentFolder(shaderPath);
                File.WriteAllText(full, source);
                AssetDatabase.ImportAsset(shaderPath, ImportAssetOptions.ForceUpdate);
                written.Add(shaderPath);
            }
            else if (File.ReadAllText(full) != source)
            {
                warnings.Add(shaderPath + " was edited — kept as is (pass force to regenerate it)");
            }
            Shader shader = AssetDatabase.LoadAssetAtPath<Shader>(shaderPath);
            if (shader == null) shader = Shader.Find(CliArgs.Str(water, "shaderName", "Studio/Environment/Water"));
            if (shader == null) throw new CliException("water shader did not import — check the Console for shader errors (shader_check " + shaderPath + ")");
            Material mat = AssetDatabase.LoadAssetAtPath<Material>(matPath);
            if (mat == null)
            {
                AssetFieldWriter.EnsureParentFolder(matPath);
                mat = new Material(shader) { name = Path.GetFileNameWithoutExtension(matPath) };
                AssetDatabase.CreateAsset(mat, matPath);
            }
            else
            {
                Undo.RecordObject(mat, "Water material");
                mat.shader = shader;
            }
            if (water["colors"] is JObject colors)
            {
                foreach (JProperty p in colors.Properties())
                {
                    if (!(p.Value is JArray c) || c.Count < 3 || !mat.HasProperty(p.Name)) continue;
                    mat.SetColor(p.Name, new Color(c[0].Value<float>(), c[1].Value<float>(), c[2].Value<float>(), c.Count > 3 ? c[3].Value<float>() : 1f));
                }
            }
            if (water["floats"] is JObject floats)
            {
                foreach (JProperty p in floats.Properties())
                {
                    if (mat.HasProperty(p.Name) && (p.Value.Type == JTokenType.Float || p.Value.Type == JTokenType.Integer)) mat.SetFloat(p.Name, p.Value.Value<float>());
                }
            }
            EditorUtility.SetDirty(mat);
            written.Add(matPath);
            return mat;
        }

        static JObject SetupScene(string name, ScriptableObject profile, JObject water, Material waterMat, bool save, JArray warnings)
        {
            Scene scene = SceneManager.GetActiveScene();
            if (!scene.IsValid()) throw new CliException("no open scene to set up");
            string rootName = "Environment_" + Sanitize(name);
            GameObject root = SceneContainer.ForScene(scene).FindOrNull(rootName);
            bool created = root == null;
            if (created)
            {
                root = new GameObject(rootName);
                SceneManager.MoveGameObjectToScene(root, scene);
                Undo.RegisterCreatedObjectUndo(root, "Environment");
            }
            Type todType = KitType("TimeOfDay", typeof(MonoBehaviour));
            Type weatherType = KitType("WeatherSystem", typeof(MonoBehaviour));
            Component tod = Ensure(root, todType);
            Component weather = Ensure(root, weatherType);
            SetField(tod, "profile", profile);
            SetField(weather, "profile", profile);
            SetField(weather, "timeOfDay", tod);

            Light sun = RenderSettings.sun;
            if (sun == null)
            {
                foreach (Light l in AllLights())
                {
                    if (l.type == LightType.Directional && l.gameObject.scene == scene)
                    {
                        sun = l;
                        break;
                    }
                }
            }
            if (sun == null)
            {
                var go = new GameObject("Sun");
                SceneManager.MoveGameObjectToScene(go, scene);
                Undo.RegisterCreatedObjectUndo(go, "Sun");
                sun = go.AddComponent<Light>();
                sun.type = LightType.Directional;
                sun.shadows = LightShadows.Soft;
                warnings.Add("the scene had no directional light — created 'Sun'");
            }
            RenderSettings.sun = sun;
            SetField(tod, "sun", sun);

            Transform moonT = root.transform.Find("Moon");
            if (moonT == null)
            {
                var m = new GameObject("Moon");
                Undo.RegisterCreatedObjectUndo(m, "Moon");
                m.transform.SetParent(root.transform, false);
                Light ml = m.AddComponent<Light>();
                ml.type = LightType.Directional;
                ml.shadows = LightShadows.None;
                ml.intensity = 0f;
                moonT = m.transform;
            }
            SetField(tod, "moon", moonT.GetComponent<Light>());

            JArray links = new JArray();
            var asJson = JObject.Parse(JsonUtility.ToJson(profile));
            if ((asJson["musicPhase"] as JArray)?.Count > 0 || (asJson["musicWeather"] as JArray)?.Count > 0)
            {
                Component link = Ensure(root, KitType("EnvironmentMusicLink", typeof(MonoBehaviour)));
                SetField(link, "profile", profile);
                SetField(link, "timeOfDay", tod);
                SetField(link, "weather", weather);
                links.Add("EnvironmentMusicLink");
            }

            JObject waterInfo = null;
            if (water != null && waterMat != null)
            {
                Transform wt = root.transform.Find("Water");
                if (wt == null)
                {
                    GameObject plane = GameObject.CreatePrimitive(PrimitiveType.Plane);
                    plane.name = "Water";
                    Undo.RegisterCreatedObjectUndo(plane, "Water");
                    Collider col = plane.GetComponent<Collider>();
                    if (col != null) UnityEngine.Object.DestroyImmediate(col);
                    plane.transform.SetParent(root.transform, false);
                    wt = plane.transform;
                }
                float level = (float)JUtil.Double(water["level"], 0.0);
                JArray size = water["size"] as JArray;
                float sx = size != null && size.Count > 1 ? size[0].Value<float>() : 200f;
                float sz = size != null && size.Count > 1 ? size[1].Value<float>() : 200f;
                Undo.RecordObject(wt, "Water");
                wt.position = new Vector3(wt.position.x, level, wt.position.z);
                wt.localScale = new Vector3(sx / 10f, 1f, sz / 10f);
                MeshRenderer mr = wt.GetComponent<MeshRenderer>();
                if (mr != null)
                {
                    mr.sharedMaterial = waterMat;
                    mr.shadowCastingMode = UnityEngine.Rendering.ShadowCastingMode.Off;
                }
                Component vol = Ensure(wt.gameObject, KitType("WaterVolume", typeof(MonoBehaviour)));
                SetField(vol, "size", new Vector2(sx, sz));
                SetField(vol, "material", waterMat);
                SetField(vol, "profile", profile);
                Camera cam = Camera.main;
                if (cam != null)
                {
                    Component uw = Ensure(cam.gameObject, KitType("UnderwaterEffect", typeof(MonoBehaviour)));
                    SetField(uw, "profile", profile);
                    links.Add("UnderwaterEffect on " + cam.name);
                }
                else warnings.Add("no Main Camera — add UnderwaterEffect to your camera for underwater fog");
                waterInfo = new JObject { ["object"] = rootName + "/Water", ["level"] = level, ["size"] = new JArray(sx, sz) };
            }

            // preview the start hour in the Editor
            Invoke(tod, "SetTime", (float)JUtil.Double(asJson["startHour"], 9.0));
            EditorSceneManager.MarkSceneDirty(scene);
            if (save) EditorSceneManager.SaveScene(scene);
            return new JObject
            {
                ["root"] = rootName,
                ["created"] = created,
                ["sun"] = sun.name,
                ["components"] = new JArray("TimeOfDay", "WeatherSystem"),
                ["links"] = links,
                ["water"] = waterInfo,
                ["saved"] = save,
            };
        }

        [CliCommand("environment_live", AllowWhilePlaying = true,
            Description = "Environment kit live control: status (hour, phase, weather, blend, frozen), set_time {hour}, set_weather {weather, seconds?} (Play Mode), freeze {hour?, weather?}, unfreeze. In Edit Mode set_time previews the lighting of an hour.")]
        public static object Live(JObject args)
        {
            string action = CliArgs.Str(args, "action", "status");
            Type todType = KitType("TimeOfDay", typeof(MonoBehaviour));
            Type weatherType = KitType("WeatherSystem", typeof(MonoBehaviour));
            Component tod = FirstLoaded(todType);
            Component weather = FirstLoaded(weatherType);
            if (tod == null) throw new CliException("no TimeOfDay in the open scenes — run environment_build first");
            bool playing = EditorApplication.isPlaying;
            switch (action)
            {
                case "status":
                    break;
                case "set_time":
                {
                    float hour = CliArgs.Float(args, "hour", -1f);
                    if (hour < 0f || hour >= 24f) throw new CliException("hour must be 0..24");
                    if (!playing) Undo.RecordObject(tod, "Preview hour");
                    Invoke(tod, "SetTime", hour);
                    break;
                }
                case "set_weather":
                {
                    string id = CliArgs.RequireStr(args, "weather");
                    if (!playing) throw new CliException("set_weather needs Play Mode (weather particles and blends run in the game)");
                    if (weather == null) throw new CliException("no WeatherSystem in the open scenes");
                    float seconds = CliArgs.Float(args, "seconds", -1f);
                    MethodInfo m = weatherType.GetMethod("SetWeather", new[] { typeof(string), typeof(float) });
                    bool ok = m != null && (bool)m.Invoke(weather, new object[] { id, seconds });
                    if (!ok) throw new CliException("unknown weather state '" + id + "'");
                    break;
                }
                case "freeze":
                {
                    if (args["hour"] != null) Invoke(tod, "Freeze", CliArgs.Float(args, "hour", 12f));
                    else Invoke(tod, "Freeze", (float)Get(tod, "hour"));
                    string id = CliArgs.Str(args, "weather", null);
                    if (id != null && weather != null && playing) weatherType.GetMethod("Freeze", new[] { typeof(string) })?.Invoke(weather, new object[] { id });
                    break;
                }
                case "unfreeze":
                    todType.GetMethod("Unfreeze")?.Invoke(tod, null);
                    if (weather != null) weatherType.GetMethod("Unfreeze")?.Invoke(weather, null);
                    break;
                default:
                    throw new CliException("unknown action '" + action + "' (status|set_time|set_weather|freeze|unfreeze)");
            }
            return Status(tod, weather, playing);
        }

        static JObject Status(Component tod, Component weather, bool playing)
        {
            var o = new JObject
            {
                ["playing"] = playing,
                ["object"] = tod.gameObject.name,
                ["hour"] = Math.Round((float)Get(tod, "hour"), 3),
                ["phase"] = Get(tod, "Phase") as string,
                ["frozen"] = (bool)(Get(tod, "Frozen") ?? false),
                ["sunElevation"] = Math.Round((float)(Get(tod, "SunElevation") ?? 0f), 2),
            };
            if (weather != null)
            {
                o["weather"] = Get(weather, "Current") as string;
                o["previousWeather"] = Get(weather, "Previous") as string;
                o["blend"] = Math.Round((float)(Get(weather, "Blend") ?? 1f), 3);
                o["lightDim"] = Math.Round((float)(Get(weather, "LightDim") ?? 0f), 3);
                o["fogAdd"] = Math.Round((float)(Get(weather, "FogAdd") ?? 0f), 4);
                o["wind"] = Math.Round((float)(Get(weather, "Wind") ?? 0f), 2);
                o["wetness"] = Math.Round((float)(Get(weather, "Wetness") ?? 0f), 3);
            }
            return o;
        }

        static Component FirstLoaded(Type t)
        {
#if UNITY_6000_7_OR_NEWER
            UnityEngine.Object[] found = UnityEngine.Object.FindObjectsByType(t, FindObjectsInactive.Exclude);
#else
            UnityEngine.Object[] found = UnityEngine.Object.FindObjectsByType(t, FindObjectsInactive.Exclude, FindObjectsSortMode.None);
#endif
            return found.Length > 0 ? found[0] as Component : null;
        }

        static Light[] AllLights()
        {
#if UNITY_6000_7_OR_NEWER
            return UnityEngine.Object.FindObjectsByType<Light>(FindObjectsInactive.Exclude);
#else
            return UnityEngine.Object.FindObjectsByType<Light>(FindObjectsInactive.Exclude, FindObjectsSortMode.None);
#endif
        }

        static Component Ensure(GameObject go, Type t)
        {
            Component c = go.GetComponent(t);
            if (c == null) c = Undo.AddComponent(go, t);
            return c;
        }

        static void SetField(Component c, string field, object value)
        {
            FieldInfo f = c.GetType().GetField(field, BindingFlags.Public | BindingFlags.Instance);
            if (f == null) return;
            Undo.RecordObject(c, "Environment setup");
            f.SetValue(c, value);
            EditorUtility.SetDirty(c);
        }

        static object Get(Component c, string member)
        {
            Type t = c.GetType();
            FieldInfo f = t.GetField(member, BindingFlags.Public | BindingFlags.Instance);
            if (f != null) return f.GetValue(c);
            PropertyInfo p = t.GetProperty(member, BindingFlags.Public | BindingFlags.Instance);
            return p?.GetValue(c);
        }

        static void Invoke(Component c, string method, float arg)
        {
            MethodInfo m = c.GetType().GetMethod(method, new[] { typeof(float) });
            if (m == null) throw new CliException(c.GetType().Name + "." + method + "(float) not found — update the environment starter kit");
            m.Invoke(c, new object[] { arg });
        }

        static string Sanitize(string s)
        {
            var chars = (s ?? "Environment").Trim().ToCharArray();
            for (int i = 0; i < chars.Length; i++)
            {
                if (!char.IsLetterOrDigit(chars[i]) && chars[i] != '-' && chars[i] != '_') chars[i] = '_';
            }
            string r = new string(chars).Trim('_');
            return r.Length == 0 ? "Environment" : r;
        }
    }
}
