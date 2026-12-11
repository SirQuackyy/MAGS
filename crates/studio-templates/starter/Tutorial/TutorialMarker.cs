using System.Collections.Generic;
using UnityEngine;

namespace Game.Starter
{
    /// <summary>
    /// A place a tutorial step points at: "Marker" steps complete when the Player-tagged object
    /// comes within <see cref="radius"/> (or enters this object's trigger collider), and a step's
    /// practice marker is where the player is moved when the step starts. Ids are listed in the
    /// generated <c>TutorialIds.Markers</c>.
    /// </summary>
    [DisallowMultipleComponent]
    public sealed class TutorialMarker : MonoBehaviour
    {
        static readonly List<TutorialMarker> s_all = new List<TutorialMarker>();

        [Tooltip("Marker id used by the tutorial plan (snake_case).")]
        public string id = "";
        [Min(0f)]
        public float radius = 1.5f;

        public static IReadOnlyList<TutorialMarker> All => s_all;

        public static TutorialMarker Find(string markerId)
        {
            if (string.IsNullOrEmpty(markerId)) return null;
            for (int i = 0; i < s_all.Count; i++)
            {
                if (s_all[i] != null && s_all[i].id == markerId) return s_all[i];
            }
            return null;
        }

        void OnEnable()
        {
            if (!s_all.Contains(this)) s_all.Add(this);
        }

        void OnDisable()
        {
            s_all.Remove(this);
        }

        void OnTriggerEnter(Collider other)
        {
            if (other.CompareTag("Player")) TutorialRunner.ReachMarker(id);
        }

        void OnTriggerEnter2D(Collider2D other)
        {
            if (other.CompareTag("Player")) TutorialRunner.ReachMarker(id);
        }

        void OnDrawGizmos()
        {
            Gizmos.color = new Color(1f, 0.8f, 0.2f, 0.8f);
            Gizmos.DrawWireSphere(transform.position, radius);
        }
    }
}
