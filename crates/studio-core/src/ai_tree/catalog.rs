//! Built-in behaviour-tree leaves of the `ai-behaviour` starter kit (Game.Starter.AI) and the
//! blackboard keys its runner and perception write. Keep in sync with `BTLeaves.cs`.

use super::KeyType;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeafKind {
    Action,
    Condition,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ArgKind {
    /// A number within `[min, max]`.
    Number { min: f64, max: f64 },
    Bool,
    Text,
    /// The name of a blackboard key of one of these types.
    Key(&'static [KeyType]),
}

#[derive(Debug, Clone, Copy)]
pub struct ArgSpec {
    pub name: &'static str,
    pub kind: ArgKind,
    /// `None` = required; `Some(default)` = optional (the default as the C# runtime applies it).
    pub default: Option<&'static str>,
}

#[derive(Debug, Clone, Copy)]
pub struct LeafSpec {
    pub name: &'static str,
    pub kind: LeafKind,
    pub description: &'static str,
    pub args: &'static [ArgSpec],
    /// Can return Success (an action that runs forever, like Patrol, cannot).
    pub can_succeed: bool,
    /// Can return Failure.
    pub can_fail: bool,
}

const OBJ: &[KeyType] = &[KeyType::Object];
const POS: &[KeyType] = &[KeyType::Vector3, KeyType::Object];
const FLOAT: &[KeyType] = &[KeyType::Float];
const BOOLK: &[KeyType] = &[KeyType::Bool];
const ANYK: &[KeyType] = &[KeyType::Float, KeyType::Bool, KeyType::Vector3, KeyType::Object];

const fn req(name: &'static str, kind: ArgKind) -> ArgSpec {
    ArgSpec { name, kind, default: None }
}
const fn opt(name: &'static str, kind: ArgKind, default: &'static str) -> ArgSpec {
    ArgSpec { name, kind, default: Some(default) }
}
const SPEED: ArgSpec = opt("speed", ArgKind::Number { min: 0.0, max: 100.0 }, "agent speed");
const STOP: ArgSpec = opt("stop_distance", ArgKind::Number { min: 0.0, max: 50.0 }, "1.5");

pub const LEAVES: &[LeafSpec] = &[
    // ---------------------------------------------------------------- actions
    LeafSpec {
        name: "Patrol",
        kind: LeafKind::Action,
        description: "Walk the runner's waypoints in order (ping-pong or loop), pausing `wait` seconds at each. Never finishes — use it as the lowest-priority branch.",
        args: &[SPEED, opt("wait", ArgKind::Number { min: 0.0, max: 60.0 }, "1"), opt("loop", ArgKind::Bool, "true")],
        can_succeed: false,
        can_fail: true, // no waypoints → Failure
    },
    LeafSpec {
        name: "MoveTo",
        kind: LeafKind::Action,
        description: "Move to a position or object key; Success on arrival, Failure when the key is empty or the point is unreachable.",
        args: &[req("key", ArgKind::Key(POS)), SPEED, STOP],
        can_succeed: true,
        can_fail: true,
    },
    LeafSpec {
        name: "Chase",
        kind: LeafKind::Action,
        description: "Follow an object key (default `target`) until within stop_distance (Success); Failure when the target is lost.",
        args: &[opt("target", ArgKind::Key(OBJ), "target"), SPEED, STOP],
        can_succeed: true,
        can_fail: true,
    },
    LeafSpec {
        name: "Attack",
        kind: LeafKind::Action,
        description: "Face the target and deal `damage` through IDamageable when within `range`, at most every `cooldown` seconds; Success after a hit, Failure when out of range / no target / cooling down.",
        args: &[
            opt("target", ArgKind::Key(OBJ), "target"),
            opt("range", ArgKind::Number { min: 0.1, max: 100.0 }, "2"),
            opt("damage", ArgKind::Number { min: 0.0, max: 100_000.0 }, "10"),
            opt("cooldown", ArgKind::Number { min: 0.0, max: 60.0 }, "1"),
        ],
        can_succeed: true,
        can_fail: true,
    },
    LeafSpec {
        name: "Flee",
        kind: LeafKind::Action,
        description: "Run away from an object key until `distance` metres away (Success); Failure without a threat.",
        args: &[opt("from", ArgKind::Key(OBJ), "target"), opt("distance", ArgKind::Number { min: 0.5, max: 500.0 }, "12"), SPEED],
        can_succeed: true,
        can_fail: true,
    },
    LeafSpec {
        name: "Search",
        kind: LeafKind::Action,
        description: "Go to a remembered position (default `last_seen`) and look around for `duration` seconds; Success when done (clears `has_last_seen`), Failure without a position.",
        args: &[opt("at", ArgKind::Key(&[KeyType::Vector3]), "last_seen"), opt("duration", ArgKind::Number { min: 0.0, max: 120.0 }, "4"), SPEED],
        can_succeed: true,
        can_fail: true,
    },
    LeafSpec {
        name: "Wait",
        kind: LeafKind::Action,
        description: "Stand still for `seconds`, then Success.",
        args: &[req("seconds", ArgKind::Number { min: 0.0, max: 600.0 })],
        can_succeed: true,
        can_fail: false,
    },
    LeafSpec {
        name: "LookAt",
        kind: LeafKind::Action,
        description: "Turn toward a position or object key; Success when facing it (Failure when the key is empty).",
        args: &[req("key", ArgKind::Key(POS)), opt("turn_speed", ArgKind::Number { min: 1.0, max: 2000.0 }, "360")],
        can_succeed: true,
        can_fail: true,
    },
    LeafSpec {
        name: "SetBool",
        kind: LeafKind::Action,
        description: "Write a bool key; always Success.",
        args: &[req("key", ArgKind::Key(BOOLK)), opt("value", ArgKind::Bool, "true")],
        can_succeed: true,
        can_fail: false,
    },
    LeafSpec {
        name: "ClearKey",
        kind: LeafKind::Action,
        description: "Reset a key (null / false / 0 / zero vector); always Success.",
        args: &[req("key", ArgKind::Key(ANYK))],
        can_succeed: true,
        can_fail: false,
    },
    LeafSpec {
        name: "Log",
        kind: LeafKind::Action,
        description: "Debug.Log a message (editor and development builds); always Success.",
        args: &[req("message", ArgKind::Text)],
        can_succeed: true,
        can_fail: false,
    },
    // ------------------------------------------------------------- conditions
    LeafSpec {
        name: "CanSeeTarget",
        kind: LeafKind::Condition,
        description: "Perception: the target is inside the sight cone and not blocked (`can_see`).",
        args: &[],
        can_succeed: true,
        can_fail: true,
    },
    LeafSpec {
        name: "CanHearTarget",
        kind: LeafKind::Condition,
        description: "Perception: the target is within hearing radius, or a noise was reported nearby (`can_hear`).",
        args: &[],
        can_succeed: true,
        can_fail: true,
    },
    LeafSpec {
        name: "InRange",
        kind: LeafKind::Condition,
        description: "An object/position key is within `range` metres.",
        args: &[opt("target", ArgKind::Key(POS), "target"), req("range", ArgKind::Number { min: 0.0, max: 1000.0 })],
        can_succeed: true,
        can_fail: true,
    },
    LeafSpec {
        name: "HealthBelow",
        kind: LeafKind::Condition,
        description: "Own normalized health (`health`, 0..1) is below `value`.",
        args: &[req("value", ArgKind::Number { min: 0.0, max: 1.0 })],
        can_succeed: true,
        can_fail: true,
    },
    LeafSpec {
        name: "HasKey",
        kind: LeafKind::Condition,
        description: "A key is set: object not null, bool true, vector3 key with its `has_<key>` flag (last_seen → has_last_seen) or non-zero, float non-zero.",
        args: &[req("key", ArgKind::Key(ANYK))],
        can_succeed: true,
        can_fail: true,
    },
    LeafSpec {
        name: "IsTrue",
        kind: LeafKind::Condition,
        description: "A bool key is true.",
        args: &[req("key", ArgKind::Key(BOOLK))],
        can_succeed: true,
        can_fail: true,
    },
    LeafSpec {
        name: "CompareFloat",
        kind: LeafKind::Condition,
        description: "Compare a float key with `value` using `op` (<, <=, >, >=, ==, !=).",
        args: &[req("key", ArgKind::Key(FLOAT)), req("op", ArgKind::Text), req("value", ArgKind::Number { min: -1e9, max: 1e9 })],
        can_succeed: true,
        can_fail: true,
    },
    LeafSpec {
        name: "Chance",
        kind: LeafKind::Condition,
        description: "Succeeds with probability `p` (0..1), re-rolled every tick.",
        args: &[req("p", ArgKind::Number { min: 0.0, max: 1.0 })],
        can_succeed: true,
        can_fail: true,
    },
];

/// Keys the runner (`EnemyBrain`) and `EnemyPerception` maintain — usable without declaring them.
pub const RESERVED_KEYS: &[(&str, KeyType, &str)] = &[
    ("self", KeyType::Object, "this enemy's GameObject"),
    ("target", KeyType::Object, "current target (Player-tagged object or the assigned target) while perceived; cleared after lose_target_after seconds"),
    ("can_see", KeyType::Bool, "target inside the sight cone with line of sight"),
    ("can_hear", KeyType::Bool, "target within hearing radius or a reported noise"),
    ("last_seen", KeyType::Vector3, "where the target was last perceived"),
    ("has_last_seen", KeyType::Bool, "last_seen is valid (Search clears it)"),
    ("health", KeyType::Float, "own Health.Normalized (1 without a Health component)"),
    ("home", KeyType::Vector3, "spawn position"),
];

pub fn leaf(name: &str) -> Option<&'static LeafSpec> {
    LEAVES.iter().find(|l| l.name == name)
}

pub fn reserved(name: &str) -> Option<KeyType> {
    RESERVED_KEYS.iter().find(|(n, _, _)| *n == name).map(|(_, t, _)| *t)
}

/// Comparison operators accepted by `CompareFloat`.
pub const COMPARE_OPS: &[&str] = &["<", "<=", ">", ">=", "==", "!="];
