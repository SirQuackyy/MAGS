using System;
using System.Reflection;
using UnityEngine;

namespace Game.Starter.Vehicles
{
    /// <summary>
    /// Points the cameras kit's rig at this vehicle when it is enabled: sets the rig's follow and
    /// look-at targets and switches <c>StudioCameraDirector</c> to <see cref="cameraState"/>
    /// (build a "drive" follow rig with camera_rig_build first). The cameras kit is found by name,
    /// so nothing happens when it isn't installed.
    /// </summary>
    [AddComponentMenu("Game/Vehicles/Vehicle Camera Hook")]
    public sealed class VehicleCameraHook : MonoBehaviour
    {
        [Tooltip("Camera rig / state id to use while driving.")]
        public string cameraState = "drive";
        [Tooltip("State to return to when this vehicle is disabled (empty = keep).")]
        public string exitState = "explore";
        public Transform lookAtOverride;

        void OnEnable()
        {
            Hook(cameraState, true);
        }

        void OnDisable()
        {
            if (!string.IsNullOrEmpty(exitState)) Hook(exitState, false);
        }

        void Hook(string state, bool target)
        {
            Type dirType = null;
            foreach (Assembly a in AppDomain.CurrentDomain.GetAssemblies())
            {
                dirType = a.GetType("Game.Starter.Cameras.StudioCameraDirector", false);
                if (dirType != null) break;
            }
            if (dirType == null) return;
            object director = dirType.GetProperty("Main", BindingFlags.Public | BindingFlags.Static)?.GetValue(null);
            if (director == null) return;
            if (target)
            {
                object rig = dirType.GetMethod("Rig", new[] { typeof(string) })?.Invoke(director, new object[] { state });
                if (rig != null)
                {
                    Type rigType = rig.GetType();
                    rigType.GetField("follow")?.SetValue(rig, transform);
                    rigType.GetField("lookAt")?.SetValue(rig, lookAtOverride != null ? lookAtOverride : transform);
                }
            }
            dirType.GetMethod("SetState", new[] { typeof(string) })?.Invoke(director, new object[] { state });
        }
    }
}
