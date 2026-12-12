using System;
using System.Collections.Generic;
using UnityEngine;

namespace Game.Starter.LipSync
{
    /// <summary>
    /// Which blendshapes of a character's face mesh form each viseme (written by the studio
    /// from <c>Design/lipsync/&lt;character&gt;.json</c> — the Lip-sync panel's auto-detect knows
    /// Oculus/Meta <c>viseme_*</c>, ARKit and VRM/VRoid names — or edited by hand).
    /// </summary>
    [CreateAssetMenu(menuName = "Game/Lip Sync/Viseme Map", fileName = "VisemeMap")]
    public class VisemeMap : ScriptableObject
    {
        [Serializable]
        public class Entry
        {
            public Viseme viseme;
            public string blendShape;
            [Range(0f, 1f)] public float weight = 1f;
        }

        public List<Entry> entries = new List<Entry>();
        [Tooltip("Eye-blink blendshapes for FaceIdle.")]
        public List<string> blinkShapes = new List<string>();

        /// <summary>Blendshape index + weight per viseme for this mesh (names matched exactly,
        /// then ignoring a <c>Mesh.</c> prefix and case). Unknown names are skipped.</summary>
        public List<KeyValuePair<int, float>>[] Resolve(Mesh mesh)
        {
            var result = new List<KeyValuePair<int, float>>[Visemes.Count];
            for (int i = 0; i < result.Length; i++) result[i] = new List<KeyValuePair<int, float>>();
            if (mesh == null) return result;
            foreach (Entry e in entries)
            {
                if (e == null || string.IsNullOrEmpty(e.blendShape)) continue;
                int index = FindBlendShape(mesh, e.blendShape);
                int v = (int)e.viseme;
                if (index >= 0 && Visemes.Valid(v)) result[v].Add(new KeyValuePair<int, float>(index, Visemes.Clamp01(e.weight)));
            }
            return result;
        }

        public static int FindBlendShape(Mesh mesh, string name)
        {
            if (mesh == null || string.IsNullOrEmpty(name)) return -1;
            int exact = mesh.GetBlendShapeIndex(name);
            if (exact >= 0) return exact;
            string want = Strip(name);
            for (int i = 0; i < mesh.blendShapeCount; i++)
            {
                if (string.Equals(Strip(mesh.GetBlendShapeName(i)), want, StringComparison.OrdinalIgnoreCase)) return i;
            }
            return -1;
        }

        static string Strip(string n)
        {
            int dot = n.LastIndexOf('.');
            return dot >= 0 ? n.Substring(dot + 1) : n;
        }
    }
}
