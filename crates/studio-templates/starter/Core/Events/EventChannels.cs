using System;
using UnityEngine;
using UnityEngine.Events;

namespace Game.Starter
{
    /// <summary>
    /// ScriptableObject event channels: decoupled "something happened" messages between systems
    /// (UI ↔ gameplay ↔ audio) without scene references. Create one asset per event
    /// (Create > Game > Events > …), reference it from the sender and the listeners.
    /// </summary>
    public abstract class EventChannel<T> : ScriptableObject
    {
        [TextArea, SerializeField] string description = "";

        /// <summary>Raised with the value passed to <see cref="Raise"/>.</summary>
        public event Action<T> Raised;

        public string Description => description;

        public void Raise(T value)
        {
            Action<T> handlers = Raised;
            if (handlers != null) handlers(value);
        }
    }

    [CreateAssetMenu(menuName = "Game/Events/Void Event", fileName = "VoidEvent")]
    public sealed class VoidEventChannel : ScriptableObject
    {
        [TextArea, SerializeField] string description = "";

        public event Action Raised;

        public string Description => description;

        public void Raise()
        {
            Action handlers = Raised;
            if (handlers != null) handlers();
        }
    }

    [CreateAssetMenu(menuName = "Game/Events/Int Event", fileName = "IntEvent")]
    public sealed class IntEventChannel : EventChannel<int>
    {
    }

    [CreateAssetMenu(menuName = "Game/Events/Float Event", fileName = "FloatEvent")]
    public sealed class FloatEventChannel : EventChannel<float>
    {
    }

    [CreateAssetMenu(menuName = "Game/Events/String Event", fileName = "StringEvent")]
    public sealed class StringEventChannel : EventChannel<string>
    {
    }

    /// <summary>Scene-side listener: forwards a <see cref="VoidEventChannel"/> to a UnityEvent.</summary>
    public sealed class VoidEventListener : MonoBehaviour
    {
        [SerializeField] VoidEventChannel channel = null;
        [SerializeField] UnityEvent response = new UnityEvent();

        void OnEnable()
        {
            if (channel != null) channel.Raised += OnRaised;
        }

        void OnDisable()
        {
            if (channel != null) channel.Raised -= OnRaised;
        }

        void OnRaised()
        {
            response.Invoke();
        }
    }
}
