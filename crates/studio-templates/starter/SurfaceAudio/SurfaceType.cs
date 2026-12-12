using UnityEngine;

namespace Game.Starter.SurfaceAudio
{
    /// <summary>Marks an object's surface explicitly (wins over material / terrain / tag detection).</summary>
    public sealed class SurfaceType : MonoBehaviour
    {
        [Tooltip("A surface id from the SurfaceAudioMap (e.g. grass, metal).")]
        public string surfaceId = "";
    }
}
