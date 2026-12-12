using System;
using Studio.Tweaks;
using UnityEngine;

namespace Game.Starter.Vehicles
{
    public enum VehicleKind
    {
        Car,
        Boat,
        Hover,
    }

    public enum Drivetrain
    {
        FrontWheel,
        RearWheel,
        AllWheel,
    }

    public enum Differential
    {
        /// <summary>Torque split evenly between the driven wheels.</summary>
        Open,
        /// <summary>The slower driven wheel gets more torque (wheels tend to turn together — drifting, karts).</summary>
        Locked,
    }

    /// <summary>
    /// Tuning of one vehicle (car, boat or hover craft) for the <c>vehicles</c> starter kit. Written by
    /// GameDev Agent Studio's Vehicles tab (<c>vehicle_profile_apply</c>) from
    /// <c>Design/vehicles/&lt;name&gt;.toml</c>; every number is [Tweakable] so you can tune it live in
    /// the Tweak panel while driving. The studio estimates top speed and 0–100 km/h from the same
    /// values (studio-core <c>vehicles.rs</c>).
    /// </summary>
    [CreateAssetMenu(menuName = "Game/Vehicle Profile", fileName = "VehicleProfile")]
    public sealed class VehicleProfile : ScriptableObject
    {
        public VehicleKind kind = VehicleKind.Car;
        public Drivetrain drivetrain = Drivetrain.RearWheel;
        public Differential differential = Differential.Open;
        [Tooltip("Torque curve: x = rpm / redline (0..1), y = share of peak torque (0..1).")]
        public Vector2[] torqueCurve = { new Vector2(0f, 0.55f), new Vector2(0.3f, 0.85f), new Vector2(0.6f, 1f), new Vector2(0.85f, 0.92f), new Vector2(1f, 0.75f) };
        [Tooltip("Forward gear ratios, first gear first.")]
        public float[] gears = { 3.4f, 2.2f, 1.6f, 1.25f, 1f, 0.83f };

        [Header("Body")]
        [Tweakable(50f, 40000f, 10f, "Body", Label = "Mass (kg)")] public float mass = 1350f;
        [Tweakable(-1.5f, 1.5f, 0.05f, "Body", Label = "Centre of mass height (offset) (m)")] public float centerOfMassHeight = -0.3f;
        [Tweakable(0.2f, 0.8f, 0.01f, "Body", Label = "Weight on front axle")] public float weightFront = 0.54f;
        [Tweakable(0.1f, 12f, 0.01f, "Body", Label = "Air drag (Cd·A) (m²)")] public float dragArea = 0.62f;
        [Tweakable(0f, 20f, 0.1f, "Body", Label = "Downforce (N/(m/s)²)")] public float downforce = 0.8f;
        [Tweakable(0f, 0.1f, 0.001f, "Body", Label = "Rolling resistance")] public float rollingResistance = 0.015f;
        [Header("Engine")]
        [Tweakable(5f, 4000f, 5f, "Engine", Label = "Peak torque (N·m)")] public float maxTorque = 330f;
        [Tweakable(1000f, 20000f, 100f, "Engine", Label = "Redline (rpm)")] public float maxRpm = 6800f;
        [Tweakable(300f, 5000f, 50f, "Engine", Label = "Idle (rpm)")] public float idleRpm = 900f;
        [Header("Gearbox")]
        [Tweakable(1f, 12f, 0.05f, "Gearbox", Label = "Final drive")] public float finalDrive = 3.9f;
        [Tweakable(0.5f, 8f, 0.05f, "Gearbox", Label = "Reverse ratio")] public float reverseRatio = 3.2f;
        [Tweakable(800f, 20000f, 100f, "Gearbox", Label = "Shift up at (rpm)")] public float shiftUpRpm = 6400f;
        [Tweakable(300f, 15000f, 100f, "Gearbox", Label = "Shift down at (rpm)")] public float shiftDownRpm = 3000f;
        [Tweakable(0f, 1.5f, 0.05f, "Gearbox", Label = "Shift time (s)")] public float shiftTime = 0.25f;
        [Header("Wheels")]
        [Tweakable(0.1f, 1.2f, 0.01f, "Wheels", Label = "Wheel radius (m)")] public float wheelRadius = 0.33f;
        [Tweakable(0.02f, 1f, 0.01f, "Wheels", Label = "Suspension travel (m)")] public float suspensionDistance = 0.2f;
        [Tweakable(1000f, 400000f, 500f, "Wheels", Label = "Spring (N/m)")] public float spring = 35000f;
        [Tweakable(100f, 50000f, 100f, "Wheels", Label = "Damper (N·s/m)")] public float damper = 4500f;
        [Tweakable(0.2f, 3f, 0.05f, "Wheels", Label = "Forward grip")] public float forwardGrip = 1f;
        [Tweakable(0.2f, 3f, 0.05f, "Wheels", Label = "Sideways grip")] public float sidewaysGrip = 1f;
        [Header("Handling")]
        [Tweakable(5f, 60f, 1f, "Handling", Label = "Steering lock (°)")] public float maxSteerAngle = 30f;
        [Tweakable(1f, 60f, 1f, "Handling", Label = "Steering at speed (°)")] public float highSpeedSteerAngle = 10f;
        [Tweakable(10f, 400f, 5f, "Handling", Label = "…reached at (km/h)")] public float steerReferenceKmh = 120f;
        [Tweakable(100f, 40000f, 100f, "Handling", Label = "Brake torque (N·m)")] public float brakeTorque = 3000f;
        [Tweakable(0f, 40000f, 100f, "Handling", Label = "Handbrake torque (N·m)")] public float handbrakeTorque = 4000f;
        [Tweakable(0f, 60000f, 250f, "Handling", Label = "Anti-roll bars (N)")] public float antiRoll = 5000f;
        [Header("Assists")]
        [Tweakable(0f, 1f, 0.05f, "Assists", Label = "Traction control")] public float tractionControl = 0.2f;
        [Tweakable(0f, 1f, 0.05f, "Assists", Label = "Stability control")] public float stabilityControl = 0.2f;
        [Header("Boat")]
        [Tweakable(100f, 200000f, 100f, "Boat", Label = "Thrust (N)")] public float thrust = 8000f;
        [Tweakable(0f, 100000f, 100f, "Boat", Label = "Reverse thrust (N)")] public float reverseThrust = 3000f;
        [Tweakable(100f, 200000f, 100f, "Boat", Label = "Rudder torque (N·m)")] public float rudderTorque = 4000f;
        [Tweakable(1f, 2000f, 1f, "Boat", Label = "Water drag (N/(m/s)²)")] public float waterDrag = 40f;
        [Header("Hover")]
        [Tweakable(0.2f, 6f, 0.05f, "Hover", Label = "Hover height (m)")] public float hoverHeight = 1.2f;
        [Tweakable(5f, 400f, 1f, "Hover", Label = "Hover spring (m/s² per m)")] public float hoverSpring = 60f;
        [Tweakable(0f, 60f, 0.5f, "Hover", Label = "Hover damper")] public float hoverDamper = 8f;
        [Tweakable(100f, 200000f, 100f, "Hover", Label = "Hover thrust (N)")] public float hoverThrust = 6500f;
        [Tweakable(10f, 100000f, 10f, "Hover", Label = "Turn torque (N·m)")] public float hoverTurn = 1800f;
        [Tweakable(0f, 10f, 0.1f, "Hover", Label = "Side grip")] public float hoverGrip = 2.5f;

        /// <summary>Torque (N·m) at an engine rpm from the curve.</summary>
        public float TorqueAt(float rpm)
        {
            float x = Mathf.Clamp01(rpm / Mathf.Max(1f, maxRpm));
            return maxTorque * Curve(x);
        }

        float Curve(float x)
        {
            if (torqueCurve == null || torqueCurve.Length == 0) return 1f;
            if (torqueCurve.Length == 1 || x <= torqueCurve[0].x) return torqueCurve[0].y;
            for (int i = 1; i < torqueCurve.Length; i++)
            {
                Vector2 a = torqueCurve[i - 1];
                Vector2 b = torqueCurve[i];
                if (x <= b.x)
                {
                    float span = b.x - a.x;
                    return span <= 1e-6f ? b.y : a.y + (b.y - a.y) * (x - a.x) / span;
                }
            }
            return torqueCurve[torqueCurve.Length - 1].y;
        }

        /// <summary>Share of the weight on the driven wheels (traction limit).</summary>
        public float DrivenShare
        {
            get
            {
                switch (drivetrain)
                {
                    case Drivetrain.FrontWheel: return weightFront;
                    case Drivetrain.RearWheel: return 1f - weightFront;
                    default: return 1f;
                }
            }
        }
    }
}
