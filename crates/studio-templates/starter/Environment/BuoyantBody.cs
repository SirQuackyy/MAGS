using Studio.Tweaks;
using UnityEngine;

namespace Game.Starter.Environment
{
    /// <summary>
    /// Floats a Rigidbody on <see cref="WaterVolume"/>s with several float points (the four bottom
    /// corners of its colliders when none are set). Each point pushes up in proportion to how deep
    /// it is (EnvironmentMath.BuoyancyForce); water drag replaces the body's damping while any
    /// point is under the surface.
    /// </summary>
    [AddComponentMenu("Game/Environment/Buoyant Body")]
    [RequireComponent(typeof(Rigidbody))]
    public sealed class BuoyantBody : MonoBehaviour
    {
        public Transform[] floatPoints = new Transform[0];
        [Tweakable(0.1f, 10f, 0.1f, "Buoyancy", Label = "Displacement")] public float displacement = 3f;
        [Tweakable(0.05f, 5f, 0.05f, "Buoyancy", Label = "Depth before submerged")] public float depthBeforeSubmerged = 1f;
        [Tweakable(0f, 20f, 0.1f, "Buoyancy", Label = "Water drag")] public float waterDrag = 1f;
        [Tweakable(0f, 20f, 0.1f, "Buoyancy", Label = "Water angular drag")] public float waterAngularDrag = 0.5f;
        [Tooltip("Use the environment profile's water settings when the water volume has one.")]
        public bool useProfileSettings = true;

        public bool InWater { get; private set; }
        public float SubmergedFraction { get; private set; }

        Rigidbody _rb;
        Vector3[] _localPoints;
        float _airDrag;
        float _airAngularDrag;

        void Awake()
        {
            _rb = GetComponent<Rigidbody>();
            EnvironmentMath.ReadDamping(_rb, out _airDrag, out _airAngularDrag);
            _localPoints = AutoPoints();
        }

        Vector3[] AutoPoints()
        {
            if (floatPoints != null && floatPoints.Length > 0) return null;
            Collider[] cols = GetComponentsInChildren<Collider>();
            if (cols.Length == 0) return new[] { Vector3.zero };
            Bounds b = cols[0].bounds;
            for (int i = 1; i < cols.Length; i++) b.Encapsulate(cols[i].bounds);
            Vector3 min = b.min;
            Vector3 max = b.max;
            Vector3 c = b.center;
            return new[]
            {
                transform.InverseTransformPoint(new Vector3(min.x, min.y, min.z)),
                transform.InverseTransformPoint(new Vector3(max.x, min.y, min.z)),
                transform.InverseTransformPoint(new Vector3(min.x, min.y, max.z)),
                transform.InverseTransformPoint(new Vector3(max.x, min.y, max.z)),
                transform.InverseTransformPoint(new Vector3(c.x, min.y, c.z)),
            };
        }

        void FixedUpdate()
        {
            int count = floatPoints != null && floatPoints.Length > 0 ? floatPoints.Length : _localPoints.Length;
            int under = 0;
            float submerged = 0f;
            float g = -Physics.gravity.y;
            for (int i = 0; i < count; i++)
            {
                Vector3 p = floatPoints != null && floatPoints.Length > 0 ? floatPoints[i].position : transform.TransformPoint(_localPoints[i]);
                WaterVolume w = WaterVolume.At(p);
                if (w == null) continue;
                float disp = displacement, depth = depthBeforeSubmerged;
                if (useProfileSettings && w.profile != null)
                {
                    disp = w.profile.buoyancyDisplacement;
                    depth = w.profile.depthBeforeSubmerged;
                }
                float surface = w.HeightAt(p.x, p.z);
                float force = EnvironmentMath.BuoyancyForce(surface, p.y, depth, disp, _rb.mass, count, g);
                if (force > 0f)
                {
                    under++;
                    submerged += Mathf.Clamp01((surface - p.y) / Mathf.Max(1e-3f, depth));
                    _rb.AddForceAtPosition(Vector3.up * force, p, ForceMode.Force);
                }
            }
            InWater = under > 0;
            SubmergedFraction = count > 0 ? submerged / count : 0f;
            if (InWater) EnvironmentMath.Damping(_rb, waterDrag, waterAngularDrag);
            else EnvironmentMath.Damping(_rb, _airDrag, _airAngularDrag);
        }
    }
}
