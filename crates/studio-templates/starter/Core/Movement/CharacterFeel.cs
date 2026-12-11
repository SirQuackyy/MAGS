using Studio.Tweaks;
using UnityEngine;

namespace Game.Starter
{
    /// <summary>
    /// Character movement described in designer terms — jump height, time to apex, time to fall,
    /// acceleration times, forgiveness windows — with the physics derived from them. Assign it to
    /// <c>PlatformerController2D</c> or <c>ThirdPersonController</c> (it overrides their own values),
    /// tune it live in GameDev Agent Studio's Tweak panel, or design it in the Feel tuner tab and press
    /// "Apply to Unity". Formulas (same as the studio's preview, docs/feel-tuner.md):
    /// g_up = 2h/t_apex², v0 = 2h/t_apex, g_down = 2h/t_fall², accel = maxSpeed/accelTime,
    /// air accel = accel × airControl, shortest hop = h × jumpCut².
    /// </summary>
    [CreateAssetMenu(menuName = "Game/Character Feel", fileName = "CharacterFeel")]
    public sealed class CharacterFeel : ScriptableObject
    {
        [Header("Jump")]
        [Tooltip("Metres from take-off to the apex of a full jump.")]
        [Tweakable(0.2f, 10f, 0.05f, "Jump")] public float jumpHeight = 3f;
        [Tooltip("Seconds from take-off to the apex.")]
        [Tweakable(0.08f, 1.5f, 0.01f, "Jump")] public float timeToApex = 0.34f;
        [Tooltip("Seconds from the apex back down to take-off height.")]
        [Tweakable(0.06f, 1.5f, 0.01f, "Jump")] public float timeToFall = 0.26f;
        [Tooltip("Share of the upward velocity kept when jump is released early (1 = fixed-height jumps).")]
        [Tweakable(0f, 1f, 0.05f, "Jump")] public float jumpCut = 0.5f;
        [Tooltip("Maximum fall speed (m/s).")]
        [Tweakable(2f, 80f, 0.5f, "Jump")] public float terminalVelocity = 24f;

        [Header("Forgiveness")]
        [Tooltip("Jump still allowed this long after walking off a ledge.")]
        [Tweakable(0f, 300f, 5f, "Forgiveness")] public float coyoteMs = 100f;
        [Tooltip("A jump pressed this long before landing still happens.")]
        [Tweakable(0f, 300f, 5f, "Forgiveness")] public float jumpBufferMs = 120f;

        [Header("Run")]
        [Tweakable(0.5f, 40f, 0.25f, "Run")] public float maxSpeed = 8f;
        [Tooltip("Seconds from standing to max speed.")]
        [Tweakable(0f, 2f, 0.01f, "Run")] public float accelTime = 0.08f;
        [Tooltip("Seconds from max speed to standing.")]
        [Tweakable(0f, 2f, 0.01f, "Run")] public float decelTime = 0.05f;
        [Tooltip("Share of ground acceleration available in the air.")]
        [Tweakable(0f, 1f, 0.05f, "Run")] public float airControl = 0.85f;

        [Header("Dash (0 distance = off)")]
        [Tweakable(0f, 20f, 0.1f, "Dash")] public float dashDistance = 0f;
        [Tweakable(0.03f, 1f, 0.01f, "Dash")] public float dashDuration = 0.15f;

        const float MinT = 0.001f;

        float H => Mathf.Max(0.01f, jumpHeight);
        float Ta => Mathf.Max(MinT, timeToApex);
        float Tf => Mathf.Max(MinT, timeToFall);

        /// <summary>Gravity while rising (m/s², positive).</summary>
        public float GravityUp => 2f * H / (Ta * Ta);
        /// <summary>Gravity while falling (m/s², positive).</summary>
        public float GravityDown => 2f * H / (Tf * Tf);
        /// <summary>Take-off speed of a full jump.</summary>
        public float JumpVelocity => 2f * H / Ta;
        public float GroundAcceleration => maxSpeed / Mathf.Max(MinT, accelTime);
        public float GroundDeceleration => maxSpeed / Mathf.Max(MinT, decelTime);
        public float AirAcceleration => GroundAcceleration * Mathf.Clamp01(airControl);
        public float CoyoteTime => Mathf.Max(0f, coyoteMs) / 1000f;
        public float JumpBuffer => Mathf.Max(0f, jumpBufferMs) / 1000f;
        public float JumpCut => Mathf.Clamp01(jumpCut);
        public float DashSpeed => dashDistance > 0f ? dashDistance / Mathf.Max(MinT, dashDuration) : 0f;
        public bool HasDash => dashDistance > 0f;
    }
}
