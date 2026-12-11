using UnityEngine;

namespace Game.Starter.ThirdPerson
{
    /// <summary>
    /// Camera-relative third-person movement on a CharacterController: walk/sprint with
    /// acceleration, turn toward the move direction, jump with coyote time and input buffering.
    /// Pivot at the feet (CharacterController.center = (0, height/2, 0)).
    /// </summary>
    [RequireComponent(typeof(CharacterController))]
    public sealed class ThirdPersonController : MonoBehaviour
    {
        [Header("Movement")]
        [SerializeField, Min(0f)] float walkSpeed = 4f;
        [SerializeField, Min(0f)] float sprintSpeed = 7f;
        [SerializeField, Min(0f)] float acceleration = 30f;
        [SerializeField, Range(0f, 1f)] float airControl = 0.4f;
        [SerializeField, Min(0f)] float turnSharpness = 12f;

        [Header("Jump & gravity")]
        [SerializeField, Min(0f)] float jumpHeight = 1.2f;
        [SerializeField] float gravity = -20f;
        [SerializeField, Min(0f)] float coyoteTime = 0.12f;
        [SerializeField, Min(0f)] float jumpBuffer = 0.12f;

        [Tooltip("Movement is relative to this camera; defaults to Camera.main.")]
        [SerializeField] Transform cameraTransform = null;

        CharacterController _cc;
        Vector3 _planar;
        float _vertical;
        float _lastGrounded = -10f;
        float _lastJumpPressed = -10f;

        public bool IsGrounded => _cc != null && _cc.isGrounded;
        public Vector3 Velocity => _planar + Vector3.up * _vertical;
        /// <summary>Horizontal speed in m/s (drive animator blend trees with this).</summary>
        public float Speed => _planar.magnitude;

        void Awake()
        {
            _cc = GetComponent<CharacterController>();
        }

        void Update()
        {
            if (PauseMenu.IsPaused) return;
            float dt = Time.deltaTime;
            Transform cam = cameraTransform != null ? cameraTransform : (Camera.main != null ? Camera.main.transform : null);
            Vector3 forward = cam != null ? Vector3.ProjectOnPlane(cam.forward, Vector3.up).normalized : Vector3.forward;
            if (forward.sqrMagnitude < 0.01f) forward = Vector3.forward;
            Vector3 right = Vector3.Cross(Vector3.up, forward);

            Vector2 input = StarterInput.Move;
            float speed = StarterInput.SprintHeld ? sprintSpeed : walkSpeed;
            Vector3 desired = (forward * input.y + right * input.x) * speed;
            float accel = acceleration * (_cc.isGrounded ? 1f : airControl);
            _planar = Vector3.MoveTowards(_planar, desired, accel * dt);

            if (desired.sqrMagnitude > 0.01f)
            {
                Quaternion target = Quaternion.LookRotation(desired.normalized, Vector3.up);
                transform.rotation = Quaternion.Slerp(transform.rotation, target, 1f - Mathf.Exp(-turnSharpness * dt));
            }

            if (_cc.isGrounded)
            {
                _lastGrounded = Time.time;
                if (_vertical < 0f) _vertical = -2f; // keep snapped to slopes/steps
            }
            if (StarterInput.JumpPressed) _lastJumpPressed = Time.time;
            if (Time.time - _lastJumpPressed <= jumpBuffer && Time.time - _lastGrounded <= coyoteTime)
            {
                _vertical = Mathf.Sqrt(-2f * gravity * jumpHeight);
                _lastJumpPressed = -10f;
                _lastGrounded = -10f;
            }
            _vertical += gravity * dt;

            CollisionFlags flags = _cc.Move((_planar + Vector3.up * _vertical) * dt);
            if ((flags & CollisionFlags.Above) != 0 && _vertical > 0f) _vertical = 0f;
        }
    }
}
