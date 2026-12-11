namespace Game.Starter.Abilities
{
    // The integer values are what Unity serializes — the studio writes the generated assets
    // with the same order (studio-core/src/abilities.rs). Append new values at the end only.

    public enum AbilityKind
    {
        Ability, // casts with wind-up / active / recovery and a cooldown
        Weapon,  // fires at fireRate, optional magazine + reload
    }

    public enum AbilityTargeting
    {
        Self,
        Direction,
        Target,
        Area,
        Projectile,
    }

    public enum EffectKind
    {
        Damage,
        Heal,
        Status,
        Knockback,
        Spawn,
        Modifier,
    }

    public enum ModifierMode
    {
        Add,
        Multiply,
    }

    public enum EffectTarget
    {
        Target,
        Self,
    }
}
