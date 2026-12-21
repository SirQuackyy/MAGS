using System;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;

namespace Studio.AgentBridge
{
    internal static partial class EditorInspector
    {
        // Optional protocol-1 summary metadata for the displayed property page.
        // Preserve the serialized curve. Never construct a drawer or grant edits.
        const int CurveKeyLimit = 32;
        const int CurveIntervals = 32;

        static bool CurveNumber(float value) => !float.IsInfinity(value) && !float.IsNaN(value);

        static JToken CurveTangent(float slope) =>
            float.IsPositiveInfinity(slope) ? new JValue("step") : Numbers(slope);

        static void DescribeCurve(SerializedProperty property, JObject row)
        {
            try
            {
                if (property.serializedObject.isEditingMultipleObjects || property.hasMultipleDifferentValues ||
                    (bool?)row["unityDrawer"] == true || (bool?)row["editable"] != false) return;
                var curve = property.animationCurveValue;
                if (curve == null) return;
                int count = curve.length;
                if (count < 0) return;
                var data = new JObject { ["version"] = 1, ["count"] = count };
                // Never materialize curve.keys or enumerate a long timeline.
                // Report its real size, distinct from a malformed or empty curve.
                if (count == 0 || count > CurveKeyLimit)
                {
                    row["curvePreview"] = data;
                    return;
                }
                if (!Enum.IsDefined(typeof(WrapMode), curve.preWrapMode) ||
                    !Enum.IsDefined(typeof(WrapMode), curve.postWrapMode)) return;
                var keys = new JArray();
                float start = curve[0].time;
                float end = start;
                for (int index = 0; index < count; index++)
                {
                    var k = curve[index];
                    if (!CurveNumber(k.time) || !CurveNumber(k.value) ||
                        (index > 0 && k.time <= end) || !Enum.IsDefined(typeof(WeightedMode), k.weightedMode))
                        return;
                    var incoming = CurveTangent(k.inTangent);
                    var outgoing = CurveTangent(k.outTangent);
                    if (incoming == null || outgoing == null) return;
                    var key = new JObject {
                        ["t"] = k.time, ["value"] = k.value, ["in"] = incoming, ["out"] = outgoing
                    };
                    if ((k.weightedMode & WeightedMode.In) != 0)
                    {
                        if (!CurveNumber(k.inWeight) || k.inWeight < 0 || k.inWeight > 1) return;
                        key["inWeight"] = k.inWeight;
                    }
                    if ((k.weightedMode & WeightedMode.Out) != 0)
                    {
                        if (!CurveNumber(k.outWeight) || k.outWeight < 0 || k.outWeight > 1) return;
                        key["outWeight"] = k.outWeight;
                    }
                    keys.Add(key);
                    end = k.time;
                }
                var samples = new JArray();
                float prior = start;
                for (int i = 0; i <= (count == 1 ? 0 : CurveIntervals); i++)
                {
                    // Use double for the time span. Opposite, finite endpoints
                    // can overflow a float. Send actual float times to GPUI.
                    float time = i == 0 ? start : i == CurveIntervals ? end :
                        (float)(start + ((double)end - start) * i / CurveIntervals);
                    if (!CurveNumber(time) || (i > 0 && time <= prior)) return;
                    var sample = Numbers(time, curve.Evaluate(time));
                    if (sample == null) return;
                    samples.Add(sample);
                    prior = time;
                }
                data["keys"] = keys;
                data["samples"] = samples;
                data["pre"] = curve.preWrapMode.ToString();
                data["post"] = curve.postWrapMode.ToString();
                row["curvePreview"] = data;
            }
            catch (Exception)
            {
                // A failed optional preview must not hide the component page.
            }
        }
    }
}
