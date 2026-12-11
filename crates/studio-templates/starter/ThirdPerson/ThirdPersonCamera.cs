using UnityEngine;

namespace Game.Starter.ThirdPerson
{
    /// <summary>
    /// Orbit camera without Cinemachine: mouse / right stick orbit, scroll zoom, pitch limits,
    /// smoothed follow and a sphere cast that pulls the camera in front of walls.
    /// Put it on the camera and assign <see cref="target"/> (the player root).
    /// </summary>
    public sealed class ThirdPersonCamera : MonoBehaviour
    {
        public Transform target;
        [SerializeField] Vector3 targetOffset = new Vector3(0f, 1.5f, 0f);
        [SerializeField, Min(0.5f)] float distance = 5f;
        [SerializeField, Min(0.1f)] float minDistance = 1.5f;
        [SerializeField, Min(0.5f)] float maxDistance = 10f;
        [SerializeField, Min(0f)] float mouseSensitivity = 0.15f;
        [SerializeField, Min(0f)] float stickDegreesPerSecond = 180f;
        [SerializeField] float minPitch = -30f;
        [SerializeField] float maxPitch = 70f;
        [SerializeField] bool invertY;
        [SerializeField, Min(0f)] float followSharpness = 20f;
        [SerializeField, Min(0f)] float collisionRadius = 0.25f;
        [SerializeField] LayerMask collisionMask = ~0;

        float _yaw;
        float _pitch = 15f;
        float _currentDistance;
        Vector3 _pivot;

        void Start()
        {
            _currentDistance = distance;
            if (target != null)
            {
                _yaw = target.eulerAngles.y;
                _pivot = target.position + targetOffset;
            }
        }

        void LateUpdate()
        {
            if (target == null) return;
            float dt = Time.unscaledDeltaTime;
            if (!PauseMenu.IsPaused)
            {
                Vector2 look = StarterInput.MouseDelta * mouseSensitivity + StarterInput.StickLook * (stickDegreesPerSecond * dt);
                _yaw += look.x;
                _pitch = Mathf.Clamp(_pitch + (invertY ? look.y : -look.y), minPitch, maxPitch);
                distance = Mathf.Clamp(distance - StarterInput.Scroll * 0.5f, minDistance, maxDistance);
            }

            _pivot = Vector3.Lerp(_pivot, target.position + targetOffset, 1f - Mathf.Exp(-followSharpness * dt));
            Quaternion rotation = Quaternion.Euler(_pitch, _yaw, 0f);
            Vector3 back = rotation * Vector3.back;

            // Casts starting inside the player's own capsule ignore it, so the mask can stay "everything".
            float wanted = distance;
            if (Physics.SphereCast(_pivot, collisionRadius, back, out RaycastHit hit, distance, collisionMask, QueryTriggerInteraction.Ignore))
                wanted = Mathf.Max(minDistance * 0.5f, hit.distance);
            _currentDistance = wanted < _currentDistance ? wanted : Mathf.Lerp(_currentDistance, wanted, 1f - Mathf.Exp(-6f * dt));

            transform.SetPositionAndRotation(_pivot + back * _currentDistance, rotation);
        }
    }
}
