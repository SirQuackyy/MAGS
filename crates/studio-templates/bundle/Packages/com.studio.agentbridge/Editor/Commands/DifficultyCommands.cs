using System;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;

namespace Studio.AgentBridge
{
    /// <summary>
    /// Writes a studio difficulty profile (<c>Design/difficulty/&lt;name&gt;.toml</c>) into the
    /// <c>difficulty</c> starter kit's DifficultyProfile ScriptableObject. Looked up by type name, so
    /// the bridge has no compile dependency on the kit.
    /// </summary>
    internal static class DifficultyCommands
    {
        const string ProfileType = "Game.Starter.Difficulty.DifficultyProfile";

        [CliCommand("difficulty_profile_apply", Description = "Create/update a DifficultyProfile asset (difficulty starter kit) from a studio profile.")]
        public static object Apply(JObject args)
        {
            string path = AssetFieldWriter.RequireAssetPath(args, "path", ".asset");
            if (!(args["profile"] is JObject profile)) throw new CliException("profile {…} is required");
            Type t;
            try
            {
                t = TypeResolver.DerivedType(ProfileType, typeof(ScriptableObject));
            }
            catch (CliException)
            {
                throw new CliException("DifficultyProfile not found — install the difficulty starter kit (unity_starter_kit_install kit=difficulty) and let Unity compile first");
            }

            bool created = false;
            ScriptableObject asset = AssetDatabase.LoadAssetAtPath<ScriptableObject>(path);
            if (asset != null && asset.GetType() != t) throw new CliException(path + " exists but is a " + asset.GetType().Name);
            if (asset == null)
            {
                AssetFieldWriter.EnsureParentFolder(path);
                asset = ScriptableObject.CreateInstance(t);
                AssetDatabase.CreateAsset(asset, path);
                created = true;
            }

            var so = new SerializedObject(asset);
            var missing = new JArray();
            int set = 0;
            foreach (JProperty p in profile.Properties())
            {
                if (p.Name == "parameters") continue;
                SerializedProperty sp = so.FindProperty(p.Name);
                if (sp == null) { missing.Add(p.Name); continue; }
                switch (sp.propertyType)
                {
                    case SerializedPropertyType.Boolean:
                        sp.boolValue = p.Value.Type == JTokenType.Boolean && (bool)p.Value;
                        break;
                    case SerializedPropertyType.Float:
                        sp.floatValue = (float)JUtil.Double(p.Value, sp.floatValue);
                        break;
                    case SerializedPropertyType.Integer:
                        sp.intValue = JUtil.Int(p.Value, sp.intValue);
                        break;
                    default:
                        missing.Add(p.Name + " (unsupported type " + sp.propertyType + ")");
                        continue;
                }
                set++;
            }

            if (profile["parameters"] is JArray pars)
            {
                SerializedProperty list = so.FindProperty("parameters");
                if (list == null || !list.isArray) throw new CliException("DifficultyProfile has no parameters list (is the kit up to date?)");
                list.arraySize = pars.Count;
                for (int i = 0; i < pars.Count; i++)
                {
                    SerializedProperty e = list.GetArrayElementAtIndex(i);
                    e.FindPropertyRelative("name").stringValue = (string)pars[i]["name"] ?? "";
                    e.FindPropertyRelative("label").stringValue = (string)pars[i]["label"] ?? "";
                    SerializedProperty pts = e.FindPropertyRelative("points");
                    JArray src = pars[i]["points"] as JArray ?? new JArray();
                    pts.arraySize = src.Count;
                    for (int j = 0; j < src.Count; j++)
                        pts.GetArrayElementAtIndex(j).vector2Value = new Vector2((float)JUtil.Double(src[j]["x"], 0), (float)JUtil.Double(src[j]["y"], 1));
                }
                set++;
            }

            so.ApplyModifiedProperties();
            EditorUtility.SetDirty(asset);
            AssetDatabase.SaveAssets();
            return new JObject { ["path"] = path, ["created"] = created, ["fieldsSet"] = set, ["missing"] = missing };
        }
    }
}
