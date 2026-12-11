using Studio.Tweaks;
using UnityEngine;

namespace Game.Starter.Feel
{
    /// <summary>Particle looks for <see cref="ParticleBurst"/>.</summary>
    public enum BurstPreset
    {
        Sparks,
        Dust,
        Confetti,
        Smoke,
        Hit,
    }

    /// <summary>
    /// One-shot particle bursts from code-configured presets (sparks, dust, confetti, smoke, hit)
    /// — no particle prefab needed. Assign <see cref="template"/> to use your own system instead
    /// (presets then only decide the particle count). The generated system needs a particle
    /// material: <c>feel_apply</c> assigns one that matches your render pipeline.
    /// </summary>
    [DisallowMultipleComponent]
    public sealed class ParticleBurst : MonoBehaviour
    {
        [Tweakable(0, 200, 1, "Burst", Label = "Count (Burst())")]
        public int count = 16;

        [Tweakable(0f, 30f, 0.1f, "Burst")]
        public float speed = 5f;

        [Tweakable(0.01f, 2f, 0.01f, "Burst")]
        public float size = 0.12f;

        [Tweakable(0.05f, 5f, 0.05f, "Burst", Label = "Lifetime (s)")]
        public float lifetime = 0.45f;

        [Tweakable(0f, 180f, 1f, "Burst", Label = "Spread (deg)")]
        public float spreadAngle = 70f;

        [Tweakable(-2f, 5f, 0.1f, "Burst")]
        public float gravity = 1f;

        [Tweakable(Group = "Burst")]
        public Color color = new Color(1f, 0.85f, 0.4f, 1f);

        [SerializeField] BurstPreset preset = BurstPreset.Sparks;

        [Tooltip("Optional: your own particle system (instantiated once as a child).")]
        [SerializeField] ParticleSystem template;

        [Tooltip("Material for the generated particle system.")]
        [SerializeField] Material material;

        [SerializeField] bool useUnscaledTime;

        ParticleSystem _system;
        BurstPreset _configured;
        bool _isConfigured;

        public void Burst() => Emit(transform.position, preset, count);

        public void Burst(float intensity) => Emit(transform.position, preset, Mathf.RoundToInt(count * Mathf.Max(0f, intensity)));

        /// <summary>Emit <paramref name="particles"/> particles of a preset at a world position.</summary>
        public void Emit(Vector3 position, BurstPreset look, int particles)
        {
            if (particles <= 0) return;
            ParticleSystem ps = System(look);
            ps.transform.position = position;
            ps.Emit(Mathf.Min(particles, 1000));
        }

        ParticleSystem System(BurstPreset look)
        {
            if (_system == null)
            {
                _isConfigured = false;
                if (template != null)
                {
                    _system = Instantiate(template, transform);
                    _system.Stop(true, ParticleSystemStopBehavior.StopEmittingAndClear);
                    var main = _system.main;
                    main.simulationSpace = ParticleSystemSimulationSpace.World;
                }
                else
                {
                    var go = new GameObject("FeelBurst");
                    go.SetActive(false);
                    go.transform.SetParent(transform, false);
                    _system = go.AddComponent<ParticleSystem>();
                    var main = _system.main;
                    main.playOnAwake = false;
                    main.loop = false;
                    main.simulationSpace = ParticleSystemSimulationSpace.World;
                    main.maxParticles = 1000;
                    var emission = _system.emission;
                    emission.enabled = false; // bursts come from Emit()
                    var r = go.GetComponent<ParticleSystemRenderer>();
                    if (material != null) r.sharedMaterial = material;
                    go.SetActive(true);
                }
            }
            if (template == null && (!_isConfigured || _configured != look)) Configure(_system, look);
            return _system;
        }

        void Configure(ParticleSystem ps, BurstPreset look)
        {
            _configured = look;
            _isConfigured = true;
            var main = ps.main;
            var shape = ps.shape;
            main.useUnscaledTime = useUnscaledTime;
            shape.enabled = true;
            shape.radius = 0.05f;
            float spd = speed, sz = size, life = lifetime, grav = gravity, spread = spreadAngle;
            Color c0 = color, c1 = color;
            switch (look)
            {
                case BurstPreset.Dust:
                    spd *= 0.35f;
                    sz *= 2.2f;
                    life *= 1.4f;
                    grav = -0.05f;
                    spread = 85f;
                    c0 = new Color(0.78f, 0.72f, 0.62f, 0.8f);
                    c1 = new Color(0.62f, 0.58f, 0.5f, 0.6f);
                    break;
                case BurstPreset.Confetti:
                    spd *= 1.1f;
                    life *= 2.5f;
                    grav *= 0.6f;
                    spread = 50f;
                    c0 = Color.HSVToRGB(Random.value, 0.8f, 1f);
                    c1 = Color.HSVToRGB(Random.value, 0.8f, 1f);
                    break;
                case BurstPreset.Smoke:
                    spd *= 0.25f;
                    sz *= 4f;
                    life *= 3f;
                    grav = -0.15f;
                    spread = 180f;
                    c0 = new Color(0.35f, 0.35f, 0.38f, 0.75f);
                    c1 = new Color(0.2f, 0.2f, 0.22f, 0.5f);
                    break;
                case BurstPreset.Hit:
                    spd *= 1.4f;
                    sz *= 0.8f;
                    life *= 0.6f;
                    grav *= 0.3f;
                    spread = 180f;
                    c0 = Color.white;
                    break;
            }
            shape.shapeType = spread >= 179f ? ParticleSystemShapeType.Sphere : ParticleSystemShapeType.Cone;
            shape.angle = Mathf.Clamp(spread * 0.5f, 0f, 90f);
            main.startSpeed = new ParticleSystem.MinMaxCurve(spd * 0.6f, spd);
            main.startSize = new ParticleSystem.MinMaxCurve(sz * 0.6f, sz);
            main.startLifetime = new ParticleSystem.MinMaxCurve(life * 0.7f, life);
            main.startColor = new ParticleSystem.MinMaxGradient(c0, c1);
            main.gravityModifier = grav;
        }

        void OnValidate()
        {
            _isConfigured = false; // re-apply tweaked values on the next burst
        }
    }
}
