using System;
using System.Collections.Generic;

namespace Game.Starter
{
    /// <summary>One state of a <see cref="StateMachine"/>.</summary>
    public interface IState
    {
        void Enter();
        void Tick(float deltaTime);
        void Exit();
    }

    /// <summary>Inline state built from delegates — handy for small AIs and game flow.</summary>
    public sealed class ActionState : IState
    {
        readonly Action _enter, _exit;
        readonly Action<float> _tick;

        public ActionState(string name, Action enter = null, Action<float> tick = null, Action exit = null)
        {
            Name = name;
            _enter = enter;
            _tick = tick;
            _exit = exit;
        }

        public string Name { get; }

        public void Enter() { _enter?.Invoke(); }
        public void Tick(float deltaTime) { _tick?.Invoke(deltaTime); }
        public void Exit() { _exit?.Invoke(); }

        public override string ToString() => Name;
    }

    /// <summary>
    /// Minimal finite state machine with conditional transitions. Call <see cref="Tick"/> from
    /// Update. "Any" transitions are checked first, then the current state's own transitions.
    /// </summary>
    public sealed class StateMachine
    {
        sealed class Transition
        {
            public IState To;
            public Func<bool> Condition;
        }

        readonly Dictionary<IState, List<Transition>> _transitions = new Dictionary<IState, List<Transition>>();
        readonly List<Transition> _any = new List<Transition>();

        public IState Current { get; private set; }
        public float TimeInState { get; private set; }

        /// <summary>(from, to) after every state change.</summary>
        public event Action<IState, IState> Changed;

        public void AddTransition(IState from, IState to, Func<bool> condition)
        {
            if (!_transitions.TryGetValue(from, out List<Transition> list))
            {
                list = new List<Transition>();
                _transitions[from] = list;
            }
            list.Add(new Transition { To = to, Condition = condition });
        }

        public void AddAnyTransition(IState to, Func<bool> condition)
        {
            _any.Add(new Transition { To = to, Condition = condition });
        }

        public void SetState(IState state)
        {
            if (state == Current) return;
            IState previous = Current;
            previous?.Exit();
            Current = state;
            TimeInState = 0f;
            Current?.Enter();
            Changed?.Invoke(previous, Current);
        }

        public void Tick(float deltaTime)
        {
            IState next = FindTransition();
            if (next != null) SetState(next);
            TimeInState += deltaTime;
            Current?.Tick(deltaTime);
        }

        IState FindTransition()
        {
            foreach (Transition t in _any)
            {
                if (t.To != Current && t.Condition()) return t.To;
            }
            if (Current != null && _transitions.TryGetValue(Current, out List<Transition> list))
            {
                foreach (Transition t in list)
                {
                    if (t.Condition()) return t.To;
                }
            }
            return null;
        }
    }
}
