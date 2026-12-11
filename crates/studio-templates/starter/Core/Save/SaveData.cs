using System;
using System.Collections.Generic;
using UnityEngine;

namespace Game.Starter
{
    /// <summary>
    /// The game's persistent state, written as JSON by <see cref="SaveService"/>. Extend it freely:
    /// <list type="bullet">
    /// <item>Use public fields (or <c>[SerializeField]</c>) of primitives, strings, enums, Unity
    /// structs (Vector3, Color…), <c>[Serializable]</c> classes/structs, arrays and <c>List&lt;T&gt;</c>.
    /// JsonUtility skips properties, dictionaries, nested lists and <c>UnityEngine.Object</c> references.</item>
    /// <item>Shipped a build? Then every shape change needs <see cref="CurrentVersion"/> + 1 and an
    /// <see cref="ISaveMigration"/>. The studio's <c>save_migration_scaffold</c> tool writes both, plus
    /// the old-save fixtures and EditMode tests (and the merge gate checks it).</item>
    /// <item>Enums are stored as numbers: append new members, never reorder or renumber them.</item>
    /// </list>
    /// </summary>
    [Serializable]
    public class SaveData
    {
        /// <summary>Shape version of this class. Bump it (and add a migration) when fields change.</summary>
        public const int CurrentVersion = 1;

        public int version = CurrentVersion;
        /// <summary>Set by <see cref="SaveService.Save"/> (ISO 8601, UTC).</summary>
        public string savedAtUtc = "";
        public float playTimeSeconds;
        public string scene = "";
        public Vector3 checkpoint;
        public int level = 1;
        public int currency;
        public List<string> unlocked = new List<string>();
        public List<SaveItemStack> inventory = new List<SaveItemStack>();

        /// <summary>Repairs nulls and out-of-range values after a load (JsonUtility may leave nulls for missing objects).</summary>
        public virtual void Sanitize()
        {
            if (savedAtUtc == null) savedAtUtc = "";
            if (scene == null) scene = "";
            if (unlocked == null) unlocked = new List<string>();
            if (inventory == null) inventory = new List<SaveItemStack>();
            inventory.RemoveAll(i => i == null || string.IsNullOrEmpty(i.id) || i.count <= 0);
            if (level < 1) level = 1;
            if (currency < 0) currency = 0;
            if (float.IsNaN(playTimeSeconds) || float.IsInfinity(playTimeSeconds) || playTimeSeconds < 0f) playTimeSeconds = 0f;
            if (float.IsNaN(checkpoint.x) || float.IsNaN(checkpoint.y) || float.IsNaN(checkpoint.z)) checkpoint = Vector3.zero;
        }
    }

    [Serializable]
    public class SaveItemStack
    {
        public string id = "";
        public int count = 1;
    }
}
