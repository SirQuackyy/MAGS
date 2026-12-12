using System.Collections.Generic;
using UnityEngine;

namespace Game.Starter.PhysicsFx
{
    /// <summary>
    /// Switches a character between its Animator and the ragdoll built by the studio
    /// (<c>ragdoll_build</c>): <see cref="EnableRagdoll"/> on death or a big hit,
    /// <see cref="ApplyImpact"/> to knock it over at a hit point, and <see cref="Recover"/> to
    /// blend the bones back into animation.
    /// </summary>
    [DisallowMultipleComponent]
    public sealed class RagdollController : MonoBehaviour
    {
        [Tooltip("The character's Animator (found in children when empty).")]
        public Animator animator;
        [Tooltip("Start in ragdoll mode (e.g. corpses placed in a level).")]
        public bool startRagdolled;
        [Tooltip("Seconds to blend from the ragdoll pose back into animation.")]
        [Range(0f, 3f)] public float blendBackTime = 0.5f;
        [Tooltip("Colliders on the character root (CharacterController, capsule) disabled while ragdolled.")]
        public Collider[] rootColliders = new Collider[0];

        readonly List<Rigidbody> _bodies = new List<Rigidbody>();
        readonly List<Collider> _bodyColliders = new List<Collider>();
        Transform[] _bones = new Transform[0];
        Vector3[] _fromPos = new Vector3[0];
        Quaternion[] _fromRot = new Quaternion[0];
        float _blend = -1f;

        public bool IsRagdolled { get; private set; }

        void Awake()
        {
            if (animator == null) animator = GetComponentInChildren<Animator>();
            foreach (Rigidbody rb in GetComponentsInChildren<Rigidbody>(true))
            {
                if (rb.transform == transform) continue;
                _bodies.Add(rb);
                foreach (Collider c in rb.GetComponents<Collider>()) _bodyColliders.Add(c);
            }
            if (animator != null) _bones = animator.GetComponentsInChildren<Transform>(true);
            SetRagdoll(startRagdolled);
        }

        /// <summary>Turn the Animator off and let physics take the bones.</summary>
        public void EnableRagdoll() => SetRagdoll(true);

        /// <summary>Knock the character over: ragdoll on, impulse at the body closest to <paramref name="point"/>.</summary>
        public void ApplyImpact(Vector3 force, Vector3 point)
        {
            SetRagdoll(true);
            Rigidbody best = null;
            float bestD = float.MaxValue;
            foreach (Rigidbody rb in _bodies)
            {
                float d = (rb.worldCenterOfMass - point).sqrMagnitude;
                if (d < bestD) { bestD = d; best = rb; }
            }
            if (best != null) best.AddForceAtPosition(force, point, ForceMode.Impulse);
        }

        /// <summary>Blend from the current ragdoll pose back into animation.</summary>
        public void Recover()
        {
            if (!IsRagdolled) return;
            _fromPos = new Vector3[_bones.Length];
            _fromRot = new Quaternion[_bones.Length];
            for (int i = 0; i < _bones.Length; i++)
            {
                _fromPos[i] = _bones[i].localPosition;
                _fromRot[i] = _bones[i].localRotation;
            }
            SetRagdoll(false);
            _blend = blendBackTime > 0f ? 0f : -1f;
        }

        void SetRagdoll(bool on)
        {
            IsRagdolled = on;
            foreach (Rigidbody rb in _bodies)
            {
                rb.isKinematic = !on;
                if (!on)
                {
#if UNITY_6000_0_OR_NEWER
                    rb.linearVelocity = Vector3.zero;
#else
                    rb.velocity = Vector3.zero;
#endif
                    rb.angularVelocity = Vector3.zero;
                }
            }
            foreach (Collider c in _bodyColliders) c.enabled = on;
            foreach (Collider c in rootColliders)
            {
                if (c != null) c.enabled = !on;
            }
            if (animator != null) animator.enabled = !on;
        }

        void LateUpdate()
        {
            if (_blend < 0f || IsRagdolled) return;
            _blend += Time.deltaTime / Mathf.Max(blendBackTime, 1e-3f);
            float t = Mathf.Clamp01(_blend);
            int n = Mathf.Min(_bones.Length, _fromPos.Length);
            for (int i = 0; i < n; i++)
            {
                Transform b = _bones[i];
                if (b == null) continue;
                b.localPosition = Vector3.Lerp(_fromPos[i], b.localPosition, t);
                b.localRotation = Quaternion.Slerp(_fromRot[i], b.localRotation, t);
            }
            if (t >= 1f) _blend = -1f;
        }
    }
}
