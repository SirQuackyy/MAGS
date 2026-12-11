using System;
using System.Collections.Generic;

namespace Game.Starter.UI
{
    /// <summary>A starter screen that can be opened on top of another (settings over pause, …).</summary>
    public interface IUiScreen
    {
        bool IsOpen { get; }
        void Show();
        void Hide();
    }

    /// <summary>
    /// Screen stack: <see cref="Push"/> hides the current top and shows the new screen;
    /// <see cref="Back"/> closes the top and shows the one below again. Esc / gamepad B on a
    /// starter screen calls <see cref="Back"/>.
    /// </summary>
    public static class UiStack
    {
        static readonly List<IUiScreen> s_stack = new List<IUiScreen>();

        public static event Action Changed;

        /// <summary>Frame of the last push/back (lets a pause key and a UI cancel in the same frame act once).</summary>
        public static int LastChangeFrame { get; private set; } = -10;

        [UnityEngine.RuntimeInitializeOnLoadMethod(UnityEngine.RuntimeInitializeLoadType.SubsystemRegistration)]
        static void ResetStatics()
        {
            s_stack.Clear();
            Changed = null;
            LastChangeFrame = -10;
        }

        public static int Count => s_stack.Count;

        public static IUiScreen Top => s_stack.Count > 0 ? s_stack[s_stack.Count - 1] : null;

        public static bool Contains(IUiScreen screen) => s_stack.Contains(screen);

        public static void Push(IUiScreen screen)
        {
            if (screen == null) return;
            s_stack.Remove(screen);
            if (Top != null) Top.Hide();
            s_stack.Add(screen);
            screen.Show();
            Notify();
        }

        /// <summary>Close the top screen; the one below is shown again. Returns false when empty.</summary>
        public static bool Back()
        {
            if (s_stack.Count == 0) return false;
            IUiScreen top = s_stack[s_stack.Count - 1];
            s_stack.RemoveAt(s_stack.Count - 1);
            top.Hide();
            if (Top != null) Top.Show();
            Notify();
            return true;
        }

        /// <summary>Remove a screen wherever it is (when it closes itself).</summary>
        public static void Remove(IUiScreen screen)
        {
            bool wasTop = Top == screen;
            if (!s_stack.Remove(screen)) return;
            if (wasTop && Top != null) Top.Show();
            Notify();
        }

        public static void Clear()
        {
            for (int i = s_stack.Count - 1; i >= 0; i--) s_stack[i].Hide();
            s_stack.Clear();
            Notify();
        }

        static void Notify()
        {
            LastChangeFrame = UnityEngine.Time.frameCount;
            Changed?.Invoke();
        }
    }
}
