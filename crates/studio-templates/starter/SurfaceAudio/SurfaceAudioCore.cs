using System.Collections.Generic;
using UnityEngine;
using UnityEngine.Audio;

namespace Game.Starter.SurfaceAudio
{
    /// <summary>
    /// Picks a variation index that is never the same twice in a row (xorshift32 — the studio's
    /// Rust mirror uses the identical algorithm and mapping, so sequences match per seed).
    /// </summary>
    public sealed class NoRepeatPicker
    {
        uint _state;
        int _last = -1;

        public NoRepeatPicker(uint seed)
        {
            _state = seed == 0 ? 0x9E3779B9u : seed;
        }

        uint Next()
        {
            uint x = _state;
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            _state = x;
            return x;
        }

        public int Pick(int n)
        {
            if (n <= 0) return 0;
            if (n == 1)
            {
                _last = 0;
                return 0;
            }
            int i;
            if (_last >= 0 && _last < n)
            {
                int r = (int)(Next() % (uint)(n - 1));
                i = r >= _last ? r + 1 : r;
            }
            else
            {
                i = (int)(Next() % (uint)n);
            }
            _last = i;
            return i;
        }
    }

    /// <summary>Runtime curves (mirrored and unit-tested in the studio).</summary>
    public static class SurfaceAudioCurves
    {
        /// <summary>Footstep volume multiplier at a horizontal speed (m/s).</summary>
        public static float FootstepVolume(float speed, SurfaceAudioSettings s)
        {
            float lo = s.footstepVolume != null && s.footstepVolume.Length > 0 ? s.footstepVolume[0] : 0.45f;
            float hi = s.footstepVolume != null && s.footstepVolume.Length > 1 ? s.footstepVolume[1] : 1f;
            if (speed <= 0f) return 0f;
            if (speed < s.walkSpeed) return lo * Mathf.Clamp(speed / s.walkSpeed, 0.3f, 1f);
            float t = Mathf.Clamp01((speed - s.walkSpeed) / Mathf.Max(0.001f, s.runSpeed - s.walkSpeed));
            return lo + (hi - lo) * t;
        }

        /// <summary>Volume / pitch / heavy for a relative collision speed; false when too slow to hear.</summary>
        public static bool ImpactResponse(float relSpeed, SurfaceAudioSettings s, out float volume, out float pitch, out bool heavy)
        {
            volume = 0f;
            pitch = 1f;
            heavy = false;
            if (float.IsNaN(relSpeed) || float.IsInfinity(relSpeed) || relSpeed < s.impactMinSpeed) return false;
            float t = Mathf.Clamp01((relSpeed - s.impactMinSpeed) / Mathf.Max(0.001f, s.impactMaxSpeed - s.impactMinSpeed));
            volume = Mathf.Clamp(Mathf.Sqrt(t), 0.05f, 1f);
            pitch = 1.06f - 0.12f * t;
            heavy = relSpeed >= s.impactHeavySpeed;
            return true;
        }

        public static float RandomIn(float[] range, float fallback)
        {
            if (range == null || range.Length == 0) return fallback;
            if (range.Length == 1) return range[0];
            return Random.Range(range[0], range[1]);
        }
    }

    /// <summary>Which surface a collider / contact point belongs to.</summary>
    public static class SurfaceDetector
    {
        /// <summary>SurfaceType component → physics material → dominant terrain layer → tag → default.</summary>
        public static SurfaceDefinition Detect(SurfaceAudioMap map, Collider col, Vector3 point)
        {
            if (map == null) return null;
            if (col == null) return map.DefaultSurface;
            SurfaceType explicitType = col.GetComponentInParent<SurfaceType>();
            if (explicitType != null)
            {
                SurfaceDefinition s = map.Find(explicitType.surfaceId);
                if (s != null) return s;
            }
            var material = col.sharedMaterial;
            if (material != null)
            {
                SurfaceDefinition s = map.MatchPhysicsMaterial(material.name);
                if (s != null) return s;
            }
            if (col is TerrainCollider)
            {
                Terrain terrain = col.GetComponent<Terrain>();
                string layer = DominantLayer(terrain, point);
                SurfaceDefinition s = map.MatchTerrainLayer(layer);
                if (s != null) return s;
            }
            SurfaceDefinition byTag = map.MatchTag(col.gameObject.tag);
            return byTag ?? map.DefaultSurface;
        }

        /// <summary>Name of the terrain layer with the highest weight at a world position.</summary>
        public static string DominantLayer(Terrain terrain, Vector3 worldPos)
        {
            if (terrain == null || terrain.terrainData == null) return null;
            TerrainData td = terrain.terrainData;
            TerrainLayer[] layers = td.terrainLayers;
            if (layers == null || layers.Length == 0) return null;
            Vector3 local = worldPos - terrain.transform.position;
            int x = Mathf.Clamp(Mathf.RoundToInt(local.x / td.size.x * (td.alphamapWidth - 1)), 0, td.alphamapWidth - 1);
            int z = Mathf.Clamp(Mathf.RoundToInt(local.z / td.size.z * (td.alphamapHeight - 1)), 0, td.alphamapHeight - 1);
            float[,,] w = td.GetAlphamaps(x, z, 1, 1);
            int best = 0;
            for (int i = 1; i < w.GetLength(2); i++)
            {
                if (w[0, 0, i] > w[0, 0, best]) best = i;
            }
            return best < layers.Length && layers[best] != null ? layers[best].name : null;
        }
    }

    /// <summary>Pooled one-shot voices with a global limit (oldest voice is stolen).</summary>
    public static class SurfaceAudioVoices
    {
        /// <summary>Optional mixer group for every surface sound (e.g. SFX).</summary>
        public static AudioMixerGroup Output;
        static readonly List<AudioSource> Pool = new List<AudioSource>();
        static readonly List<float> Started = new List<float>();
        static GameObject _host;

        public static AudioSource Play(AudioClip clip, Vector3 position, float volume, float pitch, int maxVoices)
        {
            if (clip == null || volume <= 0f) return null;
            if (_host == null)
            {
                _host = new GameObject("SurfaceAudioVoices");
                Object.DontDestroyOnLoad(_host);
                Pool.Clear();
                Started.Clear();
            }
            int limit = Mathf.Clamp(maxVoices, 1, 64);
            int pick = -1;
            for (int i = 0; i < Pool.Count; i++)
            {
                if (Pool[i] != null && !Pool[i].isPlaying)
                {
                    pick = i;
                    break;
                }
            }
            if (pick < 0 && Pool.Count < limit)
            {
                var go = new GameObject("Voice" + Pool.Count);
                go.transform.SetParent(_host.transform, false);
                var src = go.AddComponent<AudioSource>();
                src.playOnAwake = false;
                src.spatialBlend = 1f;
                src.rolloffMode = AudioRolloffMode.Linear;
                src.maxDistance = 30f;
                Pool.Add(src);
                Started.Add(0f);
                pick = Pool.Count - 1;
            }
            if (pick < 0)
            {
                pick = 0;
                for (int i = 1; i < Started.Count; i++)
                {
                    if (Started[i] < Started[pick]) pick = i;
                }
            }
            AudioSource s = Pool[pick];
            s.outputAudioMixerGroup = Output;
            s.transform.position = position;
            s.clip = clip;
            s.volume = Mathf.Clamp01(volume);
            s.pitch = pitch;
            s.Play();
            Started[pick] = Time.unscaledTime;
            return s;
        }
    }
}
