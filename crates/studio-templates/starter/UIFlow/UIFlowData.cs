using System;

namespace Game.Starter.UIFlow
{
    /// <summary><c>flow.json</c> as written by the studio (JsonUtility-friendly).</summary>
    [Serializable]
    public sealed class UIFlowData
    {
        public int version;
        public string start;
        public UIFlowScreenData[] screens = Array.Empty<UIFlowScreenData>();
        public UIFlowEdgeData[] edges = Array.Empty<UIFlowEdgeData>();

        public UIFlowScreenData Screen(string id)
        {
            foreach (UIFlowScreenData s in screens)
            {
                if (s.id == id) return s;
            }
            return null;
        }
    }

    [Serializable]
    public sealed class UIFlowScreenData
    {
        public string id;
        public string title;
        /// <summary>full | modal | hud | overlay</summary>
        public string kind;
        /// <summary>none | fade | slide_left | slide_up | scale</summary>
        public string transition;
        /// <summary>pop | none | to (see <see cref="backTarget"/>)</summary>
        public string back;
        public string backTarget;
        public string defaultFocus;
        public UIFlowActionData[] actions = Array.Empty<UIFlowActionData>();

        /// <summary>Shown over the current screen instead of replacing it.</summary>
        public bool IsLayer => kind == "modal" || kind == "overlay";

        /// <summary>Receives keyboard/gamepad focus (HUDs and overlays don't).</summary>
        public bool TakesFocus => kind != "hud" && kind != "overlay";
    }

    [Serializable]
    public sealed class UIFlowActionData
    {
        public string element;
        /// <summary>navigate | open | back | quit | event</summary>
        public string verb;
        public string arg;
    }

    [Serializable]
    public sealed class UIFlowEdgeData
    {
        public string from;
        public string to;
        /// <summary>action | event | timer | button</summary>
        public string kind;
        public string arg;
        public float seconds;
    }
}
