using UnityEngine;

namespace Game.Starter.TopDown
{
    /// <summary>Fixed-angle follow camera for top-down / isometric games, with scroll zoom.</summary>
    public sealed class TopDownCamera : MonoBehaviour
    {
        public Transform target;
        [SerializeField] Vector3 offset = new Vector3(0f, 12f, -8f);
        [SerializeField, Min(0f)] float smoothTime = 0.12f;
        [SerializeField, Range(0.3f, 3f)] float zoom = 1f;
        [SerializeField] Vector2 zoomLimits = new Vector2(0.5f, 2f);

        Vector3 _velocity;

        void Start()
        {
            if (target != null) Snap();
        }

        /// <summary>Jump to the target immediately (after teleports / respawns).</summary>
        public void Snap()
        {
            if (target == null) return;
            transform.position = target.position + offset * zoom;
            transform.rotation = Quaternion.LookRotation(-offset, Vector3.up);
        }

        void LateUpdate()
        {
            if (target == null) return;
            if (!PauseMenu.IsPaused) zoom = Mathf.Clamp(zoom - StarterInput.Scroll * 0.1f, zoomLimits.x, zoomLimits.y);
            Vector3 desired = target.position + offset * zoom;
            transform.position = Vector3.SmoothDamp(transform.position, desired, ref _velocity, smoothTime);
            transform.rotation = Quaternion.LookRotation(-offset, Vector3.up);
        }
    }
}
