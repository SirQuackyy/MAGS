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
        static JArray RenderingTable(out uint named)
        {
            named=0;
            // Preserve holes. GetDefinedRenderingLayerNames is compacted and
            // cannot be used to infer a serialized bit index.
            int count=RenderingLayerMask.GetRenderingLayerCount();
            if (count<0 || count>32) return null;
            var slots=new JArray();
            for (int bit=0;bit<32;bit++)
            {
                string name=bit<count ? RenderingLayerMask.RenderingLayerToName(bit) ?? "" : "";
                if (name.Length>96) return null;
                foreach (char c in name) if (char.IsControl(c)) return null;
                slots.Add(name);
                if (!string.IsNullOrWhiteSpace(name)) named|=1u<<bit;
            }
            return slots;
        }

        static bool NativeRendering(SerializedProperty p) =>
            p.depth==0 && p.propertyPath=="m_RenderingLayerMask" && p.serializedObject.targetObject is Renderer &&
            (p.propertyType==SerializedPropertyType.RenderingLayerMask ||
             (p.propertyType==SerializedPropertyType.Integer && p.numericType==SerializedPropertyNumericType.UInt32));

        // A script can contain any number of visually identical masks. Bind
        // the reviewed table to the actual declared field, never the label.
        static bool ScriptRendering(SerializedProperty p)
        {
            if (p.propertyType!=SerializedPropertyType.RenderingLayerMask || p.depth!=0 ||
                !(p.serializedObject.targetObject is MonoBehaviour) || p.propertyPath=="m_RenderingLayerMask")
                return false;
            var field=EditorInspectorEdit.ScriptField(p);
            return field?.FieldType==typeof(RenderingLayerMask) && !field.IsInitOnly &&
                !field.IsDefined(typeof(PropertyAttribute),true);
        }

        internal static void DescribeRendering(SerializedProperty p,JObject row,bool writable)
        {
            try
            {
                if (p.propertyType!=SerializedPropertyType.RenderingLayerMask && !NativeRendering(p)) return;
                if (p.hasMultipleDifferentValues || p.serializedObject.isEditingMultipleObjects ||
                    (bool?)row["editable"]!=false || row["numberEdit"]!=null || row["layerMaskEdit"]!=null) return;
                var slots=RenderingTable(out uint named);
                if (slots==null) return;
                row["renderingMaskPreview"]=new JObject {
                    ["version"]=1,["mask"]=p.uintValue,["slots"]=slots
                };
                if (writable && named!=0)
                {
                    if (NativeRendering(p)) row["renderingMaskEdit"]=1;
                    else if (ScriptRendering(p))
                    {
                        row["renderingMaskPreview"]["scriptField"]=p.propertyPath;
                        row["renderingMaskEdit"]=1;
                    }
                }
            }
            catch (Exception)
            {
                // The original summary and all edit restrictions remain intact.
            }
        }
#endif

        // Layer settings live outside the component fingerprint. Compare every
        // slot at review, after Undo flush, and after Unity applied the change.
        internal static uint ReviewedRendering(JObject info,JObject args)
        {
#if UNITY_6000_0_OR_NEWER
            var slots=RenderingTable(out uint named);
            var preview=info["renderingMaskPreview"] as JObject;
            if (slots!=null && named!=0 && preview!=null && (int?)info["renderingMaskEdit"]==1 &&
                args["page"]?.Type==JTokenType.Integer && args["propertyPage"]?.Type==JTokenType.Integer &&
                (string)args["kind"]=="RenderingLayerMask" && args["previousMask"]==null &&
                args["layerTable"]==null && args["numberBits"]==null &&
                args["value"]?.Type==JTokenType.Integer && uint.TryParse(args["value"].ToString(),out uint after) &&
                JToken.DeepEquals(slots,preview["slots"]) && JToken.DeepEquals(preview,args["renderingReview"]))
            {
                uint before=(uint)preview["mask"];
                if (before!=after && ((before^after)&~named)==0) return after;
            }
#endif
            throw new CliException("Rendering layers or unnamed bits changed. Refresh the component.");
        }

        const string IncludePath="m_IncludeLayers", ExcludePath="m_ExcludeLayers";
        const string PriorityPath="m_LayerOverridePriority";

        static bool PhysicsField(SerializedObject so,string path) =>
            (path==IncludePath || path==ExcludePath) && (so.targetObject is BoxCollider ||
                so.targetObject is CapsuleCollider || so.targetObject is SphereCollider ||
                so.targetObject is MeshCollider || so.targetObject is Rigidbody);

        // A Rigidbody owns the two masks, but has no collider priority.
        // The two masks can be equal. Both the side and the sibling values
        // therefore belong to the review, even if the requested value is 0.
        static JObject PhysicsPair(SerializedObject so,string path)
        {
            if (!PhysicsField(so,path) || so.isEditingMultipleObjects ||
                !EditorInspector.Visible(so,IncludePath) || !EditorInspector.Visible(so,ExcludePath)) return null;
            bool body=so.targetObject is Rigidbody;
            if (!body && !EditorInspector.Visible(so,PriorityPath)) return null;
            using var include=so.FindProperty(IncludePath);
            using var exclude=so.FindProperty(ExcludePath);
            using var priority=so.FindProperty(PriorityPath);
            bool Mask(SerializedProperty p) => p!=null && p.depth==0 && p.editable &&
                !p.hasMultipleDifferentValues && p.propertyType==SerializedPropertyType.LayerMask;
            if (!Mask(include) || !Mask(exclude)) return null;
            if (body ? priority!=null : priority==null || priority.depth!=0 ||
                priority.propertyType!=SerializedPropertyType.Integer ||
                priority.numericType!=SerializedPropertyNumericType.Int32 || priority.hasMultipleDifferentValues)
                return null;
            var pair=new JObject { ["version"]=1, ["path"]=path, ["include"]=include.intValue,
                ["exclude"]=exclude.intValue };
            if (!body) pair["priority"]=priority.intValue;
            // Preserve the original BoxCollider contract. Bind other components to
            // their concrete class and exact session component in both rows.
            // Older desktops reject the extended review and can still read it.
            if (!(so.targetObject is BoxCollider))
            {
                var component=(Component)so.targetObject;
                pair["version"]=2;
                pair["owner"]=component.GetType().FullName;
                pair["key"]=EditorInspector.Key(component);
            }
            return pair;
        }

        internal static void CheckPhysics(SerializedObject so,JObject args,bool applied)
        {
            string path=(string)args["path"];
            if (!PhysicsField(so,path))
            {
                if (args["physicsOverride"]!=null)
                    throw new CliException("The field is not a supported 3D physics layer override.");
                return;
            }
            var current=PhysicsPair(so,path);
            if (current==null || !(args["physicsOverride"] is JObject reviewed))
                throw new CliException("Refresh to review both physics masks and component settings.");
            var expected=(JObject)reviewed.DeepClone();
            if (applied) expected[path==IncludePath ? "include" : "exclude"]=args["value"].DeepClone();
            if (!JToken.DeepEquals(current,expected))
                throw new CliException("Physics layers changed. Refresh the component.");
        }

        static bool Supported(SerializedProperty p)
        {
            if (p.propertyType!=SerializedPropertyType.LayerMask || p.depth!=0 ||
                !p.editable || p.hasMultipleDifferentValues || p.serializedObject.isEditingMultipleObjects)
                return false;
            var owner=p.serializedObject.targetObject;
            if (PhysicsField(p.serializedObject,p.propertyPath)) return true;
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
            if (PhysicsField(p.serializedObject,p.propertyPath))
            {
                var pair=PhysicsPair(p.serializedObject,p.propertyPath);
                if (pair==null) return;
                // A previous desktop knows only v1 and must stay read-only.
                row["layerMaskEdit"]=2;
                row["physicsOverride"]=pair;
            }
            else row["layerMaskEdit"]=1;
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
            CheckPhysics(p.serializedObject,args,false);
            p.intValue=value;
            if (p.intValue!=value) throw new CliException("Unity could not preserve all layer bits.");
        }
    }
}
