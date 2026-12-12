using System;
using System.Collections;
using System.Collections.Generic;
using System.IO;
using Game.Starter.Settings;
using Game.Starter.UI;
using UnityEngine;
using UnityEngine.UIElements;
#if STARTER_INPUT_SYSTEM && ENABLE_INPUT_SYSTEM
using UnityEngine.InputSystem;
#endif
#if STARTER_URP
using UnityEngine.Rendering;
using UnityEngine.Rendering.Universal;
#endif

namespace Game.Starter.Photo
{
    /// <summary>
    /// Photo mode: F2 / gamepad Select freezes time and gives the main camera a free fly mode
    /// (collision + a leash around where it started), with FOV, depth of field, exposure,
    /// colour filters (URP volume overrides), frames and hide-UI; P / gamepad Start (or the
    /// Capture button) saves a screenshot to <c>persistentDataPath/Screenshots</c>.
    /// Move: WASD / left stick · look: hold right mouse / right stick · up/down: jump / crouch buttons.
    /// Camera sensitivity and invert Y come from the settings menu.
    /// </summary>
    [DisallowMultipleComponent]
    public sealed class PhotoMode : MonoBehaviour
    {
        [SerializeField] float moveSpeed = 6f;
        [SerializeField] float lookSpeed = 0.12f;
        [SerializeField] float stickLookSpeed = 120f;
        [Tooltip("How far the camera may fly from where photo mode started.")]
        [SerializeField] float leashRadius = 15f;
        [SerializeField] float collisionRadius = 0.25f;
        [SerializeField] LayerMask collisionMask = ~0;
        [SerializeField] int superSize = 1;
        [SerializeField] int sortingOrder = 400;
#if ENABLE_LEGACY_INPUT_MANAGER
        [SerializeField] KeyCode toggleKey = KeyCode.F2;
        [SerializeField] KeyCode captureKey = KeyCode.P;
#endif

        public static PhotoMode Instance { get; private set; }
        public static bool IsActive => Instance != null && Instance._active;

        /// <summary>A screenshot was written (full path).</summary>
        public static event Action<string> ScreenshotTaken;

        static readonly string[] FilterNames = { "None", "Noir", "Warm", "Cool", "Vivid", "Faded" };
        static readonly string[] FrameNames = { "None", "Thin", "Polaroid", "Cinematic" };

        UIDocument _doc;
        StyleSheet _style;
        VisualElement _root;
        VisualElement _frame;
        VisualElement _panel;
        bool _built;
        bool _active;
        bool _capturing;
        bool _hideUi;
        int _filter;
        int _frameStyle;
        float _savedTimeScale = 1f;
        CursorLockMode _savedLock;
        bool _savedCursorVisible = true;
        Camera _cam;
        Vector3 _startPos;
        Quaternion _startRot;
        float _startFov;
        Vector3 _leashCenter;
        float _yaw;
        float _pitch;
        readonly List<Behaviour> _disabled = new List<Behaviour>();
        readonly List<UIDocument> _hiddenDocs = new List<UIDocument>();
        readonly List<Canvas> _hiddenCanvases = new List<Canvas>();
        float _focusDistance = 5f;
        float _aperture = 5.6f;
        float _exposure;
        bool _dof;
#if STARTER_URP
        GameObject _volumeGo;
        VolumeProfile _profile;
        bool _savedPostProcessing;
#endif

        [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.SubsystemRegistration)]
        static void ResetStatics()
        {
            Instance = null;
            ScreenshotTaken = null;
        }

        void Awake()
        {
            Instance = this;
            _doc = ScreenHost.Create(gameObject, sortingOrder);
            _style = Resources.Load<StyleSheet>("StarterPhotoMode");
        }

        void OnEnable() => _built = false;

        void OnDestroy()
        {
            if (_active) Exit();
            if (Instance == this) Instance = null;
        }

        void Update()
        {
            if (!_built) Build();
            if (TogglePressed()) ToggleMode();
            if (!_active) return;
            if (CapturePressed() && !_capturing) Capture();
            Fly();
        }

        /// <summary>Enter or leave photo mode.</summary>
        public static void ToggleMode()
        {
            if (Instance == null) return;
            if (Instance._active) Instance.Exit();
            else Instance.Enter();
        }

        // ------------------------------------------------------------------ input

        bool TogglePressed()
        {
#if STARTER_INPUT_SYSTEM && ENABLE_INPUT_SYSTEM
            if (Keyboard.current != null && Keyboard.current[Key.F2].wasPressedThisFrame) return true;
            if (Gamepad.current != null && Gamepad.current.selectButton.wasPressedThisFrame) return true;
            return false;
#elif ENABLE_LEGACY_INPUT_MANAGER
            return Input.GetKeyDown(toggleKey) || Input.GetKeyDown(KeyCode.JoystickButton6);
#else
            return false;
#endif
        }

        /// <summary>Mouse look only while the right button is held (the cursor stays free for the panel).</summary>
        static bool LookHeld()
        {
#if STARTER_INPUT_SYSTEM && ENABLE_INPUT_SYSTEM
            return Mouse.current != null && Mouse.current.rightButton.isPressed;
#elif ENABLE_LEGACY_INPUT_MANAGER
            return Input.GetMouseButton(1);
#else
            return false;
#endif
        }

        bool CapturePressed()
        {
#if STARTER_INPUT_SYSTEM && ENABLE_INPUT_SYSTEM
            if (Keyboard.current != null && Keyboard.current[Key.P].wasPressedThisFrame) return true;
            if (Gamepad.current != null && Gamepad.current.startButton.wasPressedThisFrame) return true;
            return false;
#elif ENABLE_LEGACY_INPUT_MANAGER
            return Input.GetKeyDown(captureKey) || Input.GetKeyDown(KeyCode.JoystickButton7);
#else
            return false;
#endif
        }

        // ------------------------------------------------------------------ enter / exit

        void Enter()
        {
            _cam = Camera.main;
            if (_cam == null)
            {
                Debug.LogWarning("[PhotoMode] no Camera tagged MainCamera in the scene");
                return;
            }
            _active = true;
            _savedTimeScale = Time.timeScale;
            Time.timeScale = 0f;
            Transform t = _cam.transform;
            _startPos = t.position;
            _startRot = t.rotation;
            _startFov = _cam.fieldOfView;
            _leashCenter = _startPos;
            Vector3 e = t.rotation.eulerAngles;
            _yaw = e.y;
            _pitch = e.x > 180f ? e.x - 360f : e.x;
            // camera rigs (follow, shake, look-at) would fight the free camera: switch them off
            _disabled.Clear();
            foreach (MonoBehaviour b in _cam.GetComponents<MonoBehaviour>())
            {
                if (b == null || !b.enabled || b == this) continue;
                string ns = b.GetType().Namespace ?? "";
                if (ns.StartsWith("UnityEngine", StringComparison.Ordinal)) continue; // URP camera data etc.
                b.enabled = false;
                _disabled.Add(b);
            }
            _savedLock = UnityEngine.Cursor.lockState;
            _savedCursorVisible = UnityEngine.Cursor.visible;
            UnityEngine.Cursor.lockState = CursorLockMode.None;
            UnityEngine.Cursor.visible = true;
            SetupVolume();
            ApplyLook();
            ScreenHost.SetVisible(_root, true);
            ScreenHost.FocusFirst(_panel);
        }

        void Exit()
        {
            _active = false;
            if (_hideUi) SetOtherUiHidden(false);
            _hideUi = false;
            if (_cam != null)
            {
                _cam.transform.SetPositionAndRotation(_startPos, _startRot);
                _cam.fieldOfView = _startFov;
            }
            foreach (Behaviour b in _disabled)
                if (b != null) b.enabled = true;
            _disabled.Clear();
            TearDownVolume();
            UnityEngine.Cursor.lockState = _savedLock;
            UnityEngine.Cursor.visible = _savedCursorVisible;
            Time.timeScale = _savedTimeScale;
            ScreenHost.SetVisible(_root, false);
        }

        // ------------------------------------------------------------------ camera

        void Fly()
        {
            if (_cam == null) return;
            float dt = Time.unscaledDeltaTime;
            GameSettings s = SettingsStore.Current;
            float sens = s.cameraSensitivity;
            float invert = s.invertY ? -1f : 1f;
            Vector2 mouse = LookHeld() ? StarterInput.MouseDelta * lookSpeed * sens : Vector2.zero;
            Vector2 stick = StarterInput.StickLook * stickLookSpeed * sens * dt;
            _yaw += mouse.x + stick.x;
            _pitch = Mathf.Clamp(_pitch - (mouse.y + stick.y) * invert, -85f, 85f);
            Transform t = _cam.transform;
            t.rotation = Quaternion.Euler(_pitch, _yaw, 0f);

            Vector2 move = StarterInput.Move;
            float up = (StarterInput.JumpHeld ? 1f : 0f) - (StarterInput.CrouchHeld ? 1f : 0f);
            Vector3 wish = (t.forward * move.y + t.right * move.x + Vector3.up * up) * moveSpeed * (StarterInput.SprintHeld ? 2.5f : 1f) * dt;
            if (wish.sqrMagnitude < 1e-8f) return;
            Vector3 from = t.position;
            float dist = wish.magnitude;
            Vector3 dir = wish / dist;
            if (Physics.SphereCast(from, collisionRadius, dir, out RaycastHit hit, dist, collisionMask, QueryTriggerInteraction.Ignore))
                dist = Mathf.Max(0f, hit.distance - 0.01f);
            Vector3 to = from + dir * dist;
            Vector3 off = to - _leashCenter;
            if (off.magnitude > leashRadius) to = _leashCenter + off.normalized * leashRadius;
            t.position = to;
        }

        void ApplyLook()
        {
#if STARTER_URP
            if (_profile == null) return;
            if (_profile.TryGet(out DepthOfField dof))
            {
                dof.active = _dof;
                dof.mode.Override(DepthOfFieldMode.Bokeh);
                dof.focusDistance.Override(_focusDistance);
                dof.aperture.Override(_aperture);
            }
            if (_profile.TryGet(out ColorAdjustments color))
            {
                color.postExposure.Override(_exposure);
                float saturation = 0f, contrast = 0f;
                Color tint = Color.white;
                switch (FilterNames[_filter])
                {
                    case "Noir":
                        saturation = -100f;
                        contrast = 25f;
                        break;
                    case "Warm":
                        tint = new Color(1f, 0.88f, 0.74f);
                        break;
                    case "Cool":
                        tint = new Color(0.78f, 0.9f, 1f);
                        break;
                    case "Vivid":
                        saturation = 35f;
                        contrast = 15f;
                        break;
                    case "Faded":
                        saturation = -35f;
                        contrast = -20f;
                        break;
                }
                color.saturation.Override(saturation);
                color.contrast.Override(contrast);
                color.colorFilter.Override(tint);
            }
            if (_profile.TryGet(out Vignette vignette))
                vignette.intensity.Override(FilterNames[_filter] == "Noir" ? 0.4f : 0.15f);
#endif
        }

        void SetupVolume()
        {
#if STARTER_URP
            if (_volumeGo != null) return;
            _volumeGo = new GameObject("PhotoMode Volume");
            Volume v = _volumeGo.AddComponent<Volume>();
            v.isGlobal = true;
            v.priority = 1000f;
            _profile = ScriptableObject.CreateInstance<VolumeProfile>();
            _profile.Add<DepthOfField>(true);
            _profile.Add<ColorAdjustments>(true);
            _profile.Add<Vignette>(true);
            v.sharedProfile = _profile;
            UniversalAdditionalCameraData data = _cam != null ? _cam.GetUniversalAdditionalCameraData() : null;
            if (data != null)
            {
                _savedPostProcessing = data.renderPostProcessing;
                data.renderPostProcessing = true;
            }
#endif
        }

        void TearDownVolume()
        {
#if STARTER_URP
            if (_cam != null)
            {
                UniversalAdditionalCameraData data = _cam.GetUniversalAdditionalCameraData();
                if (data != null) data.renderPostProcessing = _savedPostProcessing;
            }
            if (_volumeGo != null) Destroy(_volumeGo);
            if (_profile != null) Destroy(_profile);
            _volumeGo = null;
            _profile = null;
#endif
        }

        // ------------------------------------------------------------------ capture

        void Capture()
        {
            StartCoroutine(CaptureRoutine());
        }

        IEnumerator CaptureRoutine()
        {
            _capturing = true;
            ScreenHost.SetVisible(_panel, false);
            yield return null;
            yield return new WaitForEndOfFrame();
            string dir = Path.Combine(Application.persistentDataPath, "Screenshots");
            Directory.CreateDirectory(dir);
            string path = Path.Combine(dir, $"photo_{DateTime.Now:yyyyMMdd_HHmmss}.png");
            ScreenCapture.CaptureScreenshot(path, Mathf.Clamp(superSize, 1, 4));
            yield return null;
            yield return null;
            ScreenHost.SetVisible(_panel, true);
            _capturing = false;
            ScreenshotTaken?.Invoke(path);
            Debug.Log($"[PhotoMode] saved {path}");
        }

        // ------------------------------------------------------------------ UI

        void SetOtherUiHidden(bool hidden)
        {
            if (hidden)
            {
                _hiddenDocs.Clear();
                _hiddenCanvases.Clear();
#if UNITY_6000_7_OR_NEWER
                UIDocument[] docs = UnityEngine.Object.FindObjectsByType<UIDocument>();
                Canvas[] canvases = UnityEngine.Object.FindObjectsByType<Canvas>();
#else
                UIDocument[] docs = UnityEngine.Object.FindObjectsByType<UIDocument>(FindObjectsSortMode.None);
                Canvas[] canvases = UnityEngine.Object.FindObjectsByType<Canvas>(FindObjectsSortMode.None);
#endif
                foreach (UIDocument d in docs)
                {
                    if (d == _doc || d.rootVisualElement == null || d.rootVisualElement.style.display == DisplayStyle.None) continue;
                    d.rootVisualElement.style.display = DisplayStyle.None;
                    _hiddenDocs.Add(d);
                }
                foreach (Canvas c in canvases)
                {
                    if (!c.enabled || !c.isRootCanvas) continue;
                    c.enabled = false;
                    _hiddenCanvases.Add(c);
                }
            }
            else
            {
                foreach (UIDocument d in _hiddenDocs)
                    if (d != null && d.rootVisualElement != null) d.rootVisualElement.style.display = DisplayStyle.Flex;
                foreach (Canvas c in _hiddenCanvases)
                    if (c != null) c.enabled = true;
                _hiddenDocs.Clear();
                _hiddenCanvases.Clear();
            }
        }

        void Build()
        {
            if (_doc == null || _doc.rootVisualElement == null) return;
            bool open = _active;
            _root = ScreenHost.BuildRoot(_doc, "photo-root", _style);
            _root.AddToClassList("photo-root");
            _root.pickingMode = PickingMode.Ignore;
            _frame = new VisualElement();
            _frame.AddToClassList("photo-frame");
            _frame.pickingMode = PickingMode.Ignore;
            _root.Add(_frame);
            _panel = new VisualElement();
            _panel.AddToClassList("studio-panel");
            _panel.AddToClassList("photo-panel");
            _root.Add(_panel);
            ScreenHost.AddLabel(_panel, UiText.Get("photo.title", "Photo mode"), "photo-title");
            AddSlider("photo.fov", "Field of view", 20f, 100f, _cam != null ? _cam.fieldOfView : 60f, v =>
            {
                if (_cam != null) _cam.fieldOfView = v;
            });
#if STARTER_URP
            var dof = new Toggle(UiText.Get("photo.dof", "Depth of field")) { value = _dof };
            dof.AddToClassList("studio-field");
            dof.RegisterValueChangedCallback(e =>
            {
                _dof = e.newValue;
                ApplyLook();
            });
            _panel.Add(dof);
            AddSlider("photo.focus", "Focus distance", 0.3f, 50f, _focusDistance, v =>
            {
                _focusDistance = v;
                ApplyLook();
            });
            AddSlider("photo.aperture", "Aperture (f-stop)", 1f, 22f, _aperture, v =>
            {
                _aperture = v;
                ApplyLook();
            });
            AddSlider("photo.exposure", "Exposure", -3f, 3f, _exposure, v =>
            {
                _exposure = v;
                ApplyLook();
            });
            AddCycle("photo.filter", "Filter", FilterNames, () => _filter, i =>
            {
                _filter = i;
                ApplyLook();
            });
#endif
            AddCycle("photo.frame", "Frame", FrameNames, () => _frameStyle, i =>
            {
                _frameStyle = i;
                ApplyFrame();
            });
            var hide = new Toggle(UiText.Get("photo.hide_ui", "Hide game UI")) { value = _hideUi };
            hide.AddToClassList("studio-field");
            hide.RegisterValueChangedCallback(e =>
            {
                _hideUi = e.newValue;
                SetOtherUiHidden(_hideUi);
            });
            _panel.Add(hide);
            ScreenHost.AddButton(_panel, UiText.Get("photo.capture", "Take photo"), Capture, "studio-primary");
            ScreenHost.AddButton(_panel, UiText.Get("photo.exit", "Exit photo mode"), Exit);
            ScreenHost.AddLabel(_panel, UiText.Get("photo.hint", "Move: WASD / left stick · Look: hold right mouse / right stick · Up/down: jump / crouch · Photo: P / Start · Exit: F2 / Select"), "studio-hint");
            ScreenHost.OnCancel(_root, Exit);
            ApplyFrame();
            _built = true;
            ScreenHost.SetVisible(_root, open);
        }

        void ApplyFrame()
        {
            if (_frame == null) return;
            foreach (string n in FrameNames) _frame.RemoveFromClassList("photo-frame-" + n.ToLowerInvariant());
            _frame.AddToClassList("photo-frame-" + FrameNames[_frameStyle].ToLowerInvariant());
        }

        void AddSlider(string key, string fallback, float min, float max, float value, Action<float> set)
        {
            var s = new Slider(UiText.Get(key, fallback), min, max) { value = Mathf.Clamp(value, min, max) };
            s.AddToClassList("studio-field");
            s.RegisterValueChangedCallback(e => set(e.newValue));
            _panel.Add(s);
        }

        void AddCycle(string key, string fallback, string[] names, Func<int> get, Action<int> set)
        {
            Button b = null;
            string label = UiText.Get(key, fallback);
            b = ScreenHost.AddButton(_panel, $"{label}: {UiText.Get(key + "." + names[get()].ToLowerInvariant(), names[get()])}", () =>
            {
                int next = (get() + 1) % names.Length;
                set(next);
                b.text = $"{label}: {UiText.Get(key + "." + names[next].ToLowerInvariant(), names[next])}";
            });
        }
    }
}
