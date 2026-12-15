#if UNITY_6000_0_OR_NEWER && STUDIO_HAS_URP && (UNITY_EDITOR_OSX || UNITY_EDITOR_LINUX)
using UnityEditor;
#if STUDIO_HAS_INPUTSYSTEM && ENABLE_INPUT_SYSTEM
using UnityEngine.InputSystem;
using UnityEngine.InputSystem.LowLevel;
#endif

namespace Studio.AgentBridge
{
    // Only create a virtual device after an explicit Game click. A local
    // watchdog removes it even if the desktop disappears without a key-up.
    internal sealed class EditorKeys
    {
#if STUDIO_HAS_INPUTSYSTEM && ENABLE_INPUT_SYSTEM
        internal static bool Available => true;
        Keyboard keyboard;
        int previous;
        double expires;

        internal void Pump(int packet)
        {
            if (packet>=0) expires=EditorApplication.timeSinceStartup+0.45;
            if (!EditorApplication.isPlaying || EditorApplication.isPaused ||
                EditorApplication.timeSinceStartup>expires || packet==0)
            {
                Release();
                return;
            }
            if (packet<0 || (packet&128)==0 || previous==packet) return;
            if (keyboard==null || !keyboard.added) keyboard=InputSystem.AddDevice<Keyboard>("MAGS Preview");
            var state = new KeyboardState();
            if ((packet&1)!=0) state.Set(Key.W,true);
            if ((packet&2)!=0) state.Set(Key.A,true);
            if ((packet&4)!=0) state.Set(Key.S,true);
            if ((packet&8)!=0) state.Set(Key.D,true);
            InputSystem.QueueStateEvent(keyboard,state);
            previous=packet;
        }

        internal void Release()
        {
            if (keyboard!=null && keyboard.added)
            {
                InputSystem.ResetDevice(keyboard);
                InputSystem.RemoveDevice(keyboard);
            }
            keyboard=null;
            previous=0;
        }
#else
        internal static bool Available => false;
        internal void Pump(int packet) {}
        internal void Release() {}
#endif
    }
}
#endif
