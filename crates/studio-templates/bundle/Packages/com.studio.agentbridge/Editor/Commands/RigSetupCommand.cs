using System;
using System.Collections.Generic;
using System.Linq;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;
using UnityEngine.SceneManagement;

namespace Studio.AgentBridge
{
    /// <summary>
    /// <c>rig_setup</c> (0.8.0): Animation Rigging constraints from the studio's rig plan —
    /// a Rig object under the character, a RigBuilder layer on its Animator object, and per
    /// constraint TwoBoneIK (generated target + hint), MultiAim (generated aim target) or one
    /// DampedTransform per bone. com.unity.animation.rigging is used through reflection and
    /// SerializedObject (the bridge compiles without the package; the command reports how to
    /// install it). Works on a scene object path or an Assets/….prefab (edited and saved).
    /// </summary>
    internal static class RigSetupCommand
    {
        const string Ns = "UnityEngine.Animations.Rigging.";

        static Type RigType(string name)
        {
            foreach (var asm in AppDomain.CurrentDomain.GetAssemblies())
            {
                Type t = asm.GetType(Ns + name, false);
                if (t != null) return t;
            }
            return null;
        }

        [CliCommand("rig_setup", Description = "Add Animation Rigging constraints (two-bone IK, multi-aim look-at, damped chains) to a character from a studio rig plan.")]
        public static object Run(JObject args)
        {
            if (!(args["plan"] is JObject plan)) throw new CliException("plan is required (studio rig plan)");
            Type rigT = RigType("Rig"), builderT = RigType("RigBuilder");
            if (rigT == null || builderT == null)
                throw new CliException("Animation Rigging is not installed — add com.unity.animation.rigging (unity_package_add), let Unity compile, then run rig_setup again");

            string target = CliArgs.RequireStr(plan, "target");
            bool prefab = target.StartsWith("Assets/", StringComparison.Ordinal) && target.EndsWith(".prefab", StringComparison.OrdinalIgnoreCase);
            GameObject root;
            GameObject prefabRoot = null;
            if (prefab)
            {
                string p = ProjectPaths.NormalizeAssetPath(target);
                if (AssetDatabase.LoadAssetAtPath<GameObject>(p) == null) throw new CliException("prefab not found: " + p);
                prefabRoot = PrefabUtility.LoadPrefabContents(p);
                root = prefabRoot;
            }
            else
            {
                root = FindInScenes(target) ?? throw new CliException($"'{target}' not found in the open scene(s) — pass its hierarchy path or an Assets/….prefab");
            }

            var created = new JArray();
            var notes = new JArray();
            try
            {
                Animator animator = root.GetComponentInChildren<Animator>(true);
                if (animator == null) throw new CliException(target + " has no Animator (add one with its avatar first)");
                GameObject host = animator.gameObject;
                string rigName = CliArgs.Str(plan, "rigName", "Rig");

                // replace an earlier rig of the same name
                Transform old = host.transform.Find(rigName);
                if (old != null)
                {
                    if (prefab) UnityEngine.Object.DestroyImmediate(old.gameObject);
                    else Undo.DestroyObjectImmediate(old.gameObject);
                    notes.Add("replaced the previous " + rigName);
                }
                var rigGo = new GameObject(rigName);
                if (!prefab) Undo.RegisterCreatedObjectUndo(rigGo, "Studio rig_setup");
                rigGo.transform.SetParent(host.transform, false);
                Component rig = rigGo.AddComponent(rigT);
                SetFloat(rig, "m_Weight", CliArgs.Float(plan, "weight", 1f));
                created.Add(Path(rigGo.transform, root.transform));

                foreach (JToken ct in plan["constraints"] as JArray ?? new JArray())
                {
                    if (!(ct is JObject c)) continue;
                    string kind = CliArgs.RequireStr(c, "type");
                    string name = CliArgs.RequireStr(c, "name");
                    switch (kind)
                    {
                        case "two_bone_ik":
                            TwoBoneIk(c, name, rigGo, animator, root, created);
                            break;
                        case "multi_aim":
                            MultiAim(c, name, rigGo, animator, root, created);
                            break;
                        case "damped":
                            Damped(c, name, rigGo, animator, root, created);
                            break;
                        default:
                            throw new CliException("unknown constraint type " + kind);
                    }
                }

                // RigBuilder on the Animator object, with this rig as a layer
                Component builder = host.GetComponent(builderT);
                if (builder == null) builder = host.AddComponent(builderT);
                var so = new SerializedObject(builder);
                SerializedProperty layers = so.FindProperty("m_RigLayers");
                if (layers == null) throw new CliException("RigBuilder.m_RigLayers not found (unsupported Animation Rigging version)");
                bool present = false;
                for (int i = layers.arraySize - 1; i >= 0; i--)
                {
                    SerializedProperty el = layers.GetArrayElementAtIndex(i).FindPropertyRelative("m_Rig");
                    if (el == null) continue;
                    if (el.objectReferenceValue == null) layers.DeleteArrayElementAtIndex(i);
                    else if (el.objectReferenceValue == rig) present = true;
                }
                if (!present)
                {
                    layers.InsertArrayElementAtIndex(layers.arraySize);
                    SerializedProperty el = layers.GetArrayElementAtIndex(layers.arraySize - 1);
                    el.FindPropertyRelative("m_Rig").objectReferenceValue = rig;
                    SerializedProperty active = el.FindPropertyRelative("m_Active");
                    if (active != null) active.boolValue = true;
                }
                so.ApplyModifiedPropertiesWithoutUndo();

                if (prefab)
                {
                    PrefabUtility.SaveAsPrefabAsset(prefabRoot, ProjectPaths.NormalizeAssetPath(target), out bool ok);
                    if (!ok) throw new CliException("could not save " + target);
                }
                else
                {
                    UnityEditor.SceneManagement.EditorSceneManager.MarkSceneDirty(root.scene);
                }
                return new JObject
                {
                    ["target"] = target,
                    ["animator"] = Path(host.transform, root.transform),
                    ["rig"] = rigName,
                    ["created"] = created,
                    ["notes"] = notes,
                    ["saved"] = prefab,
                    ["next"] = prefab ? "the prefab is saved" : "save the scene; enter Play Mode to see the constraints act",
                };
            }
            finally
            {
                if (prefabRoot != null) PrefabUtility.UnloadPrefabContents(prefabRoot);
            }
        }

        static GameObject FindInScenes(string path)
        {
            for (int i = 0; i < SceneManager.sceneCount; i++)
            {
                Scene s = SceneManager.GetSceneAt(i);
                if (!s.isLoaded) continue;
                GameObject go = SceneContainer.ForScene(s).FindOrNull(path);
                if (go != null) return go;
            }
            return null;
        }

        static string Path(Transform t, Transform root)
        {
            var parts = new List<string>();
            for (Transform c = t; c != null; c = c.parent)
            {
                parts.Add(c.name);
                if (c == root) break;
            }
            parts.Reverse();
            return string.Join("/", parts);
        }

        /// <summary>`@LeftFoot` → the humanoid bone; otherwise a path under the target.</summary>
        static Transform Bone(string reference, Animator animator, GameObject root)
        {
            if (string.IsNullOrEmpty(reference)) throw new CliException("empty bone reference");
            if (reference[0] == '@')
            {
                string n = reference.Substring(1);
                if (!Enum.TryParse(n, out HumanBodyBones hb) || hb == HumanBodyBones.LastBone) throw new CliException("unknown humanoid bone " + reference);
                if (!animator.isHuman) throw new CliException($"{reference}: the Animator's avatar is not humanoid — use bone paths (e.g. Armature/Hips/Spine)");
                Transform t = animator.GetBoneTransform(hb);
                if (t == null) throw new CliException($"{reference}: this avatar does not map {n}");
                return t;
            }
            Transform f = root.transform.Find(reference) ?? animator.transform.Find(reference);
            if (f == null) throw new CliException($"bone '{reference}' not found under {root.name}");
            return f;
        }

        static Component Make(string typeName, string name, GameObject rig, JArray created, Transform root)
        {
            Type t = RigType(typeName) ?? throw new CliException(typeName + " not found in Animation Rigging");
            var go = new GameObject(name);
            go.transform.SetParent(rig.transform, false);
            Component c = go.AddComponent(t);
            created.Add(Path(go.transform, root));
            return c;
        }

        static Transform Helper(string name, Transform parent, Vector3 pos, Quaternion rot, JArray created, Transform root)
        {
            var go = new GameObject(name);
            go.transform.SetParent(parent, false);
            go.transform.SetPositionAndRotation(pos, rot);
            created.Add(Path(go.transform, root));
            return go.transform;
        }

        static void SetFloat(Component c, string prop, float v)
        {
            var so = new SerializedObject(c);
            SerializedProperty p = so.FindProperty(prop);
            if (p != null) p.floatValue = v;
            so.ApplyModifiedPropertiesWithoutUndo();
        }

        static void Set(SerializedObject so, string prop, UnityEngine.Object v)
        {
            SerializedProperty p = so.FindProperty(prop) ?? throw new CliException("property " + prop + " not found (unsupported Animation Rigging version)");
            p.objectReferenceValue = v;
        }

        static void Set(SerializedObject so, string prop, float v)
        {
            SerializedProperty p = so.FindProperty(prop);
            if (p != null) p.floatValue = v;
        }

        static void TwoBoneIk(JObject c, string name, GameObject rig, Animator animator, GameObject root, JArray created)
        {
            Transform a = Bone(CliArgs.RequireStr(c, "root"), animator, root);
            Transform m = Bone(CliArgs.RequireStr(c, "mid"), animator, root);
            Transform tip = Bone(CliArgs.RequireStr(c, "tip"), animator, root);
            Component k = Make("TwoBoneIKConstraint", name, rig, created, root.transform);
            Transform target = Helper(name + "_target", k.transform, tip.position, tip.rotation, created, root.transform);
            // hint: away from the root→tip chord through the mid joint (knees forward, elbows back)
            Vector3 chordMid = (a.position + tip.position) * 0.5f;
            Vector3 away = m.position - chordMid;
            if (away.sqrMagnitude < 1e-6f)
            {
                string h = CliArgs.Str(c, "hint", "forward");
                away = (h == "backward" ? -1f : 1f) * animator.transform.forward;
            }
            float len = Vector3.Distance(a.position, m.position);
            Transform hint = Helper(name + "_hint", k.transform, m.position + away.normalized * Mathf.Max(0.2f, len * 0.6f), Quaternion.identity, created, root.transform);
            var so = new SerializedObject(k);
            Set(so, "m_Data.m_Root", a);
            Set(so, "m_Data.m_Mid", m);
            Set(so, "m_Data.m_Tip", tip);
            Set(so, "m_Data.m_Target", target);
            Set(so, "m_Data.m_Hint", hint);
            Set(so, "m_Data.m_TargetPositionWeight", 1f);
            Set(so, "m_Data.m_TargetRotationWeight", 1f);
            Set(so, "m_Data.m_HintWeight", 1f);
            Set(so, "m_Weight", CliArgs.Float(c, "weight", 1f));
            so.ApplyModifiedPropertiesWithoutUndo();
        }

        static int Axis(string a)
        {
            // MultiAimConstraintData.Axis: X, X_NEG, Y, Y_NEG, Z, Z_NEG
            switch (a)
            {
                case "x": return 0;
                case "-x": return 1;
                case "y": return 2;
                case "-y": return 3;
                case "-z": return 5;
                default: return 4;
            }
        }

        static void MultiAim(JObject c, string name, GameObject rig, Animator animator, GameObject root, JArray created)
        {
            Transform bone = Bone(CliArgs.RequireStr(c, "constrained"), animator, root);
            Component k = Make("MultiAimConstraint", name, rig, created, root.transform);
            float dist = CliArgs.Float(c, "distance", 2f);
            // share one LookAt target between aim constraints of this rig
            Transform target = rig.transform.Find("LookAtTarget");
            if (target == null) target = Helper("LookAtTarget", rig.transform, bone.position + animator.transform.forward * dist, Quaternion.identity, created, root.transform);
            var so = new SerializedObject(k);
            Set(so, "m_Data.m_ConstrainedObject", bone);
            SerializedProperty len = so.FindProperty("m_Data.m_SourceObjects.m_Length");
            SerializedProperty item = so.FindProperty("m_Data.m_SourceObjects.m_Item0");
            if (len == null || item == null) throw new CliException("MultiAimConstraint source array not found (unsupported Animation Rigging version)");
            len.intValue = 1;
            item.FindPropertyRelative("transform").objectReferenceValue = target;
            item.FindPropertyRelative("weight").floatValue = 1f;
            SerializedProperty aim = so.FindProperty("m_Data.m_AimAxis");
            if (aim != null) aim.intValue = Axis(CliArgs.Str(c, "aim_axis", "z"));
            SerializedProperty up = so.FindProperty("m_Data.m_UpAxis");
            if (up != null) up.intValue = Axis(CliArgs.Str(c, "up_axis", "y"));
            Set(so, "m_Data.m_MinLimit", CliArgs.Float(c, "min_limit", -60f));
            Set(so, "m_Data.m_MaxLimit", CliArgs.Float(c, "max_limit", 60f));
            foreach (string ax in new[] { "x", "y", "z" })
            {
                SerializedProperty p = so.FindProperty("m_Data.m_ConstrainedAxes." + ax);
                if (p != null) p.boolValue = true;
            }
            Set(so, "m_Weight", CliArgs.Float(c, "weight", 1f));
            so.ApplyModifiedPropertiesWithoutUndo();
        }

        static void Damped(JObject c, string name, GameObject rig, Animator animator, GameObject root, JArray created)
        {
            if (!(c["bones"] is JArray bones) || bones.Count == 0) throw new CliException(name + ": bones is empty");
            int i = 0;
            foreach (JToken b in bones)
            {
                Transform bone = Bone((string)b, animator, root);
                if (bone.parent == null) throw new CliException((string)b + " has no parent to damp against");
                Component k = Make("DampedTransform", bones.Count == 1 ? name : name + "_" + i, rig, created, root.transform);
                var so = new SerializedObject(k);
                Set(so, "m_Data.m_ConstrainedObject", bone);
                Set(so, "m_Data.m_Source", bone.parent);
                Set(so, "m_Data.m_DampPosition", CliArgs.Float(c, "damp_position", 0.5f));
                Set(so, "m_Data.m_DampRotation", CliArgs.Float(c, "damp_rotation", 0.5f));
                SerializedProperty aim = so.FindProperty("m_Data.m_MaintainAim");
                if (aim != null) aim.boolValue = true;
                Set(so, "m_Weight", CliArgs.Float(c, "weight", 1f));
                so.ApplyModifiedPropertiesWithoutUndo();
                i++;
            }
        }
    }
}
