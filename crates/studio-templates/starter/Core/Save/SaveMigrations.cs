using System.Collections.Generic;

namespace Game.Starter
{
    /// <summary>
    /// Upgrades the JSON of a save from <see cref="FromVersion"/> to <c>FromVersion + 1</c>.
    /// Work on the parsed JSON (<see cref="SaveJson.Obj"/>): old saves do not fit the current
    /// <see cref="SaveData"/> class, so migrations rename, convert and fill in raw values before
    /// JsonUtility reads them. Unknown keys are ignored by JsonUtility; missing ones get the
    /// field initializers.
    /// </summary>
    public interface ISaveMigration
    {
        int FromVersion { get; }

        void Migrate(SaveJson.Obj data);
    }

    /// <summary>The migration chain, one entry per version step (v1→v2, v2→v3, …).</summary>
    public static class SaveMigrations
    {
        static ISaveMigration[] s_all;

        public static IReadOnlyList<ISaveMigration> All => s_all ?? (s_all = Build());

        // Listed explicitly (no reflection) so IL2CPP code stripping keeps every migration.
        static ISaveMigration[] Build()
        {
            return new ISaveMigration[]
            {
                // studio:migrations:begin (save_migration_scaffold adds one line per version)
                // studio:migrations:end
            };
        }

        /// <summary>The migration that upgrades <paramref name="version"/>, or null.</summary>
        public static ISaveMigration From(int version)
        {
            foreach (ISaveMigration m in All)
            {
                if (m != null && m.FromVersion == version) return m;
            }
            return null;
        }
    }
}
