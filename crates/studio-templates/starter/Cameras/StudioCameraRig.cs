using System.Collections.Generic;
using Studio.Tweaks;
using UnityEngine;

namespace Game.Starter.Cameras
{
    /// <summary>
    /// One gameplay camera state (explore, combat, aim …) built by GameDev Agent Studio from
    /// <c>Design/cameras/&lt;set&gt;.toml</c>. With Cinemachine installed it only holds the settings (the
    /// Cinemachine camera on the same object does the work and the studio's live tuning writes
    /// both); without Cinemachine it computes the camera pose itself and
    /// <see cref="StudioCameraDirector"/> moves the real camera to it.
    /// Every value is [Tweakable] so the studio's Tweak panel can tune it in Play Mode.
    /// </summary>
    [DisallowMultipleComponent]
    public sealed class StudioCameraRig : MonoBehaviour
    {
        public string id = "";
        public CameraRigKind kind;
        [Tooltip("Set by the studio when a Cinemachine camera on this object drives the view.")]
        public bool cinemachineDriven;
        public Transform follow;
        public Transform lookAt;
        [Tooltip("Lock-on: the other objects framed together with follow.")]
        public List<Transform> targets = new List<Transform>();

        [Tweakable(5f, 170f, 0.5f, "Lens", Label = "Field of view")] public float fov = 60f;
        public bool orthographic;
        [Tweakable(0.1f, 50f, 0.1f, "Lens", Label = "Ortho size")] public float orthoSize = 6f;

        [Tweakable(0f, 50f, 0.1f, "Follow")] public float distance = 4.5f;
        [Tweakable(-10f, 100f, 0.1f, "Follow")] public float height = 1.6f;
        [Tweakable(-89f, 90f, 0.5f, "Follow")] public float pitch;
        [Tweakable(-180f, 180f, 1f, "Follow")] public float yaw;
        [Tweakable(-3f, 3f, 0.05f, "Follow", Label = "Shoulder offset")] public Vector3 shoulderOffset = new Vector3(0.6f, 0.2f, 0f);
        [Tweakable(-3f, 3f, 0.05f, "Follow", Label = "Vertical arm")] public float verticalArm = 0.4f;
        [Tweakable(-1f, 1f, 0.1f, "Follow", Label = "Camera side")] public float cameraSide = 1f;
        public bool orbit;
        [Tweakable(0f, 5f, 0.05f, "Damping")] public Vector3 damping = new Vector3(0.1f, 0.25f, 0.3f);
        [Tweakable(0f, 5f, 0.05f, "Damping", Label = "Aim damping")] public Vector2 aimDamping = new Vector2(0.3f, 0.3f);

        public bool collision = true;
        [Tweakable(0f, 2f, 0.05f, "Collision")] public float collisionRadius = 0.2f;
        public LayerMask collisionMask = ~0;

        [Tweakable(0f, 1f, 0.01f, "Framing", Label = "Dead zone")] public Vector2 deadZone;
        [Tweakable(0f, 1f, 0.01f, "Framing", Label = "Soft zone")] public Vector2 softZone = new Vector2(0.8f, 0.8f);
        [Tweakable(0f, 1f, 0.01f, "Framing", Label = "Screen position")] public Vector2 screenPosition = new Vector2(0.5f, 0.5f);
        [Tweakable(0f, 1f, 0.01f, "Framing", Label = "Look-ahead")] public float lookAhead;
        [Tweakable(0f, 30f, 0.5f, "Framing", Label = "Look-ahead smoothing")] public float lookAheadSmoothing;
        public bool useBounds;
        [Tooltip("Side-scroller: world rectangle (x, y) the whole view stays inside.")]
        public Rect bounds = new Rect(-50f, -50f, 100f, 100f);
        [Tweakable(0.05f, 2f, 0.05f, "Framing", Label = "Group framing")] public float framingSize = 0.8f;

        public CameraNoise noise;
        [Tweakable(0f, 10f, 0.1f, "Noise", Label = "Noise amplitude")] public float noiseAmplitude = 1f;
        [Tweakable(0f, 10f, 0.1f, "Noise", Label = "Noise frequency")] public float noiseFrequency = 1f;

        [Tooltip("Camera position − follow target for fixed-angle rigs (computed by the studio).")]
        public Vector3 followOffset;
        public bool fixedRotation;
        public Vector3 rotationEuler;

        [Tooltip("Cinematic: name of the Cutscene_<name> object whose PlayableDirector takes over.")]
        public string cutsceneRoot = "";
        [Tooltip("Cinematic: state to return to when the cutscene ends.")]
        public string returnTo = "";

        Vector3 _sideCentre;
        bool _sideInit;
        Vector3 _lastFollow;
        Vector3 _lookAheadOffset;
        float _noiseSeed;

        void Awake()
        {
            _noiseSeed = Random.value * 100f;
        }

        void OnEnable()
        {
            _sideInit = false;
        }

        /// <summary>
        /// Fallback (no Cinemachine): the pose this rig wants for <paramref name="cam"/> now, before
        /// damping. Returns false when the rig has nothing to show (no follow target, cinematic).
        /// </summary>
        public bool DesiredPose(Camera cam, float dt, out Vector3 position, out Quaternion rotation)
        {
            position = cam != null ? cam.transform.position : transform.position;
            rotation = cam != null ? cam.transform.rotation : transform.rotation;
            if (kind == CameraRigKind.Cinematic || follow == null) return false;
            Vector3 fp = follow.position;
            switch (kind)
            {
                case CameraRigKind.FirstPerson:
                    position = fp;
                    rotation = follow.rotation;
                    break;
                case CameraRigKind.TopDown:
                case CameraRigKind.Isometric:
                    position = fp + followOffset;
                    rotation = Quaternion.Euler(rotationEuler);
                    break;
                case CameraRigKind.SideScroller:
                    position = SidePose(cam, fp, dt);
                    rotation = Quaternion.identity;
                    break;
                case CameraRigKind.LockOn:
                    LockOnPose(fp, out position, out rotation);
                    break;
                default:
                    ShoulderPose(fp, out position, out rotation);
                    break;
            }
            if (noise != CameraNoise.None && noiseAmplitude > 0f)
            {
                float a = (noise == CameraNoise.Strong ? 1.2f : 0.35f) * noiseAmplitude;
                float t = Time.time * (noise == CameraNoise.Strong ? 2.5f : 0.8f) * Mathf.Max(0.01f, noiseFrequency) + _noiseSeed;
                rotation *= Quaternion.Euler((Mathf.PerlinNoise(t, 0.3f) - 0.5f) * a, (Mathf.PerlinNoise(0.7f, t) - 0.5f) * a, 0f);
            }
            return true;
        }

        void ShoulderPose(Vector3 fp, out Vector3 position, out Quaternion rotation)
        {
            Vector3 up = Vector3.up;
            Vector3 fwd = Vector3.ProjectOnPlane(follow.forward, up);
            if (fwd.sqrMagnitude < 0.0001f) fwd = Vector3.forward;
            fwd.Normalize();
            Vector3 right = Vector3.Cross(up, fwd);
            Vector3 pivot = fp + up * (verticalArm + shoulderOffset.y) + right * (shoulderOffset.x * cameraSide) + fwd * shoulderOffset.z;
            float d = distance;
            if (collision && Physics.SphereCast(pivot, Mathf.Max(0.01f, collisionRadius), -fwd, out RaycastHit hit, distance, collisionMask, QueryTriggerInteraction.Ignore))
            {
                if (hit.transform != follow && !hit.transform.IsChildOf(follow)) d = Mathf.Max(0.1f, hit.distance);
            }
            position = pivot - fwd * d;
            Vector3 aim = lookAt != null ? lookAt.position : pivot + fwd * 10f;
            rotation = Quaternion.LookRotation(aim - position, up);
        }

        void LockOnPose(Vector3 fp, out Vector3 position, out Quaternion rotation)
        {
            Vector3 centre = fp;
            int n = 1;
            for (int i = 0; i < targets.Count; i++)
            {
                if (targets[i] == null) continue;
                centre += targets[i].position;
                n++;
            }
            centre /= n;
            float radius = 0f;
            for (int i = 0; i < targets.Count; i++)
            {
                if (targets[i] != null) radius = Mathf.Max(radius, Vector3.Distance(centre, targets[i].position));
            }
            radius = Mathf.Max(radius, Vector3.Distance(centre, fp), 1f);
            Vector3 toCentre = Vector3.ProjectOnPlane(centre - fp, Vector3.up);
            Vector3 back = toCentre.sqrMagnitude > 0.01f ? -toCentre.normalized : -Vector3.ProjectOnPlane(follow.forward, Vector3.up).normalized;
            // pull back far enough that the group fills framingSize of the view
            float half = Mathf.Max(1f, fov) * 0.5f * Mathf.Deg2Rad;
            float needed = radius / (Mathf.Max(0.05f, framingSize) * Mathf.Tan(half));
            float d = Mathf.Max(distance, needed);
            position = fp + back * d + Vector3.up * height;
            rotation = Quaternion.LookRotation(centre - position, Vector3.up);
        }

        Vector3 SidePose(Camera cam, Vector3 fp, float dt)
        {
            float aspect = cam != null && cam.aspect > 0f ? cam.aspect : 16f / 9f;
            float viewH = orthographic ? 2f * orthoSize : 2f * Mathf.Max(0.01f, distance) * Mathf.Tan(fov * 0.5f * Mathf.Deg2Rad);
            Vector2 view = new Vector2(viewH * aspect, viewH);
            Vector3 velocity = dt > 0f && _sideInit ? (fp - _lastFollow) / dt : Vector3.zero;
            _lastFollow = fp;
            Vector3 aheadTarget = new Vector3(velocity.x, velocity.y, 0f) * lookAhead;
            float k = lookAheadSmoothing > 0f ? 1f - Mathf.Exp(-dt * (10f / lookAheadSmoothing)) : 1f;
            _lookAheadOffset = Vector3.Lerp(_lookAheadOffset, aheadTarget, k);
            Vector3 target = fp + _lookAheadOffset;
            Vector3 screenBias = new Vector3((0.5f - screenPosition.x) * view.x, (0.5f - screenPosition.y) * view.y, 0f);
            Vector3 wanted = target + screenBias;
            if (!_sideInit)
            {
                _sideCentre = wanted;
                _sideInit = true;
            }
            // dead zone: no movement while the target stays inside it; soft zone: catch up
            Vector2 halfDead = new Vector2(deadZone.x * view.x, deadZone.y * view.y) * 0.5f;
            Vector3 c = _sideCentre;
            float dx = wanted.x - c.x;
            float dy = wanted.y - c.y;
            if (Mathf.Abs(dx) > halfDead.x) c.x += dx - Mathf.Sign(dx) * halfDead.x;
            if (Mathf.Abs(dy) > halfDead.y) c.y += dy - Mathf.Sign(dy) * halfDead.y;
            Vector2 halfSoft = new Vector2(softZone.x * view.x, softZone.y * view.y) * 0.5f;
            c.x = Mathf.Clamp(c.x, wanted.x - halfSoft.x, wanted.x + halfSoft.x);
            c.y = Mathf.Clamp(c.y, wanted.y - halfSoft.y, wanted.y + halfSoft.y);
            if (useBounds)
            {
                float minX = bounds.xMin + view.x * 0.5f, maxX = bounds.xMax - view.x * 0.5f;
                float minY = bounds.yMin + view.y * 0.5f, maxY = bounds.yMax - view.y * 0.5f;
                c.x = minX <= maxX ? Mathf.Clamp(c.x, minX, maxX) : bounds.center.x;
                c.y = minY <= maxY ? Mathf.Clamp(c.y, minY, maxY) : bounds.center.y;
            }
            _sideCentre = c;
            return new Vector3(c.x, c.y, fp.z - distance);
        }

        /// <summary>Exponential per-axis damping (0 = snap), shared by the fallback director.</summary>
        public static Vector3 Damp(Vector3 current, Vector3 target, Vector3 damping, float dt)
        {
            return new Vector3(Damp1(current.x, target.x, damping.x, dt), Damp1(current.y, target.y, damping.y, dt), Damp1(current.z, target.z, damping.z, dt));
        }

        static float Damp1(float current, float target, float damping, float dt)
        {
            if (damping <= 0.0001f || dt <= 0f) return target;
            return Mathf.Lerp(current, target, 1f - Mathf.Exp(-dt / damping * 2.3f));
        }
    }
}
