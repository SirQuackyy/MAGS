using System;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;

namespace Studio.AgentBridge
{
    // Culling masks and plain script LayerMask fields refer to the project's
    // ordinary 32 layers. Rendering-layer masks and enum flags are unrelated.
    internal static class EditorInspectorLayers
    {
#if UNITY_6000_0_OR_NEWER
        // These bits index Rendering Layers, not the GameObject layer table.
        // URP script fields use the dedicated serialized type. Some built-in
        // Renderers still expose only their exact native uint field. Never
        // infer this for arbitrary scripts with a matching field name.
        internal static void DescribeRendering(SerializedProperty p,JObject row)
        {
            try
            {
                bool typed=p.propertyType==SerializedPropertyType.RenderingLayerMask;
                if (!typed && !(p.propertyType==SerializedPropertyType.Integer &&
                    p.numericType==SerializedPropertyNumericType.UInt32 &&
                    p.propertyPath=="m_RenderingLayerMask" && p.serializedObject.targetObject is Renderer)) return;
                if (p.hasMultipleDifferentValues || p.serializedObject.isEditingMultipleObjects ||
                    (bool?)row["editable"]!=false || row["numberEdit"]!=null || row["layerMaskEdit"]!=null) return;
                // Preserve holes. Defined names alone are a compact list, so
                // its index does not necessarily match the serialized bit.
                int count=RenderingLayerMask.GetRenderingLayerCount();
                if (count<0 || count>32) return;
                var slots=new JArray();
                for (int bit=0;bit<32;bit++)
                {
                    string name=bit<count ? RenderingLayerMask.RenderingLayerToName(bit) ?? "" : "";
                    if (name.Length>96) return;
                    foreach (char c in name) if (char.IsControl(c)) return;
                    slots.Add(name);
                }
                row["renderingMaskPreview"]=new JObject {
                    ["version"]=1,["mask"]=p.uintValue,["slots"]=slots
                };
            }
            catch (Exception)
            {
                // The original summary and all edit restrictions remain intact.
            }
        }
#endif

        static bool Supported(SerializedProperty p)
        {
            if (p.propertyType!=SerializedPropertyType.LayerMask || p.depth!=0 ||
                !p.editable || p.hasMultipleDifferentValues || p.serializedObject.isEditingMultipleObjects)
                return false;
            var owner=p.serializedObject.targetObject;
            if (owner is Camera || owner is Light) return p.propertyPath=="m_CullingMask";
            if (!(owner is MonoBehaviour)) return false;
            var field=EditorInspectorEdit.ScriptField(p);
            return field!=null && field.FieldType==typeof(LayerMask) && !field.IsInitOnly &&
                !field.IsDefined(typeof(PropertyAttribute),true);
        }

        // The component signature does not include changes to TagManager.
        // Preserve all slot ordinals and names, including unused slots, and
        // require an exact match at publication. Never use a shortened label.
        static JArray Table()
        {
            var names=new JArray();
            for (int bit=0;bit<32;bit++)
            {
                string name=LayerMask.LayerToName(bit) ?? "";
                if (name.Length>48 || name.Trim()!=name) return null;
                foreach (char c in name) if (char.IsControl(c)) return null;
                names.Add(name);
            }
            return names;
        }

        // Called only on an otherwise writable field, after drawer checks.
        internal static void Offer(SerializedProperty p,JObject row)
        {
            if (!Supported(p)) return;
            var names=Table();
            if (names==null) return;
            row["layerMaskEdit"]=1;
            row["layerTable"]=names;
        }

        internal static void CheckTable(JObject args)
        {
            if (!(args["layerTable"] is JArray supplied) || supplied.Count!=32 ||
                !JToken.DeepEquals(supplied,Table()))
                throw new CliException("Project layers changed. Refresh the component before editing this mask.");
        }

        internal static void Assign(SerializedProperty p,JObject args,int previous,int value)
        {
            if (!Supported(p) || args["page"]?.Type!=JTokenType.Integer ||
                args["propertyPage"]?.Type!=JTokenType.Integer || p.intValue!=previous)
                throw new CliException("Layer mask changed. Refresh the component.");
            CheckTable(args);
            p.intValue=value;
            if (p.intValue!=value) throw new CliException("Unity could not preserve all layer bits.");
        }
    }
}
