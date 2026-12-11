using UnityEngine;

namespace Game.Starter.FirstPerson
{
    /// <summary>
    /// First-person controller on a CharacterController: mouse/stick look, walk/sprint/crouch
    /// (with head-clearance check before standing), jump with coyote time, air control.
    /// <see cref="cameraRoot"/> is a child at eye height holding the camera; pitch is applied to it.
    /// </summary>
    [RequireComponent(typeof(CharacterController))]
    public sealed class FirstPersonController : MonoBehaviour
    {
        public Transform cameraRoot;

        [Header("Look")]
        [SerializeField, Min(0f)] float mouseSensitivity = 0.1f;
        [SerializeField, Min(0f)] float stickDegreesPerSecond = 160f;
        [SerializeField, Range(10f, 89f)] float maxPitch = 85f;
        [SerializeField] bool invertY;

        [Header("Movement")]
        [SerializeField, Min(0f)] float walkSpeed = 4.5f;
        [SerializeField, Min(0f)] float sprintSpeed = 7.5f;
        [SerializeField, Min(0f)] float crouchSpeed = 2.2f;
        [SerializeField, Min(0f)] float acceleration = 40f;
        [SerializeField, Range(0f, 1f)] float airControl = 0.35f;

        [Header("Jump & gravity")]
        [SerializeField, Min(0f)] float jumpHeight = 1.1f;
        [SerializeField] float gravity = -20f;
        [SerializeField, Min(0f)] float coyoteTime = 0.1f;

        [Header("Crouch")]
        [SerializeField, Min(0.5f)] float standingHeight = 1.8f;
        [SerializeField, Min(0.5f)] float crouchHeight = 1.0f;
        [SerializeField, Min(0f)] float crouchSharpness = 12f;
        [Tooltip("Eye height below the top of the capsule.")]
        [SerializeField, Min(0f)] float eyeBelowTop = 0.15f;
        [SerializeField] bool toggleCrouch;

        CharacterController _cc;
        float _pitch;
        Vector3 _planar;
        float _vertical;
        float _lastGrounded = -10f;
        bool _crouchWanted;

        public bool IsCrouching => _crouchWanted;
        public bool IsGrounded => _cc != null && _cc.isGrounded;
        public float Speed => _planar.magnitude;

        void Awake()
        {
            _cc = GetComponent<CharacterController>();
            _cc.height = standingHeight;
            _cc.center = new Vector3(0f, standingHeight * 0.5f, 0f);
        }

        void Start()
        {
            if (cameraRoot == null && Camera.main != null && Camera.main.transform.IsChildOf(transform)) cameraRoot = Camera.main.transform;
            Cursor.lockState = CursorLockMode.Locked;
            Cursor.visible = false;
        }

        void Update()
        {
            if (PauseMenu.IsPaused) return;
            float dt = Time.deltaTime;
            Look(dt);
            Crouch(dt);
            Move(dt);
        }

        void Look(float dt)
        {
            Vector2 look = StarterInput.MouseDelta * mouseSensitivity + StarterInput.StickLook * (stickDegreesPerSecond * dt);
            transform.Rotate(0f, look.x, 0f, Space.Self);
            _pitch = Mathf.Clamp(_pitch + (invertY ? look.y : -look.y), -maxPitch, maxPitch);
            if (cameraRoot != null) cameraRoot.localRotation = Quaternion.Euler(_pitch, 0f, 0f);
        }

        void Crouch(float dt)
        {
            if (toggleCrouch)
            {
                if (StarterInput.CrouchPressed) _crouchWanted = !_crouchWanted;
            }
            else
            {
                _crouchWanted = StarterInput.CrouchHeld;
            }
            if (!_crouchWanted && _cc.height < standingHeight - 0.01f && !HeadroomFor(standingHeight)) _crouchWanted = true;

            float targetHeight = _crouchWanted ? crouchHeight : standingHeight;
            float h = Mathf.Lerp(_cc.height, targetHeight, 1f - Mathf.Exp(-crouchSharpness * dt));
            _cc.height = h;
            _cc.center = new Vector3(0f, h * 0.5f, 0f);
            if (cameraRoot != null)
            {
                Vector3 p = cameraRoot.localPosition;
                cameraRoot.localPosition = new Vector3(p.x, h - eyeBelowTop, p.z);
            }
        }

        bool HeadroomFor(float height)
        {
            float radius = _cc.radius * 0.95f;
            Vector3 bottom = transform.position + Vector3.up * (_cc.height - radius);
            float needed = height - _cc.height;
            return !Physics.SphereCast(bottom, radius, Vector3.up, out _, needed, ~0, QueryTriggerInteraction.Ignore);
        }

        void Move(float dt)
        {
            Vector2 input = StarterInput.Move;
            float speed = _crouchWanted ? crouchSpeed : (StarterInput.SprintHeld && input.y > 0.1f ? sprintSpeed : walkSpeed);
            Vector3 desired = (transform.forward * input.y + transform.right * input.x) * speed;
            float accel = acceleration * (_cc.isGrounded ? 1f : airControl);
            _planar = Vector3.MoveTowards(_planar, desired, accel * dt);

            if (_cc.isGrounded)
            {
                _lastGrounded = Time.time;
                if (_vertical < 0f) _vertical = -2f;
            }
            if (StarterInput.JumpPressed && !_crouchWanted && Time.time - _lastGrounded <= coyoteTime)
            {
                _vertical = Mathf.Sqrt(-2f * gravity * jumpHeight);
                _lastGrounded = -10f;
            }
            _vertical += gravity * dt;
            CollisionFlags flags = _cc.Move((_planar + Vector3.up * _vertical) * dt);
            if ((flags & CollisionFlags.Above) != 0 && _vertical > 0f) _vertical = 0f;
        }
    }
}
