using System;
using System.Collections.Generic;
using Studio.Tweaks;
using UnityEngine;

namespace Game.Starter.Difficulty
{
    /// <summary>
    /// A gameplay value driven by the difficulty level: piecewise-linear over <see cref="points"/>
    /// (x = level 0..1, y = value), clamped to the first/last point — e.g. "enemy_health" from
    /// 0.7× at level 0 to 1.4× at level 1.
    /// </summary>
    [Serializable]
    public sealed class DifficultyParameter
    {
        public string name = "enemy_health";
        public string label = "Enemy health ×";
        public Vector2[] points = { new Vector2(0f, 1f), new Vector2(1f, 1f) };

        public float Evaluate(float level)
        {
            if (points == null || points.Length == 0) return 1f;
            if (points.Length == 1 || level <= points[0].x) return points[0].y;
            for (int i = 1; i < points.Length; i++)
            {
                Vector2 a = points[i - 1];
                Vector2 b = points[i];
                if (level <= b.x)
                {
                    float span = b.x - a.x;
                    return span <= 0f ? b.y : a.y + (b.y - a.y) * (level - a.x) / span;
                }
            }
            return points[points.Length - 1].y;
        }
    }

    /// <summary>
    /// Settings of the <see cref="DifficultyDirector"/>. Created/updated by the studio's Difficulty
    /// tab ("Apply to Unity") from <c>Design/difficulty/&lt;name&gt;.toml</c>; every number is
    /// [Tweakable] so you can tune it live in the Tweak panel while playing.
    /// The decision rule is mirrored in the studio (studio-core <c>difficulty.rs</c>) so its
    /// simulations match the game.
    /// </summary>
    [CreateAssetMenu(menuName = "Game/Difficulty Profile", fileName = "DifficultyProfile")]
    public sealed class DifficultyProfile : ScriptableObject
    {
        [Tooltip("Off = no dynamic difficulty: the level stays at Initial Level.")]
        public bool enabled = true;

        [Header("Target experience")]
        [Tweakable(0f, 60f, 0.5f, "Target", Label = "Deaths per 10 min")] public float targetDeathsPer10Min = 4f;
        [Tweakable(0f, 30f, 0.5f, "Target", Label = "± band")] public float targetBand = 2f;
        [Tweakable(0f, 1000f, 1f, "Target", Label = "Damage per minute (0 = off)")] public float targetDamagePerMinute;

        [Header("Director")]
        [Tweakable(0f, 1f, 0.01f, "Director", Label = "Initial level")] public float initialLevel = 0.5f;
        [Tweakable(0f, 1f, 0.01f, "Director", Label = "Min level")] public float minLevel;
        [Tweakable(0f, 1f, 0.01f, "Director", Label = "Max level")] public float maxLevel = 1f;
        [Tweakable(0f, 2f, 0.01f, "Director", Label = "Gain")] public float gain = 0.2f;
        [Tweakable(0f, 0.89f, 0.01f, "Director", Label = "Hysteresis")] public float hysteresis = 0.15f;
        [Tweakable(0.01f, 1f, 0.01f, "Director", Label = "Max step")] public float maxStep = 0.1f;
        [Tweakable(1f, 600f, 1f, "Director", Label = "Update every (s)")] public float updateInterval = 30f;
        [Tweakable(10f, 3600f, 5f, "Director", Label = "Window (s)")] public float windowSeconds = 300f;
        [Tweakable(0f, 1f, 0.01f, "Director", Label = "Assist mode cap")] public float assistLevel = 0.2f;

        [Header("Signal weights")]
        [Tweakable(0f, 5f, 0.05f, "Signals", Label = "Deaths")] public float deathsWeight = 1f;
        [Tweakable(0f, 5f, 0.05f, "Signals", Label = "Damage")] public float damageWeight = 0.5f;
        [Tweakable(0f, 5f, 0.05f, "Signals", Label = "Checkpoint time")] public float checkpointWeight = 0.5f;
        [Tweakable(0f, 5f, 0.05f, "Signals", Label = "Accuracy")] public float accuracyWeight = 0.3f;
        [Tweakable(0f, 1800f, 5f, "Signals", Label = "Checkpoint par (s, 0 = off)")] public float checkpointPar;
        [Tweakable(0f, 1f, 0.01f, "Signals", Label = "Accuracy target (0 = off)")] public float accuracyTarget;

        [Header("Parameters driven by the level")]
        public List<DifficultyParameter> parameters = new List<DifficultyParameter>();

        public DifficultyParameter Find(string parameterName)
        {
            if (parameters == null) return null;
            for (int i = 0; i < parameters.Count; i++)
            {
                if (parameters[i] != null && parameters[i].name == parameterName) return parameters[i];
            }
            return null;
        }
    }
}
