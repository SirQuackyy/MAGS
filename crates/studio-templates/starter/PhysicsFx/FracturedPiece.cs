using System.Collections;
using System.Collections.Generic;
using UnityEngine;

namespace Game.Starter.PhysicsFx
{
    /// <summary>Runtime helper on a fractured instance: resets chunk poses, fades them out and returns to the pool.</summary>
    public sealed class FracturedPiece : MonoBehaviour
    {
        Rigidbody[] _bodies = new Rigidbody[0];
        Vector3[] _pos = new Vector3[0];
        Quaternion[] _rot = new Quaternion[0];
        Vector3[] _scale = new Vector3[0];

        internal void Capture(GameObject prefab)
        {
            _bodies = GetComponentsInChildren<Rigidbody>(true);
            _pos = new Vector3[_bodies.Length];
            _rot = new Quaternion[_bodies.Length];
            _scale = new Vector3[_bodies.Length];
            for (int i = 0; i < _bodies.Length; i++)
            {
                Transform t = _bodies[i].transform;
                _pos[i] = t.localPosition;
                _rot[i] = t.localRotation;
                _scale[i] = t.localScale;
            }
        }

        internal void Activate(Vector3 inherit, Vector3 point, float force, float radius, float lifetime, float fade, Stack<FracturedPiece> pool)
        {
            for (int i = 0; i < _bodies.Length; i++)
            {
                Transform t = _bodies[i].transform;
                t.localPosition = _pos[i];
                t.localRotation = _rot[i];
                t.localScale = _scale[i];
            }
            gameObject.SetActive(true);
            foreach (Rigidbody rb in _bodies)
            {
                rb.isKinematic = false;
#if UNITY_6000_0_OR_NEWER
                rb.linearVelocity = inherit;
#else
                rb.velocity = inherit;
#endif
                rb.angularVelocity = Vector3.zero;
                if (force > 0f) rb.AddExplosionForce(force, point, Mathf.Max(radius, 0.01f), 0.2f, ForceMode.Impulse);
            }
            StopAllCoroutines();
            if (lifetime > 0f) StartCoroutine(FadeOut(lifetime, fade, pool));
        }

        IEnumerator FadeOut(float lifetime, float fade, Stack<FracturedPiece> pool)
        {
            yield return new WaitForSeconds(lifetime);
            float t = 0f;
            while (t < fade)
            {
                t += Time.deltaTime;
                float k = 1f - Mathf.Clamp01(t / Mathf.Max(fade, 1e-3f));
                for (int i = 0; i < _bodies.Length; i++) _bodies[i].transform.localScale = _scale[i] * k;
                yield return null;
            }
            gameObject.SetActive(false);
            pool.Push(this);
        }
    }
}
