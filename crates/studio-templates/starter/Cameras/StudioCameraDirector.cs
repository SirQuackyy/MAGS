using System;
using System.Collections.Generic;
using UnityEngine;
using UnityEngine.Playables;

namespace Game.Starter.Cameras
{
    /// <summary>A custom blend between two camera states (rig ids, or * for any).</summary>
    [Serializable]
    public sealed class CameraStateBlend
    {
        public string from = "*";
        public string to = "";
        public CameraBlendStyle style = CameraBlendStyle.EaseInOut;
        [Min(0f)] public float time = 0.5f;
    }

    /// <summary>
    /// Switches gameplay camera states: <c>StudioCameraDirector.Main.SetState("combat")</c>.
    /// Each child <see cref="StudioCameraRig"/> is one state; exactly one rig object is active.
    /// With Cinemachine the active rig's Cinemachine camera goes live and the brain blends (custom
    /// blends asset made by the studio); without Cinemachine this component moves the camera to the
    /// active rig's pose and blends itself with the same blend table. Cinematic states play the
    /// <c>Cutscene_&lt;name&gt;</c> PlayableDirector and return to <c>returnTo</c> when it stops.
    /// </summary>
    [DefaultExecutionOrder(500)]
    public sealed class StudioCameraDirector : MonoBehaviour
    {
        [SerializeField] string startState = "";
        [Tooltip("Set by the studio when Cinemachine drives the cameras (this component only switches states).")]
        [SerializeField] bool cinemachineDriven;
        [Tooltip("Camera moved in fallback mode (default: Camera.main).")]
        [SerializeField] Camera targetCamera;
        [SerializeField] float defaultBlend = 0.5f;
        [SerializeField] CameraBlendStyle defaultStyle = CameraBlendStyle.EaseInOut;
        [SerializeField] List<CameraStateBlend> blends = new List<CameraStateBlend>();

        static readonly List<StudioCameraDirector> s_all = new List<StudioCameraDirector>();

        readonly List<StudioCameraRig> _rigs = new List<StudioCameraRig>();
        StudioCameraRig _active;
        string _state = "";
        string _beforeCinematic = "";
        PlayableDirector _cutscene;

        // fallback blending
        Vector3 _fromPos;
        Quaternion _fromRot;
        float _fromFov;
        float _fromOrtho;
        float _blendTime;
        float _blendElapsed;
        CameraBlendStyle _blendStyle;
        Vector3 _dampedPos;
        bool _hasPose;

        /// <summary>(previous state, new state).</summary>
        public event Action<string, string> StateChanged;

        /// <summary>The first enabled director (most games have one).</summary>
        public static StudioCameraDirector Main => s_all.Count > 0 ? s_all[0] : null;

        public string CurrentState => _state;
        public bool CinemachineDriven => cinemachineDriven;
        public IReadOnlyList<StudioCameraRig> Rigs => _rigs;

        void OnEnable()
        {
            if (!s_all.Contains(this)) s_all.Add(this);
            CollectRigs();
        }

        void OnDisable()
        {
            s_all.Remove(this);
            if (_cutscene != null) _cutscene.stopped -= OnCutsceneStopped;
        }

        void Start()
        {
            string first = !string.IsNullOrEmpty(startState) ? startState : _rigs.Count > 0 ? _rigs[0].id : "";
            if (!string.IsNullOrEmpty(first)) SetState(first, true);
        }

        public void CollectRigs()
        {
            _rigs.Clear();
            GetComponentsInChildren(true, _rigs);
        }

        public StudioCameraRig Rig(string id)
        {
            for (int i = 0; i < _rigs.Count; i++)
            {
                if (_rigs[i] != null && _rigs[i].id == id) return _rigs[i];
            }
            return null;
        }

        public bool SetState(string state) => SetState(state, false);

        /// <summary>Make <paramref name="state"/> the live camera; <paramref name="instant"/> skips the blend.</summary>
        public bool SetState(string state, bool instant)
        {
            StudioCameraRig next = Rig(state);
            if (next == null)
            {
                Debug.LogWarning("[Cameras] no camera state '" + state + "' under " + name, this);
                return false;
            }
            string previous = _state;
            if (previous == state && _active == next) return true;
            Camera cam = Cam();
            if (!cinemachineDriven && cam != null)
            {
                _fromPos = cam.transform.position;
                _fromRot = cam.transform.rotation;
                _fromFov = cam.fieldOfView;
                _fromOrtho = cam.orthographicSize;
                FindBlend(previous, state, out _blendStyle, out _blendTime);
                if (instant || !_hasPose) _blendTime = 0f;
                _blendElapsed = 0f;
            }
            for (int i = 0; i < _rigs.Count; i++)
            {
                if (_rigs[i] != null) _rigs[i].gameObject.SetActive(_rigs[i] == next);
            }
            _active = next;
            _state = state;
            if (next.kind == CameraRigKind.Cinematic) PlayCutscene(next, previous);
            StateChanged?.Invoke(previous, state);
            return true;
        }

        void PlayCutscene(StudioCameraRig rig, string previous)
        {
            _beforeCinematic = !string.IsNullOrEmpty(rig.returnTo) ? rig.returnTo : previous;
            GameObject root = string.IsNullOrEmpty(rig.cutsceneRoot) ? null : GameObject.Find(rig.cutsceneRoot);
            PlayableDirector d = root != null ? root.GetComponent<PlayableDirector>() : null;
            if (d == null)
            {
                Debug.LogWarning("[Cameras] cinematic state '" + rig.id + "': no PlayableDirector on '" + rig.cutsceneRoot + "' — build the cutscene first", this);
                if (!string.IsNullOrEmpty(_beforeCinematic) && _beforeCinematic != rig.id) SetState(_beforeCinematic);
                return;
            }
            if (_cutscene != null) _cutscene.stopped -= OnCutsceneStopped;
            _cutscene = d;
            _cutscene.stopped += OnCutsceneStopped;
            _cutscene.Play();
        }

        void OnCutsceneStopped(PlayableDirector d)
        {
            d.stopped -= OnCutsceneStopped;
            if (_cutscene == d) _cutscene = null;
            if (_active != null && _active.kind == CameraRigKind.Cinematic && !string.IsNullOrEmpty(_beforeCinematic)) SetState(_beforeCinematic);
        }

        /// <summary>Blend style + seconds for from → to (explicit pair, then * → to, then from → *, then the default).</summary>
        public void FindBlend(string from, string to, out CameraBlendStyle style, out float time)
        {
            CameraStateBlend wild = null;
            for (int i = 0; i < blends.Count; i++)
            {
                CameraStateBlend b = blends[i];
                if (b.to == to && b.from == from)
                {
                    style = b.style;
                    time = b.style == CameraBlendStyle.Cut ? 0f : b.time;
                    return;
                }
                if (wild == null && ((b.from == "*" && b.to == to) || (b.from == from && b.to == "*"))) wild = b;
            }
            if (wild != null)
            {
                style = wild.style;
                time = wild.style == CameraBlendStyle.Cut ? 0f : wild.time;
                return;
            }
            style = defaultStyle;
            time = defaultStyle == CameraBlendStyle.Cut ? 0f : defaultBlend;
        }

        Camera Cam()
        {
            if (targetCamera == null) targetCamera = Camera.main;
            return targetCamera;
        }

        void LateUpdate()
        {
            if (cinemachineDriven || _active == null) return;
            Camera cam = Cam();
            if (cam == null) return;
            float dt = Time.deltaTime;
            if (!_active.DesiredPose(cam, dt, out Vector3 pos, out Quaternion rot)) return;
            _dampedPos = _hasPose ? StudioCameraRig.Damp(_dampedPos, pos, _active.damping, dt) : pos;
            _hasPose = true;
            float fov = _active.fov;
            float ortho = _active.orthoSize;
            cam.orthographic = _active.orthographic;
            if (_blendElapsed < _blendTime)
            {
                _blendElapsed += dt;
                float w = Weight(_blendStyle, _blendTime > 0f ? _blendElapsed / _blendTime : 1f);
                cam.transform.SetPositionAndRotation(Vector3.Lerp(_fromPos, _dampedPos, w), Quaternion.Slerp(_fromRot, rot, w));
                cam.fieldOfView = Mathf.Lerp(_fromFov, fov, w);
                cam.orthographicSize = Mathf.Lerp(_fromOrtho, ortho, w);
                return;
            }
            cam.transform.SetPositionAndRotation(_dampedPos, rot);
            cam.fieldOfView = fov;
            cam.orthographicSize = ortho;
        }

        /// <summary>Blend weight at normalized time t (matches studio-core's BlendStyle::weight).</summary>
        public static float Weight(CameraBlendStyle style, float t)
        {
            t = Mathf.Clamp01(t);
            switch (style)
            {
                case CameraBlendStyle.Cut: return 1f;
                case CameraBlendStyle.Linear: return t;
                case CameraBlendStyle.EaseIn: return t * t;
                case CameraBlendStyle.EaseOut: return 1f - (1f - t) * (1f - t);
                default: return t * t * (3f - 2f * t);
            }
        }
    }
}
