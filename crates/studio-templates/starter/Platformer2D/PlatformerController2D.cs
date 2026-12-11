using UnityEngine;

namespace Game.Starter.Platformer2D
{
    /// <summary>
    /// Responsive 2D platformer movement on a dynamic Rigidbody2D: acceleration/deceleration,
    /// coyote time, jump buffering, variable jump height (release to cut), faster falls, optional
    /// air jumps. Ground detection uses contact normals, so no ground layer setup is needed.
    /// Assign a <see cref="CharacterFeel"/> to drive everything from designer values (jump height,
    /// time to apex/fall, acceleration times, coyote/buffer, dash on Sprint) — tune it live in
    /// GameDev Agent Studio's Tweak panel or design it in the Feel tuner.
    /// </summary>
    [RequireComponent(typeof(Rigidbody2D))]
    public sealed class PlatformerController2D : MonoBehaviour
    {
        [Header("Run")]
        [SerializeField, Min(0f)] float maxSpeed = 8f;
        [SerializeField, Min(0f)] float groundAcceleration = 80f;
        [SerializeField, Min(0f)] float groundDeceleration = 90f;
        [SerializeField, Min(0f)] float airAcceleration = 45f;

        [Header("Jump")]
        [SerializeField, Min(0f)] float jumpHeight = 3.2f;
        [SerializeField, Min(0f)] float coyoteTime = 0.1f;
        [SerializeField, Min(0f)] float jumpBuffer = 0.12f;
        [SerializeField, Range(0f, 1f)] float jumpCutMultiplier = 0.5f;
        [SerializeField, Min(1f)] float fallGravityMultiplier = 1.8f;
        [SerializeField, Min(0f)] float maxFallSpeed = 20f;
        [SerializeField, Min(0)] int airJumps = 0;

        [Header("Feel profile (overrides the values above)")]
        [SerializeField] CharacterFeel feel = null;

        [Header("Visual")]
        [SerializeField] bool flipSpriteWithDirection = true;

        Rigidbody2D _rb;
        SpriteRenderer _sprite;
        ContactFilter2D _groundFilter;
        float _baseGravity;
        float _lastGrounded = -10f;
        float _lastJumpPressed = -10f;
        bool _cutJump;
        bool _grounded;
        int _airJumpsLeft;
        float _moveInput;
        bool _sprintWas;
        bool _dashRequested;
        float _dashUntil = -10f;
        float _dashDir = 1f;
        float _facing = 1f;

        public bool IsGrounded => _grounded;
        public bool IsDashing => Time.time < _dashUntil;
        public CharacterFeel Feel { get => feel; set => feel = value; }
        public Vector2 Velocity => GetVelocity();

        void Awake()
        {
            _rb = GetComponent<Rigidbody2D>();
            _sprite = GetComponentInChildren<SpriteRenderer>();
            _rb.freezeRotation = true;
            _rb.interpolation = RigidbodyInterpolation2D.Interpolate;
            _rb.collisionDetectionMode = CollisionDetectionMode2D.Continuous;
            _baseGravity = _rb.gravityScale > 0f ? _rb.gravityScale : 3f;
            _groundFilter = new ContactFilter2D();
            _groundFilter.useTriggers = false;
            _groundFilter.SetNormalAngle(45f, 135f); // contact normals pointing up = ground
        }

        void Update()
        {
            if (PauseMenu.IsPaused) return;
            _moveInput = StarterInput.Move.x;
            if (StarterInput.JumpPressed) _lastJumpPressed = Time.time;
            if (StarterInput.JumpReleased) _cutJump = true;
            bool sprint = StarterInput.SprintHeld;
            if (sprint && !_sprintWas && feel != null && feel.HasDash) _dashRequested = true;
            _sprintWas = sprint;
            if (Mathf.Abs(_moveInput) > 0.1f) _facing = Mathf.Sign(_moveInput);
            if (flipSpriteWithDirection && _sprite != null && Mathf.Abs(_moveInput) > 0.1f) _sprite.flipX = _moveInput < 0f;
        }

        void FixedUpdate()
        {
            float dt = Time.fixedDeltaTime;
            Vector2 v = GetVelocity();
            _grounded = _rb.IsTouching(_groundFilter);
            if (_grounded && v.y <= 0.01f)
            {
                _lastGrounded = Time.time;
                _airJumpsLeft = airJumps;
            }

            // designer values from the feel profile, else this component's own fields
            float world = Mathf.Max(0.01f, Mathf.Abs(Physics2D.gravity.y));
            bool f = feel != null;
            float speed = f ? feel.maxSpeed : maxSpeed;
            float accel = f ? feel.GroundAcceleration : groundAcceleration;
            float decel = f ? feel.GroundDeceleration : groundDeceleration;
            float airAccel = f ? feel.AirAcceleration : airAcceleration;
            float coyote = f ? feel.CoyoteTime : coyoteTime;
            float buffer = f ? feel.JumpBuffer : jumpBuffer;
            float cut = f ? feel.JumpCut : jumpCutMultiplier;
            float terminal = f ? feel.terminalVelocity : maxFallSpeed;
            float riseScale = f ? feel.GravityUp / world : _baseGravity;
            float fallScale = f ? feel.GravityDown / world : _baseGravity * fallGravityMultiplier;
            float jumpVelocity = f ? feel.JumpVelocity : Mathf.Sqrt(2f * world * _baseGravity * jumpHeight);

            if (_dashRequested)
            {
                _dashRequested = false;
                if (f && feel.HasDash)
                {
                    _dashUntil = Time.time + Mathf.Max(0.03f, feel.dashDuration);
                    _dashDir = _facing;
                }
            }
            if (IsDashing && f)
            {
                v.x = _dashDir * feel.DashSpeed;
                v.y = 0f;
                _rb.gravityScale = 0f;
                SetVelocity(v);
                return;
            }

            float target = _moveInput * speed;
            float rate = _grounded ? (Mathf.Abs(target) > 0.01f ? accel : decel) : airAccel;
            v.x = Mathf.MoveTowards(v.x, target, rate * dt);

            bool buffered = Time.time - _lastJumpPressed <= buffer;
            if (buffered && Time.time - _lastGrounded <= coyote)
            {
                v.y = jumpVelocity;
                _lastJumpPressed = -10f;
                _lastGrounded = -10f;
                _cutJump = false;
            }
            else if (buffered && !_grounded && _airJumpsLeft > 0)
            {
                v.y = jumpVelocity;
                _airJumpsLeft--;
                _lastJumpPressed = -10f;
                _cutJump = false;
            }

            if (_cutJump)
            {
                if (v.y > 0f) v.y *= cut;
                _cutJump = false;
            }
            _rb.gravityScale = v.y < 0f ? fallScale : riseScale;
            if (v.y < -terminal) v.y = -terminal;
            SetVelocity(v);
        }

        Vector2 GetVelocity()
        {
#if UNITY_6000_0_OR_NEWER
            return _rb.linearVelocity;
#else
            return _rb.velocity;
#endif
        }

        void SetVelocity(Vector2 v)
        {
#if UNITY_6000_0_OR_NEWER
            _rb.linearVelocity = v;
#else
            _rb.velocity = v;
#endif
        }
    }
}
