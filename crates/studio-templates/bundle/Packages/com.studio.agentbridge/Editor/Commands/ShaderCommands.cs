using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.Rendering;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

namespace Studio.AgentBridge
{
    /// <summary>
    /// <c>shader_check</c>: (re)import a .shader and report the Editor's compiler messages, passes and
    /// keywords. <c>shader_preview</c>: render a shader/material on a sphere, cube, quad or project mesh
    /// in a temporary preview scene (own camera + lights, nothing touches the open scenes) to a PNG.
    /// </summary>
    internal static class ShaderCommands
    {
        [CliCommand("shader_check", Description = "Import a .shader and return its compiler errors/warnings, passes and keywords.")]
        public static object Check(JObject args)
        {
            string path = ProjectPaths.NormalizeAssetPath(CliArgs.RequireStr(args, "path"));
            if (!path.EndsWith(".shader", StringComparison.OrdinalIgnoreCase)) throw new CliException("path must be a .shader asset");
            if (!File.Exists(ProjectPaths.Full(path))) throw new CliException("shader not found: " + path);
            AssetDatabase.ImportAsset(path, ImportAssetOptions.ForceUpdate | ImportAssetOptions.ForceSynchronousImport);
            var shader = AssetDatabase.LoadAssetAtPath<Shader>(path);
            if (shader == null) throw new CliException("Unity did not import a Shader from " + path);

            var errors = new JArray();
            var warnings = new JArray();
            foreach (ShaderMessage m in ShaderUtil.GetShaderMessages(shader))
            {
                var o = new JObject
                {
                    ["message"] = m.message,
                    ["details"] = m.messageDetails,
                    ["file"] = m.file,
                    ["line"] = m.line,
                    ["platform"] = m.platform.ToString(),
                };
                if (m.severity == ShaderCompilerMessageSeverity.Error) errors.Add(o);
                else warnings.Add(o);
            }
            var passes = new JArray();
            for (int i = 0; i < shader.subshaderCount; i++) passes.Add(shader.GetPassCountInSubshader(i));
            return new JObject
            {
                ["path"] = path,
                ["name"] = shader.name,
                ["hasError"] = ShaderUtil.ShaderHasError(shader),
                ["isSupported"] = shader.isSupported,
                ["renderQueue"] = shader.renderQueue,
                ["subshaders"] = shader.subshaderCount,
                ["passesPerSubshader"] = passes,
                ["keywords"] = new JArray(shader.keywordSpace.keywordNames.Cast<object>().ToArray()),
                ["errors"] = errors,
                ["warnings"] = warnings,
                ["note"] = "variants compile lazily in the Editor; errors in rarely used variants may only appear once they render",
            };
        }

        // The thumbnail path inspects the Shader Unity already imported.
        // Leave explicit reimport and variant compilation to shader_check.
        internal static JObject MaterialStatus(Material material) => CachedStatus(material.shader);

        static JObject CachedStatus(Shader shader)
        {
            var pipeline = UnityEngine.Rendering.GraphicsSettings.currentRenderPipeline;
            var rows = new JArray();
            var report = new JObject {
                ["version"] = 1, ["assetRevision"] = EditorAssets.Revision,
                ["pipeline"] = pipeline ? pipeline.GetType().Name : "Built-in",
                ["graphicsApi"] = SystemInfo.graphicsDeviceType.ToString(),
                ["supported"] = false, ["error"] = !shader,
                ["count"] = 0, ["messages"] = rows
            };
            if (!shader)
            {
                report["name"] = "Missing shader";
                return report;
            }
            report["name"] = ShaderSummaryText(shader.name, 160);
            report["supported"] = shader.isSupported;
            report["error"] = ShaderUtil.ShaderHasError(shader) || shader.name == "Hidden/InternalErrorShader";
            var messages = ShaderUtil.GetShaderMessages(shader);
            report["count"] = messages.Length;
            foreach (var message in messages.OrderByDescending(m => m.severity == ShaderCompilerMessageSeverity.Error).Take(6))
            {
                // Compiler diagnostics can contain machine-specific paths.
                // Keep only the source filename and its line when available.
                string file = message.file ?? "";
                int separator = Math.Max(file.LastIndexOf('/'), file.LastIndexOf('\\'));
                rows.Add(new JObject {
                    ["error"] = message.severity == ShaderCompilerMessageSeverity.Error,
                    ["message"] = ShaderSummaryText(message.message, 240),
                    ["file"] = ShaderSummaryText(file.Substring(separator + 1), 120),
                    ["line"] = Math.Max(0, message.line),
                    ["platform"] = message.platform.ToString()
                });
            }
            return report;
        }

        static string ShaderSummaryText(string value, int length)
        {
            string text = new string((value ?? "").Select(c => char.IsControl(c) ? ' ' : c)
                .Take(length).ToArray()).Trim();
            return text.Length == 0 ? "Unavailable" : text;
        }

        [CliCommand("shader_preview", Description = "Render a shader or material on a sphere/cube/quad/project mesh in a temporary preview scene to a PNG.")]
        public static object Preview(JObject args) => Render(args, false);

        [CliCommand("shader_scene_mesh_preview", Description = "Compare materials on one selected saved MeshRenderer in an isolated preview camera.")]
        public static object PreviewSceneMesh(JObject args) => Render(args, true);

        static object Render(JObject args, bool useSceneMesh)
        {
            // An epoch identifies an explicit desktop request. Managed role previews
            // retain their established execution and fallback policy.
            if (useSceneMesh || args["editorEpoch"] != null)
            {
                if (args["editorEpoch"]?.Type != JTokenType.String || (string)args["editorEpoch"] != Bridge.Epoch)
                    throw new CliException("Editor session changed. Refresh before continuing.");
                if (Application.isBatchMode || EditorApplication.isPlayingOrWillChangePlaymode)
                    throw new CliException("Stop Play Mode before rendering a Materials preview.");
            }
            if (useSceneMesh && args["useCurrent"]?.Type != JTokenType.Boolean)
                throw new CliException("Choose the assigned material or a candidate material.");
            bool useCurrent = useSceneMesh && (bool)args["useCurrent"];
            var sceneMesh = useSceneMesh ? new ShaderSceneMesh(args["sceneMesh"] as JObject) : null;

            int size = Mathf.Clamp(CliArgs.Int(args, "size", 512), 64, 2048);
            string background = CliArgs.Str(args, "background", "#2B2D31");
            if (!ColorUtility.TryParseHtmlString(background, out Color bg)) throw new CliException("background must be \"#RRGGBB\"");
            float pitch = 50f, yaw = -30f;
            if (args["lightAngle"] is JArray la && la.Count == 2)
            {
                pitch = la[0].ToObject<float>();
                yaw = la[1].ToObject<float>();
            }
            else if (args["lightAngle"] != null && args["lightAngle"].Type != JTokenType.Null)
            {
                yaw = CliArgs.Float(args, "lightAngle", yaw);
            }
            float meshYaw = CliArgs.Float(args, "rotation", 0f);

            Material material = null;
            Shader previewShader = null;
            string materialPath = CliArgs.Str(args, "material");
            string shaderArg = CliArgs.Str(args, "shader");
            if (useCurrent)
            {
                material = sceneMesh.Current;
                materialPath = AssetDatabase.GetAssetPath(material);
            }
            else if (!string.IsNullOrEmpty(materialPath))
            {
                materialPath = ProjectPaths.NormalizeAssetPath(materialPath);
                material = AssetDatabase.LoadAssetAtPath<Material>(materialPath);
                if (material == null) throw new CliException("material not found: " + materialPath);
            }
            else if (!string.IsNullOrEmpty(shaderArg))
            {
                previewShader = shaderArg.EndsWith(".shader", StringComparison.OrdinalIgnoreCase)
                    ? AssetDatabase.LoadAssetAtPath<Shader>(ProjectPaths.NormalizeAssetPath(shaderArg))
                    : Shader.Find(shaderArg);
                if (previewShader == null) throw new CliException("shader not found: " + shaderArg);
            }
            else
            {
                throw new CliException("pass material (Assets/...mat) or shader (Assets/...shader or a shader name)");
            }

            string meshArg = useSceneMesh ? "selected Scene mesh" : CliArgs.Str(args, "mesh", "sphere");
            Mesh mesh = sceneMesh?.Mesh ?? PreviewMeshes.Get(meshArg);
            if (mesh == null)
            {
                string meshPath = ProjectPaths.NormalizeAssetPath(meshArg);
                mesh = AssetDatabase.LoadAllAssetsAtPath(meshPath).OfType<Mesh>().FirstOrDefault();
                if (mesh == null) throw new CliException("mesh must be sphere, cube, quad or an asset path containing a Mesh: " + meshArg);
            }

            string id = Bridge.CurrentRequestId;
            if (!BridgeRequest.IsSafeId(id)) id = Guid.NewGuid().ToString("N");
            string previews = BridgePaths.ShaderPreviews;
            Directory.CreateDirectory(previews);
            string outPath = Path.Combine(previews, id + ".png");
            AtomicFile.TryDelete(outPath);

            Scene scene = default;
            var created = new List<GameObject>();
            Shader renderedShader = material != null ? material.shader : previewShader;
            string shaderName = renderedShader != null ? renderedShader.name : null;
            try
            {
                scene = EditorSceneManager.NewPreviewScene();
                if (previewShader != null)
                    material = new Material(previewShader) { hideFlags = HideFlags.HideAndDontSave, name = "StudioPreview" };

                GameObject Make(string name, params Type[] components)
                {
                    GameObject go = EditorUtility.CreateGameObjectWithHideFlags(name, HideFlags.HideAndDontSave, components);
                    created.Add(go);
                    SceneManager.MoveGameObjectToScene(go, scene);
                    return go;
                }

                GameObject target = Make("PreviewMesh", typeof(MeshFilter), typeof(MeshRenderer));
                target.GetComponent<MeshFilter>().sharedMesh = mesh;
                var renderer = target.GetComponent<MeshRenderer>();
                renderer.sharedMaterials = Enumerable.Repeat(material, Math.Max(1, mesh.subMeshCount)).ToArray();
                if (sceneMesh != null)
                    sceneMesh.Place(target.transform, name => Make(name));
                else
                    target.transform.rotation = Quaternion.Euler(0, meshYaw, 0);

                Light key = Make("PreviewKeyLight", typeof(Light)).GetComponent<Light>();
                key.type = LightType.Directional;
                key.intensity = 1.2f;
                key.color = Color.white;
                key.transform.rotation = Quaternion.Euler(pitch, yaw, 0);
                Light fill = Make("PreviewFillLight", typeof(Light)).GetComponent<Light>();
                fill.type = LightType.Directional;
                fill.intensity = 0.35f;
                fill.color = new Color(0.8f, 0.85f, 1f);
                fill.transform.rotation = Quaternion.Euler(-pitch * 0.5f, yaw + 180f, 0);

                Camera cam = Make("PreviewCamera", typeof(Camera)).GetComponent<Camera>();
                cam.enabled = false;
                cam.scene = scene;
                cam.cameraType = CameraType.Preview;
                cam.clearFlags = CameraClearFlags.SolidColor;
                cam.backgroundColor = bg;
                cam.fieldOfView = 30f;
                Bounds bounds = renderer.bounds;
                float radius = Mathf.Max(0.01f, bounds.extents.magnitude);
                float distance = radius / Mathf.Sin(cam.fieldOfView * 0.5f * Mathf.Deg2Rad) * 1.05f;
                bool flat = string.Equals(meshArg, "quad", StringComparison.OrdinalIgnoreCase);
                Quaternion view = flat ? Quaternion.identity : Quaternion.Euler(20f, -35f, 0f);
                cam.transform.SetPositionAndRotation(bounds.center - view * Vector3.forward * distance, view);
                cam.nearClipPlane = Mathf.Max(0.01f, distance - radius * 2f);
                cam.farClipPlane = distance + radius * 2f;

                ScreenshotCommand.RenderToPng(cam, size, size, outPath);
            }
            finally
            {
                foreach (GameObject go in created)
                {
                    if (go != null) UnityEngine.Object.DestroyImmediate(go);
                }
                if (previewShader != null && material != null) UnityEngine.Object.DestroyImmediate(material);
                if (scene.IsValid()) EditorSceneManager.ClosePreviewScene(scene);
            }

            JObject result = ScreenshotCommand.Result(outPath, size, size, "shader_preview");
            result["shader"] = shaderName;
            result["material"] = materialPath;
            result["mesh"] = meshArg;
            if (args["editorEpoch"] != null)
                result["shaderStatus"] = CachedStatus(renderedShader);
            if (sceneMesh != null)
                result["sceneMesh"] = sceneMesh.Receipt(useCurrent);
            return result;
        }
    }

    /// <summary>Procedural preview meshes (never saved; shared for the session).</summary>
    internal static class PreviewMeshes
    {
        static Mesh s_sphere, s_cube, s_quad;

        public static Mesh Get(string kind)
        {
            switch ((kind ?? "").ToLowerInvariant())
            {
                case "sphere": return s_sphere != null ? s_sphere : (s_sphere = Sphere(48, 24));
                case "cube": return s_cube != null ? s_cube : (s_cube = Cube());
                case "quad": return s_quad != null ? s_quad : (s_quad = Quad());
                default: return null;
            }
        }

        static Mesh Finish(string name, List<Vector3> v, List<Vector3> n, List<Vector2> uv, List<int> tris)
        {
            var m = new Mesh { name = name, hideFlags = HideFlags.HideAndDontSave };
            m.SetVertices(v);
            m.SetNormals(n);
            m.SetUVs(0, uv);
            m.SetTriangles(tris, 0);
            m.RecalculateTangents();
            m.RecalculateBounds();
            return m;
        }

        static Mesh Sphere(int lon, int lat)
        {
            var v = new List<Vector3>();
            var n = new List<Vector3>();
            var uv = new List<Vector2>();
            var tris = new List<int>();
            for (int y = 0; y <= lat; y++)
            {
                float theta = (float)y / lat * Mathf.PI;
                for (int x = 0; x <= lon; x++)
                {
                    float phi = (float)x / lon * Mathf.PI * 2f;
                    var dir = new Vector3(Mathf.Sin(theta) * Mathf.Cos(phi), Mathf.Cos(theta), Mathf.Sin(theta) * Mathf.Sin(phi));
                    v.Add(dir * 0.5f);
                    n.Add(dir);
                    uv.Add(new Vector2(1f - (float)x / lon, 1f - (float)y / lat));
                }
            }
            for (int y = 0; y < lat; y++)
            {
                for (int x = 0; x < lon; x++)
                {
                    int a = y * (lon + 1) + x, b = a + lon + 1;
                    tris.AddRange(new[] { a, a + 1, b, b, a + 1, b + 1 });
                }
            }
            return Finish("StudioPreviewSphere", v, n, uv, tris);
        }

        static void Face(Vector3 normal, Vector3 up, List<Vector3> v, List<Vector3> n, List<Vector2> uv, List<int> tris)
        {
            // viewed from outside (looking along -normal): right = up x forward
            Vector3 right = Vector3.Cross(up, -normal) * 0.5f;
            Vector3 u = up * 0.5f;
            Vector3 c = normal * 0.5f;
            int i = v.Count;
            v.AddRange(new[] { c - right - u, c - right + u, c + right + u, c + right - u });
            n.AddRange(new[] { normal, normal, normal, normal });
            uv.AddRange(new[] { new Vector2(0, 0), new Vector2(0, 1), new Vector2(1, 1), new Vector2(1, 0) });
            tris.AddRange(new[] { i, i + 1, i + 2, i, i + 2, i + 3 });
        }

        static Mesh Cube()
        {
            var v = new List<Vector3>();
            var n = new List<Vector3>();
            var uv = new List<Vector2>();
            var tris = new List<int>();
            Face(Vector3.forward, Vector3.up, v, n, uv, tris);
            Face(Vector3.back, Vector3.up, v, n, uv, tris);
            Face(Vector3.right, Vector3.up, v, n, uv, tris);
            Face(Vector3.left, Vector3.up, v, n, uv, tris);
            Face(Vector3.up, Vector3.forward, v, n, uv, tris);
            Face(Vector3.down, Vector3.back, v, n, uv, tris);
            return Finish("StudioPreviewCube", v, n, uv, tris);
        }

        static Mesh Quad()
        {
            var v = new List<Vector3>();
            var n = new List<Vector3>();
            var uv = new List<Vector2>();
            var tris = new List<int>();
            Face(Vector3.back, Vector3.up, v, n, uv, tris);
            return Finish("StudioPreviewQuad", v, n, uv, tris);
        }
    }
}
