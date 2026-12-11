using UnityEngine;
#if STARTER_INPUT_SYSTEM && ENABLE_INPUT_SYSTEM
using UnityEngine.InputSystem;
#endif

namespace Game.Starter
{
    /// <summary>
    /// Device-agnostic input for the starter controllers: keyboard + mouse and gamepad.
    /// Uses the Input System package (actions created in code, no .inputactions asset) when it is
    /// installed and enabled in Player Settings, otherwise the legacy Input Manager.
    /// Replace with your own action asset later; controllers only call these properties.
    /// </summary>
    public static class StarterInput
    {
        /// <summary>When false every query returns "no input" (cutscenes, menus).</summary>
        public static bool Enabled = true;

#if STARTER_INPUT_SYSTEM && ENABLE_INPUT_SYSTEM
        static InputAction s_move, s_lookStick, s_jump, s_sprint, s_crouch, s_interact, s_pause, s_fire;
        static bool s_ready;

        [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.SubsystemRegistration)]
        static void ResetStatics()
        {
            // With "Enter Play Mode Options" (no domain reload) statics survive; rebuild the actions.
            if (s_ready)
            {
                foreach (InputAction a in All()) a.Dispose();
            }
            s_ready = false;
            Enabled = true;
        }

        static InputAction[] All()
        {
            return new[] { s_move, s_lookStick, s_jump, s_sprint, s_crouch, s_interact, s_pause, s_fire };
        }

        static void Ensure()
        {
            if (s_ready) return;
            s_ready = true;
            s_move = new InputAction("Move", InputActionType.Value, expectedControlType: "Vector2");
            s_move.AddCompositeBinding("2DVector")
                .With("Up", "<Keyboard>/w").With("Down", "<Keyboard>/s")
                .With("Left", "<Keyboard>/a").With("Right", "<Keyboard>/d");
            s_move.AddCompositeBinding("2DVector")
                .With("Up", "<Keyboard>/upArrow").With("Down", "<Keyboard>/downArrow")
                .With("Left", "<Keyboard>/leftArrow").With("Right", "<Keyboard>/rightArrow");
            s_move.AddBinding("<Gamepad>/leftStick");

            s_lookStick = new InputAction("LookStick", InputActionType.Value, "<Gamepad>/rightStick", expectedControlType: "Vector2");
            s_jump = Button("Jump", "<Keyboard>/space", "<Gamepad>/buttonSouth");
            s_sprint = Button("Sprint", "<Keyboard>/leftShift", "<Gamepad>/leftStickPress");
            s_crouch = Button("Crouch", "<Keyboard>/leftCtrl", "<Keyboard>/c", "<Gamepad>/buttonEast");
            s_interact = Button("Interact", "<Keyboard>/e", "<Gamepad>/buttonWest");
            s_pause = Button("Pause", "<Keyboard>/escape", "<Gamepad>/start");
            s_fire = Button("Fire", "<Mouse>/leftButton", "<Gamepad>/rightTrigger");
            foreach (InputAction a in All()) a.Enable();
        }

        static InputAction Button(string name, params string[] bindings)
        {
            var a = new InputAction(name, InputActionType.Button);
            foreach (string b in bindings) a.AddBinding(b);
            return a;
        }

        public static Vector2 Move { get { if (!Enabled) return Vector2.zero; Ensure(); return Vector2.ClampMagnitude(s_move.ReadValue<Vector2>(), 1f); } }

        /// <summary>Mouse movement this frame in pixels.</summary>
        public static Vector2 MouseDelta { get { if (!Enabled || Mouse.current == null) return Vector2.zero; return Mouse.current.delta.ReadValue(); } }

        /// <summary>Right stick, -1..1 (multiply by degrees/second and deltaTime).</summary>
        public static Vector2 StickLook { get { if (!Enabled) return Vector2.zero; Ensure(); return s_lookStick.ReadValue<Vector2>(); } }

        /// <summary>Mouse wheel, + is away from the user (notches; ~1 per click).</summary>
        public static float Scroll
        {
            get
            {
                if (!Enabled || Mouse.current == null) return 0f;
                float y = Mouse.current.scroll.ReadValue().y;
                // Older Input System versions report platform units (120 per notch on Windows).
                return Mathf.Abs(y) >= 20f ? y / 120f : y;
            }
        }

        public static Vector2 PointerPosition { get { return Mouse.current != null ? Mouse.current.position.ReadValue() : Vector2.zero; } }

        public static bool JumpPressed { get { return Enabled && Pressed(ref s_jump); } }
        public static bool JumpHeld { get { return Enabled && Held(ref s_jump); } }
        public static bool JumpReleased { get { return Enabled && Released(ref s_jump); } }
        public static bool SprintHeld { get { return Enabled && Held(ref s_sprint); } }
        public static bool CrouchHeld { get { return Enabled && Held(ref s_crouch); } }
        public static bool CrouchPressed { get { return Enabled && Pressed(ref s_crouch); } }
        public static bool InteractPressed { get { return Enabled && Pressed(ref s_interact); } }
        public static bool FireHeld { get { return Enabled && Held(ref s_fire); } }
        public static bool FirePressed { get { return Enabled && Pressed(ref s_fire); } }

        /// <summary>Works even while <see cref="Enabled"/> is false so menus can always be closed.</summary>
        public static bool PausePressed { get { return Pressed(ref s_pause); } }

        static bool Pressed(ref InputAction a) { Ensure(); return a.WasPressedThisFrame(); }
        static bool Held(ref InputAction a) { Ensure(); return a.IsPressed(); }
        static bool Released(ref InputAction a) { Ensure(); return a.WasReleasedThisFrame(); }
#else
        public static Vector2 Move
        {
            get
            {
                if (!Enabled) return Vector2.zero;
                return Vector2.ClampMagnitude(new Vector2(Input.GetAxisRaw("Horizontal"), Input.GetAxisRaw("Vertical")), 1f);
            }
        }

        /// <summary>Mouse movement this frame in (approximate) pixels.</summary>
        public static Vector2 MouseDelta
        {
            get
            {
                if (!Enabled) return Vector2.zero;
                // The default Input Manager axes scale raw mouse deltas by 0.1.
                return new Vector2(Input.GetAxisRaw("Mouse X"), Input.GetAxisRaw("Mouse Y")) * 10f;
            }
        }

        /// <summary>Gamepad right stick needs custom Input Manager axes; zero by default.</summary>
        public static Vector2 StickLook { get { return Vector2.zero; } }

        public static float Scroll { get { return Enabled ? Input.mouseScrollDelta.y : 0f; } }
        public static Vector2 PointerPosition { get { return Input.mousePosition; } }

        public static bool JumpPressed { get { return Enabled && Input.GetButtonDown("Jump"); } }
        public static bool JumpHeld { get { return Enabled && Input.GetButton("Jump"); } }
        public static bool JumpReleased { get { return Enabled && Input.GetButtonUp("Jump"); } }
        public static bool SprintHeld { get { return Enabled && (Input.GetKey(KeyCode.LeftShift) || Input.GetKey(KeyCode.JoystickButton8)); } }
        public static bool CrouchHeld { get { return Enabled && (Input.GetKey(KeyCode.LeftControl) || Input.GetKey(KeyCode.C) || Input.GetKey(KeyCode.JoystickButton1)); } }
        public static bool CrouchPressed { get { return Enabled && (Input.GetKeyDown(KeyCode.LeftControl) || Input.GetKeyDown(KeyCode.C) || Input.GetKeyDown(KeyCode.JoystickButton1)); } }
        public static bool InteractPressed { get { return Enabled && (Input.GetKeyDown(KeyCode.E) || Input.GetKeyDown(KeyCode.JoystickButton2)); } }
        public static bool FireHeld { get { return Enabled && Input.GetMouseButton(0); } }
        public static bool FirePressed { get { return Enabled && Input.GetMouseButtonDown(0); } }
        public static bool PausePressed { get { return Input.GetKeyDown(KeyCode.Escape) || Input.GetKeyDown(KeyCode.JoystickButton7); } }
#endif
    }
}
