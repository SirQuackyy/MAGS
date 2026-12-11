using System.Collections.Generic;
using UnityEngine;
using UnityEngine.UIElements;

namespace Game.Starter.UIFlow
{
    /// <summary>
    /// Spatial d-pad / arrow-key focus navigation — the same rule GameDev Agent Studio's UI flow
    /// check uses: among focusable elements whose centre lies strictly in the pressed direction,
    /// pick the smallest <c>forward distance + 2 × sideways offset</c> (document order breaks ties).
    /// </summary>
    public static class UIFlowNavigation
    {
        public enum Direction
        {
            Up,
            Down,
            Left,
            Right,
        }

        /// <summary>Focusable, enabled, visible controls under <paramref name="root"/> in document order.</summary>
        public static List<VisualElement> Focusables(VisualElement root)
        {
            var list = new List<VisualElement>();
            root.Query<VisualElement>().ForEach(e =>
            {
                if (e.focusable && e.canGrabFocus && e.enabledInHierarchy && e.visible && e.resolvedStyle.display != DisplayStyle.None && IsControl(e))
                {
                    list.Add(e);
                }
            });
            return list;
        }

        /// <summary>Whole controls only — not the inner parts of a Slider, TextField or ListView.</summary>
        static bool IsControl(VisualElement e)
        {
            for (VisualElement p = e.parent; p != null; p = p.parent)
            {
                if (p is BaseField<float> || p is BaseField<bool> || p is BaseField<string> || p is BaseField<int> || p is ListView || p is Button) return false;
            }
            return true;
        }

        public static VisualElement Next(IList<VisualElement> candidates, VisualElement from, Direction d)
        {
            Vector2 c = from.worldBound.center;
            VisualElement best = null;
            float bestScore = float.MaxValue;
            foreach (VisualElement e in candidates)
            {
                if (e == from) continue;
                Vector2 delta = e.worldBound.center - c;
                float forward;
                float side;
                switch (d)
                {
                    case Direction.Right:
                        forward = delta.x;
                        side = Mathf.Abs(delta.y);
                        break;
                    case Direction.Left:
                        forward = -delta.x;
                        side = Mathf.Abs(delta.y);
                        break;
                    case Direction.Down:
                        forward = delta.y;
                        side = Mathf.Abs(delta.x);
                        break;
                    default:
                        forward = -delta.y;
                        side = Mathf.Abs(delta.x);
                        break;
                }
                if (forward <= 0.5f) continue;
                float score = forward + 2f * side;
                if (score < bestScore - 0.01f)
                {
                    bestScore = score;
                    best = e;
                }
            }
            return best;
        }
    }
}
