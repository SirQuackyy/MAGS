using System.Collections.Generic;
using UnityEngine;

namespace Game.Starter
{
    /// <summary>
    /// An ordered tutorial. The studio generates Resources/StudioTutorial.asset, which
    /// <see cref="TutorialBootstrap"/> starts automatically on the first play (first-time user
    /// experience) until it is completed.
    /// </summary>
    [CreateAssetMenu(menuName = "Game/Tutorial Sequence", fileName = "TutorialSequence")]
    public sealed class TutorialSequence : ScriptableObject
    {
        [Tooltip("Completion is stored under this id.")]
        public string sequenceId = "tutorial";
        public string title = "Tutorial";
        [Tooltip("Start automatically (first-time user experience) until completed.")]
        public bool autoStart = true;
        [Tooltip("Scene name or path to auto-start in; empty = the first scene that loads.")]
        public string startScene = "";
        public bool allowSkip = true;
        public List<TutorialStep> steps = new List<TutorialStep>();
    }
}
