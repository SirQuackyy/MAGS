using System;
using System.Collections.Generic;
using UnityEngine;

namespace Game.Starter
{
    /// <summary>
    /// Generic object pool (bullets, VFX, enemies, UI rows). Avoids per-spawn allocations and
    /// GC spikes. For prefabs use <see cref="PrefabPool{T}"/>.
    /// </summary>
    public sealed class ObjectPool<T> where T : class
    {
        readonly Stack<T> _free = new Stack<T>();
        readonly HashSet<T> _freeSet = new HashSet<T>();
        readonly Func<T> _create;
        readonly Action<T> _onGet, _onRelease, _onDestroy;
        readonly int _maxSize;

        public ObjectPool(Func<T> create, Action<T> onGet = null, Action<T> onRelease = null, Action<T> onDestroy = null,
            int prewarm = 0, int maxSize = 256)
        {
            _create = create ?? throw new ArgumentNullException(nameof(create));
            _onGet = onGet;
            _onRelease = onRelease;
            _onDestroy = onDestroy;
            _maxSize = Math.Max(1, maxSize);
            for (int i = 0; i < prewarm && i < _maxSize; i++)
            {
                T item = _create();
                CountAll++;
                _onRelease?.Invoke(item);
                _free.Push(item);
                _freeSet.Add(item);
            }
        }

        public int CountAll { get; private set; }
        public int CountInactive => _free.Count;
        public int CountActive => CountAll - _free.Count;

        public T Get()
        {
            T item;
            if (_free.Count > 0)
            {
                item = _free.Pop();
                _freeSet.Remove(item);
            }
            else
            {
                item = _create();
                CountAll++;
            }
            _onGet?.Invoke(item);
            return item;
        }

        public void Release(T item)
        {
            if (item == null) return;
            if (_freeSet.Contains(item))
            {
                Debug.LogWarning("[ObjectPool] item released twice");
                return;
            }
            _onRelease?.Invoke(item);
            if (_free.Count >= _maxSize)
            {
                _onDestroy?.Invoke(item);
                CountAll--;
                return;
            }
            _free.Push(item);
            _freeSet.Add(item);
        }

        public void Clear()
        {
            while (_free.Count > 0)
            {
                T item = _free.Pop();
                _onDestroy?.Invoke(item);
                CountAll--;
            }
            _freeSet.Clear();
        }
    }

    /// <summary>Pool of prefab instances: <c>Spawn</c> activates, <c>Despawn</c> deactivates.</summary>
    public sealed class PrefabPool<T> where T : Component
    {
        readonly ObjectPool<T> _pool;
        readonly Transform _parent;

        public PrefabPool(T prefab, Transform parent = null, int prewarm = 0, int maxSize = 256)
        {
            if (prefab == null) throw new ArgumentNullException(nameof(prefab));
            _parent = parent;
            _pool = new ObjectPool<T>(
                () => UnityEngine.Object.Instantiate(prefab, _parent),
                item => item.gameObject.SetActive(true),
                item => { if (item != null) item.gameObject.SetActive(false); },
                item => { if (item != null) UnityEngine.Object.Destroy(item.gameObject); },
                prewarm, maxSize);
        }

        public int CountActive => _pool.CountActive;

        public T Spawn(Vector3 position, Quaternion rotation)
        {
            T item = _pool.Get();
            item.transform.SetPositionAndRotation(position, rotation);
            return item;
        }

        public void Despawn(T item)
        {
            _pool.Release(item);
        }

        public void Clear()
        {
            _pool.Clear();
        }
    }
}
