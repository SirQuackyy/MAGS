using System;
using System.Globalization;
using UnityEngine;

namespace Game.Starter.AI
{
    /// <summary>Text argument of a leaf (numbers are parsed with the invariant culture).</summary>
    [Serializable]
    public sealed class BTArg
    {
        public string key;
        public string value;
    }

    /// <summary>One scoring input of a utility child: score = curve(blackboard value) × weight.</summary>
    [Serializable]
    public sealed class BTConsiderationData
    {
        public string key;
        /// <summary>linear (min→0, max→1), inverse, step (≥ threshold → 1) or bool.</summary>
        public string curve = "linear";
        public float min;
        public float max = 1f;
        public float threshold = 0.5f;
        public float weight = 1f;
    }

    /// <summary>A node as authored in Design/ai/&lt;enemy&gt;.toml (built by GameDev Agent Studio).</summary>
    [Serializable]
    public sealed class BTNodeData
    {
        public string id;
        /// <summary>selector, sequence, parallel, utility, inverter, succeeder, repeater, cooldown, condition, action.</summary>
        public string type;
        /// <summary>Leaf name (Chase, CanSeeTarget, …) or a label.</summary>
        public string name;
        /// <summary>Indices into <see cref="BehaviourTreeAsset.nodes"/>.</summary>
        public int[] children = Array.Empty<int>();
        public BTArg[] args = Array.Empty<BTArg>();
        /// <summary>parallel: all | one.</summary>
        public string policy = "all";
        /// <summary>repeater: completions before Success (0 = forever unless <see cref="until"/>).</summary>
        public int count;
        /// <summary>repeater: success | failure | empty.</summary>
        public string until = "";
        /// <summary>cooldown seconds.</summary>
        public float seconds;
        /// <summary>selector: re-check higher priorities every tick; sequence: re-run earlier children.</summary>
        public bool reactive;
        /// <summary>utility: margin a new best child needs to replace the running one.</summary>
        public float hysteresis = 0.1f;
        public BTConsiderationData[] considerations = Array.Empty<BTConsiderationData>();

        public string Arg(string key, string fallback)
        {
            if (args != null)
            {
                for (int i = 0; i < args.Length; i++)
                {
                    if (args[i] != null && args[i].key == key) return args[i].value;
                }
            }
            return fallback;
        }

        public float ArgFloat(string key, float fallback)
        {
            string s = Arg(key, null);
            return s != null && float.TryParse(s, NumberStyles.Float, CultureInfo.InvariantCulture, out float v) ? v : fallback;
        }

        public bool ArgBool(string key, bool fallback)
        {
            string s = Arg(key, null);
            return s != null && bool.TryParse(s, out bool v) ? v : fallback;
        }
    }

    [Serializable]
    public sealed class BTKeyData
    {
        public string name;
        /// <summary>float, bool, vector3 or object.</summary>
        public string type;
    }

    [Serializable]
    public sealed class BTPerceptionData
    {
        public float sightRange = 12f;
        /// <summary>Full cone angle in degrees.</summary>
        public float sightAngle = 110f;
        public float hearingRadius = 5f;
        public float loseTargetAfter = 4f;
        public float eyeHeight = 1.6f;
    }

    /// <summary>
    /// A behaviour tree for <see cref="EnemyBrain"/>. Author it in GameDev Agent Studio (Enemy AI tab,
    /// <c>Design/ai/&lt;enemy&gt;.toml</c>) and press Build — the studio validates the tree and writes this
    /// asset through the bridge's <c>ai_tree_build</c>. Hand edits here are overwritten on the next build.
    /// </summary>
    [CreateAssetMenu(menuName = "Game/AI/Behaviour Tree", fileName = "BehaviourTree")]
    public sealed class BehaviourTreeAsset : ScriptableObject
    {
        public string treeName = "Enemy";
        public float tickRate = 10f;
        public int rootIndex;
        public BTPerceptionData perception = new BTPerceptionData();
        public BTKeyData[] keys = Array.Empty<BTKeyData>();
        public BTNodeData[] nodes = Array.Empty<BTNodeData>();
        [Tooltip("Design/ai source this asset was built from.")]
        public string sourcePath;
        public string sourceHash;
    }
}
