using UnityEngine;

namespace Game.Starter.Platformer2D
{
    /// <summary>
    /// Responsive 2D platformer movement on a dynamic Rigidbody2D: acceleration/deceleration,
    /// coyote time, jump buffering, variable jump height (release to cut), faster falls, optional
    /// air jumps. Ground detection uses contact normals, so no ground layer setup is needed.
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

        public bool IsGrounded => _grounded;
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

            float target = _moveInput * maxSpeed;
            float rate = _grounded ? (Mathf.Abs(target) > 0.01f ? groundAcceleration : groundDeceleration) : airAcceleration;
            v.x = Mathf.MoveTowards(v.x, target, rate * dt);

            float g = Mathf.Abs(Physics2D.gravity.y) * _baseGravity;
            bool buffered = Time.time - _lastJumpPressed <= jumpBuffer;
            if (buffered && Time.time - _lastGrounded <= coyoteTime)
            {
                v.y = Mathf.Sqrt(2f * g * jumpHeight);
                _lastJumpPressed = -10f;
                _lastGrounded = -10f;
                _cutJump = false;
            }
            else if (buffered && !_grounded && _airJumpsLeft > 0)
            {
                v.y = Mathf.Sqrt(2f * g * jumpHeight);
                _airJumpsLeft--;
                _lastJumpPressed = -10f;
                _cutJump = false;
            }

            if (_cutJump)
            {
                if (v.y > 0f) v.y *= jumpCutMultiplier;
                _cutJump = false;
            }
            _rb.gravityScale = v.y < 0f ? _baseGravity * fallGravityMultiplier : _baseGravity;
            if (v.y < -maxFallSpeed) v.y = -maxFallSpeed;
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
