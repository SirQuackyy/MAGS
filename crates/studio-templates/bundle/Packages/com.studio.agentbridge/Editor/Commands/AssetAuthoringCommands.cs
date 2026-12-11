using System;
using System.Collections.Generic;
using System.IO;
using Newtonsoft.Json;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;
using UnityEngine.Rendering;

namespace Studio.AgentBridge
{
    /// <summary>Applies <c>{propertyPath: value | {assetRef: …}}</c> maps to assets and importers via SerializedObject.</summary>
    internal static class AssetFieldWriter
    {
        public static JObject Apply(UnityEngine.Object target, JObject fields)
        {
            var applied = new JObject();
            if (fields == null || fields.Count == 0) return applied;
            using (var so = new SerializedObject(target))
            {
                foreach (KeyValuePair<string, JToken> kv in fields)
                {
                    SerializedProperty prop = so.FindProperty(kv.Key);
                    if (prop == null)
                    {
                        throw new CliException($"{target.GetType().Name} has no serialized property '{kv.Key}'. Top-level properties: " +
                                               string.Join(", ", SerializedValueUtil.TopLevelPaths(so)));
                    }
                    JToken value = kv.Value ?? JValue.CreateNull();
                    if (value is JObject wrapper && wrapper.Count == 1)
                    {
                        if (wrapper["assetRef"] != null) value = wrapper["assetRef"];
                        else if (wrapper["objectRef"] != null)
                            throw new CliException($"'{kv.Key}': objectRef only works inside prefabs/scenes (prefab_wire); use assetRef for assets");
                    }
                    SerializedValueUtil.Assign(prop, value, ResolveAssetReference);
                    applied[kv.Key] = kv.Value;
                }
                so.ApplyModifiedPropertiesWithoutUndo();
            }
            return applied;
        }

        static UnityEngine.Object ResolveAssetReference(JToken reference, Type fieldType)
        {
            if (JUtil.IsNull(reference)) return null;
            if (reference.Type == JTokenType.String) return PrefabWireCommand.LoadAsset((string)reference, null, null, fieldType);
            if (reference is JObject o && (!JUtil.IsNull(o["path"]) || !JUtil.IsNull(o["guid"])))
                return PrefabWireCommand.LoadAsset((string)o["path"], (string)o["guid"], (string)o["subAsset"], fieldType);
            throw new CliException("asset reference must be null, an asset path, or {path|guid[, subAsset]}");
        }

        public static string RequireAssetPath(JObject args, string key, string extension)
        {
            string path = ProjectPaths.NormalizeAssetPath(CliArgs.RequireStr(args, key));
            if (!path.StartsWith("Assets/", StringComparison.Ordinal) || !path.EndsWith(extension, StringComparison.OrdinalIgnoreCase))
                throw new CliException($"{key} must be an Assets/.../*{extension} path");
            return path;
        }

        public static void EnsureParentFolder(string assetPath)
        {
            string dir = Path.GetDirectoryName(assetPath)?.Replace('\\', '/');
            AssetFolders.Ensure(string.IsNullOrEmpty(dir) ? "Assets" : dir);
        }
    }

    internal static class CreateAssetCommand
    {
        [CliCommand("create_asset", Description = "Create (or overwrite in place) a ScriptableObject .asset and set its fields.")]
        public static object Run(JObject args)
        {
            string typeName = CliArgs.RequireStr(args, "type");
            string path = AssetFieldWriter.RequireAssetPath(args, "path", ".asset");
            bool overwrite = CliArgs.Bool(args, "overwrite", false);

            Type type = TypeResolver.DerivedType(typeName, typeof(ScriptableObject));
            if (type.IsAbstract || type.IsGenericTypeDefinition || typeof(EditorWindow).IsAssignableFrom(type) ||
                typeof(Editor).IsAssignableFrom(type))
                throw new CliException($"{type.FullName} cannot be created as an asset");

            ScriptableObject asset = null;
            UnityEngine.Object existing = AssetDatabase.LoadMainAssetAtPath(path);
            if (existing != null)
            {
                if (!overwrite) throw new CliException("an asset already exists at " + path + " (pass overwrite:true)");
                if (existing.GetType() == type)
                {
                    // Reset to defaults in place so the GUID (and every reference to it) survives.
                    ScriptableObject fresh = ScriptableObject.CreateInstance(type);
                    EditorUtility.CopySerialized(fresh, existing);
                    UnityEngine.Object.DestroyImmediate(fresh);
                    asset = (ScriptableObject)existing;
                }
                else if (!AssetDatabase.DeleteAsset(path))
                {
                    throw new CliException("could not replace " + path);
                }
            }

            if (asset == null)
            {
                AssetFieldWriter.EnsureParentFolder(path);
                asset = ScriptableObject.CreateInstance(type);
                if (asset == null) throw new CliException("ScriptableObject.CreateInstance failed for " + type.FullName);
                AssetDatabase.CreateAsset(asset, path);
            }

            AssetFieldWriter.Apply(asset, args["fields"] as JObject);
            EditorUtility.SetDirty(asset);
            AssetDatabase.SaveAssets();
            return new JObject
            {
                ["path"] = path,
                ["guid"] = AssetDatabase.AssetPathToGUID(path),
                ["type"] = type.FullName,
            };
        }
    }

    internal static class CreateMaterialCommand
    {
        static readonly string[] BaseMapProps = { "_BaseMap", "_BaseColorMap", "_MainTex" };
        static readonly string[] ColorProps = { "_BaseColor", "_Color" };
        static readonly string[] NormalMapProps = { "_BumpMap", "_NormalMap" };
        static readonly string[] MetallicMapProps = { "_MetallicGlossMap", "_MaskMap" };
        static readonly string[] OcclusionMapProps = { "_OcclusionMap" };
        static readonly string[] EmissionMapProps = { "_EmissionMap", "_EmissiveColorMap" };
        static readonly string[] EmissionColorProps = { "_EmissionColor", "_EmissiveColor" };
        static readonly string[] MetallicProps = { "_Metallic" };
        static readonly string[] SmoothnessProps = { "_Smoothness", "_Glossiness" };

        [CliCommand("create_material", Description = "Create a pipeline-appropriate material with colors, PBR values and textures.")]
        public static object Run(JObject args)
        {
            string path = AssetFieldWriter.RequireAssetPath(args, "path", ".mat");
            bool overwrite = CliArgs.Bool(args, "overwrite", false);
            string shaderName = CliArgs.Str(args, "shader") ?? DefaultShaderName();
            Shader shader = Shader.Find(shaderName);
            if (shader == null) throw new CliException("shader not found: " + shaderName);

            Material material = AssetDatabase.LoadAssetAtPath<Material>(path);
            bool created = false;
            if (material != null)
            {
                if (!overwrite) throw new CliException("a material already exists at " + path + " (pass overwrite:true)");
                material.shader = shader; // edit in place, keeping the GUID
            }
            else
            {
                if (AssetDatabase.LoadMainAssetAtPath(path) != null) throw new CliException("a non-material asset exists at " + path);
                material = new Material(shader);
                created = true;
            }

            var applied = new JObject();
            var warnings = new JArray();

            JToken color = args["color"];
            if (!JUtil.IsNull(color))
            {
                Color c = ParseColor(color, "color");
                SetColor(material, ColorProps, c, applied, warnings, "color");
            }
            if (!JUtil.IsNull(args["metallic"]))
                SetFloat(material, MetallicProps, CliArgs.Float(args, "metallic", 0f), applied, warnings, "metallic");
            if (!JUtil.IsNull(args["smoothness"]))
                SetFloat(material, SmoothnessProps, CliArgs.Float(args, "smoothness", 0.5f), applied, warnings, "smoothness");

            if (args["textures"] is JObject textures)
            {
                foreach (KeyValuePair<string, JToken> kv in textures)
                {
                    string texPath = ProjectPaths.NormalizeAssetPath((string)kv.Value);
                    var tex = AssetDatabase.LoadAssetAtPath<Texture>(texPath);
                    if (tex == null) throw new CliException($"textures.{kv.Key}: no texture at {texPath}");
                    switch (kv.Key)
                    {
                        case "baseMap":
                            SetTexture(material, BaseMapProps, tex, applied, warnings, kv.Key);
                            break;
                        case "normalMap":
                            if (SetTexture(material, NormalMapProps, tex, applied, warnings, kv.Key)) material.EnableKeyword("_NORMALMAP");
                            if (AssetImporter.GetAtPath(texPath) is TextureImporter ti && ti.textureType != TextureImporterType.NormalMap)
                                warnings.Add($"{texPath} is not imported as a Normal Map (use import_settings preset texture-normal)");
                            break;
                        case "metallicMap":
                            if (SetTexture(material, MetallicMapProps, tex, applied, warnings, kv.Key))
                            {
                                material.EnableKeyword("_METALLICSPECGLOSSMAP");
                                material.EnableKeyword("_MASKMAP");
                            }
                            break;
                        case "occlusionMap":
                            if (SetTexture(material, OcclusionMapProps, tex, applied, warnings, kv.Key)) material.EnableKeyword("_OCCLUSIONMAP");
                            break;
                        case "emissionMap":
                            if (SetTexture(material, EmissionMapProps, tex, applied, warnings, kv.Key)) EnableEmission(material);
                            break;
                        default:
                            throw new CliException("unknown texture slot '" + kv.Key + "' (baseMap, normalMap, metallicMap, occlusionMap, emissionMap)");
                    }
                }
            }

            JToken emission = args["emission"];
            if (!JUtil.IsNull(emission))
            {
                Color e = ParseColor(emission, "emission");
                if (SetColor(material, EmissionColorProps, e, applied, warnings, "emission")) EnableEmission(material);
            }

            if (created)
            {
                AssetFieldWriter.EnsureParentFolder(path);
                AssetDatabase.CreateAsset(material, path);
            }
            else
            {
                EditorUtility.SetDirty(material);
            }
            AssetDatabase.SaveAssets();

            return new JObject
            {
                ["path"] = path,
                ["guid"] = AssetDatabase.AssetPathToGUID(path),
                ["shader"] = shader.name,
                ["applied"] = applied,
                ["warnings"] = warnings,
            };
        }

        /// <summary>URP → "Universal Render Pipeline/Lit", HDRP → "HDRP/Lit", otherwise "Standard".</summary>
        internal static string DefaultShaderName()
        {
            RenderPipelineAsset pipeline = GraphicsSettings.currentRenderPipeline;
            if (pipeline == null) return "Standard";
            string typeName = pipeline.GetType().Name;
            if (typeName.Contains("Universal")) return "Universal Render Pipeline/Lit";
            if (typeName.Contains("HDRenderPipeline") || typeName.Contains("HighDefinition")) return "HDRP/Lit";
            return "Standard";
        }

        static void EnableEmission(Material m)
        {
            m.EnableKeyword("_EMISSION");
            // Renamed BakedEmissive -> BakedEmission in Unity 6; resolve by name so neither
            // version hits an obsolete-API warning.
            MaterialGlobalIlluminationFlags baked;
            if (!Enum.TryParse("BakedEmission", out baked) && !Enum.TryParse("BakedEmissive", out baked))
                baked = (MaterialGlobalIlluminationFlags)2;
            m.globalIlluminationFlags = baked;
        }

        static Color ParseColor(JToken token, string name)
        {
            if (token.Type == JTokenType.String)
            {
                if (ColorUtility.TryParseHtmlString((string)token, out Color c)) return c;
                throw new CliException(name + " must be \"#RRGGBB\", \"#RRGGBBAA\" or [r,g,b(,a)]");
            }
            if (token is JArray a && (a.Count == 3 || a.Count == 4))
            {
                try
                {
                    return new Color(a[0].ToObject<float>(), a[1].ToObject<float>(), a[2].ToObject<float>(),
                        a.Count == 4 ? a[3].ToObject<float>() : 1f);
                }
                catch (Exception)
                {
                    // fall through
                }
            }
            throw new CliException(name + " must be \"#RRGGBB\", \"#RRGGBBAA\" or [r,g,b(,a)]");
        }

        static string FirstProperty(Material m, string[] candidates)
        {
            foreach (string p in candidates)
            {
                if (m.HasProperty(p)) return p;
            }
            return null;
        }

        static bool SetColor(Material m, string[] props, Color c, JObject applied, JArray warnings, string label)
        {
            string p = FirstProperty(m, props);
            if (p == null)
            {
                warnings.Add($"shader {m.shader.name} has no {label} property ({string.Join("/", props)})");
                return false;
            }
            m.SetColor(p, c);
            applied[p] = new JArray { c.r, c.g, c.b, c.a };
            return true;
        }

        static bool SetFloat(Material m, string[] props, float v, JObject applied, JArray warnings, string label)
        {
            string p = FirstProperty(m, props);
            if (p == null)
            {
                warnings.Add($"shader {m.shader.name} has no {label} property ({string.Join("/", props)})");
                return false;
            }
            m.SetFloat(p, v);
            applied[p] = v;
            return true;
        }

        static bool SetTexture(Material m, string[] props, Texture t, JObject applied, JArray warnings, string label)
        {
            string p = FirstProperty(m, props);
            if (p == null)
            {
                warnings.Add($"shader {m.shader.name} has no {label} slot ({string.Join("/", props)})");
                return false;
            }
            m.SetTexture(p, t);
            applied[p] = AssetDatabase.GetAssetPath(t);
            return true;
        }
    }
}
