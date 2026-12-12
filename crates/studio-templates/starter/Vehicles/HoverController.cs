using UnityEngine;

namespace Game.Starter.Vehicles
{
    /// <summary>
    /// Hover craft: four spring raycasts hold it at <c>hoverHeight</c> (spring + damper per corner),
    /// thrust pushes along the nose, turn torque steers and side grip kills sideways sliding.
    /// Air drag follows the profile (<c>½·ρ·CdA·v²</c>), matching the studio's estimate.
    /// </summary>
    [AddComponentMenu("Game/Vehicles/Hover Controller")]
    [RequireComponent(typeof(Rigidbody))]
    public sealed class HoverController : MonoBehaviour
    {
        public VehicleProfile profile;
        public bool playerControlled = true;
        [Tooltip("Half-size of the four hover points (x = half width, z = half length).")]
        public Vector2 halfSize = new Vector2(1f, 1.8f);
        public LayerMask groundMask = ~0;

        public VehicleControls Controls;
        public float SpeedKmh { get; private set; }
        public bool Grounded { get; private set; }

        Rigidbody _rb;

        void Awake()
        {
            _rb = GetComponent<Rigidbody>();
            if (profile != null) _rb.mass = profile.mass;
            VehiclePhysics.Damping(_rb, 0.05f, 2f);
        }

        void FixedUpdate()
        {
            if (profile == null) return;
            if (playerControlled) Controls = VehicleInput.Read();
            Vector3[] corners =
            {
                new Vector3(-halfSize.x, 0f, -halfSize.y),
                new Vector3(halfSize.x, 0f, -halfSize.y),
                new Vector3(-halfSize.x, 0f, halfSize.y),
                new Vector3(halfSize.x, 0f, halfSize.y),
            };
            int hits = 0;
            float reach = profile.hoverHeight * 2f;
            foreach (Vector3 local in corners)
            {
                Vector3 p = transform.TransformPoint(local);
                if (!Physics.Raycast(p, -transform.up, out RaycastHit hit, reach, groundMask, QueryTriggerInteraction.Ignore)) continue;
                if (hit.rigidbody == _rb) continue;
                hits++;
                float compression = profile.hoverHeight - hit.distance;
                float pointVel = Vector3.Dot(_rb.GetPointVelocity(p), transform.up);
                float accel = compression * profile.hoverSpring - pointVel * profile.hoverDamper;
                _rb.AddForceAtPosition(transform.up * accel * profile.mass / corners.Length, p);
            }
            Grounded = hits > 0;
            Vector3 vel = VehiclePhysics.Velocity(_rb);
            SpeedKmh = vel.magnitude * 3.6f;
            _rb.AddForce(-vel.normalized * VehiclePhysics.AirDrag(profile.dragArea, vel.magnitude));
            if (!Grounded) return;
            _rb.AddForce(Vector3.ProjectOnPlane(transform.forward, Vector3.up).normalized * profile.hoverThrust * Controls.throttle);
            _rb.AddTorque(transform.up * profile.hoverTurn * Controls.steer);
            float side = Vector3.Dot(vel, transform.right);
            _rb.AddForce(-transform.right * side * profile.hoverGrip * profile.mass);
        }
    }
}
