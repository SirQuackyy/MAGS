using Studio.Tweaks;
using UnityEngine;

namespace Game.Starter.Vehicles
{
    /// <summary>
    /// Boat: floats on the environment kit's water (WaterVolume, found by name) or on a flat plane at
    /// <see cref="fallbackWaterLevel"/>, with float points at the hull corners, propeller thrust at
    /// the stern and a rudder whose torque grows with speed. Water drag follows the profile
    /// (<c>waterDrag · v²</c>), so the studio's top-speed estimate holds.
    /// </summary>
    [AddComponentMenu("Game/Vehicles/Boat Controller")]
    [RequireComponent(typeof(Rigidbody))]
    public sealed class BoatController : MonoBehaviour
    {
        public VehicleProfile profile;
        public bool playerControlled = true;
        [Tooltip("Used when no WaterVolume covers the boat.")]
        public float fallbackWaterLevel;
        [Tooltip("Hull half-size for the four float points (x = half width, z = half length).")]
        public Vector2 hullHalfSize = new Vector2(1f, 2.5f);
        [Tweakable(0.1f, 10f, 0.1f, "Boat", Label = "Buoyancy")] public float buoyancy = 2.5f;
        [Tweakable(0.05f, 3f, 0.05f, "Boat", Label = "Depth before submerged")] public float depthBeforeSubmerged = 0.5f;
        [Tweakable(0f, 20f, 0.1f, "Boat", Label = "Sideways drag")] public float sidewaysDrag = 3f;

        public VehicleControls Controls;
        public float SpeedKmh { get; private set; }

        Rigidbody _rb;

        void Awake()
        {
            _rb = GetComponent<Rigidbody>();
            if (profile != null) _rb.mass = profile.mass;
            VehiclePhysics.Damping(_rb, 0.05f, 1.5f);
        }

        float SurfaceAt(Vector3 p)
        {
            return VehiclePhysics.SampleWater(p, out float h) ? h : fallbackWaterLevel;
        }

        void FixedUpdate()
        {
            if (profile == null) return;
            if (playerControlled) Controls = VehicleInput.Read();
            float g = -Physics.gravity.y;
            Vector3[] corners =
            {
                new Vector3(-hullHalfSize.x, 0f, -hullHalfSize.y),
                new Vector3(hullHalfSize.x, 0f, -hullHalfSize.y),
                new Vector3(-hullHalfSize.x, 0f, hullHalfSize.y),
                new Vector3(hullHalfSize.x, 0f, hullHalfSize.y),
            };
            int wet = 0;
            foreach (Vector3 local in corners)
            {
                Vector3 p = transform.TransformPoint(local);
                float surface = SurfaceAt(p);
                if (p.y >= surface) continue;
                wet++;
                float sub = Mathf.Clamp01((surface - p.y) / Mathf.Max(1e-3f, depthBeforeSubmerged));
                _rb.AddForceAtPosition(Vector3.up * sub * buoyancy * profile.mass * g / corners.Length, p);
            }
            Vector3 vel = VehiclePhysics.Velocity(_rb);
            SpeedKmh = vel.magnitude * 3.6f;
            if (wet == 0) return;
            float forward = Vector3.Dot(vel, transform.forward);
            float side = Vector3.Dot(vel, transform.right);
            float thrust = Controls.throttle >= 0f ? profile.thrust * Controls.throttle : profile.reverseThrust * Controls.throttle;
            Vector3 stern = transform.TransformPoint(new Vector3(0f, -0.3f, -hullHalfSize.y));
            _rb.AddForceAtPosition(transform.forward * thrust, stern);
            _rb.AddForce(-transform.forward * Mathf.Sign(forward) * profile.waterDrag * forward * forward);
            _rb.AddForce(-transform.right * side * sidewaysDrag * profile.mass * 0.1f);
            float rudder = profile.rudderTorque * Controls.steer * Mathf.Clamp(forward / 5f, -1f, 1f);
            _rb.AddTorque(transform.up * rudder);
        }
    }
}
