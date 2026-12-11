using UnityEngine;

namespace Game.Starter
{
    /// <summary>
    /// Smooth 2D follow camera with a look-ahead in the direction of travel, an optional dead
    /// zone and optional world bounds. Put it on the camera and assign <see cref="target"/>.
    /// </summary>
    public sealed class CameraFollow2D : MonoBehaviour
    {
        public Transform target;
        [SerializeField] Vector2 offset = new Vector2(0f, 1f);
        [SerializeField, Min(0f)] float smoothTime = 0.15f;
        [SerializeField, Min(0f)] float lookAhead = 1.5f;
        [SerializeField] Vector2 deadZone = new Vector2(0.5f, 0.75f);
        [SerializeField] bool clampToBounds;
        [SerializeField] Rect bounds = new Rect(-50, -50, 100, 100);

        Vector3 _velocity;
        Vector3 _lastTargetPos;
        float _lookAheadX;
        Camera _camera;

        void Start()
        {
            _camera = GetComponent<Camera>();
            if (target != null)
            {
                _lastTargetPos = target.position;
                transform.position = new Vector3(target.position.x + offset.x, target.position.y + offset.y, transform.position.z);
            }
        }

        void LateUpdate()
        {
            if (target == null) return;
            Vector3 tp = target.position;
            float dx = tp.x - _lastTargetPos.x;
            _lastTargetPos = tp;
            if (Mathf.Abs(dx) > 0.001f) _lookAheadX = Mathf.Lerp(_lookAheadX, Mathf.Sign(dx) * lookAhead, 4f * Time.deltaTime);

            Vector3 desired = transform.position;
            float gx = tp.x + offset.x + _lookAheadX, gy = tp.y + offset.y;
            if (Mathf.Abs(gx - desired.x) > deadZone.x) desired.x = gx - Mathf.Sign(gx - desired.x) * deadZone.x;
            if (Mathf.Abs(gy - desired.y) > deadZone.y) desired.y = gy - Mathf.Sign(gy - desired.y) * deadZone.y;

            Vector3 pos = Vector3.SmoothDamp(transform.position, desired, ref _velocity, smoothTime);
            if (clampToBounds && _camera != null && _camera.orthographic)
            {
                float halfH = _camera.orthographicSize, halfW = halfH * _camera.aspect;
                pos.x = Mathf.Clamp(pos.x, bounds.xMin + halfW, Mathf.Max(bounds.xMin + halfW, bounds.xMax - halfW));
                pos.y = Mathf.Clamp(pos.y, bounds.yMin + halfH, Mathf.Max(bounds.yMin + halfH, bounds.yMax - halfH));
            }
            transform.position = pos;
        }
    }
}
