using UnityEngine;

namespace Game.Starter.TopDown
{
    /// <summary>
    /// 8-direction top-down movement on a Rigidbody2D (gravity off) with acceleration, sprint and
    /// optional facing: toward movement, or toward the mouse pointer (twin-stick style).
    /// </summary>
    [RequireComponent(typeof(Rigidbody2D))]
    public sealed class TopDownController2D : MonoBehaviour
    {
        public enum Facing
        {
            None,
            MoveDirection,
            Pointer,
        }

        [SerializeField, Min(0f)] float speed = 6f;
        [SerializeField, Min(0f)] float sprintMultiplier = 1.5f;
        [SerializeField, Min(0f)] float acceleration = 60f;
        [SerializeField] Facing facing = Facing.MoveDirection;
        [SerializeField, Min(0f)] float turnSharpness = 18f;

        Rigidbody2D _rb;
        Vector2 _input;
        Camera _camera;

        /// <summary>Last non-zero move (or aim) direction, normalized.</summary>
        public Vector2 FacingDirection { get; private set; } = Vector2.down;

        void Awake()
        {
            _rb = GetComponent<Rigidbody2D>();
            _rb.gravityScale = 0f;
            _rb.freezeRotation = facing == Facing.None;
            _rb.interpolation = RigidbodyInterpolation2D.Interpolate;
        }

        void Start()
        {
            _camera = Camera.main;
        }

        void Update()
        {
            _input = PauseMenu.IsPaused ? Vector2.zero : StarterInput.Move;
        }

        void FixedUpdate()
        {
            float dt = Time.fixedDeltaTime;
            float max = speed * (StarterInput.SprintHeld ? sprintMultiplier : 1f);
            Vector2 v = Vector2.MoveTowards(GetVelocity(), _input * max, acceleration * dt);
            SetVelocity(v);

            Vector2 dir = Vector2.zero;
            if (facing == Facing.MoveDirection && _input.sqrMagnitude > 0.01f) dir = _input.normalized;
            if (facing == Facing.Pointer && _camera != null)
            {
                Vector3 p = _camera.ScreenToWorldPoint(StarterInput.PointerPosition);
                dir = ((Vector2)p - _rb.position).normalized;
            }
            if (dir.sqrMagnitude > 0.01f)
            {
                FacingDirection = dir;
                float angle = Mathf.Atan2(dir.y, dir.x) * Mathf.Rad2Deg - 90f;
                _rb.MoveRotation(Mathf.LerpAngle(_rb.rotation, angle, 1f - Mathf.Exp(-turnSharpness * dt)));
            }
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
