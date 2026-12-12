using System.Collections.Generic;
using Studio.Tweaks;
using UnityEngine;

namespace Game.Starter.Environment
{
    /// <summary>
    /// A rectangular body of water centred on this transform (surface at its Y). Its waves match
    /// the generated water shader (<c>Studio/Environment/Water</c>); <see cref="SampleHeight"/> is
    /// what buoyant bodies, boats and the underwater effect read. Wave values are taken from the
    /// material when one is assigned.
    /// </summary>
    [AddComponentMenu("Game/Environment/Water Volume")]
    public sealed class WaterVolume : MonoBehaviour
    {
        [Tooltip("Surface size in metres (x, z).")]
        public Vector2 size = new Vector2(200f, 200f);
        [Tweakable(0f, 1f, 0.01f, "Water", Label = "Wave height")] public float waveHeight = 0.08f;
        [Tweakable(0.05f, 10f, 0.05f, "Water", Label = "Wave scale")] public float waveScale = 1f;
        [Tweakable(0f, 5f, 0.05f, "Water", Label = "Wave speed")] public float waveSpeed = 1f;
        [Tooltip("When set, wave values are read from this material (_WaveHeight, _WaveScale, _WaveSpeed).")]
        public Material material;
        public EnvironmentProfile profile;

        static readonly List<WaterVolume> s_all = new List<WaterVolume>();

        void OnEnable()
        {
            if (!s_all.Contains(this)) s_all.Add(this);
            SyncFromMaterial();
        }

        void OnDisable()
        {
            s_all.Remove(this);
        }

        public void SyncFromMaterial()
        {
            if (material == null) return;
            if (material.HasProperty("_WaveHeight")) waveHeight = material.GetFloat("_WaveHeight");
            if (material.HasProperty("_WaveScale")) waveScale = material.GetFloat("_WaveScale");
            if (material.HasProperty("_WaveSpeed")) waveSpeed = material.GetFloat("_WaveSpeed");
        }

        /// <summary>World Y of the surface at (x, z) now.</summary>
        public float HeightAt(float x, float z)
        {
            return EnvironmentMath.WaterHeight(transform.position.y, x, z, Time.timeSinceLevelLoad, waveHeight, waveScale, waveSpeed);
        }

        /// <summary>True when (x, z) is over this water.</summary>
        public bool Covers(Vector3 p)
        {
            Vector3 c = transform.position;
            return Mathf.Abs(p.x - c.x) <= size.x * 0.5f && Mathf.Abs(p.z - c.z) <= size.y * 0.5f;
        }

        /// <summary>Surface height under <paramref name="position"/> from the first water volume covering it.</summary>
        public static bool SampleHeight(Vector3 position, out float height)
        {
            foreach (WaterVolume w in s_all)
            {
                if (w != null && w.isActiveAndEnabled && w.Covers(position))
                {
                    height = w.HeightAt(position.x, position.z);
                    return true;
                }
            }
            height = 0f;
            return false;
        }

        /// <summary>The water volume covering <paramref name="position"/>, or null.</summary>
        public static WaterVolume At(Vector3 position)
        {
            foreach (WaterVolume w in s_all)
            {
                if (w != null && w.isActiveAndEnabled && w.Covers(position)) return w;
            }
            return null;
        }

        void OnDrawGizmosSelected()
        {
            Gizmos.color = new Color(0.2f, 0.7f, 1f, 0.6f);
            Gizmos.DrawWireCube(transform.position, new Vector3(size.x, 0.01f, size.y));
        }
    }
}
