//! Ability & weapon designer (com.studio.agentbridge 0.9.0).
//!
//! An ability *set* lives in `Design/abilities/<name>.toml`: resources (mana, stamina, ammo),
//! stats with per-level scaling, damage types, status effects, enemy **archetypes** (health,
//! armor, resistances — used for time-to-kill) and the abilities/weapons themselves with their
//! timings and effects. From it the studio
//!
//! * explains every ability in plain language ("Deals 40 fire damage · burns for 3 s"),
//! * computes sustained DPS and time-to-kill per archetype (and per level), flags outliers
//!   (3× the median DPS, free spam loops, unreachable combos),
//! * writes the `abilities` starter kit's ScriptableObjects (`AbilityDefinition`,
//!   `StatusEffectDefinition`, `ResistanceProfile`, `AbilityDatabase`) as Unity YAML under
//!   `Assets/_Project/Abilities/<set>/` — no Editor needed; with the Editor open the bridge's
//!   `ability_build` imports them, links spawn prefabs and checks every asset loads.
//!
//! Timing model (documented in docs/cameras-and-abilities.md): a cast takes
//! `windup + active + recovery`; the cooldown starts when the cast starts, so one use per
//! `max(cooldown, cast)`; a resource with `regen` caps the rate at `regen / cost`. Weapons fire
//! every `1 / fire_rate` and, with a magazine, pay `reload` per magazine. Damage per hit is
//! `(amount + per_point × stat) × (1 − resistance) − armor` (never below 0); a status applied each
//! use reaches `min(max_stacks, stacks × duration / cycle)` steady stacks.

use crate::camera_rig::Issue;
use crate::events::Level;
use crate::unity::{CallOptions, UnityBridge};
use crate::unity_meta::deterministic_guid;
use crate::engine::Studio;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const SETS_DIR: &str = "Design/abilities";
pub const KIT_ID: &str = "abilities";
/// Generated assets of a set live under `<ASSETS_DIR>/<set>/`.
pub const ASSETS_DIR: &str = "Assets/_Project/Abilities";

// ------------------------------------------------------------------ model

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum AbilityKind {
    #[default]
    Ability,
    Weapon,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum Targeting {
    #[serde(rename = "self")]
    SelfOnly,
    #[default]
    Direction,
    Target,
    Area,
    Projectile,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EffectKind {
    Damage,
    Heal,
    Status,
    Knockback,
    Spawn,
    Modifier,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ModifierMode {
    #[default]
    Add,
    #[serde(alias = "mul")]
    Multiply,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum EffectTarget {
    #[default]
    Target,
    #[serde(rename = "self")]
    SelfOnly,
}

/// C# enum values (`Game.Starter.Abilities`) — Unity serializes enums as their integer.
pub fn kind_index(k: AbilityKind) -> u8 {
    match k {
        AbilityKind::Ability => 0,
        AbilityKind::Weapon => 1,
    }
}
pub fn targeting_index(t: Targeting) -> u8 {
    match t {
        Targeting::SelfOnly => 0,
        Targeting::Direction => 1,
        Targeting::Target => 2,
        Targeting::Area => 3,
        Targeting::Projectile => 4,
    }
}
pub fn effect_index(k: EffectKind) -> u8 {
    match k {
        EffectKind::Damage => 0,
        EffectKind::Heal => 1,
        EffectKind::Status => 2,
        EffectKind::Knockback => 3,
        EffectKind::Spawn => 4,
        EffectKind::Modifier => 5,
    }
}
pub fn mode_index(m: ModifierMode) -> u8 {
    match m {
        ModifierMode::Add => 0,
        ModifierMode::Multiply => 1,
    }
}
pub fn target_index(t: EffectTarget) -> u8 {
    match t {
        EffectTarget::Target => 0,
        EffectTarget::SelfOnly => 1,
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Resource {
    pub id: String,
    #[serde(default = "hundred")]
    pub max: f64,
    /// Per second (0 = only refilled by gameplay, e.g. ammo pickups).
    #[serde(default)]
    pub regen: f64,
}

fn hundred() -> f64 {
    100.0
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stat {
    pub base: f64,
    #[serde(default)]
    pub per_level: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scaling {
    pub stat: String,
    pub per_point: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatModifier {
    pub stat: String,
    #[serde(default)]
    pub mode: ModifierMode,
    pub value: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatusDef {
    pub id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    pub duration: f64,
    /// Seconds between ticks (0 = no ticking damage).
    #[serde(default)]
    pub tick: f64,
    #[serde(default)]
    pub tick_damage: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub damage_type: Option<String>,
    #[serde(default = "one_u32")]
    pub max_stacks: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modifiers: Vec<StatModifier>,
}

fn one_u32() -> u32 {
    1
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Archetype {
    pub id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    pub hp: f64,
    /// Flat damage removed from every hit.
    #[serde(default)]
    pub armor: f64,
    /// damage type → fraction removed (0.25 = takes 25 % less; −0.5 = takes 50 % more).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub resist: BTreeMap<String, f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cost {
    pub resource: String,
    pub amount: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Hooks {
    /// VFX preset/prefab name (VFX tools), played on activate.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub vfx: String,
    /// SFX name (audio tools).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sfx: String,
    /// Animator trigger/state (animator tools).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub animation: String,
    /// Feel event (feel_apply: hit | jump | land | pickup | death).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub feel: String,
}

impl Hooks {
    fn is_empty(&self) -> bool {
        self.vfx.is_empty() && self.sfx.is_empty() && self.animation.is_empty() && self.feel.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Effect {
    pub kind: EffectKind,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub amount: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub damage_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scaling: Option<Scaling>,
    /// status: id of a [[status]].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default = "one_u32", skip_serializing_if = "is_one")]
    pub stacks: u32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub force: f64,
    /// spawn: Assets/….prefab
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefab: Option<String>,
    /// modifier: stat id, mode, value, duration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stat: Option<String>,
    #[serde(default)]
    pub mode: ModifierMode,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub value: f64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub duration: f64,
    #[serde(default)]
    pub target: EffectTarget,
}

fn is_zero(v: &f64) -> bool {
    *v == 0.0
}

fn is_one(v: &u32) -> bool {
    *v == 1
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ability {
    pub id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(default)]
    pub kind: AbilityKind,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<Cost>,
    #[serde(default)]
    pub cooldown: f64,
    #[serde(default)]
    pub windup: f64,
    #[serde(default)]
    pub active: f64,
    #[serde(default)]
    pub recovery: f64,
    #[serde(default)]
    pub targeting: Targeting,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub range: f64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub radius: f64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub projectile_speed: f64,
    /// Hits per use (multi-hit attacks); default 1.
    #[serde(default = "one_u32", skip_serializing_if = "is_one")]
    pub hits: u32,
    /// weapon: shots per magazine (0 = no reload).
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub magazine: u32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub reload: f64,
    /// weapon: shots per second.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub fire_rate: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub combo_next: Option<String>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub combo_window: f64,
    /// Only usable as a combo follow-up (never directly).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub combo_only: bool,
    #[serde(default = "one_u32", skip_serializing_if = "is_one")]
    pub unlock_level: u32,
    #[serde(default, skip_serializing_if = "Hooks::is_empty")]
    pub hooks: Hooks,
    #[serde(default, rename = "effect", skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<Effect>,
}

fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct AbilitySet {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// Level the balance numbers are computed at (default 1).
    #[serde(default = "one_u32")]
    pub level: u32,
    #[serde(default = "default_max_level")]
    pub max_level: u32,
    #[serde(default)]
    pub damage_types: Vec<String>,
    #[serde(default, rename = "resource", skip_serializing_if = "Vec::is_empty")]
    pub resources: Vec<Resource>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub stats: BTreeMap<String, Stat>,
    #[serde(default, rename = "status", skip_serializing_if = "Vec::is_empty")]
    pub statuses: Vec<StatusDef>,
    #[serde(default, rename = "archetype", skip_serializing_if = "Vec::is_empty")]
    pub archetypes: Vec<Archetype>,
    #[serde(default, rename = "ability")]
    pub abilities: Vec<Ability>,
}

fn default_max_level() -> u32 {
    20
}

impl AbilitySet {
    pub fn ability(&self, id: &str) -> Option<&Ability> {
        self.abilities.iter().find(|a| a.id == id)
    }
    pub fn status(&self, id: &str) -> Option<&StatusDef> {
        self.statuses.iter().find(|s| s.id == id)
    }
    pub fn archetype(&self, id: &str) -> Option<&Archetype> {
        self.archetypes.iter().find(|a| a.id == id)
    }
    pub fn resource(&self, id: &str) -> Option<&Resource> {
        self.resources.iter().find(|r| r.id == id)
    }
    /// Stat value at `level` (base + per_level × (level − 1)).
    pub fn stat_at(&self, stat: &str, level: u32) -> f64 {
        self.stats.get(stat).map(|s| s.base + s.per_level * (level.max(1) - 1) as f64).unwrap_or(0.0)
    }
}

pub fn parse(text: &str) -> Result<AbilitySet> {
    toml::from_str(text).map_err(|e| anyhow::anyhow!("{e}"))
}

pub fn to_toml(s: &AbilitySet) -> Result<String> {
    Ok(toml::to_string_pretty(s)?)
}

fn valid_id(s: &str) -> bool {
    crate::camera_rig::valid_name(s)
}

pub fn display_name(a: &Ability) -> String {
    if a.name.is_empty() {
        a.id.clone()
    } else {
        a.name.clone()
    }
}

// ------------------------------------------------------------------ validation

fn rng(v: &mut Vec<Issue>, who: &str, what: &str, x: f64, lo: f64, hi: f64) {
    if !x.is_finite() || x < lo || x > hi {
        v.push(Issue::err(Some(who), format!("{what} must be between {lo} and {hi} (got {x})")));
    }
}

/// Plain-language problems (errors block building; warnings are advice).
pub fn validate(set: &AbilitySet) -> Vec<Issue> {
    let mut v = vec![];
    if !valid_id(&set.name) {
        v.push(Issue::err(None, "name must be 1–64 characters of A–Z a–z 0–9 - _ (it names the file and the asset folder)"));
    }
    if set.abilities.is_empty() {
        v.push(Issue::err(None, "add at least one [[ability]]"));
    }
    if set.level == 0 || set.level > set.max_level {
        v.push(Issue::err(None, format!("level must be 1..max_level ({})", set.max_level)));
    }
    let types: BTreeSet<&str> = set.damage_types.iter().map(String::as_str).collect();
    if types.len() != set.damage_types.len() {
        v.push(Issue::warn(None, "damage_types lists a type twice"));
    }
    let check_type = |v: &mut Vec<Issue>, who: &str, t: &Option<String>| {
        if let Some(t) = t {
            if !types.contains(t.as_str()) {
                v.push(Issue::err(Some(who), format!("damage type `{t}` is not in damage_types ({})", set.damage_types.join(", "))));
            }
        }
    };
    let mut seen = BTreeSet::new();
    for r in &set.resources {
        if !valid_id(&r.id) || !seen.insert(format!("r:{}", r.id)) {
            v.push(Issue::err(None, format!("resource id `{}` is invalid or duplicated", r.id)));
        }
        rng(&mut v, &r.id, "max", r.max, 0.0, 1e7);
        rng(&mut v, &r.id, "regen", r.regen, 0.0, 1e6);
    }
    for (id, s) in &set.stats {
        if !valid_id(id) {
            v.push(Issue::err(None, format!("stat id `{id}` must be A–Z a–z 0–9 - _")));
        }
        rng(&mut v, id, "base", s.base, -1e6, 1e6);
        rng(&mut v, id, "per_level", s.per_level, -1e5, 1e5);
    }
    for s in &set.statuses {
        if !valid_id(&s.id) || !seen.insert(format!("s:{}", s.id)) {
            v.push(Issue::err(None, format!("status id `{}` is invalid or duplicated", s.id)));
        }
        rng(&mut v, &s.id, "duration", s.duration, 0.0, 3600.0);
        rng(&mut v, &s.id, "tick", s.tick, 0.0, 600.0);
        rng(&mut v, &s.id, "tick_damage", s.tick_damage, 0.0, 1e6);
        if s.tick_damage > 0.0 && s.tick <= 0.0 {
            v.push(Issue::err(Some(&s.id), "tick_damage needs tick > 0 (seconds between ticks)"));
        }
        if s.max_stacks == 0 || s.max_stacks > 999 {
            v.push(Issue::err(Some(&s.id), "max_stacks must be 1–999"));
        }
        check_type(&mut v, &s.id, &s.damage_type);
        for m in &s.modifiers {
            if !set.stats.contains_key(&m.stat) {
                v.push(Issue::warn(Some(&s.id), format!("modifier stat `{}` is not in [stats] — runtime code must provide it", m.stat)));
            }
        }
    }
    for a in &set.archetypes {
        if !valid_id(&a.id) || !seen.insert(format!("a:{}", a.id)) {
            v.push(Issue::err(None, format!("archetype id `{}` is invalid or duplicated", a.id)));
        }
        rng(&mut v, &a.id, "hp", a.hp, 0.01, 1e9);
        rng(&mut v, &a.id, "armor", a.armor, 0.0, 1e6);
        for (t, r) in &a.resist {
            if !types.contains(t.as_str()) {
                v.push(Issue::err(Some(&a.id), format!("resistance to `{t}`: not in damage_types")));
            }
            rng(&mut v, &a.id, &format!("resist.{t}"), *r, -10.0, 1.0);
        }
    }
    let ids: BTreeSet<&str> = set.abilities.iter().map(|a| a.id.as_str()).collect();
    let mut aseen = BTreeSet::new();
    for a in &set.abilities {
        let id = a.id.as_str();
        if !valid_id(id) {
            v.push(Issue::err(None, format!("ability id `{id}` must be 1–64 characters of A–Z a–z 0–9 - _")));
        } else if !aseen.insert(id) {
            v.push(Issue::err(Some(id), "duplicate ability id"));
        }
        for (what, x) in [("cooldown", a.cooldown), ("windup", a.windup), ("active", a.active), ("recovery", a.recovery), ("reload", a.reload), ("combo_window", a.combo_window)] {
            rng(&mut v, id, what, x, 0.0, 3600.0);
        }
        rng(&mut v, id, "range", a.range, 0.0, 1e5);
        rng(&mut v, id, "radius", a.radius, 0.0, 1e4);
        rng(&mut v, id, "fire_rate", a.fire_rate, 0.0, 1000.0);
        if a.hits == 0 {
            v.push(Issue::err(Some(id), "hits must be at least 1"));
        }
        if let Some(c) = &a.cost {
            if set.resource(&c.resource).is_none() {
                v.push(Issue::err(Some(id), format!("cost resource `{}` is not a [[resource]] ({})", c.resource, set.resources.iter().map(|r| r.id.as_str()).collect::<Vec<_>>().join(", "))));
            }
            rng(&mut v, id, "cost.amount", c.amount, 0.0, 1e7);
        }
        if a.kind == AbilityKind::Weapon && a.fire_rate <= 0.0 && a.cooldown <= 0.0 {
            v.push(Issue::err(Some(id), "weapons need fire_rate (shots per second) or a cooldown"));
        }
        if a.magazine > 0 && a.reload <= 0.0 {
            v.push(Issue::warn(Some(id), "magazine without reload time — reloading is instant"));
        }
        if a.targeting == Targeting::Projectile && a.projectile_speed <= 0.0 {
            v.push(Issue::warn(Some(id), "projectile targeting without projectile_speed — the runtime uses 20 units/s"));
        }
        if a.targeting == Targeting::Area && a.radius <= 0.0 {
            v.push(Issue::err(Some(id), "area targeting needs radius > 0"));
        }
        if let Some(n) = &a.combo_next {
            if !ids.contains(n.as_str()) {
                v.push(Issue::err(Some(id), format!("combo_next `{n}` is not an ability id")));
            } else if n == id {
                v.push(Issue::err(Some(id), "combo_next points at itself"));
            }
            if a.combo_window <= 0.0 {
                v.push(Issue::warn(Some(id), "combo_next without combo_window — the follow-up can never be chained"));
            }
        }
        if a.unlock_level == 0 || a.unlock_level > set.max_level {
            v.push(Issue::err(Some(id), format!("unlock_level must be 1..max_level ({})", set.max_level)));
        }
        if a.effects.is_empty() {
            v.push(Issue::warn(Some(id), "no effects — the ability does nothing yet"));
        }
        for (i, e) in a.effects.iter().enumerate() {
            let who = format!("{id} effect {}", i + 1);
            match e.kind {
                EffectKind::Damage | EffectKind::Heal => {
                    if e.amount <= 0.0 && e.scaling.is_none() {
                        v.push(Issue::err(Some(&who), "needs amount > 0 or scaling"));
                    }
                    rng(&mut v, &who, "amount", e.amount, 0.0, 1e7);
                    if e.kind == EffectKind::Damage {
                        if e.damage_type.is_none() && !set.damage_types.is_empty() {
                            v.push(Issue::warn(Some(&who), format!("no damage_type — counts as `{}`", set.damage_types[0])));
                        }
                        check_type(&mut v, &who, &e.damage_type);
                    }
                    if let Some(sc) = &e.scaling {
                        if !set.stats.contains_key(&sc.stat) {
                            v.push(Issue::err(Some(&who), format!("scaling stat `{}` is not in [stats]", sc.stat)));
                        }
                    }
                }
                EffectKind::Status => match &e.status {
                    Some(s) if set.status(s).is_some() => {
                        if e.stacks == 0 {
                            v.push(Issue::err(Some(&who), "stacks must be at least 1"));
                        }
                    }
                    Some(s) => v.push(Issue::err(Some(&who), format!("status `{s}` is not a [[status]]"))),
                    None => v.push(Issue::err(Some(&who), "status effects need status = \"<id>\"")),
                },
                EffectKind::Knockback => {
                    if e.force <= 0.0 {
                        v.push(Issue::err(Some(&who), "knockback needs force > 0"));
                    }
                }
                EffectKind::Spawn => match e.prefab.as_deref() {
                    Some(p) if p.starts_with("Assets/") && p.ends_with(".prefab") => {}
                    _ => v.push(Issue::err(Some(&who), "spawn needs prefab = \"Assets/….prefab\"")),
                },
                EffectKind::Modifier => {
                    if e.stat.as_deref().unwrap_or("").is_empty() {
                        v.push(Issue::err(Some(&who), "modifier needs stat"));
                    }
                    if e.duration <= 0.0 {
                        v.push(Issue::warn(Some(&who), "modifier without duration lasts until removed by code"));
                    }
                }
            }
        }
    }
    v
}

pub fn has_errors(v: &[Issue]) -> bool {
    crate::camera_rig::has_errors(v)
}

// ------------------------------------------------------------------ plain language

fn num(x: f64) -> String {
    let r = (x * 100.0).round() / 100.0;
    if r.fract() == 0.0 {
        format!("{}", r as i64)
    } else {
        format!("{r}")
    }
}

/// "Deals 40 (+1.5 × power) fire damage" etc.
pub fn effect_summary(set: &AbilitySet, e: &Effect) -> String {
    let scaling = e.scaling.as_ref().map(|s| format!(" (+{} × {})", num(s.per_point), s.stat)).unwrap_or_default();
    let who = if e.target == EffectTarget::SelfOnly { " to self" } else { "" };
    match e.kind {
        EffectKind::Damage => {
            let t = e.damage_type.clone().or_else(|| set.damage_types.first().cloned()).map(|t| format!(" {t}")).unwrap_or_default();
            format!("Deals {}{scaling}{t} damage{who}", num(e.amount))
        }
        EffectKind::Heal => format!("Heals {}{scaling}{}", num(e.amount), if e.target == EffectTarget::Target { " (target)" } else { "" }),
        EffectKind::Status => {
            let s = e.status.as_deref().and_then(|id| set.status(id));
            match s {
                Some(s) => {
                    let name = if s.name.is_empty() { s.id.clone() } else { s.name.clone() };
                    let dot = if s.tick_damage > 0.0 && s.tick > 0.0 {
                        format!(", {}{} damage every {} s", num(s.tick_damage), s.damage_type.as_deref().map(|t| format!(" {t}")).unwrap_or_default(), num(s.tick))
                    } else {
                        String::new()
                    };
                    let stacks = if s.max_stacks > 1 { format!(", stacks up to {}", s.max_stacks) } else { String::new() };
                    let mods: Vec<String> = s.modifiers.iter().map(|m| modifier_text(&m.stat, m.mode, m.value)).collect();
                    let mods = if mods.is_empty() { String::new() } else { format!(", {}", mods.join(", ")) };
                    format!("Applies {name}{} for {} s{dot}{mods}{stacks}{who}", if e.stacks > 1 { format!(" ×{}", e.stacks) } else { String::new() }, num(s.duration))
                }
                None => format!("Applies {}", e.status.clone().unwrap_or_default()),
            }
        }
        EffectKind::Knockback => format!("Knocks back with force {}", num(e.force)),
        EffectKind::Spawn => format!("Spawns {}", e.prefab.as_deref().and_then(|p| Path::new(p).file_stem()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()),
        EffectKind::Modifier => {
            let d = if e.duration > 0.0 { format!(" for {} s", num(e.duration)) } else { String::new() };
            format!("{}{d}{who}", capitalize(&modifier_text(e.stat.as_deref().unwrap_or("?"), e.mode, e.value)))
        }
    }
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

fn modifier_text(stat: &str, mode: ModifierMode, value: f64) -> String {
    match mode {
        ModifierMode::Add if value >= 0.0 => format!("+{} {stat}", num(value)),
        ModifierMode::Add => format!("{} {stat}", num(value)),
        ModifierMode::Multiply => {
            let pct = (value - 1.0) * 100.0;
            if pct >= 0.0 {
                format!("+{}% {stat}", num(pct))
            } else {
                format!("{}% {stat}", num(pct))
            }
        }
    }
}

/// One line per ability: effects, cost, cooldown, cast time.
pub fn ability_summary(set: &AbilitySet, a: &Ability) -> String {
    let mut parts: Vec<String> = a.effects.iter().map(|e| effect_summary(set, e)).collect();
    if a.hits > 1 {
        parts.push(format!("{} hits", a.hits));
    }
    if let Some(c) = &a.cost {
        parts.push(format!("costs {} {}", num(c.amount), c.resource));
    }
    if a.kind == AbilityKind::Weapon && a.fire_rate > 0.0 {
        parts.push(format!("{} shots/s", num(a.fire_rate)));
        if a.magazine > 0 {
            parts.push(format!("{}-round magazine, {} s reload", a.magazine, num(a.reload)));
        }
    }
    if a.cooldown > 0.0 {
        parts.push(format!("{} s cooldown", num(a.cooldown)));
    }
    let cast = cast_time(a);
    if cast > 0.0 {
        parts.push(format!("{} s cast", num(cast)));
    }
    if let Some(n) = &a.combo_next {
        parts.push(format!("chains into {n} within {} s", num(a.combo_window)));
    }
    parts.join(" · ")
}

// ------------------------------------------------------------------ balance

pub fn cast_time(a: &Ability) -> f64 {
    a.windup + a.active + a.recovery
}

/// Seconds between uses when used as often as possible (see the module docs).
pub fn cycle_time(set: &AbilitySet, a: &Ability) -> (f64, Option<String>) {
    let mut note = None;
    let mut cycle = if a.kind == AbilityKind::Weapon && a.fire_rate > 0.0 {
        let shot = 1.0 / a.fire_rate;
        if a.magazine > 0 {
            (a.magazine as f64 * shot + a.reload) / a.magazine as f64
        } else {
            shot
        }
        .max(a.cooldown)
    } else {
        a.cooldown.max(cast_time(a))
    };
    let magazine_fed = a.kind == AbilityKind::Weapon && a.magazine > 0;
    if let Some(c) = a.cost.as_ref().filter(|c| c.amount > 0.0 && !magazine_fed) {
        match set.resource(&c.resource) {
            Some(r) if r.regen > 0.0 => {
                let limit = c.amount / r.regen;
                if limit > cycle {
                    note = Some(format!("limited by {} regen ({} per use / {}/s)", r.id, num(c.amount), num(r.regen)));
                    cycle = limit;
                }
            }
            Some(r) => note = Some(format!("{} does not regenerate: {} use(s) per full bar", r.id, (r.max / c.amount).floor())),
            None => {}
        }
    }
    (cycle.max(0.05), note)
}

/// Damage of one hit of effect `e` against `arch` at `level` (after resistance and armor).
pub fn hit_damage(set: &AbilitySet, e: &Effect, arch: Option<&Archetype>, level: u32) -> f64 {
    let base = e.amount + e.scaling.as_ref().map(|s| s.per_point * set.stat_at(&s.stat, level)).unwrap_or(0.0);
    let ty = e.damage_type.clone().or_else(|| set.damage_types.first().cloned()).unwrap_or_default();
    let (resist, armor) = arch.map(|a| (a.resist.get(&ty).copied().unwrap_or(0.0), a.armor)).unwrap_or((0.0, 0.0));
    (base * (1.0 - resist) - armor).max(0.0)
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DpsBreakdown {
    pub ability: String,
    pub archetype: Option<String>,
    pub level: u32,
    /// Direct damage per use (all damage effects × hits).
    pub per_use: f64,
    pub cycle_s: f64,
    pub direct_dps: f64,
    /// Damage-over-time DPS at steady stacks.
    pub dot_dps: f64,
    pub dps: f64,
    /// Seconds to kill the archetype (None without archetype or with 0 DPS).
    pub ttk_s: Option<f64>,
    pub note: Option<String>,
}

pub fn dps(set: &AbilitySet, a: &Ability, arch: Option<&Archetype>, level: u32) -> DpsBreakdown {
    let (cycle, note) = cycle_time(set, a);
    let per_use: f64 = a.effects.iter().filter(|e| e.kind == EffectKind::Damage && e.target == EffectTarget::Target).map(|e| hit_damage(set, e, arch, level)).sum::<f64>() * a.hits as f64;
    let mut dot = 0.0;
    for e in a.effects.iter().filter(|e| e.kind == EffectKind::Status && e.target == EffectTarget::Target) {
        if let Some(s) = e.status.as_deref().and_then(|id| set.status(id)) {
            if s.tick > 0.0 && s.tick_damage > 0.0 && s.duration > 0.0 {
                let steady = (e.stacks as f64 * s.duration / cycle).min(s.max_stacks as f64);
                let ty = s.damage_type.clone().or_else(|| set.damage_types.first().cloned()).unwrap_or_default();
                let resist = arch.map(|a| a.resist.get(&ty).copied().unwrap_or(0.0)).unwrap_or(0.0);
                dot += (s.tick_damage * (1.0 - resist)).max(0.0) / s.tick * steady;
            }
        }
    }
    let direct = per_use / cycle;
    let total = direct + dot;
    DpsBreakdown {
        ability: a.id.clone(),
        archetype: arch.map(|a| a.id.clone()),
        level,
        per_use: round2(per_use),
        cycle_s: round3(cycle),
        direct_dps: round2(direct),
        dot_dps: round2(dot),
        dps: round2(total),
        ttk_s: arch.filter(|_| total > 0.0).map(|a| round2(a.hp / total)),
        note,
    }
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

pub fn deals_damage(a: &Ability) -> bool {
    a.effects.iter().any(|e| e.target == EffectTarget::Target && (e.kind == EffectKind::Damage || e.kind == EffectKind::Status))
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Matrix {
    pub level: u32,
    pub abilities: Vec<String>,
    pub archetypes: Vec<String>,
    /// `dps[ability][archetype]`
    pub dps: Vec<Vec<f64>>,
    /// Time to kill in seconds (None = cannot kill: 0 DPS).
    pub ttk: Vec<Vec<Option<f64>>>,
}

/// DPS / time-to-kill of every damaging ability vs every archetype at `level`.
pub fn matrix(set: &AbilitySet, level: u32) -> Matrix {
    let abil: Vec<&Ability> = set.abilities.iter().filter(|a| deals_damage(a)).collect();
    let mut m = Matrix { level, abilities: abil.iter().map(|a| a.id.clone()).collect(), archetypes: set.archetypes.iter().map(|a| a.id.clone()).collect(), dps: vec![], ttk: vec![] };
    for a in abil {
        let rows: Vec<DpsBreakdown> = set.archetypes.iter().map(|ar| dps(set, a, Some(ar), level)).collect();
        m.dps.push(rows.iter().map(|r| r.dps).collect());
        m.ttk.push(rows.iter().map(|r| r.ttk_s).collect());
    }
    m
}

/// DPS of one ability vs an archetype for levels 1..=max (for balance curves).
pub fn dps_by_level(set: &AbilitySet, a: &Ability, arch: Option<&Archetype>) -> Vec<(u32, f64)> {
    (1..=set.max_level.max(1)).map(|l| (l, dps(set, a, arch, l).dps)).collect()
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Finding {
    /// outlier | spam | unreachable-combo | heal-outpaces | no-damage
    pub kind: String,
    pub ability: String,
    pub message: String,
}

fn median(mut v: Vec<f64>) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = v.len();
    Some(if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 })
}

/// Balance red flags at the set's level (raw DPS without an archetype).
pub fn outliers(set: &AbilitySet) -> Vec<Finding> {
    let mut out = vec![];
    let lvl = set.level;
    let damaging: Vec<(&Ability, f64)> = set.abilities.iter().filter(|a| deals_damage(a)).map(|a| (a, dps(set, a, None, lvl).dps)).collect();
    if damaging.len() >= 3 {
        if let Some(med) = median(damaging.iter().map(|(_, d)| *d).collect()).filter(|m| *m > 0.0) {
            for (a, d) in &damaging {
                if *d > 3.0 * med {
                    out.push(Finding { kind: "outlier".into(), ability: a.id.clone(), message: format!("{} DPS is {:.1}× the median ({}) — nerf it or raise its cost/cooldown", num(*d), d / med, num(med)) });
                }
            }
        }
    }
    for a in &set.abilities {
        let free = a.cost.as_ref().is_none_or(|c| c.amount <= 0.0);
        let fast = cycle_time(set, a).0 < 0.25;
        let weapon_with_reload = a.kind == AbilityKind::Weapon && a.magazine > 0 && a.reload > 0.0;
        if deals_damage(a) && free && fast && !weapon_with_reload {
            out.push(Finding {
                kind: "spam".into(),
                ability: a.id.clone(),
                message: format!("no cost and a {} s cycle — it can be spammed with no downside; add a cooldown, cost or reload", num(cycle_time(set, a).0)),
            });
        }
        if !a.effects.iter().any(|e| e.kind != EffectKind::Spawn) && !a.effects.is_empty() && !a.effects.iter().any(|e| e.kind == EffectKind::Spawn && e.prefab.is_some()) {
            out.push(Finding { kind: "no-effect".into(), ability: a.id.clone(), message: "only spawn effects without prefabs".into() });
        }
    }
    let linked: BTreeSet<&str> = set.abilities.iter().filter_map(|a| a.combo_next.as_deref()).collect();
    for a in set.abilities.iter().filter(|a| a.combo_only) {
        if !linked.contains(a.id.as_str()) {
            out.push(Finding { kind: "unreachable-combo".into(), ability: a.id.clone(), message: "combo_only, but no ability's combo_next leads here — players can never use it".into() });
        }
    }
    // a combo chain that loops back without any direct entry point is unreachable too
    for a in set.abilities.iter().filter(|a| !a.combo_only) {
        let mut cur = a.combo_next.as_deref();
        let mut steps = 0;
        while let Some(n) = cur {
            steps += 1;
            if steps > set.abilities.len() + 1 {
                out.push(Finding { kind: "combo-loop".into(), ability: a.id.clone(), message: "its combo chain loops forever — make sure the runtime resets the chain (combo_window)".into() });
                break;
            }
            cur = set.ability(n).and_then(|x| x.combo_next.as_deref());
        }
    }
    out
}

// ------------------------------------------------------------------ Unity assets

/// Kit scripts the generated assets reference (folder-relative).
pub const SCRIPT_ABILITY: &str = "AbilityDefinition.cs";
pub const SCRIPT_STATUS: &str = "StatusEffectDefinition.cs";
pub const SCRIPT_PROFILE: &str = "ResistanceProfile.cs";
pub const SCRIPT_DATABASE: &str = "AbilityDatabase.cs";

pub fn set_dir(set: &str) -> String {
    format!("{ASSETS_DIR}/{set}")
}
pub fn ability_rel(set: &str, id: &str) -> String {
    format!("{}/Abilities/{id}.asset", set_dir(set))
}
pub fn status_rel(set: &str, id: &str) -> String {
    format!("{}/Statuses/{id}.asset", set_dir(set))
}
pub fn profile_rel(set: &str, id: &str) -> String {
    format!("{}/Profiles/{id}.asset", set_dir(set))
}
pub fn database_rel(set: &str) -> String {
    format!("{}/{set}_Database.asset", set_dir(set))
}

pub fn yaml_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => {}
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\x{:02X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn yf(v: f64) -> String {
    if v.is_finite() {
        let r = (v * 1e6).round() / 1e6;
        if r.fract() == 0.0 {
            format!("{}", r as i64)
        } else {
            format!("{r}")
        }
    } else {
        "0".into()
    }
}

fn so_header(script_guid: &str, name: &str) -> String {
    format!(
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!114 &11400000\nMonoBehaviour:\n  m_ObjectHideFlags: 0\n  m_CorrespondingSourceObject: {{fileID: 0}}\n  m_PrefabInstance: {{fileID: 0}}\n  m_PrefabAsset: {{fileID: 0}}\n  m_GameObject: {{fileID: 0}}\n  m_Enabled: 1\n  m_EditorHideFlags: 0\n  m_Script: {{fileID: 11500000, guid: {script_guid}, type: 3}}\n  m_Name: {name}\n  m_EditorClassIdentifier: \n"
    )
}

fn asset_ref(guid: Option<&str>) -> String {
    match guid {
        Some(g) => format!("{{fileID: 11400000, guid: {g}, type: 2}}"),
        None => "{fileID: 0}".into(),
    }
}

/// Root GameObject fileID of a text-serialized prefab (the object a prefab reference points at):
/// the Transform/RectTransform whose `m_Father` is `{fileID: 0}` names its `m_GameObject`.
pub fn prefab_root_file_id(prefab_yaml: &str) -> Option<i64> {
    let mut cur_go: Option<i64> = None;
    let mut in_transform = false;
    for line in prefab_yaml.lines() {
        if let Some(rest) = line.strip_prefix("--- !u!") {
            in_transform = rest.starts_with("4 ") || rest.starts_with("224 ");
            cur_go = None;
            continue;
        }
        if !in_transform {
            continue;
        }
        let t = line.trim();
        if let Some(v) = t.strip_prefix("m_GameObject: {fileID: ") {
            cur_go = v.trim_end_matches('}').trim().parse().ok();
        } else if t == "m_Father: {fileID: 0}" {
            if let Some(g) = cur_go {
                return Some(g);
            }
        }
    }
    None
}

/// Everything a build needs to know about existing files (GUIDs from `.meta`s, prefab root ids).
pub struct AssetContext<'a> {
    pub script_guid: &'a dyn Fn(&str) -> String,
    pub asset_guid: &'a dyn Fn(&str) -> String,
    pub prefab_ref: &'a dyn Fn(&str) -> Option<(String, i64)>,
}

pub fn render_status(s: &StatusDef, script_guid: &str) -> String {
    let mut y = so_header(script_guid, &s.id);
    y += &format!("  id: {}\n", yaml_str(&s.id));
    y += &format!("  displayName: {}\n", yaml_str(if s.name.is_empty() { &s.id } else { &s.name }));
    y += &format!("  duration: {}\n", yf(s.duration));
    y += &format!("  tick: {}\n", yf(s.tick));
    y += &format!("  tickDamage: {}\n", yf(s.tick_damage));
    y += &format!("  damageType: {}\n", yaml_str(s.damage_type.as_deref().unwrap_or("")));
    y += &format!("  maxStacks: {}\n", s.max_stacks);
    if s.modifiers.is_empty() {
        y += "  modifiers: []\n";
    } else {
        y += "  modifiers:\n";
        for m in &s.modifiers {
            y += &format!("  - stat: {}\n    mode: {}\n    value: {}\n", yaml_str(&m.stat), mode_index(m.mode), yf(m.value));
        }
    }
    y
}

pub fn render_profile(a: &Archetype, script_guid: &str) -> String {
    let mut y = so_header(script_guid, &a.id);
    y += &format!("  id: {}\n", yaml_str(&a.id));
    y += &format!("  displayName: {}\n", yaml_str(if a.name.is_empty() { &a.id } else { &a.name }));
    y += &format!("  maxHealth: {}\n", yf(a.hp));
    y += &format!("  armor: {}\n", yf(a.armor));
    if a.resist.is_empty() {
        y += "  resistances: []\n";
    } else {
        y += "  resistances:\n";
        for (t, v) in &a.resist {
            y += &format!("  - damageType: {}\n    value: {}\n", yaml_str(t), yf(*v));
        }
    }
    y
}

pub fn render_ability(set: &AbilitySet, a: &Ability, script_guid: &str, cx: &AssetContext) -> (String, Vec<String>) {
    let mut warnings = vec![];
    let mut y = so_header(script_guid, &a.id);
    y += &format!("  id: {}\n", yaml_str(&a.id));
    y += &format!("  displayName: {}\n", yaml_str(&display_name(a)));
    y += &format!("  kind: {}\n", kind_index(a.kind));
    let description = if a.description.is_empty() { ability_summary(set, a) } else { a.description.clone() };
    y += &format!("  description: {}\n", yaml_str(&description));
    y += &format!("  costResource: {}\n", yaml_str(a.cost.as_ref().map(|c| c.resource.as_str()).unwrap_or("")));
    y += &format!("  costAmount: {}\n", yf(a.cost.as_ref().map(|c| c.amount).unwrap_or(0.0)));
    for (k, v) in [("cooldown", a.cooldown), ("windup", a.windup), ("active", a.active), ("recovery", a.recovery)] {
        y += &format!("  {k}: {}\n", yf(v));
    }
    y += &format!("  targeting: {}\n", targeting_index(a.targeting));
    y += &format!("  range: {}\n", yf(a.range));
    y += &format!("  radius: {}\n", yf(a.radius));
    y += &format!("  projectileSpeed: {}\n", yf(a.projectile_speed));
    y += &format!("  hits: {}\n", a.hits);
    y += &format!("  magazine: {}\n", a.magazine);
    y += &format!("  reload: {}\n", yf(a.reload));
    y += &format!("  fireRate: {}\n", yf(a.fire_rate));
    y += &format!("  comboNext: {}\n", yaml_str(a.combo_next.as_deref().unwrap_or("")));
    y += &format!("  comboWindow: {}\n", yf(a.combo_window));
    y += &format!("  comboOnly: {}\n", u8::from(a.combo_only));
    y += &format!("  unlockLevel: {}\n", a.unlock_level);
    y += &format!(
        "  hooks:\n    vfx: {}\n    sfx: {}\n    animation: {}\n    feel: {}\n",
        yaml_str(&a.hooks.vfx),
        yaml_str(&a.hooks.sfx),
        yaml_str(&a.hooks.animation),
        yaml_str(&a.hooks.feel)
    );
    if a.effects.is_empty() {
        y += "  effects: []\n";
    } else {
        y += "  effects:\n";
        for e in &a.effects {
            let (stat, per) = e.scaling.as_ref().map(|s| (s.stat.as_str(), s.per_point)).unwrap_or(("", 0.0));
            let damage_type = if e.kind == EffectKind::Damage { e.damage_type.clone().or_else(|| set.damage_types.first().cloned()).unwrap_or_default() } else { e.damage_type.clone().unwrap_or_default() };
            let prefab = e.prefab.as_deref().unwrap_or("");
            let prefab_ref = if prefab.is_empty() {
                "{fileID: 0}".to_owned()
            } else {
                match (cx.prefab_ref)(prefab) {
                    Some((g, id)) => format!("{{fileID: {id}, guid: {g}, type: 3}}"),
                    None => {
                        warnings.push(format!("{}: {prefab} not found (or not a text prefab) — it is linked when Unity runs ability_build", a.id));
                        "{fileID: 0}".to_owned()
                    }
                }
            };
            y += &format!("  - kind: {}\n", effect_index(e.kind));
            y += &format!("    amount: {}\n", yf(e.amount));
            y += &format!("    damageType: {}\n", yaml_str(&damage_type));
            y += &format!("    scalingStat: {}\n", yaml_str(stat));
            y += &format!("    scalingPerPoint: {}\n", yf(per));
            y += &format!("    status: {}\n", yaml_str(e.status.as_deref().unwrap_or("")));
            y += &format!("    stacks: {}\n", e.stacks);
            y += &format!("    force: {}\n", yf(e.force));
            y += &format!("    spawnPrefab: {prefab_ref}\n");
            y += &format!("    spawnPrefabPath: {}\n", yaml_str(prefab));
            y += &format!("    stat: {}\n", yaml_str(e.stat.as_deref().unwrap_or("")));
            y += &format!("    mode: {}\n", mode_index(e.mode));
            y += &format!("    value: {}\n", yf(e.value));
            y += &format!("    duration: {}\n", yf(e.duration));
            y += &format!("    target: {}\n", target_index(e.target));
        }
    }
    (y, warnings)
}

pub fn render_database(set: &AbilitySet, script_guid: &str, cx: &AssetContext) -> String {
    let mut y = so_header(script_guid, &format!("{}_Database", set.name));
    y += &format!("  setName: {}\n", yaml_str(&set.name));
    let list = |y: &mut String, key: &str, rels: Vec<String>| {
        if rels.is_empty() {
            *y += &format!("  {key}: []\n");
        } else {
            *y += &format!("  {key}:\n");
            for r in rels {
                *y += &format!("  - {}\n", asset_ref(Some(&(cx.asset_guid)(&r))));
            }
        }
    };
    list(&mut y, "abilities", set.abilities.iter().map(|a| ability_rel(&set.name, &a.id)).collect());
    list(&mut y, "statuses", set.statuses.iter().map(|s| status_rel(&set.name, &s.id)).collect());
    list(&mut y, "profiles", set.archetypes.iter().map(|a| profile_rel(&set.name, &a.id)).collect());
    if set.damage_types.is_empty() {
        y += "  damageTypes: []\n";
    } else {
        y += "  damageTypes:\n";
        for t in &set.damage_types {
            y += &format!("  - {}\n", yaml_str(t));
        }
    }
    if set.resources.is_empty() {
        y += "  resources: []\n";
    } else {
        y += "  resources:\n";
        for r in &set.resources {
            y += &format!("  - id: {}\n    max: {}\n    regen: {}\n", yaml_str(&r.id), yf(r.max), yf(r.regen));
        }
    }
    if set.stats.is_empty() {
        y += "  stats: []\n";
    } else {
        y += "  stats:\n";
        for (id, s) in &set.stats {
            y += &format!("  - id: {}\n    baseValue: {}\n    perLevel: {}\n", yaml_str(id), yf(s.base), yf(s.per_level));
        }
    }
    y
}

#[derive(Debug, Clone)]
pub struct GeneratedFile {
    pub rel: String,
    pub guid: String,
    pub contents: String,
}

/// Every generated asset for `set` (database last). Returns files + warnings.
pub fn render_all(set: &AbilitySet, cx: &AssetContext) -> (Vec<GeneratedFile>, Vec<String>) {
    let kit = kit_dir();
    let script = |f: &str| (cx.script_guid)(&format!("{kit}/{f}"));
    let mut files = vec![];
    let mut warnings = vec![];
    for s in &set.statuses {
        let rel = status_rel(&set.name, &s.id);
        files.push(GeneratedFile { guid: (cx.asset_guid)(&rel), contents: render_status(s, &script(SCRIPT_STATUS)), rel });
    }
    for a in &set.archetypes {
        let rel = profile_rel(&set.name, &a.id);
        files.push(GeneratedFile { guid: (cx.asset_guid)(&rel), contents: render_profile(a, &script(SCRIPT_PROFILE)), rel });
    }
    for a in &set.abilities {
        let rel = ability_rel(&set.name, &a.id);
        let (y, w) = render_ability(set, a, &script(SCRIPT_ABILITY), cx);
        warnings.extend(w);
        files.push(GeneratedFile { guid: (cx.asset_guid)(&rel), contents: y, rel });
    }
    let rel = database_rel(&set.name);
    files.push(GeneratedFile { guid: (cx.asset_guid)(&rel), contents: render_database(set, &script(SCRIPT_DATABASE), cx), rel });
    (files, warnings)
}

pub fn kit_dir() -> String {
    studio_templates::starter_kit(KIT_ID).map(|k| k.install_dir()).unwrap_or_else(|| format!("{}/Abilities", studio_templates::STARTER_INSTALL_DIR))
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildReport {
    pub written: Vec<String>,
    pub unchanged: Vec<String>,
    pub removed: Vec<String>,
    pub kit_written: Vec<String>,
    pub kit_skipped_modified: Vec<String>,
    pub warnings: Vec<String>,
    pub database: String,
}

fn write_if_changed(path: &Path, contents: &[u8]) -> Result<bool> {
    if std::fs::read(path).ok().as_deref() == Some(contents) {
        return Ok(false);
    }
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    crate::unity::atomic_write(path, contents)?;
    Ok(true)
}

fn meta_guid(root: &Path, rel: &str) -> Option<String> {
    let t = std::fs::read_to_string(root.join(format!("{rel}.meta"))).ok()?;
    t.lines().find_map(|l| l.trim().strip_prefix("guid:").map(|g| g.trim().to_owned())).filter(|g| g.len() == 32 && g.chars().all(|c| c.is_ascii_hexdigit()))
}

/// Install the kit and (re)write `Assets/_Project/Abilities/<set>/` from `set` (validated first).
/// Removes generated assets of abilities/statuses/archetypes that no longer exist.
pub fn build(root: &Path, set: &AbilitySet) -> Result<BuildReport> {
    let issues = validate(set);
    if has_errors(&issues) {
        bail!("fix the ability set first: {}", issues.iter().filter(|i| i.is_error()).map(|i| i.to_string()).collect::<Vec<_>>().join("; "));
    }
    let kit = crate::unity_requests::install_starter_kit(root, KIT_ID)?;
    let mut report = BuildReport { kit_written: kit.written, kit_skipped_modified: kit.skipped_modified, warnings: issues.iter().filter(|i| !i.is_error()).map(|i| i.to_string()).collect(), database: database_rel(&set.name), ..Default::default() };
    // script GUIDs: existing .meta (Unity's or ours) or a deterministic one written now
    let mut script_metas: Vec<(String, String)> = vec![];
    let script_guid = |rel: &str| meta_guid(root, rel).unwrap_or_else(|| deterministic_guid(rel));
    for f in [SCRIPT_ABILITY, SCRIPT_STATUS, SCRIPT_PROFILE, SCRIPT_DATABASE] {
        let rel = format!("{}/{f}", kit_dir());
        if meta_guid(root, &rel).is_none() {
            script_metas.push((rel.clone(), deterministic_guid(&rel)));
        }
    }
    for (rel, g) in &script_metas {
        write_if_changed(&root.join(format!("{rel}.meta")), format!("fileFormatVersion: 2\nguid: {g}\n").as_bytes())?;
    }
    let asset_guid = |rel: &str| meta_guid(root, rel).unwrap_or_else(|| deterministic_guid(rel));
    let prefab_ref = |rel: &str| {
        let g = meta_guid(root, rel)?;
        let text = std::fs::read_to_string(root.join(rel)).ok()?;
        prefab_root_file_id(&text).map(|id| (g, id))
    };
    let cx = AssetContext { script_guid: &script_guid, asset_guid: &asset_guid, prefab_ref: &prefab_ref };
    let (files, warnings) = render_all(set, &cx);
    report.warnings.extend(warnings);
    let keep: BTreeSet<String> = files.iter().map(|f| f.rel.clone()).collect();
    for f in &files {
        let changed = write_if_changed(&root.join(&f.rel), f.contents.as_bytes())?;
        let meta = root.join(format!("{}.meta", f.rel));
        if !meta.exists() {
            write_if_changed(&meta, format!("fileFormatVersion: 2\nguid: {}\nNativeFormatImporter:\n  externalObjects: {{}}\n  mainObjectFileID: 11400000\n  userData: \n  assetBundleName: \n  assetBundleVariant: \n", f.guid).as_bytes())?;
        }
        if changed {
            report.written.push(f.rel.clone());
        } else {
            report.unchanged.push(f.rel.clone());
        }
    }
    for sub in ["Abilities", "Statuses", "Profiles"] {
        let dir = root.join(set_dir(&set.name)).join(sub);
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        let mut stale: Vec<String> = rd
            .flatten()
            .filter_map(|e| e.file_name().to_str().map(str::to_owned))
            .filter(|n| n.ends_with(".asset"))
            .map(|n| format!("{}/{sub}/{n}", set_dir(&set.name)))
            .filter(|rel| !keep.contains(rel))
            .collect();
        stale.sort();
        for rel in stale {
            std::fs::remove_file(root.join(&rel))?;
            let _ = std::fs::remove_file(root.join(format!("{rel}.meta")));
            report.removed.push(rel);
        }
    }
    Ok(report)
}

// ------------------------------------------------------------------ files

pub fn set_rel(name: &str) -> String {
    format!("{SETS_DIR}/{name}.toml")
}

#[derive(Debug, Clone, Serialize)]
pub struct SetEntry {
    pub name: String,
    pub path: String,
    pub set: Option<AbilitySet>,
    pub issues: Vec<Issue>,
}

pub fn list(root: &Path) -> Vec<SetEntry> {
    let Ok(rd) = std::fs::read_dir(root.join(SETS_DIR)) else { return vec![] };
    let mut out = vec![];
    for e in rd.flatten() {
        let fname = e.file_name().to_string_lossy().into_owned();
        let Some(stem) = fname.strip_suffix(".toml") else { continue };
        if stem.starts_with('.') || !e.path().is_file() {
            continue;
        }
        let rel = format!("{SETS_DIR}/{fname}");
        out.push(match std::fs::read_to_string(e.path()).map_err(anyhow::Error::from).and_then(|t| parse(&t)) {
            Ok(set) => SetEntry { name: if set.name.is_empty() { stem.to_owned() } else { set.name.clone() }, path: rel, issues: validate(&set), set: Some(set) },
            Err(err) => SetEntry { name: stem.to_owned(), path: rel, set: None, issues: vec![Issue::err(None, format!("{err:#}"))] },
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

pub fn find(root: &Path, name: &str) -> Result<SetEntry> {
    list(root)
        .into_iter()
        .find(|e| e.name == name || Path::new(&e.path).file_stem().is_some_and(|s| s == name))
        .with_context(|| format!("no ability set `{name}` under {SETS_DIR}/ — start from the template (ability_design action=template)"))
}

pub fn save(root: &Path, set: &AbilitySet) -> Result<String> {
    let issues = validate(set);
    if has_errors(&issues) {
        bail!("not saved — {}", issues.iter().filter(|i| i.is_error()).map(|i| i.to_string()).collect::<Vec<_>>().join("; "));
    }
    let rel = set_rel(&set.name);
    let abs = root.join(&rel);
    std::fs::create_dir_all(abs.parent().context("abilities dir")?)?;
    let header = "# Abilities & weapons (MAGS — Abilities tab / ability_design). Build with \"Build in Unity\" or ability_build.\n";
    crate::unity::atomic_write(&abs, format!("{header}{}", to_toml(set)?).as_bytes())?;
    Ok(rel)
}

fn source_path(root: &Path, file: &str) -> Result<PathBuf> {
    let (path, relative) = crate::guard::resolve_in_root(root, file)?;
    let design = crate::guard::dunce_canonical(root).join(SETS_DIR);
    anyhow::ensure!(
        relative == file
            && path.parent() == Some(design.as_path())
            && path.extension().is_some_and(|ext| ext == "toml")
            && path.symlink_metadata()?.is_file()
            && crate::guard::normalize_canonical_path(path.canonicalize()?) == path,
        "Select a regular file in Design/abilities."
    );
    Ok(path)
}

pub fn read_source(root: &Path, file: &str) -> Result<String> {
    Ok(std::fs::read_to_string(source_path(root, file)?)?)
}

fn reviewed_source(root: &Path, file: &str, expected: &str) -> Result<PathBuf> {
    let path = source_path(root, file)?;
    anyhow::ensure!(
        std::fs::read_to_string(&path)? == expected,
        "This ability file changed on disk. Reload it before saving or building."
    );
    Ok(path)
}

fn reviewed_build_set(root: &Path, file: &str, expected: &str) -> Result<AbilitySet> {
    reviewed_source(root, file, expected)?;
    let set = parse(expected)?;
    anyhow::ensure!(
        !list(root).iter().any(|entry| entry.path != file && entry.name.eq_ignore_ascii_case(&set.name)),
        "Another ability file uses this set name. Give the sets distinct names before building."
    );
    Ok(set)
}

pub fn save_reviewed_source(root: &Path, file: &str, expected: &str, draft: &str) -> Result<()> {
    use std::io::Write;

    let path = reviewed_source(root, file, expected)?;
    let issues = validate(&parse(draft)?);
    anyhow::ensure!(
        !has_errors(&issues),
        "Fix the reported ability errors before saving."
    );
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().context("Missing ability folder")?)?;
    temp.as_file().set_permissions(path.metadata()?.permissions())?;
    temp.write_all(draft.as_bytes())?;
    temp.as_file().sync_all()?;
    reviewed_source(root, file, expected)?;
    temp.persist(path).map_err(|error| error.error)?;
    Ok(())
}

/// Starter set for new projects / the template action.
pub const TEMPLATE: &str = r#"name = "player"
title = "Player abilities"
level = 1
max_level = 20
damage_types = ["physical", "fire", "ice"]

[[resource]]
id = "mana"
max = 100.0
regen = 5.0

[[resource]]
id = "ammo"
max = 120.0

[stats]
power = { base = 10.0, per_level = 2.0 }

[[status]]
id = "burn"
name = "Burn"
duration = 3.0
tick = 1.0
tick_damage = 5.0
damage_type = "fire"
max_stacks = 3

[[status]]
id = "chill"
name = "Chill"
duration = 2.0
modifiers = [{ stat = "move_speed", mode = "multiply", value = 0.7 }]

[[archetype]]
id = "grunt"
name = "Grunt"
hp = 120.0

[[archetype]]
id = "brute"
name = "Brute"
hp = 400.0
armor = 4.0
resist = { physical = 0.3, fire = -0.25 }

[[ability]]
id = "slash"
name = "Slash"
cooldown = 0.6
windup = 0.1
active = 0.1
recovery = 0.25
targeting = "direction"
range = 2.0
combo_next = "slash_finisher"
combo_window = 0.5
hooks = { animation = "Slash", sfx = "sword_swing", feel = "hit" }

[[ability.effect]]
kind = "damage"
amount = 18.0
damage_type = "physical"
scaling = { stat = "power", per_point = 0.5 }

[[ability]]
id = "slash_finisher"
name = "Finisher"
combo_only = true
cooldown = 1.2
windup = 0.2
active = 0.1
recovery = 0.4
range = 2.5
hooks = { animation = "Finisher", feel = "hit" }

[[ability.effect]]
kind = "damage"
amount = 35.0
damage_type = "physical"
scaling = { stat = "power", per_point = 0.8 }

[[ability.effect]]
kind = "knockback"
force = 6.0

[[ability]]
id = "fireball"
name = "Fireball"
cost = { resource = "mana", amount = 20.0 }
cooldown = 4.0
windup = 0.3
active = 0.1
recovery = 0.3
targeting = "projectile"
range = 25.0
projectile_speed = 22.0
hooks = { vfx = "Fireball", sfx = "fireball_cast", animation = "Cast" }

[[ability.effect]]
kind = "damage"
amount = 40.0
damage_type = "fire"
scaling = { stat = "power", per_point = 1.5 }

[[ability.effect]]
kind = "status"
status = "burn"

[[ability]]
id = "frost_nova"
name = "Frost Nova"
cost = { resource = "mana", amount = 30.0 }
cooldown = 10.0
windup = 0.4
active = 0.2
recovery = 0.4
targeting = "area"
radius = 5.0
hooks = { vfx = "FrostNova" }

[[ability.effect]]
kind = "damage"
amount = 25.0
damage_type = "ice"

[[ability.effect]]
kind = "status"
status = "chill"

[[ability]]
id = "pistol"
name = "Pistol"
kind = "weapon"
cost = { resource = "ammo", amount = 1.0 }
fire_rate = 4.0
magazine = 12
reload = 1.4
targeting = "direction"
range = 40.0
hooks = { vfx = "MuzzleFlash", sfx = "pistol_shot", feel = "hit" }

[[ability.effect]]
kind = "damage"
amount = 12.0
damage_type = "physical"
"#;

// ------------------------------------------------------------------ studio actions

fn bridge_for(s: &Studio) -> UnityBridge {
    let cfg = s.config();
    let mut b = UnityBridge::new(&s.paths.root, cfg.unity.editor_path.clone());
    b.eval_cli = cfg.unity.eval_cli.clone();
    b
}

/// Bridge arguments for `ability_build` (import + prefab links + load check).
pub fn bridge_args(set: &AbilitySet, report: &BuildReport) -> Value {
    let mut paths: Vec<String> = report.written.iter().chain(report.unchanged.iter()).cloned().collect();
    paths.sort();
    json!({ "set": set.name, "database": report.database, "paths": paths, "kitDir": kit_dir() })
}

impl Studio {
    pub fn ability_sets(&self) -> Vec<SetEntry> {
        list(&self.paths.root)
    }

    /// Write the ScriptableObjects for an ability set; when Unity is open, compile (kit installed
    /// now) and run the bridge's `ability_build` (import, prefab links, load check).
    pub async fn ability_build(&self, name: &str) -> Result<Value> {
        let e = find(&self.paths.root, name)?;
        let set = e.set.with_context(|| e.issues.iter().map(|i| i.to_string()).collect::<Vec<_>>().join("; "))?;
        self.build_ability_set(set).await
    }

    /// Build the exact approved desktop source. The set name determines the asset destination.
    pub async fn ability_build_reviewed(&self, file: &str, expected: &str) -> Result<Value> {
        self.build_ability_set(reviewed_build_set(&self.paths.root, file, expected)?).await
    }

    async fn build_ability_set(&self, set: AbilitySet) -> Result<Value> {
        let root = self.paths.root.clone();
        let s2 = set.clone();
        let report = tokio::task::spawn_blocking(move || build(&root, &s2)).await??;
        let mut out = json!({ "report": report });
        let bridge = bridge_for(self);
        if bridge.is_online() {
            let o = CallOptions { timeout: Duration::from_secs(300), role: "studio".into(), allow_batch: false };
            if !report.kit_written.is_empty() {
                let c = bridge.call("compile", json!({}), &o).await?.into_result()?;
                if c["errors"].as_array().is_some_and(|e| !e.is_empty()) {
                    bail!("Unity reports compile errors after installing the abilities kit — fix them and build again");
                }
            }
            match bridge.call("ability_build", bridge_args(&set, &report), &o).await.and_then(|r| r.into_result()) {
                Ok(r) => out["unity"] = r,
                Err(err) => out["unityError"] = json!(format!("{err:#}")),
            }
        } else {
            out["note"] = json!("Unity is not open: the assets are written and import when the Editor opens (prefab links are made then via ability_build)");
        }
        self.log(Level::Info, "abilities", format!("built {}: {} written, {} unchanged, {} removed", set.name, report.written.len(), report.unchanged.len(), report.removed.len()));
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tpl() -> AbilitySet {
        parse(TEMPLATE).unwrap()
    }

    #[test]
    fn template_parses_validates_and_round_trips() {
        let s = tpl();
        let issues = validate(&s);
        assert!(!has_errors(&issues), "{issues:?}");
        assert_eq!(s.abilities.len(), 5);
        let again = parse(&to_toml(&s).unwrap()).unwrap();
        assert_eq!(again, s);
        assert!(parse("name = \"a\"\n[[ability]]\nid = \"x\"\ncooldwn = 1\n").is_err(), "typos are rejected");
    }

    #[test]
    fn reviewed_source_rejects_stale_and_invalid_edits_and_preserves_exact_draft() {
        let root = tempfile::tempdir().unwrap();
        let file = set_rel("player");
        let path = root.path().join(&file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, TEMPLATE).unwrap();
        let draft = TEMPLATE.replace("Player abilities", "Tuned abilities");
        let external = format!("# someone else's edit\n{TEMPLATE}");
        std::fs::write(&path, &external).unwrap();
        assert!(save_reviewed_source(root.path(), &file, TEMPLATE, &draft).is_err());
        assert!(save_reviewed_source(root.path(), &file, &external, "not TOML").is_err());
        assert_eq!(read_source(root.path(), &file).unwrap(), external);
        save_reviewed_source(root.path(), &file, &external, &draft).unwrap();
        assert_eq!(read_source(root.path(), &file).unwrap(), draft);
        assert!(reviewed_build_set(root.path(), &file, TEMPLATE).is_err());
        assert_eq!(reviewed_build_set(root.path(), &file, &draft).unwrap().title, "Tuned abilities");
        let duplicate = path.with_file_name("alternate.toml");
        std::fs::write(duplicate, TEMPLATE.replacen("player", "Player", 1)).unwrap();
        assert!(reviewed_build_set(root.path(), &file, &draft).unwrap_err().to_string().contains("Another ability file"));
        assert!(read_source(root.path(), "Design/abilities/../abilities/player.toml").is_err());
    }

    #[test]
    fn validation_catches_broken_references() {
        let mut s = tpl();
        s.abilities[2].cost = Some(Cost { resource: "rage".into(), amount: 10.0 });
        s.abilities[2].effects[1].status = Some("freeze".into());
        s.abilities[0].combo_next = Some("nope".into());
        s.abilities[3].radius = 0.0;
        s.abilities[3].effects[0].damage_type = Some("lightning".into());
        s.statuses[0].tick = 0.0;
        s.archetypes[1].resist.insert("poison".into(), 0.5);
        let msgs: Vec<String> = validate(&s).iter().filter(|i| i.is_error()).map(|i| i.to_string()).collect();
        for want in ["cost resource `rage`", "status `freeze` is not a [[status]]", "combo_next `nope`", "area targeting needs radius", "damage type `lightning`", "tick_damage needs tick", "resistance to `poison`"] {
            assert!(msgs.iter().any(|m| m.contains(want)), "{want}: {msgs:?}");
        }
        let mut w = tpl();
        w.abilities[4].fire_rate = 0.0;
        assert!(validate(&w).iter().any(|i| i.is_error() && i.message.contains("weapons need fire_rate")));
    }

    #[test]
    fn plain_language_summaries() {
        let s = tpl();
        let fb = s.ability("fireball").unwrap();
        let t = ability_summary(&s, fb);
        assert!(t.starts_with("Deals 40 (+1.5 × power) fire damage · Applies Burn for 3 s, 5 fire damage every 1 s, stacks up to 3"), "{t}");
        assert!(t.contains("costs 20 mana") && t.contains("4 s cooldown") && t.contains("0.7 s cast"), "{t}");
        let nova = ability_summary(&s, s.ability("frost_nova").unwrap());
        assert!(nova.contains("Applies Chill for 2 s, -30% move_speed"), "{nova}");
        let pistol = ability_summary(&s, s.ability("pistol").unwrap());
        assert!(pistol.contains("4 shots/s") && pistol.contains("12-round magazine, 1.4 s reload"), "{pistol}");
        assert!(ability_summary(&s, s.ability("slash").unwrap()).contains("chains into slash_finisher within 0.5 s"));
    }

    #[test]
    fn dps_and_ttk_math() {
        let s = tpl();
        // slash: (18 + 0.5 × power10) = 23 per hit; cycle = max(0.6 cooldown, 0.45 cast) = 0.6
        let slash = dps(&s, s.ability("slash").unwrap(), None, 1);
        assert_eq!(slash.per_use, 23.0);
        assert_eq!(slash.cycle_s, 0.6);
        assert!((slash.dps - 38.33).abs() < 0.01, "{slash:?}");
        // level 5: power = 10 + 2×4 = 18 → 27 per hit
        assert_eq!(dps(&s, s.ability("slash").unwrap(), None, 5).per_use, 27.0);
        // brute: 30 % physical resist and 4 armor → 23 × 0.7 − 4 = 12.1
        let brute = s.archetype("brute");
        let vs = dps(&s, s.ability("slash").unwrap(), brute, 1);
        assert!((vs.per_use - 12.1).abs() < 1e-9, "{vs:?}");
        assert!((vs.ttk_s.unwrap() - 400.0 / vs.dps).abs() < 0.05);
        // fireball: mana 20 per use at 5/s regen → 4 s; cooldown 4 → cycle 4; burn steady stacks = 1×3/4
        let fb = dps(&s, s.ability("fireball").unwrap(), None, 1);
        assert_eq!(fb.cycle_s, 4.0);
        assert_eq!(fb.per_use, 55.0);
        assert!((fb.dot_dps - 5.0 * 0.75).abs() < 1e-9, "{fb:?}");
        // weapon: 12 shots at 4/s = 3 s + 1.4 s reload per 12 shots
        let p = dps(&s, s.ability("pistol").unwrap(), None, 1);
        assert!((p.cycle_s - (3.0 + 1.4) / 12.0).abs() < 1e-3, "{p:?}");
        assert!((p.dps - 12.0 / ((3.0 + 1.4) / 12.0)).abs() < 0.02);
        // resource-limited: cooldown 0 but 20 mana at 5/s → one cast per 4 s
        let mut s2 = s.clone();
        s2.abilities[2].cooldown = 0.0;
        let (c, note) = cycle_time(&s2, &s2.abilities[2]);
        assert_eq!(c, 4.0);
        assert!(note.unwrap().contains("mana regen"));
        let fire_weak = dps(&s, s.ability("fireball").unwrap(), brute, 1);
        assert!(fire_weak.per_use > fb.per_use - 8.0, "fire weakness (-25 %) offsets most of the armor");
        // TTK grid
        let m = matrix(&s, 1);
        assert_eq!(m.archetypes, vec!["grunt", "brute"]);
        assert!(m.abilities.contains(&"pistol".to_owned()));
        assert_eq!(m.ttk.len(), m.abilities.len());
        assert!(m.ttk.iter().all(|r| r.len() == 2 && r.iter().all(|x| x.is_some())));
        let curve = dps_by_level(&s, s.ability("slash").unwrap(), None);
        assert_eq!(curve.len(), 20);
        assert!(curve.windows(2).all(|w| w[1].1 >= w[0].1), "power scaling never lowers DPS");
    }

    #[test]
    fn resistance_matrix_handles_weakness_and_immunity() {
        let mut s = tpl();
        let a = s.ability("frost_nova").unwrap().clone();
        let mut arch = s.archetype("grunt").unwrap().clone();
        arch.resist.insert("ice".into(), 1.0);
        assert_eq!(hit_damage(&s, &a.effects[0], Some(&arch), 1), 0.0, "immune");
        arch.resist.insert("ice".into(), -1.0);
        assert_eq!(hit_damage(&s, &a.effects[0], Some(&arch), 1), 50.0, "takes double");
        arch.armor = 100.0;
        assert_eq!(hit_damage(&s, &a.effects[0], Some(&arch), 1), 0.0, "never negative");
        s.archetypes.push(Archetype { id: "golem".into(), name: String::new(), hp: 100.0, armor: 0.0, resist: [("physical".to_owned(), 1.0), ("fire".to_owned(), 1.0), ("ice".to_owned(), 1.0)].into() });
        let m = matrix(&s, 1);
        let col = m.archetypes.iter().position(|a| a == "golem").unwrap();
        assert!(m.ttk.iter().all(|r| r[col].is_none()), "nothing can kill an all-immune golem");
    }

    #[test]
    fn outliers_spam_and_unreachable_combos() {
        let s = tpl();
        assert!(outliers(&s).is_empty(), "{:?}", outliers(&s));
        let mut s = tpl();
        s.abilities[2].cooldown = 0.0;
        s.abilities[2].windup = 0.0;
        s.abilities[2].active = 0.0;
        s.abilities[2].recovery = 0.0;
        s.abilities[2].cost = None;
        s.abilities[2].effects[0].amount = 4000.0;
        s.abilities[0].combo_next = None;
        let f = outliers(&s);
        assert!(f.iter().any(|x| x.kind == "outlier" && x.ability == "fireball"), "{f:?}");
        assert!(f.iter().any(|x| x.kind == "spam" && x.ability == "fireball"), "{f:?}");
        assert!(f.iter().any(|x| x.kind == "unreachable-combo" && x.ability == "slash_finisher"), "{f:?}");
        assert!(!f.iter().any(|x| x.ability == "pistol"), "a weapon with a magazine and reload is not spam");
        let mut l = tpl();
        l.abilities[1].combo_next = Some("slash".into());
        l.abilities[1].combo_window = 0.4;
        assert!(outliers(&l).iter().any(|x| x.kind == "combo-loop"), "slash → finisher → slash loops");
    }

    #[test]
    fn enum_indices_match_the_csharp_kit() {
        let cs = include_str!("../../studio-templates/starter/Abilities/AbilityEnums.cs");
        let order = |name: &str| -> Vec<String> {
            let start = cs.find(&format!("enum {name}")).unwrap_or_else(|| panic!("enum {name}"));
            let body = &cs[start..];
            let body = &body[body.find('{').unwrap() + 1..body.find('}').unwrap()];
            let code: String = body.lines().map(|l| l.split("//").next().unwrap_or("")).collect::<Vec<_>>().join("\n");
            code.split(',').map(|x| x.trim().to_owned()).filter(|x| !x.is_empty()).collect()
        };
        assert_eq!(order("AbilityKind"), ["Ability", "Weapon"]);
        assert_eq!(order("AbilityTargeting"), ["Self", "Direction", "Target", "Area", "Projectile"]);
        assert_eq!(order("EffectKind"), ["Damage", "Heal", "Status", "Knockback", "Spawn", "Modifier"]);
        assert_eq!(order("ModifierMode"), ["Add", "Multiply"]);
        assert_eq!(order("EffectTarget"), ["Target", "Self"]);
        assert_eq!(targeting_index(Targeting::Projectile), 4);
        assert_eq!(effect_index(EffectKind::Modifier), 5);
        assert_eq!(target_index(EffectTarget::SelfOnly), 1);
    }

    #[test]
    fn assets_render_with_references_and_fields_the_kit_declares() {
        let s = tpl();
        let script = |rel: &str| deterministic_guid(rel);
        let asset = |rel: &str| deterministic_guid(rel);
        let prefab = |_: &str| None;
        let cx = AssetContext { script_guid: &script, asset_guid: &asset, prefab_ref: &prefab };
        let (files, warnings) = render_all(&s, &cx);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(files.len(), s.statuses.len() + s.archetypes.len() + s.abilities.len() + 1);
        let db = files.last().unwrap();
        assert_eq!(db.rel, "Assets/_Project/Abilities/player/player_Database.asset");
        for a in &s.abilities {
            assert!(db.contents.contains(&deterministic_guid(&ability_rel("player", &a.id))), "{} referenced", a.id);
        }
        let fb = files.iter().find(|f| f.rel.ends_with("Abilities/fireball.asset")).unwrap();
        assert!(fb.contents.contains("  m_Name: fireball\n"));
        assert!(fb.contents.contains(&format!("m_Script: {{fileID: 11500000, guid: {}, type: 3}}", deterministic_guid(&format!("{}/AbilityDefinition.cs", kit_dir())))));
        assert!(fb.contents.contains("  targeting: 4\n") && fb.contents.contains("  - kind: 2\n") && fb.contents.contains("    status: \"burn\"\n"));
        // every serialized key we write exists as a field in the C# kit
        let ability_cs = include_str!("../../studio-templates/starter/Abilities/AbilityDefinition.cs");
        for key in ["id", "displayName", "kind", "description", "costResource", "costAmount", "cooldown", "windup", "active", "recovery", "targeting", "range", "radius", "projectileSpeed", "hits", "magazine", "reload", "fireRate", "comboNext", "comboWindow", "comboOnly", "unlockLevel", "hooks", "effects", "amount", "damageType", "scalingStat", "scalingPerPoint", "status", "stacks", "force", "spawnPrefab", "spawnPrefabPath", "stat", "mode", "value", "duration", "target", "vfx", "sfx", "animation", "feel"] {
            assert!(ability_cs.contains(&format!(" {key};")) || ability_cs.contains(&format!(" {key} =")), "AbilityDefinition.cs lacks `{key}`");
        }
        let status_cs = include_str!("../../studio-templates/starter/Abilities/StatusEffectDefinition.cs");
        for key in ["id", "displayName", "duration", "tick", "tickDamage", "damageType", "maxStacks", "modifiers", "stat", "mode", "value"] {
            assert!(status_cs.contains(&format!(" {key};")) || status_cs.contains(&format!(" {key} =")), "StatusEffectDefinition.cs lacks `{key}`");
        }
        let profile_cs = include_str!("../../studio-templates/starter/Abilities/ResistanceProfile.cs");
        for key in ["id", "displayName", "maxHealth", "armor", "resistances", "damageType", "value"] {
            assert!(profile_cs.contains(&format!(" {key};")) || profile_cs.contains(&format!(" {key} =")), "ResistanceProfile.cs lacks `{key}`");
        }
        let db_cs = include_str!("../../studio-templates/starter/Abilities/AbilityDatabase.cs");
        for key in ["setName", "abilities", "statuses", "profiles", "damageTypes", "resources", "stats", "max", "regen", "baseValue", "perLevel"] {
            assert!(db_cs.contains(&format!(" {key};")) || db_cs.contains(&format!(" {key} =")), "AbilityDatabase.cs lacks `{key}`");
        }
        assert_eq!(yaml_str("a\"b\\c\nd"), "\"a\\\"b\\\\c\\nd\"");
    }

    #[test]
    fn prefab_root_is_found() {
        let y = "%YAML 1.1\n--- !u!1 &111\nGameObject:\n  m_Name: Bolt\n--- !u!4 &222\nTransform:\n  m_GameObject: {fileID: 333}\n  m_Father: {fileID: 444}\n--- !u!4 &555\nTransform:\n  m_GameObject: {fileID: 111}\n  m_Father: {fileID: 0}\n";
        assert_eq!(prefab_root_file_id(y), Some(111));
        assert_eq!(prefab_root_file_id("--- !u!1 &1\nGameObject:\n"), None);
    }

    #[test]
    fn build_writes_assets_keeps_guids_and_removes_stale() {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(t.path().join("Assets")).unwrap();
        let mut s = tpl();
        let r = build(t.path(), &s).unwrap();
        assert!(!r.kit_written.is_empty(), "kit installed");
        assert!(r.written.iter().any(|p| p.ends_with("fireball.asset")));
        let meta = std::fs::read_to_string(t.path().join(format!("{}.meta", ability_rel("player", "fireball")))).unwrap();
        assert!(meta.contains("guid: ") && meta.contains("mainObjectFileID: 11400000"));
        // the script .meta exists so the assets resolve their MonoScript before Unity imports
        assert!(t.path().join(format!("{}/AbilityDefinition.cs.meta", kit_dir())).is_file());
        // Unity-assigned GUIDs survive rebuilds
        std::fs::write(t.path().join(format!("{}.meta", ability_rel("player", "pistol"))), "fileFormatVersion: 2\nguid: 0123456789abcdef0123456789abcdef\n").unwrap();
        s.abilities.retain(|a| a.id != "frost_nova");
        let r2 = build(t.path(), &s).unwrap();
        assert!(r2.removed.iter().any(|p| p.ends_with("frost_nova.asset")), "{r2:?}");
        let db = std::fs::read_to_string(t.path().join(database_rel("player"))).unwrap();
        assert!(db.contains("guid: 0123456789abcdef0123456789abcdef"), "database keeps the existing GUID");
        assert!(r2.unchanged.iter().any(|p| p.ends_with("slash.asset")));
        let args = bridge_args(&s, &r2);
        assert_eq!(args["set"], "player");
        assert!(args["paths"].as_array().unwrap().iter().any(|p| p.as_str().unwrap().ends_with("player_Database.asset")));
        // save/list/find
        save(t.path(), &s).unwrap();
        assert_eq!(list(t.path()).len(), 1);
        assert!(find(t.path(), "player").is_ok());
    }
}
