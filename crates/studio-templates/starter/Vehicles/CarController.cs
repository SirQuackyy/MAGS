using System;
using Studio.Tweaks;
using UnityEngine;

namespace Game.Starter.Vehicles
{
    /// <summary>One wheel: its collider, optional visual mesh and position flags.</summary>
    [Serializable]
    public sealed class CarWheel
    {
        public WheelCollider collider;
        public Transform visual;
        public bool front;
        [NonSerialized] public float slip;
    }

    /// <summary>
    /// WheelCollider car driven by a <see cref="VehicleProfile"/>: engine torque curve, automatic
    /// gearbox, open/locked differential, speed-sensitive steering, brakes and handbrake, anti-roll
    /// bars, downforce, traction control (cuts torque on wheelspin) and stability control (damps
    /// unwanted yaw). Wheels are found among the child WheelColliders when the list is empty
    /// (names containing "F" / "Front" are front wheels).
    /// </summary>
    [AddComponentMenu("Game/Vehicles/Car Controller")]
    [RequireComponent(typeof(Rigidbody))]
    public sealed class CarController : MonoBehaviour
    {
        public VehicleProfile profile;
        public CarWheel[] wheels = new CarWheel[0];
        [Tooltip("Read VehicleInput (player / override) every frame.")]
        public bool playerControlled = true;
        [Tweakable(0f, 3f, 0.05f, "Car", Label = "Boost torque ×")] public float boostMultiplier = 1.3f;

        public int Gear { get; private set; } = 1;
        public float Rpm { get; private set; }
        public float SpeedKmh { get; private set; }
        public VehicleControls Controls;

        Rigidbody _rb;
        float _shiftTimer;

        void Awake()
        {
            _rb = GetComponent<Rigidbody>();
            if (wheels == null || wheels.Length == 0) wheels = FindWheels();
            ApplyProfile();
        }

        CarWheel[] FindWheels()
        {
            WheelCollider[] cols = GetComponentsInChildren<WheelCollider>();
            var list = new CarWheel[cols.Length];
            for (int i = 0; i < cols.Length; i++)
            {
                string n = cols[i].name.ToLowerInvariant();
                bool front = n.Contains("front") || n.StartsWith("f") || n.Contains("_f") || transform.InverseTransformPoint(cols[i].transform.position).z > 0f;
                list[i] = new CarWheel { collider = cols[i], front = front };
            }
            return list;
        }

        /// <summary>Push the profile's mass, centre of mass, suspension and grip to the Rigidbody and wheels.</summary>
        public void ApplyProfile()
        {
            if (profile == null || _rb == null) return;
            _rb.mass = profile.mass;
            _rb.centerOfMass = new Vector3(0f, profile.centerOfMassHeight, (profile.weightFront - 0.5f) * 2f);
            foreach (CarWheel w in wheels)
            {
                if (w?.collider == null) continue;
                WheelCollider c = w.collider;
                c.radius = profile.wheelRadius;
                c.suspensionDistance = profile.suspensionDistance;
                JointSpring s = c.suspensionSpring;
                s.spring = profile.spring;
                s.damper = profile.damper;
                c.suspensionSpring = s;
                WheelFrictionCurve fw = c.forwardFriction;
                fw.stiffness = profile.forwardGrip;
                c.forwardFriction = fw;
                WheelFrictionCurve sw = c.sidewaysFriction;
                sw.stiffness = profile.sidewaysGrip;
                c.sidewaysFriction = sw;
            }
        }

        bool Driven(CarWheel w)
        {
            switch (profile.drivetrain)
            {
                case Drivetrain.FrontWheel: return w.front;
                case Drivetrain.RearWheel: return !w.front;
                default: return true;
            }
        }

        void FixedUpdate()
        {
            if (profile == null) return;
            if (playerControlled) Controls = VehicleInput.Read();
            Vector3 vel = VehiclePhysics.Velocity(_rb);
            float forwardSpeed = Vector3.Dot(vel, transform.forward);
            SpeedKmh = vel.magnitude * 3.6f;

            // gearbox: rpm from the driven wheels
            float wheelRpm = 0f;
            int driven = 0;
            foreach (CarWheel w in wheels)
            {
                if (w?.collider != null && Driven(w))
                {
                    wheelRpm += Mathf.Abs(w.collider.rpm);
                    driven++;
                }
            }
            wheelRpm = driven > 0 ? wheelRpm / driven : 0f;
            bool reverse = Gear < 0;
            float ratio = reverse ? profile.reverseRatio : RatioOf(Gear);
            Rpm = Mathf.Max(profile.idleRpm, wheelRpm * ratio * profile.finalDrive);
            if (_shiftTimer > 0f) _shiftTimer -= Time.fixedDeltaTime;
            else if (!reverse && profile.gears != null && profile.gears.Length > 0)
            {
                if (Rpm >= profile.shiftUpRpm && Gear < profile.gears.Length) Shift(Gear + 1);
                else if (Rpm <= profile.shiftDownRpm && Gear > 1) Shift(Gear - 1);
            }

            // throttle / brake / reverse
            float throttle = Controls.throttle;
            float motor = 0f;
            float brake = 0f;
            if (throttle > 0.01f)
            {
                if (reverse && forwardSpeed < -0.5f) brake = profile.brakeTorque * throttle;
                else
                {
                    if (reverse) Gear = 1;
                    motor = throttle;
                }
            }
            else if (throttle < -0.01f)
            {
                if (forwardSpeed > 0.5f) brake = profile.brakeTorque * -throttle;
                else
                {
                    Gear = -1;
                    motor = -throttle;
                }
            }
            float torque = 0f;
            if (_shiftTimer <= 0f && Rpm < profile.maxRpm && motor > 0f)
            {
                torque = profile.TorqueAt(Rpm) * (Gear < 0 ? profile.reverseRatio : RatioOf(Gear)) * profile.finalDrive * 0.9f * motor;
                if (Controls.boost) torque *= boostMultiplier;
                if (Gear < 0) torque = -torque;
            }

            // differential: open splits evenly; locked favours the slower driven wheel
            float avgRpm = wheelRpm;
            float steerAngle = Mathf.Lerp(profile.maxSteerAngle, profile.highSpeedSteerAngle, Mathf.Clamp01(SpeedKmh / Mathf.Max(1f, profile.steerReferenceKmh))) * Controls.steer;
            foreach (CarWheel w in wheels)
            {
                if (w?.collider == null) continue;
                WheelCollider c = w.collider;
                float share = 0f;
                if (Driven(w) && driven > 0)
                {
                    share = 1f / driven;
                    if (profile.differential == Differential.Locked && avgRpm > 1f)
                        share *= Mathf.Clamp(avgRpm / Mathf.Max(1f, Mathf.Abs(c.rpm)), 0.5f, 1.5f);
                }
                float wheelTorque = torque * share;
                if (c.GetGroundHit(out WheelHit hit))
                {
                    w.slip = Mathf.Abs(hit.forwardSlip);
                    // traction control: cut torque on wheelspin
                    if (profile.tractionControl > 0f && w.slip > 0.4f) wheelTorque *= 1f - profile.tractionControl * Mathf.Clamp01((w.slip - 0.4f) * 2f);
                }
                c.motorTorque = wheelTorque;
                c.brakeTorque = brake + (Controls.handbrake && !w.front ? profile.handbrakeTorque : 0f);
                if (w.front) c.steerAngle = steerAngle;
                if (w.visual != null)
                {
                    c.GetWorldPose(out Vector3 pos, out Quaternion rot);
                    w.visual.SetPositionAndRotation(pos, rot);
                }
            }

            AntiRoll();
            // downforce and stability (yaw damping relative to what the steering asks for)
            _rb.AddForce(-transform.up * profile.downforce * vel.sqrMagnitude);
            if (profile.stabilityControl > 0f && SpeedKmh > 10f)
            {
                float wanted = steerAngle * Mathf.Deg2Rad * forwardSpeed / 3f;
                float yaw = Vector3.Dot(_rb.angularVelocity, transform.up);
                _rb.AddTorque(transform.up * (wanted - yaw) * profile.stabilityControl * profile.mass * 0.5f);
            }
        }

        float RatioOf(int gear)
        {
            if (profile.gears == null || profile.gears.Length == 0) return 1f;
            return profile.gears[Mathf.Clamp(gear - 1, 0, profile.gears.Length - 1)];
        }

        void Shift(int gear)
        {
            Gear = gear;
            _shiftTimer = profile.shiftTime;
        }

        /// <summary>Anti-roll: push the compressed side down and the extended side up, per axle.</summary>
        void AntiRoll()
        {
            if (profile.antiRoll <= 0f) return;
            for (int axle = 0; axle < 2; axle++)
            {
                CarWheel left = null, right = null;
                foreach (CarWheel w in wheels)
                {
                    if (w?.collider == null || w.front != (axle == 0)) continue;
                    float x = transform.InverseTransformPoint(w.collider.transform.position).x;
                    if (x < 0f) left = w;
                    else right = w;
                }
                if (left == null || right == null) continue;
                float travelL = Travel(left.collider, out bool groundedL);
                float travelR = Travel(right.collider, out bool groundedR);
                float force = (travelL - travelR) * profile.antiRoll;
                if (groundedL) _rb.AddForceAtPosition(left.collider.transform.up * -force, left.collider.transform.position);
                if (groundedR) _rb.AddForceAtPosition(right.collider.transform.up * force, right.collider.transform.position);
            }
        }

        static float Travel(WheelCollider c, out bool grounded)
        {
            grounded = c.GetGroundHit(out WheelHit hit);
            if (!grounded || c.suspensionDistance <= 0f) return 1f;
            return (-c.transform.InverseTransformPoint(hit.point).y - c.radius) / c.suspensionDistance;
        }
    }
}
