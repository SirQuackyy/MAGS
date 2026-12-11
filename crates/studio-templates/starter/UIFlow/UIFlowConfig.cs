using System;
using System.Collections.Generic;
using UnityEngine;
using UnityEngine.UIElements;

namespace Game.Starter.UIFlow
{
    /// <summary>
    /// The generated screen flow: <c>flow.json</c> (screens, button actions, edges) plus the UXML of
    /// every screen. Written by GameDev Agent Studio's UI flow build
    /// (<c>Assets/_Project/UI/Flow/UIFlowConfig.asset</c>) — rebuild instead of editing by hand.
    /// </summary>
    [CreateAssetMenu(menuName = "Game/UI Flow Config", fileName = "UIFlowConfig")]
    public sealed class UIFlowConfig : ScriptableObject
    {
        public TextAsset flow;
        public List<UIFlowScreenAsset> screens = new List<UIFlowScreenAsset>();

        public VisualTreeAsset Find(string id)
        {
            foreach (UIFlowScreenAsset s in screens)
            {
                if (s != null && s.id == id) return s.uxml;
            }
            return null;
        }
    }

    [Serializable]
    public sealed class UIFlowScreenAsset
    {
        public string id;
        public VisualTreeAsset uxml;
    }
}
