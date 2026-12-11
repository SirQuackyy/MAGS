using System;
using System.Reflection;
using Studio.Tweaks;
using UnityEngine;
using UnityEngine.Events;

namespace Game.Starter.Feel
{
    /// <summary>Implement on a controller to give <see cref="FeelMotionEvents"/> a fast grounded check.</summary>
    public interface IGroundedSource
    {
        bool IsGrounded { get; }
    }

    /// <summary>
    /// Raises <c>onJump</c> / <c>onLand</c> from any controller with a <c>bool IsGrounded</c>
    /// property (every starter controller has one) — so jump/land feel needs no controller changes.
    /// A jump is leaving the ground while moving up faster than <see cref="minJumpSpeed"/>; a
    /// landing needs at least <see cref="minAirTime"/> in the air. <see cref="LastLandingSpeed"/>
    /// is the fastest fall speed of the last airtime.
    /// </summary>
    [DisallowMultipleComponent]
    public sealed class FeelMotionEvents : MonoBehaviour
    {
        [Tooltip("Component with a public bool IsGrounded property (default: the first one on this object).")]
        [SerializeField] Component groundedSource;

        [Tweakable(0f, 10f, 0.1f, "Motion", Label = "Min jump speed")]
        public float minJumpSpeed = 1f;

        [Tweakable(0f, 1f, 0.01f, "Motion", Label = "Min air time (s)")]
        public float minAirTime = 0.08f;

        [Tweakable(0.5f, 40f, 0.5f, "Motion", Label = "Reference landing speed")]
        public float referenceLandingSpeed = 8f;

        [SerializeField] UnityEvent onJump = new UnityEvent();
        [SerializeField] UnityEvent onLand = new UnityEvent();

        public event Action Jumped;
        public event Action Landed;

        public float LastLandingSpeed { get; private set; }

        Func<bool> _grounded;
        bool _wasGrounded = true;
        bool _jumpChecked;
        float _airTime;
        float _lastY;
        float _fallSpeed;

        void Awake()
        {
            _grounded = Resolve();
            _lastY = transform.position.y;
            if (_grounded == null) Debug.LogWarning($"[Feel] {name}: FeelMotionEvents found no IsGrounded source", this);
        }

        Func<bool> Resolve()
        {
            Component c = groundedSource;
            if (c == null)
            {
                foreach (Component comp in GetComponents<Component>())
                {
                    if (comp == this || comp == null) continue;
                    if (comp is IGroundedSource || GroundedGetter(comp) != null)
                    {
                        c = comp;
                        break;
                    }
                }
            }
            if (c == null) return null;
            if (c is IGroundedSource g) return () => g.IsGrounded;
            MethodInfo getter = GroundedGetter(c);
            return getter == null ? null : (Func<bool>)Delegate.CreateDelegate(typeof(Func<bool>), c, getter);
        }

        static MethodInfo GroundedGetter(Component c)
        {
            PropertyInfo p = c.GetType().GetProperty("IsGrounded", BindingFlags.Instance | BindingFlags.Public);
            return p != null && p.PropertyType == typeof(bool) ? p.GetGetMethod() : null;
        }

        void Update()
        {
            if (_grounded == null) return;
            float dt = Time.deltaTime;
            if (dt <= 0f) return;
            float y = transform.position.y;
            float vy = (y - _lastY) / dt;
            _lastY = y;

            bool grounded = _grounded();
            if (_wasGrounded && !grounded)
            {
                _airTime = 0f;
                _fallSpeed = 0f;
                _jumpChecked = false;
            }
            if (!grounded)
            {
                _airTime += dt;
                if (!_jumpChecked)
                {
                    _jumpChecked = true;
                    if (vy >= minJumpSpeed)
                    {
                        onJump.Invoke();
                        Jumped?.Invoke();
                    }
                }
                _fallSpeed = Mathf.Max(_fallSpeed, -vy);
            }
            else if (!_wasGrounded && _airTime >= minAirTime)
            {
                LastLandingSpeed = _fallSpeed;
                onLand.Invoke();
                Landed?.Invoke();
            }
            _wasGrounded = grounded;
        }
    }
}
