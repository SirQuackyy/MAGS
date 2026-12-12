using System;
using System.Reflection;
using UnityEngine;

namespace Game.Starter.Vehicles
{
    /// <summary>
    /// Driving input on top of the core kit's StarterInput (Input System or legacy, keyboard and
    /// gamepad): Move.y = throttle / brake, Move.x = steering, Jump = handbrake, Sprint = boost.
    /// Set <see cref="Override"/> from AI drivers or replays.
    /// </summary>
    public struct VehicleControls
    {
        public float throttle;
        public float steer;
        public bool handbrake;
        public bool boost;
    }

    public static class VehicleInput
    {
        /// <summary>When set, controllers read this instead of the player's input.</summary>
        public static Func<VehicleControls> Override;

        public static VehicleControls Read()
        {
            if (Override != null) return Override();
            Vector2 move = StarterInput.Move;
            return new VehicleControls
            {
                throttle = move.y,
                steer = move.x,
                handbrake = StarterInput.JumpHeld,
                boost = StarterInput.SprintHeld,
            };
        }
    }

    /// <summary>Rigidbody helpers that compile on Unity 2022.3 and Unity 6 (velocity / damping renames).</summary>
    public static class VehiclePhysics
    {
        public static Vector3 Velocity(Rigidbody rb)
        {
#if UNITY_6000_0_OR_NEWER
            return rb.linearVelocity;
#else
            return rb.velocity;
#endif
        }

        public static void Damping(Rigidbody rb, float linear, float angular)
        {
#if UNITY_6000_0_OR_NEWER
            rb.linearDamping = linear;
            rb.angularDamping = angular;
#else
            rb.drag = linear;
            rb.angularDrag = angular;
#endif
        }

        /// <summary>Aerodynamic drag force (N) for a speed: ½·ρ·CdA·v².</summary>
        public static float AirDrag(float dragArea, float speed)
        {
            return 0.5f * 1.225f * dragArea * speed * speed;
        }

        static MethodInfo s_sampleWater;
        static bool s_lookedUp;

        /// <summary>
        /// Water surface height from the environment kit's WaterVolume when it is installed
        /// (found by name — no assembly dependency), else false.
        /// </summary>
        public static bool SampleWater(Vector3 position, out float height)
        {
            height = 0f;
            if (!s_lookedUp)
            {
                s_lookedUp = true;
                foreach (Assembly a in AppDomain.CurrentDomain.GetAssemblies())
                {
                    Type t = a.GetType("Game.Starter.Environment.WaterVolume", false);
                    if (t == null) continue;
                    s_sampleWater = t.GetMethod("SampleHeight", BindingFlags.Public | BindingFlags.Static);
                    break;
                }
            }
            if (s_sampleWater == null) return false;
            object[] args = { position, 0f };
            bool ok = (bool)s_sampleWater.Invoke(null, args);
            height = (float)args[1];
            return ok;
        }
    }
}
