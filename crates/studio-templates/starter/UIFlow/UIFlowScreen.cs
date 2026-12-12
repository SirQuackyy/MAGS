using UnityEngine.UIElements;

namespace Game.Starter.UIFlow
{
    /// <summary>
    /// Per-screen controller: subclass it (the studio generates one per screen in
    /// <c>Assets/_Project/Scripts/UI/Flow/</c>), return the screen id from <see cref="ScreenId"/>,
    /// and bind values in <see cref="OnShow"/>. The router finds subclasses by reflection — keep a
    /// parameterless constructor and <c>[UnityEngine.Scripting.Preserve]</c> for IL2CPP builds.
    /// Buttons are wired by the router from flow.json; you don't need to hook them up here.
    /// </summary>
    public abstract class UIFlowScreen
    {
        public abstract string ScreenId { get; }

        /// <summary>The router showing this screen.</summary>
        public UIFlowRouter Router { get; internal set; }

        /// <summary>Called every time the screen is shown; <paramref name="root"/> is a fresh instance of its UXML.</summary>
        protected internal virtual void OnShow(VisualElement root)
        {
        }

        /// <summary>Called when the screen is removed (navigated away from or closed).</summary>
        protected internal virtual void OnHide()
        {
        }
    }
}
