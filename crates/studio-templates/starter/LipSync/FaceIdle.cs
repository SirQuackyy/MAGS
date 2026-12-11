using System.Collections.Generic;
using UnityEngine;

namespace Game.Starter.LipSync
{
    /// <summary>
    /// Idle face layer: random eye blinks (and an optional subtle brow drift) on top of the
    /// lip-sync. Blink shapes come from the <see cref="VisemeMap"/> or are auto-detected
    /// (<c>eyeBlinkLeft/Right</c>, <c>Blink</c>, <c>Fcl_EYE_Close</c>, <c>eyesClosed</c>).
    /// </summary>
    public class FaceIdle : MonoBehaviour
    {
        public SkinnedMeshRenderer face;
        public VisemeMap map;
        public List<string> blinkShapes = new List<string>();
        public Vector2 blinkInterval = new Vector2(2f, 6f);
        [Range(0.02f, 0.3f)] public float closeTime = 0.06f;
        [Range(0.02f, 0.5f)] public float openTime = 0.1f;
        [Tooltip("Optional brow blendshape for a slow, subtle drift (empty = off).")]
        public string browShape = "";
        [Range(0f, 30f)] public float browAmount = 8f;

        readonly List<int> _blink = new List<int>();
        int _brow = -1;
        float _next;
        float _phase = -1f;

        void Start()
        {
            if (face == null) face = GetComponentInChildren<SkinnedMeshRenderer>();
            Mesh mesh = face != null ? face.sharedMesh : null;
            if (mesh == null) return;
            var names = new List<string>(blinkShapes);
            if (names.Count == 0 && map != null) names.AddRange(map.blinkShapes);
            if (names.Count == 0)
            {
                for (int i = 0; i < mesh.blendShapeCount; i++)
                {
                    string n = mesh.GetBlendShapeName(i).ToLowerInvariant();
                    if ((n.Contains("blink") || n.Contains("eyeclose") || n.Contains("eye_close") || n.EndsWith("eyesclosed")) && !n.Contains("squint")) _blink.Add(i);
                }
            }
            foreach (string n in names)
            {
                int i = VisemeMap.FindBlendShape(mesh, n);
                if (i >= 0 && !_blink.Contains(i)) _blink.Add(i);
            }
            if (!string.IsNullOrEmpty(browShape)) _brow = VisemeMap.FindBlendShape(mesh, browShape);
            Schedule();
        }

        void Schedule()
        {
            _next = Time.time + Random.Range(Mathf.Min(blinkInterval.x, blinkInterval.y), Mathf.Max(blinkInterval.x, blinkInterval.y));
        }

        void LateUpdate()
        {
            if (face == null) return;
            if (_phase < 0f && Time.time >= _next) _phase = 0f;
            if (_phase >= 0f && _blink.Count > 0)
            {
                _phase += Time.deltaTime;
                float w = _phase < closeTime ? _phase / closeTime : 1f - (_phase - closeTime) / openTime;
                w = Mathf.Clamp01(w);
                foreach (int i in _blink) face.SetBlendShapeWeight(i, w * 100f);
                if (_phase >= closeTime + openTime)
                {
                    foreach (int i in _blink) face.SetBlendShapeWeight(i, 0f);
                    _phase = -1f;
                    Schedule();
                }
            }
            if (_brow >= 0) face.SetBlendShapeWeight(_brow, Mathf.PerlinNoise(Time.time * 0.3f, 0.5f) * browAmount);
        }
    }
}
