using System;
using System.Collections.Generic;
using UnityEngine;

namespace Game.Starter.Difficulty
{
    /// <summary>How the player chose to play (persisted in PlayerPrefs).</summary>
    public enum DifficultyMode
    {
        /// <summary>The director adjusts the level from the skill signals.</summary>
        Adaptive,
        /// <summary>No dynamic difficulty: the level stays at the profile's initial level.</summary>
        Fixed,
        /// <summary>Accessibility assist: adaptive, but never above the profile's assist cap.</summary>
        Assist,
    }

    /// <summary>
    /// A custom skill signal (e.g. puzzle hints used, lap time vs par). Return the normalised error:
    /// positive = the player struggles, negative = too easy, roughly in [-1, 1].
    /// </summary>
    public interface ISkillSignal
    {
        float Weight { get; }
        bool TryRead(out float error);
    }

    /// <summary>
    /// Dynamic difficulty director. Report what happens (<see cref="ReportDeath"/>,
    /// <see cref="ReportDamage"/>, <see cref="ReportCheckpoint"/>, <see cref="ReportShot"/>, or put
    /// <see cref="PlayerHealthSignals"/> on the player) and read values with
    /// <see cref="Get"/> — e.g. <c>hp = baseHp * DifficultyDirector.Get("enemy_health")</c>.
    /// <para>
    /// Every <c>updateInterval</c> seconds the signals of the last <c>windowSeconds</c> become a
    /// pressure in [-1, 1] (weighted mean of normalised errors); inside ±hysteresis nothing changes,
    /// outside the level moves by <c>-gain × (pressure ∓ hysteresis)</c>, clamped to ±maxStep and to
    /// [minLevel, maxLevel] (≤ assistLevel in assist mode). The studio simulates this exact rule on
    /// recorded playtests (Difficulty tab).
    /// </para>
    /// </summary>
    [DefaultExecutionOrder(-50)]
    public sealed class DifficultyDirector : MonoBehaviour
    {
        const string ModeKey = "studio.difficulty.mode";

        [SerializeField] DifficultyProfile profile;
        [SerializeField] bool persistAcrossScenes = true;
        [Tooltip("Also count StudioTelemetry player_death / player_damage events (Editor and development builds only).")]
        [SerializeField] bool listenToTelemetry = true;
        [SerializeField] FloatUnityEvent onLevelChanged = new FloatUnityEvent();

        public static DifficultyDirector Instance { get; private set; }

        /// <summary>(new level). Fired after every change.</summary>
        public static event Action<float> LevelChanged;

        public float Level { get; private set; }
        public float LastPressure { get; private set; }
        public DifficultyProfile Profile => profile;

        readonly Queue<float> _deaths = new Queue<float>();
        readonly Queue<Vector2> _damage = new Queue<Vector2>();      // (time, amount)
        readonly Queue<Vector2> _checkpoints = new Queue<Vector2>(); // (time, seconds taken)
        readonly Queue<Vector2> _shots = new Queue<Vector2>();       // (time, 1 hit / 0 miss)
        readonly List<ISkillSignal> _custom = new List<ISkillSignal>();
        float _startTime;
        float _nextUpdate;
        float _lastCheckpoint;
        DifficultyMode _mode;

        public DifficultyMode Mode
        {
            get => _mode;
            set
            {
                _mode = value;
                PlayerPrefs.SetInt(ModeKey, (int)value);
                SetLevel(Clamp(Level));
            }
        }

        /// <summary>Value of a profile parameter at the current level (fallback when missing).</summary>
        public static float Get(string parameterName, float fallback = 1f)
        {
            DifficultyDirector d = Instance;
            if (d == null || d.profile == null) return fallback;
            DifficultyParameter p = d.profile.Find(parameterName);
            return p != null ? p.Evaluate(d.Level) : fallback;
        }

        public static void ReportDeath()
        {
            if (Instance != null) Instance._deaths.Enqueue(Time.time);
        }

        public static void ReportDamage(float amount)
        {
            if (Instance != null && amount > 0f) Instance._damage.Enqueue(new Vector2(Time.time, amount));
        }

        /// <summary>Call when a checkpoint is reached (time since the previous one is measured).</summary>
        public static void ReportCheckpoint()
        {
            DifficultyDirector d = Instance;
            if (d == null) return;
            d._checkpoints.Enqueue(new Vector2(Time.time, Time.time - d._lastCheckpoint));
            d._lastCheckpoint = Time.time;
        }

        public static void ReportShot(bool hit)
        {
            if (Instance != null) Instance._shots.Enqueue(new Vector2(Time.time, hit ? 1f : 0f));
        }

        public void AddSignal(ISkillSignal signal)
        {
            if (signal != null && !_custom.Contains(signal)) _custom.Add(signal);
        }

        public void RemoveSignal(ISkillSignal signal)
        {
            _custom.Remove(signal);
        }

        void Awake()
        {
            if (Instance != null && Instance != this)
            {
                Destroy(gameObject);
                return;
            }
            Instance = this;
            if (persistAcrossScenes) DontDestroyOnLoad(gameObject);
            _mode = (DifficultyMode)Mathf.Clamp(PlayerPrefs.GetInt(ModeKey, 0), 0, 2);
            _startTime = Time.time;
            _lastCheckpoint = Time.time;
            Level = Clamp(profile != null ? profile.initialLevel : 0.5f);
            _nextUpdate = Time.time + (profile != null ? profile.updateInterval : 30f);
        }

        void OnEnable()
        {
            if (listenToTelemetry) StudioTelemetry.Recorded += OnTelemetry;
        }

        void OnDisable()
        {
            StudioTelemetry.Recorded -= OnTelemetry;
        }

        void OnDestroy()
        {
            if (Instance == this) Instance = null;
        }

        void OnTelemetry(string eventName, Vector3 position, string data)
        {
            if (eventName == "player_death") ReportDeath();
            else if (eventName == "player_damage")
            {
                float amount;
                ReportDamage(float.TryParse(data, System.Globalization.NumberStyles.Float, System.Globalization.CultureInfo.InvariantCulture, out amount) ? amount : 1f);
            }
        }

        void Update()
        {
            if (profile == null || Time.time < _nextUpdate) return;
            _nextUpdate = Time.time + Mathf.Max(1f, profile.updateInterval);
            Trim(Time.time - profile.windowSeconds);
            LastPressure = Pressure();
            SetLevel(Step(Level, LastPressure));
        }

        void SetLevel(float level)
        {
            if (Mathf.Approximately(level, Level)) return;
            Level = level;
            LevelChanged?.Invoke(level);
            onLevelChanged.Invoke(level);
            // recorded playtests keep the level so the studio knows what difficulty a session was played at
            StudioTelemetry.Event("difficulty", transform.position, level.ToString("0.###", System.Globalization.CultureInfo.InvariantCulture));
        }

        float Clamp(float level)
        {
            if (profile == null) return Mathf.Clamp01(level);
            float l = Mathf.Clamp(level, profile.minLevel, profile.maxLevel);
            if (_mode == DifficultyMode.Assist) l = Mathf.Min(l, Mathf.Max(profile.assistLevel, profile.minLevel));
            return l;
        }

        /// <summary>One director step (same rule as the studio's simulator).</summary>
        float Step(float level, float pressure)
        {
            if (!profile.enabled || _mode == DifficultyMode.Fixed) return Clamp(profile.initialLevel);
            if (Mathf.Abs(pressure) <= profile.hysteresis) return Clamp(level);
            float beyond = pressure - profile.hysteresis * Mathf.Sign(pressure);
            float delta = Mathf.Clamp(-profile.gain * beyond, -profile.maxStep, profile.maxStep);
            return Clamp(level + delta);
        }

        void Trim(float since)
        {
            while (_deaths.Count > 0 && _deaths.Peek() <= since) _deaths.Dequeue();
            while (_damage.Count > 0 && _damage.Peek().x <= since) _damage.Dequeue();
            while (_checkpoints.Count > 0 && _checkpoints.Peek().x <= since) _checkpoints.Dequeue();
            while (_shots.Count > 0 && _shots.Peek().x <= since) _shots.Dequeue();
        }

        /// <summary>Weighted mean of normalised signal errors in [-1, 1]; positive = struggling.</summary>
        float Pressure()
        {
            DifficultyProfile p = profile;
            float span = Mathf.Max(Mathf.Min(p.windowSeconds, Time.time - _startTime), Mathf.Max(1f, p.updateInterval));
            float sum = 0f, weights = 0f;

            void Add(float weight, float error)
            {
                if (weight <= 0f || float.IsNaN(error) || float.IsInfinity(error)) return;
                sum += weight * Mathf.Clamp(error, -1f, 1f);
                weights += weight;
            }

            float deathsPer10 = _deaths.Count / span * 600f;
            Add(p.deathsWeight, (deathsPer10 - p.targetDeathsPer10Min) / Mathf.Max(Mathf.Max(p.targetDeathsPer10Min, 0.5f), p.targetBand));
            if (p.targetDamagePerMinute > 0f)
            {
                float dmg = 0f;
                foreach (Vector2 d in _damage) dmg += d.y;
                Add(p.damageWeight, (dmg / span * 60f - p.targetDamagePerMinute) / p.targetDamagePerMinute);
            }
            if (p.checkpointPar > 0f && _checkpoints.Count > 0)
            {
                float total = 0f;
                foreach (Vector2 c in _checkpoints) total += c.y;
                Add(p.checkpointWeight, (total / _checkpoints.Count - p.checkpointPar) / p.checkpointPar);
            }
            if (p.accuracyTarget > 0f && _shots.Count > 0)
            {
                float hits = 0f;
                foreach (Vector2 s in _shots) hits += s.y;
                Add(p.accuracyWeight, (p.accuracyTarget - hits / _shots.Count) / p.accuracyTarget);
            }
            for (int i = 0; i < _custom.Count; i++)
            {
                float e;
                if (_custom[i] != null && _custom[i].TryRead(out e)) Add(_custom[i].Weight, e);
            }
            return weights <= 0f ? 0f : Mathf.Clamp(sum / weights, -1f, 1f);
        }
    }
}
