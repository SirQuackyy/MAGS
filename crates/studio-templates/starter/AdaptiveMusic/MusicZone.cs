using UnityEngine;

namespace Game.Starter.Music
{
    /// <summary>
    /// Trigger area that switches the music state while the player is inside (3D or 2D trigger
    /// colliders), e.g. a "tension" zone before the boss room. No code needed.
    /// </summary>
    public sealed class MusicZone : MonoBehaviour
    {
        [Tooltip("State to switch to on enter (a state of the MusicSet).")]
        public string state = "tension";
        [Tooltip("Go back to the state that played before when the player leaves.")]
        public bool restorePreviousOnExit = true;
        [Tooltip("Only objects with this tag count (empty = anything).")]
        public string playerTag = "Player";

        string _previous = "";
        int _inside;

        bool Counts(GameObject g) => string.IsNullOrEmpty(playerTag) || g.CompareTag(playerTag);

        void Enter(GameObject g)
        {
            if (!Counts(g) || MusicDirector.Instance == null) return;
            if (_inside++ > 0) return;
            _previous = MusicDirector.Instance.CurrentState;
            MusicDirector.Instance.SetState(state);
        }

        void Exit(GameObject g)
        {
            if (!Counts(g) || MusicDirector.Instance == null || _inside == 0) return;
            if (--_inside > 0) return;
            if (restorePreviousOnExit && !string.IsNullOrEmpty(_previous) && MusicDirector.Instance.CurrentState == state)
            {
                MusicDirector.Instance.SetState(_previous);
            }
        }

        void OnTriggerEnter(Collider other) => Enter(other.gameObject);
        void OnTriggerExit(Collider other) => Exit(other.gameObject);
        void OnTriggerEnter2D(Collider2D other) => Enter(other.gameObject);
        void OnTriggerExit2D(Collider2D other) => Exit(other.gameObject);
    }
}
