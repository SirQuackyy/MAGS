using System.Collections;
using System.Collections.Generic;
using UnityEngine;
using UnityEngine.Events;

namespace Game.Starter.PhysicsFx
{
    /// <summary>
    /// A breakable prop: when its health runs out (<see cref="Damage"/>) or it is hit harder than
    /// <see cref="impactSpeed"/>, it swaps itself for its fractured prefab (built by the studio's
    /// <c>destructible_build</c> from a <c>fracture_mesh</c> FBX), throws the chunks apart with an
    /// explosion force, and fades them out after <see cref="chunkLifetime"/>. Fractured copies are
    /// pooled so repeated breaks don't allocate.
    /// </summary>
    public sealed class Destructible : MonoBehaviour
    {
        [Tooltip("Fractured version (chunks with Rigidbodies + convex colliders).")]
        public GameObject fracturedPrefab;
        [Tooltip("Damage needed to break it (0 = breaks on the first Damage call).")]
        [Min(0f)] public float health = 50f;
        [Tooltip("Relative collision speed (m/s) that breaks it; 0 = collisions never break it.")]
        [Min(0f)] public float impactSpeed = 8f;
        [Min(0f)] public float explosionForce = 250f;
        [Min(0f)] public float explosionRadius = 2f;
        [Tooltip("Seconds before the chunks fade away (0 = they stay).")]
        [Min(0f)] public float chunkLifetime = 6f;
        [Min(0f)] public float fadeDuration = 1.5f;
        [Tooltip("Fractured copies created up front (pooling).")]
        [Range(0, 16)] public int poolSize = 1;
        public UnityEvent onBroken = new UnityEvent();

        static readonly Dictionary<GameObject, Stack<FracturedPiece>> s_pool = new Dictionary<GameObject, Stack<FracturedPiece>>();
        bool _broken;

        public bool IsBroken => _broken;

        void Awake()
        {
            if (fracturedPrefab == null) return;
            Stack<FracturedPiece> pool = PoolFor(fracturedPrefab);
            while (pool.Count < poolSize) pool.Push(Create(fracturedPrefab));
        }

        static Stack<FracturedPiece> PoolFor(GameObject prefab)
        {
            if (!s_pool.TryGetValue(prefab, out Stack<FracturedPiece> s))
            {
                s = new Stack<FracturedPiece>();
                s_pool[prefab] = s;
            }
            return s;
        }

        static FracturedPiece Create(GameObject prefab)
        {
            GameObject go = Instantiate(prefab);
            go.SetActive(false);
            FracturedPiece p = go.GetComponent<FracturedPiece>();
            if (p == null) p = go.AddComponent<FracturedPiece>();
            p.Capture(prefab);
            return p;
        }

        /// <summary>Apply damage; breaks at the hit point when health reaches zero.</summary>
        public void Damage(float amount, Vector3 point)
        {
            if (_broken) return;
            health -= Mathf.Max(0f, amount);
            if (health <= 0f) Break(point);
        }

        /// <summary>Apply damage at the prop's centre.</summary>
        public void Damage(float amount) => Damage(amount, transform.position);

        void OnCollisionEnter(Collision c)
        {
            if (_broken || impactSpeed <= 0f) return;
            if (c.relativeVelocity.magnitude < impactSpeed) return;
            Vector3 point = c.contactCount > 0 ? c.GetContact(0).point : transform.position;
            Break(point);
        }

        /// <summary>Swap for the fractured prefab and blast the chunks away from <paramref name="point"/>.</summary>
        public void Break(Vector3 point)
        {
            if (_broken) return;
            _broken = true;
            if (fracturedPrefab != null)
            {
                Stack<FracturedPiece> pool = PoolFor(fracturedPrefab);
                FracturedPiece piece = pool.Count > 0 ? pool.Pop() : Create(fracturedPrefab);
                Transform t = piece.transform;
                t.SetPositionAndRotation(transform.position, transform.rotation);
                t.localScale = transform.lossyScale;
                Vector3 inherit = Vector3.zero;
                Rigidbody own = GetComponent<Rigidbody>();
#if UNITY_6000_0_OR_NEWER
                if (own != null) inherit = own.linearVelocity;
#else
                if (own != null) inherit = own.velocity;
#endif
                piece.Activate(inherit, point, explosionForce, explosionRadius, chunkLifetime, fadeDuration, pool);
            }
            onBroken.Invoke();
            gameObject.SetActive(false);
        }
    }
}
