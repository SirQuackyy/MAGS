using UnityEngine;

namespace Game.Starter.Environment
{
    /// <summary>One evaluated moment of the day (colours are sRGB like the profile's keys).</summary>
    public struct DaySample
    {
        public Color sunColor;
        public float sunIntensity;
        public Color ambientSky;
        public Color ambientEquator;
        public Color ambientGround;
        public Color fogColor;
        public float fogDensity;
        public float skyExposure;
        public Color skyTint;
    }

    /// <summary>
    /// The environment kit's formulas. GameDev Agent Studio implements exactly the same maths
    /// (studio-core <c>environment.rs</c>) for its previews, so what the Environment tab shows is
    /// what the game does.
    /// </summary>
    public static class EnvironmentMath
    {
        /// <summary>Hour wrapped into 0..24.</summary>
        public static float WrapHour(float hour)
        {
            float w = hour % 24f;
            if (w < 0f) w += 24f;
            return w >= 24f ? 0f : w;
        }

        /// <summary>
        /// Sun elevation and azimuth (degrees; azimuth clockwise from north) for an hour at a
        /// latitude and declination (season).
        /// </summary>
        public static void SunAngles(float hour, float latitude, float declination, out float elevation, out float azimuth)
        {
            float phi = latitude * Mathf.Deg2Rad;
            float dec = declination * Mathf.Deg2Rad;
            float h = (WrapHour(hour) - 12f) * 15f * Mathf.Deg2Rad;
            float sinEl = Mathf.Clamp(Mathf.Sin(phi) * Mathf.Sin(dec) + Mathf.Cos(phi) * Mathf.Cos(dec) * Mathf.Cos(h), -1f, 1f);
            elevation = Mathf.Asin(sinEl) * Mathf.Rad2Deg;
            float a = Mathf.Atan2(Mathf.Sin(h), Mathf.Cos(h) * Mathf.Sin(phi) - Mathf.Tan(dec) * Mathf.Cos(phi)) * Mathf.Rad2Deg + 180f;
            azimuth = Mathf.Repeat(a, 360f);
        }

        /// <summary>Euler angles of the directional light (it points away from the sun).</summary>
        public static Vector3 SunLightEuler(float hour, float latitude, float declination, float northOffset)
        {
            SunAngles(hour, latitude, declination, out float el, out float az);
            return new Vector3(el, Mathf.Repeat(az + 180f + northOffset, 360f), 0f);
        }

        /// <summary>The day at <paramref name="hour"/>: linear between neighbouring keys, wrapping at midnight. Keys must be sorted by hour.</summary>
        public static DaySample EvaluateDay(DayKey[] keys, float hour)
        {
            if (keys == null || keys.Length == 0) return default;
            if (keys.Length == 1) return keys[0].ToSample();
            float h = WrapHour(hour);
            int next = -1;
            for (int i = 0; i < keys.Length; i++)
            {
                if (keys[i].hour > h)
                {
                    next = i;
                    break;
                }
            }
            DayKey a, b;
            if (next <= 0)
            {
                a = keys[keys.Length - 1];
                b = keys[0];
            }
            else
            {
                a = keys[next - 1];
                b = keys[next];
            }
            float span = Mathf.Repeat(b.hour - a.hour, 24f);
            float into = Mathf.Repeat(h - a.hour, 24f);
            float t = span <= 1e-6f ? 0f : Mathf.Clamp01(into / span);
            return Lerp(a.ToSample(), b.ToSample(), t);
        }

        public static DaySample Lerp(DaySample a, DaySample b, float t)
        {
            return new DaySample
            {
                sunColor = Color.Lerp(a.sunColor, b.sunColor, t),
                sunIntensity = Mathf.Lerp(a.sunIntensity, b.sunIntensity, t),
                ambientSky = Color.Lerp(a.ambientSky, b.ambientSky, t),
                ambientEquator = Color.Lerp(a.ambientEquator, b.ambientEquator, t),
                ambientGround = Color.Lerp(a.ambientGround, b.ambientGround, t),
                fogColor = Color.Lerp(a.fogColor, b.fogColor, t),
                fogDensity = Mathf.Lerp(a.fogDensity, b.fogDensity, t),
                skyExposure = Mathf.Lerp(a.skyExposure, b.skyExposure, t),
                skyTint = Color.Lerp(a.skyTint, b.skyTint, t),
            };
        }

        /// <summary>Name of the phase active at <paramref name="hour"/> (latest start at or before it, wrapping); null without phases.</summary>
        public static string PhaseAt(DayPhase[] phases, float hour)
        {
            if (phases == null || phases.Length == 0) return null;
            float h = WrapHour(hour);
            DayPhase best = null;
            DayPhase last = null;
            foreach (DayPhase p in phases)
            {
                if (p == null) continue;
                if (last == null || p.startHour > last.startHour) last = p;
                if (p.startHour <= h && (best == null || p.startHour > best.startHour)) best = p;
            }
            return (best ?? last)?.name;
        }

        /// <summary>True when the clock passed <paramref name="target"/> going from <paramref name="previous"/> to <paramref name="current"/> (handles midnight).</summary>
        public static bool Crossed(float previous, float current, float target)
        {
            previous = WrapHour(previous);
            current = WrapHour(current);
            target = WrapHour(target);
            if (Mathf.Approximately(previous, current)) return false;
            if (previous < current) return target > previous && target <= current;
            return target > previous || target <= current;
        }

        /// <summary>Weather blend progress: smoothstep of elapsed / seconds (1 when seconds is 0).</summary>
        public static float BlendFactor(float elapsed, float seconds)
        {
            if (seconds <= 0f) return 1f;
            float t = Mathf.Clamp01(elapsed / seconds);
            return t * t * (3f - 2f * t);
        }

        /// <summary>Water surface height — the same vertex waves as the generated water shader.</summary>
        public static float WaterHeight(float level, float x, float z, float time, float height, float scale, float speed)
        {
            return level + Mathf.Sin((x + z) * scale + time * speed) * height;
        }

        /// <summary>
        /// Upward force of one float point: proportional to how far it is under the surface (full
        /// at <paramref name="depthBeforeSubmerged"/>); with displacement 1 the points of a fully
        /// submerged body exactly cancel gravity.
        /// </summary>
        public static float BuoyancyForce(float waterY, float pointY, float depthBeforeSubmerged, float displacement, float mass, int points, float gravity)
        {
            if (pointY >= waterY || points <= 0) return 0f;
            float submerged = Mathf.Clamp01((waterY - pointY) / Mathf.Max(1e-3f, depthBeforeSubmerged));
            return submerged * displacement * mass * gravity / points;
        }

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

        public static void ReadDamping(Rigidbody rb, out float linear, out float angular)
        {
#if UNITY_6000_0_OR_NEWER
            linear = rb.linearDamping;
            angular = rb.angularDamping;
#else
            linear = rb.drag;
            angular = rb.angularDrag;
#endif
        }
    }
}
