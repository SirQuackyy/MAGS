using System;
using System.Collections.Generic;
using UnityEngine;

namespace Game.Starter.SurfaceAudio
{
    /// <summary>Event kinds a surface can have clips for (the studio's Design/audio/surfaces.toml).</summary>
    public static class SurfaceEvents
    {
        public const string Footstep = "footstep";
        public const string Land = "land";
        public const string ImpactLight = "impact_light";
        public const string ImpactHeavy = "impact_heavy";
    }

    [Serializable]
    public sealed class SurfaceAudioSettings
    {
        [Tooltip("Distance-travelled footsteps: metres per step.")]
        public float strideM = 0.75f;
        public float walkSpeed = 2f;
        public float runSpeed = 6f;
        [Tooltip("Footstep volume multiplier at walk .. run speed.")]
        public float[] footstepVolume = { 0.45f, 1f };
        [Tooltip("Collisions slower than this (relative m/s) are silent.")]
        public float impactMinSpeed = 0.6f;
        public float impactMaxSpeed = 12f;
        [Tooltip("At or above this the heavy impact clips play.")]
        public float impactHeavySpeed = 6f;
        public int impactCooldownMs = 80;
        public int maxVoices = 12;
        [Tooltip("Occlusion raycasts per second per source (0 = off).")]
        public float occlusionRateHz = 8f;
        public float occlusionCutoffHz = 1200f;
        public float occlusionVolume = 0.6f;
    }

    [Serializable]
    public sealed class SurfaceEventClips
    {
        public string kind = SurfaceEvents.Footstep;
        [Tooltip("Indices into the build's clip list (studio definition; resolved into audioClips).")]
        public int[] clips = new int[0];
        public AudioClip[] audioClips = new AudioClip[0];
        public float[] volume = { 0.85f, 1f };
        public float[] pitch = { 0.94f, 1.06f };
    }

    [Serializable]
    public sealed class SurfaceDefinition
    {
        public string id = "";
        public string name = "";
        [Tooltip("Collider physics-material names (lower case, matched case-insensitively).")]
        public string[] physicsMaterials = new string[0];
        [Tooltip("Terrain layer names (the dominant layer under the contact point).")]
        public string[] terrainLayers = new string[0];
        public string[] tags = new string[0];
        public List<SurfaceEventClips> events = new List<SurfaceEventClips>();

        public SurfaceEventClips Find(string kind)
        {
            foreach (SurfaceEventClips e in events)
            {
                if (e != null && e.kind == kind) return e;
            }
            return null;
        }
    }

    /// <summary>
    /// Footstep and impact sounds per surface. Built by the studio's Surface audio tab from
    /// <c>Design/audio/surfaces.toml</c> (or edit it here and untick <see cref="managedByStudio"/>).
    /// </summary>
    [CreateAssetMenu(menuName = "Game/Audio/Surface Audio Map", fileName = "SurfaceAudioMap")]
    public sealed class SurfaceAudioMap : ScriptableObject
    {
        public string defaultSurface = "stone";
        public SurfaceAudioSettings settings = new SurfaceAudioSettings();
        public List<SurfaceDefinition> surfaces = new List<SurfaceDefinition>();
        [Tooltip("Off = the studio's Build leaves this asset alone.")]
        public bool managedByStudio = true;

        public SurfaceDefinition Find(string id)
        {
            if (string.IsNullOrEmpty(id)) return null;
            foreach (SurfaceDefinition s in surfaces)
            {
                if (s != null && s.id == id) return s;
            }
            return null;
        }

        public SurfaceDefinition DefaultSurface => Find(defaultSurface);

        static string Key(string s)
        {
            if (string.IsNullOrEmpty(s)) return "";
            string k = s.Trim();
            if (k.EndsWith(" (Instance)", StringComparison.Ordinal)) k = k.Substring(0, k.Length - " (Instance)".Length);
            return k.ToLowerInvariant();
        }

        static bool Contains(string[] list, string key)
        {
            if (list == null || key.Length == 0) return false;
            foreach (string s in list)
            {
                if (Key(s) == key) return true;
            }
            return false;
        }

        public SurfaceDefinition MatchPhysicsMaterial(string materialName)
        {
            string k = Key(materialName);
            foreach (SurfaceDefinition s in surfaces)
            {
                if (s != null && Contains(s.physicsMaterials, k)) return s;
            }
            return null;
        }

        public SurfaceDefinition MatchTerrainLayer(string layerName)
        {
            string k = Key(layerName);
            foreach (SurfaceDefinition s in surfaces)
            {
                if (s != null && Contains(s.terrainLayers, k)) return s;
            }
            return null;
        }

        public SurfaceDefinition MatchTag(string tag)
        {
            if (string.IsNullOrEmpty(tag) || tag == "Untagged") return null;
            foreach (SurfaceDefinition s in surfaces)
            {
                if (s == null || s.tags == null) continue;
                foreach (string t in s.tags)
                {
                    if (t == tag) return s;
                }
            }
            return null;
        }

        /// <summary>Studio build: JSON definition (camelCase keys) + the clips it indexes.</summary>
        public void ApplyDefinition(string json, AudioClip[] clips)
        {
            JsonUtility.FromJsonOverwrite(json, this);
            if (surfaces == null) surfaces = new List<SurfaceDefinition>();
            foreach (SurfaceDefinition s in surfaces)
            {
                if (s == null || s.events == null) continue;
                foreach (SurfaceEventClips e in s.events)
                {
                    int n = e.clips != null ? e.clips.Length : 0;
                    e.audioClips = new AudioClip[n];
                    for (int i = 0; i < n; i++)
                    {
                        int ix = e.clips[i];
                        e.audioClips[i] = clips != null && ix >= 0 && ix < clips.Length ? clips[ix] : null;
                    }
                }
            }
        }
    }
}
