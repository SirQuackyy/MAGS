using UnityEngine;

namespace Game.Starter.TopDown
{
    /// <summary>
    /// Top-down / isometric movement on a CharacterController: camera-yaw-relative 8-direction
    /// movement, sprint, gravity, and facing toward movement or toward the mouse on the ground plane.
    /// </summary>
    [RequireComponent(typeof(CharacterController))]
    public sealed class TopDownController3D : MonoBehaviour
    {
        [SerializeField, Min(0f)] float speed = 6f;
        [SerializeField, Min(0f)] float sprintMultiplier = 1.5f;
        [SerializeField, Min(0f)] float acceleration = 50f;
        [SerializeField] float gravity = -25f;
        [SerializeField] bool aimAtPointer;
        [SerializeField, Min(0f)] float turnSharpness = 15f;

        CharacterController _cc;
        Vector3 _planar;
        float _vertical;
        Camera _camera;

        public float Speed => _planar.magnitude;

        void Awake()
        {
            _cc = GetComponent<CharacterController>();
        }

        void Start()
        {
            _camera = Camera.main;
        }

        void Update()
        {
            if (PauseMenu.IsPaused) return;
            float dt = Time.deltaTime;
            Vector2 input = StarterInput.Move;
            Vector3 forward = Vector3.forward, right = Vector3.right;
            if (_camera != null)
            {
                forward = Vector3.ProjectOnPlane(_camera.transform.forward, Vector3.up);
                if (forward.sqrMagnitude < 0.01f) forward = Vector3.ProjectOnPlane(_camera.transform.up, Vector3.up);
                forward.Normalize();
                right = Vector3.Cross(Vector3.up, forward);
            }
            Vector3 desired = (forward * input.y + right * input.x) * speed * (StarterInput.SprintHeld ? sprintMultiplier : 1f);
            _planar = Vector3.MoveTowards(_planar, desired, acceleration * dt);

            Vector3 look = Vector3.zero;
            if (aimAtPointer && _camera != null)
            {
                Ray ray = _camera.ScreenPointToRay(StarterInput.PointerPosition);
                var ground = new Plane(Vector3.up, transform.position);
                if (ground.Raycast(ray, out float enter)) look = Vector3.ProjectOnPlane(ray.GetPoint(enter) - transform.position, Vector3.up);
            }
            else if (desired.sqrMagnitude > 0.01f)
            {
                look = desired;
            }
            if (look.sqrMagnitude > 0.01f)
                transform.rotation = Quaternion.Slerp(transform.rotation, Quaternion.LookRotation(look.normalized, Vector3.up), 1f - Mathf.Exp(-turnSharpness * dt));

            if (_cc.isGrounded && _vertical < 0f) _vertical = -2f;
            _vertical += gravity * dt;
            _cc.Move((_planar + Vector3.up * _vertical) * dt);
        }
    }
}
