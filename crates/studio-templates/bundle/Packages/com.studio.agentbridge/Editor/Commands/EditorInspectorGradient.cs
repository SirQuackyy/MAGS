#if UNITY_6000_5_OR_NEWER
using System;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;

namespace Studio.AgentBridge
{
    internal static partial class EditorInspector
    {
        // An optional supplement to a read-only summary. Native evaluation
        // respects the interpolation mode, gradient space and alpha keys.
        // Never construct a drawer, follow a managed reference or grant edits.
        static void DescribeGradient(SerializedProperty p, JObject row)
        {
            try
            {
                if (p.serializedObject.isEditingMultipleObjects || p.hasMultipleDifferentValues) return;
                var gradient = p.gradientValue;
                if (gradient == null || gradient.colorKeyCount < 2 || gradient.colorKeyCount > 8 ||
                    gradient.alphaKeyCount < 2 || gradient.alphaKeyCount > 8 ||
                    !Enum.IsDefined(typeof(GradientMode), gradient.mode) ||
                    !Enum.IsDefined(typeof(ColorSpace), gradient.colorSpace)) return;
                var colors = new JArray();
                var alphas = new JArray();
                var samples = new JArray();
                float last = 0f;
                foreach (var k in gradient.colorKeys)
                {
                    var rgb = Numbers(k.time, k.color.r, k.color.g, k.color.b);
                    if (rgb == null || k.time < last || k.time > 1f) return;
                    colors.Add(rgb);
                    last = k.time;
                }
                last = 0f;
                foreach (var k in gradient.alphaKeys)
                {
                    var alpha = Numbers(k.time, k.alpha);
                    if (alpha == null || k.time < last || k.time > 1f) return;
                    alphas.Add(alpha);
                    last = k.time;
                }
                if (colors.Count != gradient.colorKeyCount || alphas.Count != gradient.alphaKeyCount) return;
                for (int i = 0; i <= 16; i++)
                {
                    Color c = gradient.Evaluate(i / 16f);
                    var rgba = Numbers(c.r, c.g, c.b, c.a);
                    if (rgba == null) return;
                    samples.Add(rgba);
                }
                row["gradientPreview"] = new JObject {
                    ["version"]=1, ["mode"]=gradient.mode.ToString(), ["space"]=gradient.colorSpace.ToString(),
                    ["colorKeys"]=colors, ["alphaKeys"]=alphas, ["samples"]=samples
                };
            }
            catch (Exception)
            {
                // Keep the original type and Unity handoff if this property's
                // native reader is unavailable. Never substitute a default ramp.
            }
        }
    }
}
#endif
