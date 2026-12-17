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
