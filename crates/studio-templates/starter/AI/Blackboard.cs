using System.Collections.Generic;
using System.Globalization;
using UnityEngine;

namespace Game.Starter.AI
{
    public enum BBType
    {
        Float,
        Bool,
        Vector3,
        Object,
    }

    /// <summary>
    /// Typed key/value store of one enemy. Keys are resolved to indices when the tree is built, so
    /// reads and writes during a tick don't allocate. Reserved keys (written by <see cref="EnemyBrain"/>):
    /// self, target, can_see, can_hear, last_seen, has_last_seen, health, home.
    /// </summary>
    public sealed class Blackboard
    {
        readonly Dictionary<string, int> _index = new Dictionary<string, int>();
        readonly List<string> _names = new List<string>();
        readonly List<BBType> _types = new List<BBType>();
        float[] _f = new float[0];
        bool[] _b = new bool[0];
        Vector3[] _v = new Vector3[0];
        Object[] _o = new Object[0];

        public int Count => _names.Count;

        public static bool TryParseType(string s, out BBType type)
        {
            switch ((s ?? "").Trim().ToLowerInvariant())
            {
                case "float":
                case "number":
                case "int":
                    type = BBType.Float;
                    return true;
                case "bool":
                case "boolean":
                    type = BBType.Bool;
                    return true;
                case "vector3":
                case "vec3":
                case "position":
                    type = BBType.Vector3;
                    return true;
                case "object":
                case "transform":
                case "gameobject":
                    type = BBType.Object;
                    return true;
                default:
                    type = BBType.Float;
                    return false;
            }
        }

        /// <summary>Add a key (existing keys keep their type) and return its index.</summary>
        public int Define(string name, BBType type)
        {
            if (_index.TryGetValue(name, out int existing)) return existing;
            int i = _names.Count;
            _index[name] = i;
            _names.Add(name);
            _types.Add(type);
            System.Array.Resize(ref _f, i + 1);
            System.Array.Resize(ref _b, i + 1);
            System.Array.Resize(ref _v, i + 1);
            System.Array.Resize(ref _o, i + 1);
            return i;
        }

        public int IndexOf(string name) => name != null && _index.TryGetValue(name, out int i) ? i : -1;
        public string NameAt(int i) => _names[i];
        public BBType TypeAt(int i) => _types[i];

        public float GetFloat(int i) => i >= 0 ? _f[i] : 0f;
        public bool GetBool(int i) => i >= 0 && _b[i];
        public Vector3 GetVector(int i) => i >= 0 ? _v[i] : Vector3.zero;
        public Object GetObject(int i) => i >= 0 ? _o[i] : null;

        public void SetFloat(int i, float v) { if (i >= 0) _f[i] = v; }
        public void SetBool(int i, bool v) { if (i >= 0) _b[i] = v; }
        public void SetVector(int i, Vector3 v) { if (i >= 0) _v[i] = v; }
        public void SetObject(int i, Object v) { if (i >= 0) _o[i] = v; }

        /// <summary>Position of a vector3 key, or of an object key (Transform / GameObject / Component).</summary>
        public bool TryGetPosition(int i, out Vector3 pos)
        {
            pos = Vector3.zero;
            if (i < 0) return false;
            if (_types[i] == BBType.Vector3)
            {
                pos = _v[i];
                return true;
            }
            if (_types[i] != BBType.Object || _o[i] == null) return false;
            if (_o[i] is Transform t) { pos = t.position; return true; }
            if (_o[i] is GameObject go) { pos = go.transform.position; return true; }
            if (_o[i] is Component c) { pos = c.transform.position; return true; }
            return false;
        }

        /// <summary>Transform of an object key (null when empty or not a scene object).</summary>
        public Transform GetTransform(int i)
        {
            Object o = GetObject(i);
            if (o is Transform t) return t;
            if (o is GameObject go) return go.transform;
            if (o is Component c) return c.transform;
            return null;
        }

        /// <summary>HasKey semantics: object not null, bool true, float non-zero, vector3 non-zero.</summary>
        public bool IsSet(int i)
        {
            if (i < 0) return false;
            switch (_types[i])
            {
                case BBType.Bool: return _b[i];
                case BBType.Float: return _f[i] != 0f;
                case BBType.Vector3: return _v[i] != Vector3.zero;
                default: return _o[i] != null;
            }
        }

        public void Clear(int i)
        {
            if (i < 0) return;
            _f[i] = 0f;
            _b[i] = false;
            _v[i] = Vector3.zero;
            _o[i] = null;
        }

        /// <summary>Number for utility scoring: floats as is, bools 0/1, others 0.</summary>
        public float AsNumber(int i)
        {
            if (i < 0) return 0f;
            switch (_types[i])
            {
                case BBType.Float: return _f[i];
                case BBType.Bool: return _b[i] ? 1f : 0f;
                default: return 0f;
            }
        }

        /// <summary>JSON literal of a value (debugger only — allocates).</summary>
        public string ValueJson(int i)
        {
            switch (_types[i])
            {
                case BBType.Float: return _f[i].ToString("0.###", CultureInfo.InvariantCulture);
                case BBType.Bool: return _b[i] ? "true" : "false";
                case BBType.Vector3:
                    return "[" + _v[i].x.ToString("0.##", CultureInfo.InvariantCulture) + "," + _v[i].y.ToString("0.##", CultureInfo.InvariantCulture) + "," + _v[i].z.ToString("0.##", CultureInfo.InvariantCulture) + "]";
                default:
                    return _o[i] == null ? "null" : "\"" + BTDebug.Escape(_o[i].name) + "\"";
            }
        }
    }
}
