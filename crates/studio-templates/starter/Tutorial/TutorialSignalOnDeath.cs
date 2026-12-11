using UnityEngine;

namespace Game.Starter
{
    /// <summary>
    /// Raises a tutorial signal when this object's <see cref="Health"/> dies — put it on a
    /// training dummy for a "defeat the dummy" step (signal id from <c>TutorialIds.Signals</c>).
    /// </summary>
    [RequireComponent(typeof(Health))]
    public sealed class TutorialSignalOnDeath : MonoBehaviour
    {
        public string signal = "dummy_defeated";

        Health _health;

        void Awake()
        {
            _health = GetComponent<Health>();
        }

        void OnEnable()
        {
            if (_health != null) _health.Died += OnDied;
        }

        void OnDisable()
        {
            if (_health != null) _health.Died -= OnDied;
        }

        void OnDied()
        {
            TutorialRunner.Signal(signal);
        }
    }
}
