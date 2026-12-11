using System;
using UnityEngine;

namespace Game.Starter
{
    /// <summary>
    /// Playtest telemetry for GameDev Agent Studio heatmaps. Call
    /// <c>StudioTelemetry.Event("death", transform.position)</c> wherever something worth mapping
    /// happens (deaths, damage, pickups, checkpoints, "stuck" moments). While a playtest is recorded
    /// in the Editor (Agent Studio › Record playtest, AI playtests), the Agent Bridge recorder
    /// subscribes to <see cref="Recorded"/> and stores the events in
    /// <c>Tests/Replays/&lt;name&gt;/log.json</c>; the studio's Heatmaps tab and the
    /// <c>playtest_heatmap</c> tool draw them over the level. Nothing is sent anywhere, and outside the
    /// Editor and development builds the calls do nothing.
    /// </summary>
    public static class StudioTelemetry
    {
        /// <summary>(event name, world position, optional data). The Agent Bridge recorder listens here.</summary>
        public static event Action<string, Vector3, string> Recorded;

        /// <summary>Record an event at a world position.</summary>
        public static void Event(string name, Vector3 position, string data = null)
        {
#if UNITY_EDITOR || DEVELOPMENT_BUILD
            if (string.IsNullOrEmpty(name)) return;
            Action<string, Vector3, string> handler = Recorded;
            if (handler == null) return;
            try
            {
                handler(name, position, data ?? "");
            }
            catch (Exception e)
            {
                Debug.LogException(e);
            }
#endif
        }

        /// <summary>Record an event at a component's position.</summary>
        public static void Event(string name, Component at, string data = null)
        {
            if (at != null) Event(name, at.transform.position, data);
        }
    }
}
