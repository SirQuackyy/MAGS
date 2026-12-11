using UnityEngine;

namespace Game.Starter.Abilities
{
    /// <summary>
    /// A projectile launched by <see cref="AbilityRunner"/>: flies straight at a fixed speed, applies
    /// the ability's effects to the first thing it hits (trigger or collision, 3D or 2D) and spawns
    /// the ability's spawn-effect prefabs at the impact point.
    /// </summary>
    public sealed class AbilityProjectile : MonoBehaviour
    {
        AbilityRunner _owner;
        AbilityDefinition _ability;
        Vector3 _velocity;
        float _maxDistance;
        float _travelled;
        bool _done;

        public void Launch(AbilityRunner owner, AbilityDefinition ability, Vector3 direction, float speed, float maxDistance)
        {
            _owner = owner;
            _ability = ability;
            _velocity = direction.normalized * speed;
            _maxDistance = maxDistance;
        }

        void Update()
        {
            if (_done || _ability == null) return;
            Vector3 step = _velocity * Time.deltaTime;
            transform.position += step;
            _travelled += step.magnitude;
            if (_travelled >= _maxDistance) Finish();
        }

        void OnTriggerEnter(Collider other) => Impact(other.gameObject);

        void OnCollisionEnter(Collision collision) => Impact(collision.gameObject);

        void OnTriggerEnter2D(Collider2D other) => Impact(other.gameObject);

        void OnCollisionEnter2D(Collision2D collision) => Impact(collision.gameObject);

        void Impact(GameObject other)
        {
            if (_done || _owner == null || other == _owner.gameObject || other.transform.IsChildOf(_owner.transform)) return;
            _owner.ApplyEffects(_ability, other, transform.position);
            Finish();
        }

        void Finish()
        {
            _done = true;
            for (int i = 0; i < _ability.effects.Count; i++)
            {
                AbilityEffect e = _ability.effects[i];
                if (e.kind == EffectKind.Spawn && e.spawnPrefab != null) Instantiate(e.spawnPrefab, transform.position, transform.rotation);
            }
            Destroy(gameObject);
        }
    }
}
