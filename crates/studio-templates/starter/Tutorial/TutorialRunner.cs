using System;
using System.Collections.Generic;
using System.Globalization;
using System.Text;
using UnityEngine;
using UnityEngine.UIElements;
#if STARTER_INPUT_SYSTEM && ENABLE_INPUT_SYSTEM
using UnityEngine.InputSystem;
#endif
#if STARTER_TUTORIAL_LOCALIZATION
using UnityEngine.Localization.Settings;
using UnityEngine.Localization.Tables;
#endif

namespace Game.Starter
{
    /// <summary>
    /// Runs a <see cref="TutorialSequence"/>: a UI Toolkit prompt box near the bottom of the
    /// screen, one <see cref="TutorialStep"/> at a time.
    /// <list type="bullet">
    /// <item><c>{ActionName}</c> in prompts becomes the player's current binding for that input
    /// action (InputAction.GetBindingDisplayString), switching between keyboard/mouse and gamepad
    /// with the device the player last used.</item>
    /// <item>Steps complete on an action performed N times, reaching a <see cref="TutorialMarker"/>,
    /// a game <see cref="Signal"/> (e.g. <see cref="TutorialSignalOnDeath"/> on a training dummy) or
    /// a timer. A hint line appears when a step takes longer than its expected time.</item>
    /// <item>Skip (if allowed) and <see cref="Replay"/>; completion is stored with
    /// <see cref="TutorialProgress"/> (the save system). <see cref="Completed"/> is the hook for
    /// the rest of the first-time user experience.</item>
    /// <item>In the Editor and development builds every step event is logged as
    /// <c>[StudioTutorial] {json}</c>; GameDev Agent Studio's playtest recordings keep these lines
    /// and turn them into the tutorial funnel (time per step, retries, where players get stuck).</item>
    /// </list>
    /// <see cref="TutorialBootstrap"/> creates one automatically for the studio-generated tutorial.
    /// </summary>
    [DisallowMultipleComponent]
    public sealed class TutorialRunner : MonoBehaviour
    {
        public const string LogPrefix = "[StudioTutorial] ";
        /// <summary>String Table Collection the studio imports the prompts into.</summary>
        public const string TableName = "Tutorial";

        [SerializeField] TutorialSequence sequence = null;
#if STARTER_INPUT_SYSTEM && ENABLE_INPUT_SYSTEM
        [Tooltip("Optional action asset to read bindings from (default: the PlayerInput's actions, then any enabled action).")]
        [SerializeField] InputActionAsset actions = null;
#endif
        [Tooltip("Begin in Start() (a runner placed in a scene). The bootstrap-created runner begins immediately.")]
        [SerializeField] bool beginOnStart = true;
        [Tooltip("Start even if the tutorial was completed.")]
        [SerializeField] bool forceStart = false;
        [Tooltip("Log [StudioTutorial] step events in the Editor and development builds (the studio's tutorial funnel).")]
        [SerializeField] bool emitTelemetry = true;
        [Tooltip("Leave empty to create a scale-with-screen-size PanelSettings at run time.")]
        [SerializeField] PanelSettings panelSettings = null;
        [SerializeField] int sortingOrder = 90;

        public static TutorialRunner Instance { get; private set; }

        /// <summary>A step began (step, index).</summary>
        public static event Action<TutorialStep, int> StepStarted;
        /// <summary>A step was completed (step, index).</summary>
        public static event Action<TutorialStep, int> StepCompleted;
        /// <summary>The tutorial ended (sequence, skipped) — continue the first-time user experience here.</summary>
        public static event Action<TutorialSequence, bool> Completed;

        bool _running;
        bool _begun;
        int _index = -1;
        float _stepTime;
        int _progress;
        bool _hintShown;
        bool _signalled;
        bool _labelsDirty;
        bool _gamepadActive;
        bool _boundToAction;
        bool _legacyFailed;
        float _rebindIn;
        GameObject _player;
        float _playerLookupIn;

        UIDocument _document;
        VisualElement _overlay;
        VisualElement _box;
        Label _counter;
        Label _prompt;
        Label _hint;
        Button _skip;

#if STARTER_INPUT_SYSTEM && ENABLE_INPUT_SYSTEM
        InputAction _action;
#endif

        public TutorialSequence Sequence => sequence;
        public bool IsRunning => _running;
        public int StepIndex => _index;

        public TutorialStep CurrentStep
        {
            get
            {
                if (!_running || sequence == null || sequence.steps == null || _index < 0 || _index >= sequence.steps.Count) return null;
                return sequence.steps[_index];
            }
        }

        /// <summary>The prompt as shown (bindings resolved, no rich-text tags).</summary>
        public string CurrentPrompt { get; private set; } = "";

        [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.SubsystemRegistration)]
        static void ResetStatics()
        {
            Instance = null;
            StepStarted = null;
            StepCompleted = null;
            Completed = null;
        }

        // ------------------------------------------------------------------ static API

        /// <summary>Complete the current step if it waits for this signal (e.g. "dummy_defeated").</summary>
        public static void Signal(string signalId)
        {
            TutorialRunner r = Instance;
            TutorialStep s = r != null ? r.CurrentStep : null;
            if (s != null && s.trigger == TutorialTrigger.Signal && s.target == signalId) r._signalled = true;
        }

        /// <summary>Called by <see cref="TutorialMarker"/> triggers.</summary>
        public static void ReachMarker(string markerId)
        {
            TutorialRunner r = Instance;
            TutorialStep s = r != null ? r.CurrentStep : null;
            if (s != null && s.trigger == TutorialTrigger.Marker && s.target == markerId) r._signalled = true;
        }

        /// <summary>Tell the funnel the player failed and retries the current step (died, fell off, …).</summary>
        public static void ReportRetry(string reason)
        {
            TutorialRunner r = Instance;
            TutorialStep s = r != null ? r.CurrentStep : null;
            if (s != null) r.Emit("step_retry", s, r._index, 0, 0, reason, -1f);
        }

        // ------------------------------------------------------------------ lifecycle

        void Awake()
        {
            if (Instance != null && Instance != this)
            {
                Debug.LogWarning("[Tutorial] a TutorialRunner already exists; removing the duplicate on " + name);
                Destroy(this);
                return;
            }
            Instance = this;
        }

        void Start()
        {
            if (beginOnStart && !_begun) Begin(sequence, forceStart || TutorialBootstrap.ForceRequested());
        }

        void OnEnable()
        {
#if STARTER_INPUT_SYSTEM && ENABLE_INPUT_SYSTEM
            InputSystem.onActionChange -= OnActionChange;
            InputSystem.onActionChange += OnActionChange;
#endif
            _labelsDirty = true;
            if (_running) BindAction(CurrentStep);
        }

        void OnDisable()
        {
#if STARTER_INPUT_SYSTEM && ENABLE_INPUT_SYSTEM
            InputSystem.onActionChange -= OnActionChange;
#endif
            UnbindAction();
        }

        void OnDestroy()
        {
            if (_running) Emit("run_abort", CurrentStep, _index, 0, 0, "destroyed", -1f);
            if (Instance == this) Instance = null;
        }

        /// <summary>Start the tutorial (<paramref name="seq"/> null = the assigned one, else Resources/StudioTutorial).</summary>
        public void Begin(TutorialSequence seq, bool force)
        {
            _begun = true;
            if (seq != null) sequence = seq;
            if (sequence == null) sequence = Resources.Load<TutorialSequence>(TutorialBootstrap.ResourceName);
            if (sequence == null || sequence.steps == null || sequence.steps.Count == 0)
            {
                Debug.LogWarning("[Tutorial] no tutorial steps (build the tutorial in GameDev Agent Studio or assign a TutorialSequence)");
                return;
            }
            if (!force && TutorialProgress.IsCompleted(sequence.sequenceId)) return;
            UnbindAction();
            _gamepadActive = InitialGamepad();
            EnsureDocument();
            _running = true;
            Emit("run_start", null, -1, sequence.steps.Count, 0, force ? "forced" : null, -1f);
            EnterStep(0);
        }

        /// <summary>Skip the rest of the tutorial (it counts as completed).</summary>
        public void Skip()
        {
            if (!_running) return;
            TutorialStep s = CurrentStep;
            if (s != null) Emit("step_skip", s, _index, 0, 0, null, _stepTime);
            Finish(true);
        }

        /// <summary>Skip only the current step.</summary>
        public void SkipStep()
        {
            TutorialStep s = CurrentStep;
            if (s == null) return;
            Emit("step_skip", s, _index, 0, 0, null, _stepTime);
            EnterStep(_index + 1);
        }

        /// <summary>Forget completion and play the tutorial again (e.g. from a settings menu).</summary>
        public void Replay()
        {
            if (sequence != null) TutorialProgress.SetCompleted(sequence.sequenceId, false);
            _running = false;
            Begin(sequence, true);
        }

        void EnterStep(int i)
        {
            UnbindAction();
            while (i < sequence.steps.Count && sequence.steps[i] == null) i++;
            _index = i;
            if (i >= sequence.steps.Count)
            {
                Finish(false);
                return;
            }
            TutorialStep s = sequence.steps[i];
            _stepTime = 0f;
            _progress = 0;
            _hintShown = false;
            _signalled = false;
            _legacyFailed = false;
            MoveToPracticeMarker(s);
            BindAction(s);
            Refresh();
            Emit("step_start", s, i, 0, 0, null, -1f);
            if (StepStarted != null) StepStarted(s, i);
        }

        void Complete(TutorialStep s)
        {
            Emit("step_complete", s, _index, 0, 0, null, _stepTime);
            if (StepCompleted != null) StepCompleted(s, _index);
            EnterStep(_index + 1);
        }

        void Finish(bool skipped)
        {
            UnbindAction();
            _running = false;
            CurrentPrompt = "";
            ShowBox(false);
            TutorialProgress.SetCompleted(sequence.sequenceId, true);
            Emit("run_complete", null, -1, 0, 0, skipped ? "skipped" : "completed", -1f);
            if (Completed != null) Completed(sequence, skipped);
        }

        void Update()
        {
            if (!_running) return;
            TutorialStep s = CurrentStep;
            if (s == null)
            {
                EnterStep(_index + 1);
                return;
            }
            _stepTime += Time.deltaTime;
            if (_overlay == null || _overlay.panel == null) _labelsDirty = true;
            if (!_hintShown && !string.IsNullOrEmpty(s.hint) && _stepTime >= Mathf.Max(1, s.expectedSeconds))
            {
                _hintShown = true;
                _labelsDirty = true;
            }
            if (s.trigger == TutorialTrigger.Action && !_boundToAction)
            {
                _rebindIn -= Time.unscaledDeltaTime;
                if (_rebindIn <= 0f)
                {
                    _rebindIn = 1f;
                    BindAction(s); // actions created lazily (e.g. StarterInput) appear after the first frames
                }
                if (!_boundToAction) PollLegacy(s);
            }
            if (StepDone(s))
            {
                Complete(s);
                return;
            }
            if (_labelsDirty) Refresh();
        }

        bool StepDone(TutorialStep s)
        {
            switch (s.trigger)
            {
                case TutorialTrigger.Action:
                    return _progress >= Mathf.Max(1, s.count);
                case TutorialTrigger.Marker:
                    return _signalled || NearMarker(s.target);
                case TutorialTrigger.Signal:
                    return _signalled;
                case TutorialTrigger.Timer:
                    return _stepTime >= Mathf.Max(1, s.count);
                default:
                    return false;
            }
        }

        void Progress()
        {
            TutorialStep s = CurrentStep;
            if (s == null) return;
            _progress++;
            Emit("step_progress", s, _index, _progress, Mathf.Max(1, s.count), null, -1f);
        }

        // ------------------------------------------------------------------ input

        void BindAction(TutorialStep s)
        {
            UnbindAction();
            if (s == null || s.trigger != TutorialTrigger.Action) return;
#if STARTER_INPUT_SYSTEM && ENABLE_INPUT_SYSTEM
            _action = FindAction(s.target);
            if (_action != null)
            {
                _action.performed += OnPerformed;
                _boundToAction = true;
            }
#endif
        }

        void UnbindAction()
        {
#if STARTER_INPUT_SYSTEM && ENABLE_INPUT_SYSTEM
            if (_action != null) _action.performed -= OnPerformed;
            _action = null;
#endif
            _boundToAction = false;
        }

        /// <summary>Legacy Input Manager fallback (no Input System, or the action is not found).</summary>
        void PollLegacy(TutorialStep s)
        {
            if (_legacyFailed || string.IsNullOrEmpty(s.target)) return;
            try
            {
                if (string.Equals(s.target, "Move", StringComparison.OrdinalIgnoreCase))
                {
                    if (Mathf.Abs(Input.GetAxisRaw("Horizontal")) + Mathf.Abs(Input.GetAxisRaw("Vertical")) > 0.5f) Progress();
                }
                else if (Input.GetButtonDown(s.target))
                {
                    Progress();
                }
            }
            catch (Exception)
            {
                _legacyFailed = true; // no such button, or the legacy Input Manager is disabled
            }
        }

#if STARTER_INPUT_SYSTEM && ENABLE_INPUT_SYSTEM
        void OnPerformed(InputAction.CallbackContext ctx)
        {
            Progress();
        }

        void OnActionChange(object obj, InputActionChange change)
        {
            if (change != InputActionChange.ActionPerformed) return;
            var a = obj as InputAction;
            InputControl c = a != null ? a.activeControl : null;
            if (c == null || c.device == null) return;
            bool pad = c.device is Gamepad || c.device is Joystick;
            if (pad != _gamepadActive)
            {
                _gamepadActive = pad;
                _labelsDirty = true;
            }
        }

        InputAction FindAction(string actionName)
        {
            if (string.IsNullOrEmpty(actionName)) return null;
            InputAction a = null;
            if (actions != null) a = actions.FindAction(actionName, false);
            if (a == null)
            {
                var players = PlayerInput.all;
                for (int i = 0; i < players.Count && a == null; i++)
                {
                    if (players[i] != null && players[i].actions != null) a = players[i].actions.FindAction(actionName, false);
                }
            }
            if (a == null)
            {
                List<InputAction> enabled = InputSystem.ListEnabledActions();
                for (int i = 0; i < enabled.Count && a == null; i++)
                {
                    if (string.Equals(enabled[i].name, actionName, StringComparison.OrdinalIgnoreCase)) a = enabled[i];
                }
            }
            return a;
        }

        static bool IsGamepadPath(string path)
        {
            string p = path.ToLowerInvariant();
            return p.Contains("gamepad") || p.Contains("controller>") || p.StartsWith("<joystick>", StringComparison.Ordinal) || p.Contains("xinput");
        }

        static string DisplayFor(InputAction a, bool gamepad)
        {
            var bindings = a.bindings;
            for (int i = 0; i < bindings.Count; i++)
            {
                InputBinding b = bindings[i];
                if (b.isPartOfComposite) continue;
                string path = b.isComposite ? (i + 1 < bindings.Count ? bindings[i + 1].effectivePath : "") : b.effectivePath;
                if (string.IsNullOrEmpty(path) || IsGamepadPath(path) != gamepad) continue;
                string s = a.GetBindingDisplayString(i);
                if (!string.IsNullOrEmpty(s)) return s;
            }
            return null;
        }

        bool InitialGamepad()
        {
            var players = PlayerInput.all;
            if (players.Count > 0 && players[0] != null && !string.IsNullOrEmpty(players[0].currentControlScheme))
                return players[0].currentControlScheme.IndexOf("pad", StringComparison.OrdinalIgnoreCase) >= 0;
            return Keyboard.current == null && Gamepad.current != null;
        }
#else
        bool InitialGamepad()
        {
            return false;
        }
#endif

        /// <summary>Label for <c>{actionName}</c>: the current binding, else the name itself.</summary>
        string BindingLabel(string actionName)
        {
#if STARTER_INPUT_SYSTEM && ENABLE_INPUT_SYSTEM
            InputAction a = FindAction(actionName);
            if (a != null)
            {
                string label = DisplayFor(a, _gamepadActive);
                if (string.IsNullOrEmpty(label)) label = DisplayFor(a, !_gamepadActive);
                if (!string.IsNullOrEmpty(label)) return label;
            }
#endif
            return actionName;
        }

        string Resolve(string text)
        {
            if (string.IsNullOrEmpty(text)) return "";
            if (text.IndexOf('{') < 0) return text;
            var sb = new StringBuilder(text.Length + 16);
            int i = 0;
            while (i < text.Length)
            {
                int open = text.IndexOf('{', i);
                int close = open >= 0 ? text.IndexOf('}', open + 1) : -1;
                if (open < 0 || close < 0)
                {
                    sb.Append(text, i, text.Length - i);
                    break;
                }
                sb.Append(text, i, open - i);
                string actionName = text.Substring(open + 1, close - open - 1).Trim();
                sb.Append("<b>").Append(BindingLabel(actionName)).Append("</b>");
                i = close + 1;
            }
            return sb.ToString();
        }

        static string Localize(string key, string fallback)
        {
#if STARTER_TUTORIAL_LOCALIZATION
            if (!string.IsNullOrEmpty(key))
            {
                try
                {
                    if (LocalizationSettings.HasSettings)
                    {
                        StringTable table = LocalizationSettings.StringDatabase.GetTable(TableName);
                        StringTableEntry entry = table != null ? table.GetEntry(key) : null;
                        if (entry != null)
                        {
                            string v = entry.GetLocalizedString();
                            if (!string.IsNullOrEmpty(v)) return v;
                        }
                    }
                }
                catch (Exception)
                {
                    // no table yet, or a platform without synchronous loading (WebGL): source text
                }
            }
#endif
            return fallback ?? "";
        }

        // ------------------------------------------------------------------ world

        GameObject Player()
        {
            if (_player != null) return _player;
            _playerLookupIn -= Time.unscaledDeltaTime;
            if (_playerLookupIn > 0f) return null;
            _playerLookupIn = 1f;
            _player = GameObject.FindWithTag("Player");
            return _player;
        }

        bool NearMarker(string markerId)
        {
            TutorialMarker m = TutorialMarker.Find(markerId);
            GameObject p = m != null ? Player() : null;
            if (p == null) return false;
            return (p.transform.position - m.transform.position).sqrMagnitude <= m.radius * m.radius;
        }

        void MoveToPracticeMarker(TutorialStep s)
        {
            if (string.IsNullOrEmpty(s.practiceMarker)) return;
            TutorialMarker m = TutorialMarker.Find(s.practiceMarker);
            _playerLookupIn = 0f;
            GameObject p = m != null ? Player() : null;
            if (p == null) return;
            var cc = p.GetComponent<CharacterController>();
            bool wasEnabled = cc != null && cc.enabled;
            if (wasEnabled) cc.enabled = false;
            p.transform.position = m.transform.position;
            if (wasEnabled) cc.enabled = true;
            Physics.SyncTransforms();
            Physics2D.SyncTransforms();
        }

        // ------------------------------------------------------------------ UI

        void EnsureDocument()
        {
            if (_document != null) return;
            _document = GetComponent<UIDocument>();
            if (_document == null) _document = gameObject.AddComponent<UIDocument>();
            if (_document.panelSettings == null)
            {
                if (panelSettings == null)
                {
                    panelSettings = ScriptableObject.CreateInstance<PanelSettings>();
                    panelSettings.scaleMode = PanelScaleMode.ScaleWithScreenSize;
                    panelSettings.referenceResolution = new Vector2Int(1920, 1080);
                }
                _document.panelSettings = panelSettings;
            }
            _document.sortingOrder = sortingOrder;
        }

        void BuildUi()
        {
            VisualElement root = _document != null ? _document.rootVisualElement : null;
            if (root == null) return;
            var overlay = new VisualElement { name = "tutorial-root" };
            overlay.pickingMode = PickingMode.Ignore;
            overlay.style.position = Position.Absolute;
            overlay.style.left = 0;
            overlay.style.right = 0;
            overlay.style.top = 0;
            overlay.style.bottom = 0;
            overlay.style.alignItems = Align.Center;
            overlay.style.justifyContent = Justify.FlexEnd;
            overlay.style.paddingBottom = 72;

            var box = new VisualElement { name = "tutorial-box" };
            box.style.maxWidth = new Length(70f, LengthUnit.Percent);
            box.style.alignItems = Align.Center;
            box.style.paddingLeft = 28;
            box.style.paddingRight = 28;
            box.style.paddingTop = 14;
            box.style.paddingBottom = 14;
            box.style.borderTopLeftRadius = 12;
            box.style.borderTopRightRadius = 12;
            box.style.borderBottomLeftRadius = 12;
            box.style.borderBottomRightRadius = 12;
            box.style.backgroundColor = new Color(0.08f, 0.09f, 0.12f, 0.88f);

            _counter = new Label { name = "tutorial-counter" };
            _counter.style.fontSize = 18;
            _counter.style.color = new Color(0.65f, 0.68f, 0.75f, 1f);
            _prompt = new Label { name = "tutorial-prompt" };
            _prompt.style.fontSize = 30;
            _prompt.style.color = Color.white;
            _prompt.style.whiteSpace = WhiteSpace.Normal;
            _prompt.style.unityTextAlign = TextAnchor.MiddleCenter;
            _hint = new Label { name = "tutorial-hint" };
            _hint.style.fontSize = 22;
            _hint.style.marginTop = 6;
            _hint.style.color = new Color(1f, 0.86f, 0.5f, 1f);
            _hint.style.whiteSpace = WhiteSpace.Normal;
            _hint.style.unityTextAlign = TextAnchor.MiddleCenter;
            _skip = new Button(Skip) { name = "tutorial-skip", text = "Skip tutorial" };
            _skip.style.marginTop = 10;
            _skip.style.fontSize = 16;

            box.Add(_counter);
            box.Add(_prompt);
            box.Add(_hint);
            box.Add(_skip);
            overlay.Add(box);
            root.Add(overlay);
            _overlay = overlay;
            _box = box;
        }

        void Refresh()
        {
            _labelsDirty = false;
            TutorialStep s = CurrentStep;
            if (s == null)
            {
                CurrentPrompt = "";
                ShowBox(false);
                return;
            }
            string prompt = Resolve(Localize(s.promptKey, s.prompt));
            CurrentPrompt = prompt.Replace("<b>", "").Replace("</b>", "");
            EnsureDocument();
            if (_overlay == null || _overlay.panel == null) BuildUi();
            if (_prompt == null || _overlay == null || _overlay.panel == null)
            {
                _labelsDirty = true; // the UIDocument is not ready yet: try again next frame
                return;
            }
            int total = sequence.steps.Count;
            _counter.text = total > 1 ? (_index + 1).ToString(CultureInfo.InvariantCulture) + " / " + total.ToString(CultureInfo.InvariantCulture) : "";
            _prompt.text = prompt;
            bool hint = _hintShown && !string.IsNullOrEmpty(s.hint);
            _hint.text = hint ? Resolve(Localize(s.hintKey, s.hint)) : "";
            _hint.style.display = hint ? DisplayStyle.Flex : DisplayStyle.None;
            _skip.style.display = sequence.allowSkip ? DisplayStyle.Flex : DisplayStyle.None;
            ShowBox(true);
        }

        void ShowBox(bool visible)
        {
            if (_box != null) _box.style.display = visible ? DisplayStyle.Flex : DisplayStyle.None;
        }

        // ------------------------------------------------------------------ telemetry

        void Emit(string evt, TutorialStep s, int index, int n, int need, string reason, float sec)
        {
            if (!emitTelemetry || !(Application.isEditor || Debug.isDebugBuild)) return;
            var sb = new StringBuilder(160);
            sb.Append("{\"e\":\"").Append(evt).Append('"');
            if (sequence != null) AppendString(sb, "seq", sequence.sequenceId);
            if (s != null) AppendString(sb, "id", s.id);
            sb.Append(",\"i\":").Append(index.ToString(CultureInfo.InvariantCulture));
            if (n > 0 || need > 0)
            {
                sb.Append(",\"n\":").Append(n.ToString(CultureInfo.InvariantCulture));
                sb.Append(",\"need\":").Append(need.ToString(CultureInfo.InvariantCulture));
            }
            if (!string.IsNullOrEmpty(reason)) AppendString(sb, "reason", reason);
            if (sec >= 0f) sb.Append(",\"sec\":").Append(sec.ToString("0.###", CultureInfo.InvariantCulture));
            sb.Append('}');
            Debug.Log(LogPrefix + sb);
        }

        static void AppendString(StringBuilder sb, string key, string value)
        {
            sb.Append(",\"").Append(key).Append("\":\"");
            if (value != null)
            {
                foreach (char c in value)
                {
                    switch (c)
                    {
                        case '"': sb.Append("\\\""); break;
                        case '\\': sb.Append("\\\\"); break;
                        case '\n': sb.Append("\\n"); break;
                        case '\r': sb.Append("\\r"); break;
                        case '\t': sb.Append("\\t"); break;
                        default:
                            if (c < ' ') sb.Append("\\u").Append(((int)c).ToString("x4", CultureInfo.InvariantCulture));
                            else sb.Append(c);
                            break;
                    }
                }
            }
            sb.Append('"');
        }
    }
}
