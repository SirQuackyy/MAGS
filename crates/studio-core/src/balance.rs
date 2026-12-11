//! Balance & economy simulation: a declarative TOML model (`Design/balance/<name>.toml`)
//! of XP/level curves, currency sources/sinks and weighted drop tables with pity, run as a
//! seeded Monte Carlo over N players × M sessions.
//!
//! Formulas are a tiny, safe arithmetic language (see [`Formula`]): numbers, variables,
//! `+ - * / % ^`, comparisons, and a fixed set of pure functions. There are no loops,
//! assignments or user functions, sources are length/depth/node capped, and evaluation is a
//! single walk over the parsed tree — a formula can never run unbounded.
//!
//! ```toml
//! name = "Core loop"
//! players = 1000
//! sessions = 20
//! session_minutes = { min = 15, max = 40 }   # or a number
//!
//! [vars]
//! base_xp = 100
//! growth = 1.5
//!
//! [progression]
//! max_level = 50
//! xp_to_next = "base_xp * level ^ growth"
//! xp_per_minute = "40 + 2 * level"
//!
//! [[economy.sources]]
//! name = "quests"
//! currency = "gold"
//! per_minute = "5 + level"
//! variance = 0.2                 # ±20 % uniform noise
//!
//! [[economy.sinks]]
//! name = "upgrades"
//! currency = "gold"
//! per_minute = "if(gold > 200, 12, 0)"
//!
//! [[drops]]
//! name = "boss chest"
//! rolls_per_session = 2
//! pity = { rarity = "legendary", after = 40 }
//! entries = [
//!   { item = "sword", rarity = "common", weight = 70 },
//!   { item = "shield", rarity = "rare", weight = 25 },
//!   { item = "blade", rarity = "legendary", weight = 5 },
//! ]
//! ```

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

// =====================================================================================
// Formula language
// =====================================================================================

const MAX_FORMULA_CHARS: usize = 1_000;
const MAX_DEPTH: usize = 32;
const MAX_NODES: usize = 400;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Op {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Pow,
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
    Ne,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Func {
    Min,
    Max,
    Floor,
    Ceil,
    Round,
    Abs,
    Sqrt,
    Ln,
    Log10,
    Exp,
    Clamp,
    If,
}

impl Func {
    fn parse(name: &str) -> Option<(Func, usize, usize)> {
        // (func, min args, max args)
        Some(match name {
            "min" => (Func::Min, 1, 16),
            "max" => (Func::Max, 1, 16),
            "floor" => (Func::Floor, 1, 1),
            "ceil" => (Func::Ceil, 1, 1),
            "round" => (Func::Round, 1, 1),
            "abs" => (Func::Abs, 1, 1),
            "sqrt" => (Func::Sqrt, 1, 1),
            "ln" => (Func::Ln, 1, 1),
            "log10" => (Func::Log10, 1, 1),
            "exp" => (Func::Exp, 1, 1),
            "clamp" => (Func::Clamp, 3, 3),
            "if" => (Func::If, 3, 3),
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Node {
    Num(f64),
    Var(usize),
    Neg(Box<Node>),
    Bin(Op, Box<Node>, Box<Node>),
    Call(Func, Vec<Node>),
}

/// A compiled formula. Variables are bound to slots at compile time, so evaluation is a
/// plain tree walk over `&[f64]` (no lookups, no allocation).
#[derive(Debug, Clone, PartialEq)]
pub struct Formula {
    src: String,
    root: Node,
}

/// Function names that cannot be used as variables.
pub const FUNCTIONS: &[&str] = &["min", "max", "floor", "ceil", "round", "abs", "sqrt", "ln", "log10", "exp", "clamp", "if"];

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(f64),
    Ident(String),
    Op(&'static str),
    LParen,
    RParen,
    Comma,
}

fn tokenize(src: &str) -> Result<Vec<(usize, Tok)>> {
    let b = src.as_bytes();
    let mut i = 0;
    let mut out = vec![];
    while i < b.len() {
        let c = b[i] as char;
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        let start = i;
        if c.is_ascii_digit() || (c == '.' && b.get(i + 1).is_some_and(|d| d.is_ascii_digit())) {
            while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'.') {
                i += 1;
            }
            if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
                let mut j = i + 1;
                if j < b.len() && (b[j] == b'+' || b[j] == b'-') {
                    j += 1;
                }
                if j < b.len() && b[j].is_ascii_digit() {
                    i = j;
                    while i < b.len() && b[i].is_ascii_digit() {
                        i += 1;
                    }
                }
            }
            let text = &src[start..i];
            let n: f64 = text.parse().map_err(|_| anyhow::anyhow!("bad number `{text}` at {start}"))?;
            out.push((start, Tok::Num(n)));
            continue;
        }
        if c.is_ascii_alphabetic() || c == '_' {
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            out.push((start, Tok::Ident(src[start..i].to_owned())));
            continue;
        }
        let two = src.get(i..i + 2).unwrap_or("");
        let op2 = ["<=", ">=", "==", "!="].into_iter().find(|o| *o == two);
        if let Some(o) = op2 {
            out.push((start, Tok::Op(o)));
            i += 2;
            continue;
        }
        let t = match c {
            '+' => Tok::Op("+"),
            '-' => Tok::Op("-"),
            '*' => Tok::Op("*"),
            '/' => Tok::Op("/"),
            '%' => Tok::Op("%"),
            '^' => Tok::Op("^"),
            '<' => Tok::Op("<"),
            '>' => Tok::Op(">"),
            '(' => Tok::LParen,
            ')' => Tok::RParen,
            ',' => Tok::Comma,
            _ => bail!("unexpected character `{c}` at {start}"),
        };
        out.push((start, t));
        i += 1;
    }
    Ok(out)
}

struct Parser<'a> {
    toks: Vec<(usize, Tok)>,
    pos: usize,
    depth: usize,
    nodes: usize,
    resolve: &'a dyn Fn(&str) -> Option<usize>,
}

impl Parser<'_> {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos).map(|(_, t)| t)
    }

    fn at(&self) -> usize {
        self.toks.get(self.pos).map(|(p, _)| *p).unwrap_or(usize::MAX)
    }

    fn node(&mut self, n: Node) -> Result<Node> {
        self.nodes += 1;
        if self.nodes > MAX_NODES {
            bail!("formula is too large (more than {MAX_NODES} terms)");
        }
        Ok(n)
    }

    fn enter(&mut self) -> Result<()> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            bail!("formula nests deeper than {MAX_DEPTH} levels");
        }
        Ok(())
    }

    fn eat_op(&mut self, ops: &[&'static str]) -> Option<&'static str> {
        if let Some(Tok::Op(o)) = self.peek() {
            if let Some(found) = ops.iter().find(|x| *x == o) {
                self.pos += 1;
                return Some(found);
            }
        }
        None
    }

    // comparison := additive (cmp additive)?
    fn comparison(&mut self) -> Result<Node> {
        self.enter()?;
        let left = self.additive()?;
        let r = if let Some(o) = self.eat_op(&["<=", ">=", "==", "!=", "<", ">"]) {
            let right = self.additive()?;
            let op = match o {
                "<" => Op::Lt,
                "<=" => Op::Le,
                ">" => Op::Gt,
                ">=" => Op::Ge,
                "==" => Op::Eq,
                _ => Op::Ne,
            };
            self.node(Node::Bin(op, Box::new(left), Box::new(right)))?
        } else {
            left
        };
        self.depth -= 1;
        Ok(r)
    }

    fn additive(&mut self) -> Result<Node> {
        let mut left = self.multiplicative()?;
        while let Some(o) = self.eat_op(&["+", "-"]) {
            let right = self.multiplicative()?;
            left = self.node(Node::Bin(if o == "+" { Op::Add } else { Op::Sub }, Box::new(left), Box::new(right)))?;
        }
        Ok(left)
    }

    fn multiplicative(&mut self) -> Result<Node> {
        let mut left = self.unary()?;
        while let Some(o) = self.eat_op(&["*", "/", "%"]) {
            let right = self.unary()?;
            let op = match o {
                "*" => Op::Mul,
                "/" => Op::Div,
                _ => Op::Rem,
            };
            left = self.node(Node::Bin(op, Box::new(left), Box::new(right)))?;
        }
        Ok(left)
    }

    // unary binds looser than ^ (so -2^2 = -4, like maths and spreadsheets' POWER)
    fn unary(&mut self) -> Result<Node> {
        if self.eat_op(&["-"]).is_some() {
            self.enter()?;
            let inner = self.unary()?;
            self.depth -= 1;
            return self.node(Node::Neg(Box::new(inner)));
        }
        if self.eat_op(&["+"]).is_some() {
            self.enter()?;
            let inner = self.unary()?;
            self.depth -= 1;
            return Ok(inner);
        }
        self.power()
    }

    // power := primary ('^' unary)?   (right-associative: 2^3^2 = 2^9)
    fn power(&mut self) -> Result<Node> {
        let base = self.primary()?;
        if self.eat_op(&["^"]).is_some() {
            self.enter()?;
            let exp = self.unary()?;
            self.depth -= 1;
            return self.node(Node::Bin(Op::Pow, Box::new(base), Box::new(exp)));
        }
        Ok(base)
    }

    fn primary(&mut self) -> Result<Node> {
        let at = self.at();
        match self.toks.get(self.pos).map(|(_, t)| t.clone()) {
            Some(Tok::Num(n)) => {
                self.pos += 1;
                self.node(Node::Num(n))
            }
            Some(Tok::LParen) => {
                self.pos += 1;
                let e = self.comparison()?;
                if self.peek() != Some(&Tok::RParen) {
                    bail!("expected `)` at {}", self.at_label());
                }
                self.pos += 1;
                Ok(e)
            }
            Some(Tok::Ident(name)) => {
                self.pos += 1;
                if self.peek() == Some(&Tok::LParen) {
                    let (f, min, max) = Func::parse(&name).with_context(|| format!("unknown function `{name}` (known: {})", FUNCTIONS.join(", ")))?;
                    self.pos += 1;
                    let mut args = vec![];
                    if self.peek() != Some(&Tok::RParen) {
                        loop {
                            args.push(self.comparison()?);
                            match self.peek() {
                                Some(Tok::Comma) => self.pos += 1,
                                Some(Tok::RParen) => break,
                                _ => bail!("expected `,` or `)` in {name}(…) at {}", self.at_label()),
                            }
                        }
                    }
                    self.pos += 1;
                    if args.len() < min || args.len() > max {
                        bail!("{name}() takes {} argument(s), got {}", if min == max { min.to_string() } else { format!("{min}..{max}") }, args.len());
                    }
                    return self.node(Node::Call(f, args));
                }
                if FUNCTIONS.contains(&name.as_str()) {
                    bail!("`{name}` is a function: call it as {name}(…)");
                }
                let slot = (self.resolve)(&name).with_context(|| format!("unknown variable `{name}`"))?;
                self.node(Node::Var(slot))
            }
            Some(t) => bail!("unexpected {} at {at}", tok_label(&t)),
            None => bail!("unexpected end of formula"),
        }
    }

    fn at_label(&self) -> String {
        match self.toks.get(self.pos) {
            Some((p, _)) => p.to_string(),
            None => "end".into(),
        }
    }
}

fn tok_label(t: &Tok) -> String {
    match t {
        Tok::Num(n) => format!("number {n}"),
        Tok::Ident(s) => format!("`{s}`"),
        Tok::Op(o) => format!("`{o}`"),
        Tok::LParen => "`(`".into(),
        Tok::RParen => "`)`".into(),
        Tok::Comma => "`,`".into(),
    }
}

impl Formula {
    /// Parse `src`, binding each variable name through `resolve` (name → slot index).
    pub fn compile(src: &str, resolve: &dyn Fn(&str) -> Option<usize>) -> Result<Formula> {
        if src.len() > MAX_FORMULA_CHARS {
            bail!("formula is longer than {MAX_FORMULA_CHARS} characters");
        }
        let toks = tokenize(src)?;
        if toks.is_empty() {
            bail!("empty formula");
        }
        let mut p = Parser { toks, pos: 0, depth: 0, nodes: 0, resolve };
        let root = p.comparison()?;
        if p.pos < p.toks.len() {
            bail!("unexpected {} at {}", tok_label(&p.toks[p.pos].1), p.toks[p.pos].0);
        }
        Ok(Formula { src: src.to_owned(), root })
    }

    /// Compile against a fixed list of variable names (slot = index).
    pub fn with_vars(src: &str, names: &[&str]) -> Result<Formula> {
        Self::compile(src, &|n| names.iter().position(|x| *x == n))
    }

    pub fn source(&self) -> &str {
        &self.src
    }

    /// Evaluate with `slots[i]` as the value of variable `i`. Out-of-range slots read 0.
    pub fn eval(&self, slots: &[f64]) -> f64 {
        eval(&self.root, slots)
    }

    /// The formula is a constant (no variables) — its value.
    pub fn constant(&self) -> Option<f64> {
        fn has_var(n: &Node) -> bool {
            match n {
                Node::Num(_) => false,
                Node::Var(_) => true,
                Node::Neg(a) => has_var(a),
                Node::Bin(_, a, b) => has_var(a) || has_var(b),
                Node::Call(_, args) => args.iter().any(has_var),
            }
        }
        (!has_var(&self.root)).then(|| self.eval(&[]))
    }
}

fn b(v: bool) -> f64 {
    if v { 1.0 } else { 0.0 }
}

fn eval(n: &Node, s: &[f64]) -> f64 {
    match n {
        Node::Num(v) => *v,
        Node::Var(i) => s.get(*i).copied().unwrap_or(0.0),
        Node::Neg(a) => -eval(a, s),
        Node::Bin(op, l, r) => {
            let (a, c) = (eval(l, s), eval(r, s));
            match op {
                Op::Add => a + c,
                Op::Sub => a - c,
                Op::Mul => a * c,
                Op::Div => a / c,
                Op::Rem => a % c,
                Op::Pow => a.powf(c),
                Op::Lt => b(a < c),
                Op::Le => b(a <= c),
                Op::Gt => b(a > c),
                Op::Ge => b(a >= c),
                Op::Eq => b((a - c).abs() < 1e-9),
                Op::Ne => b((a - c).abs() >= 1e-9),
            }
        }
        Node::Call(f, args) => {
            let v = |i: usize| eval(&args[i], s);
            match f {
                Func::Min => args.iter().map(|a| eval(a, s)).fold(f64::INFINITY, f64::min),
                Func::Max => args.iter().map(|a| eval(a, s)).fold(f64::NEG_INFINITY, f64::max),
                Func::Floor => v(0).floor(),
                Func::Ceil => v(0).ceil(),
                Func::Round => v(0).round(),
                Func::Abs => v(0).abs(),
                Func::Sqrt => v(0).sqrt(),
                Func::Ln => v(0).ln(),
                Func::Log10 => v(0).log10(),
                Func::Exp => v(0).exp(),
                Func::Clamp => {
                    let (x, lo, hi) = (v(0), v(1), v(2));
                    if x < lo { lo } else if x > hi { hi } else { x }
                }
                // only the chosen branch is evaluated
                Func::If => {
                    if v(0) != 0.0 { v(1) } else { v(2) }
                }
            }
        }
    }
}

// =====================================================================================
// Deterministic PRNG (SplitMix64 seeding + xoshiro256**), identical on every platform
// =====================================================================================

#[derive(Debug, Clone)]
pub struct Rng {
    s: [u64; 4],
}

fn splitmix(x: &mut u64) -> u64 {
    *x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *x;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

impl Rng {
    pub fn new(seed: u64) -> Self {
        let mut x = seed;
        Self { s: [splitmix(&mut x), splitmix(&mut x), splitmix(&mut x), splitmix(&mut x)] }
    }

    pub fn next_u64(&mut self) -> u64 {
        let r = self.s[1].wrapping_mul(5).rotate_left(7).wrapping_mul(9);
        let t = self.s[1] << 17;
        self.s[2] ^= self.s[0];
        self.s[3] ^= self.s[1];
        self.s[1] ^= self.s[2];
        self.s[0] ^= self.s[3];
        self.s[2] ^= t;
        self.s[3] = self.s[3].rotate_left(45);
        r
    }

    /// Uniform in [0, 1).
    pub fn f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 * (1.0 / (1u64 << 53) as f64)
    }

    pub fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.f64()
    }
}

// =====================================================================================
// Model
// =====================================================================================

/// A number or a formula string.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(untagged)]
pub enum Amount {
    Num(f64),
    Formula(String),
}

impl Amount {
    fn src(&self) -> String {
        match self {
            Amount::Num(n) => format!("{n}"),
            Amount::Formula(s) => s.clone(),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(untagged)]
pub enum Minutes {
    Fixed(f64),
    Range { min: f64, max: f64 },
}

impl Default for Minutes {
    fn default() -> Self {
        Minutes::Fixed(30.0)
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Progression {
    #[serde(default = "default_max_level")]
    pub max_level: u32,
    /// XP needed to go from `level` to `level + 1`.
    pub xp_to_next: Option<Amount>,
    /// XP earned per minute at `level`.
    pub xp_per_minute: Option<Amount>,
    /// XP earned once per session.
    pub xp_per_session: Option<Amount>,
}

fn default_max_level() -> u32 {
    50
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Flow {
    pub name: String,
    pub currency: String,
    pub per_minute: Option<Amount>,
    pub per_session: Option<Amount>,
    /// Probability (0..1) that the flow happens in a given minute/session (default 1).
    #[serde(default)]
    pub chance: Option<f64>,
    /// Uniform relative noise, e.g. 0.2 = ±20 % (default 0).
    #[serde(default)]
    pub variance: Option<f64>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Economy {
    #[serde(default)]
    pub start: BTreeMap<String, f64>,
    #[serde(default)]
    pub sources: Vec<Flow>,
    #[serde(default)]
    pub sinks: Vec<Flow>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DropEntry {
    pub item: String,
    #[serde(default)]
    pub rarity: Option<String>,
    pub weight: f64,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Pity {
    /// Rarity guaranteed by the pity timer.
    pub rarity: String,
    /// Guarantee on this roll when the previous `after - 1` rolls had none of `rarity`.
    pub after: u32,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DropTable {
    pub name: String,
    pub rolls_per_minute: Option<Amount>,
    pub rolls_per_session: Option<Amount>,
    #[serde(default)]
    pub pity: Option<Pity>,
    pub entries: Vec<DropEntry>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BalanceModel {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub seed: Option<u64>,
    #[serde(default)]
    pub players: Option<u32>,
    #[serde(default)]
    pub sessions: Option<u32>,
    #[serde(default)]
    pub session_minutes: Minutes,
    #[serde(default)]
    pub vars: BTreeMap<String, f64>,
    #[serde(default)]
    pub progression: Option<Progression>,
    #[serde(default)]
    pub economy: Economy,
    #[serde(default)]
    pub drops: Vec<DropTable>,
}

/// Folder of balance models, relative to the project root.
pub const MODELS_DIR: &str = "Design/balance";

pub const MAX_PLAYERS: u32 = 100_000;
pub const MAX_SESSIONS: u32 = 1_000;
/// players × total simulated minutes cap (keeps one run to a few seconds).
pub const MAX_PLAYER_MINUTES: f64 = 60_000_000.0;

impl BalanceModel {
    pub fn parse(text: &str) -> Result<Self> {
        Self::parse_with(text, &serde_json::Map::new())
    }

    /// Parse and apply dotted-path overrides (`"vars.growth": 1.6`,
    /// `"progression.xp_to_next": "120 * level ^ 1.4"`, `"economy.sinks.0.per_minute": 8`).
    pub fn parse_with(text: &str, overrides: &serde_json::Map<String, serde_json::Value>) -> Result<Self> {
        let mut table: toml::Table = text.parse().context("balance model is not valid TOML")?;
        for (path, v) in overrides {
            apply_override(&mut table, path, v).with_context(|| format!("override `{path}`"))?;
        }
        let m: BalanceModel = toml::Value::Table(table).try_into().context("balance model")?;
        Ok(m)
    }

    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        Self::parse(&text).with_context(|| path.display().to_string())
    }

    pub fn currencies(&self) -> Vec<String> {
        let mut c: Vec<String> = self.economy.start.keys().cloned().collect();
        for f in self.economy.sources.iter().chain(&self.economy.sinks) {
            if !c.contains(&f.currency) {
                c.push(f.currency.clone());
            }
        }
        c
    }
}

fn json_to_toml(v: &serde_json::Value) -> Result<toml::Value> {
    Ok(match v {
        serde_json::Value::Bool(b) => toml::Value::Boolean(*b),
        serde_json::Value::Number(n) => match n.as_i64() {
            Some(i) => toml::Value::Integer(i),
            None => toml::Value::Float(n.as_f64().context("number")?),
        },
        serde_json::Value::String(s) => toml::Value::String(s.clone()),
        serde_json::Value::Array(a) => toml::Value::Array(a.iter().map(json_to_toml).collect::<Result<_>>()?),
        serde_json::Value::Object(o) => {
            let mut t = toml::Table::new();
            for (k, v) in o {
                t.insert(k.clone(), json_to_toml(v)?);
            }
            toml::Value::Table(t)
        }
        serde_json::Value::Null => bail!("null is not a TOML value"),
    })
}

fn apply_override(table: &mut toml::Table, path: &str, v: &serde_json::Value) -> Result<()> {
    let parts: Vec<&str> = path.split('.').filter(|p| !p.is_empty()).collect();
    if parts.is_empty() || parts.len() > 8 {
        bail!("expected a dotted path like vars.growth");
    }
    let value = json_to_toml(v)?;
    let mut cur: &mut toml::Value = table.entry(parts[0]).or_insert_with(|| toml::Value::Table(Default::default()));
    for (i, p) in parts.iter().enumerate().skip(1) {
        cur = match cur {
            toml::Value::Table(t) => t.entry(*p).or_insert_with(|| toml::Value::Table(Default::default())),
            toml::Value::Array(a) => {
                let idx: usize = p.parse().with_context(|| format!("`{}` is an array: use an index", parts[..i].join(".")))?;
                a.get_mut(idx).with_context(|| format!("index {idx} out of range"))?
            }
            _ => bail!("`{}` is not a table", parts[..i].join(".")),
        };
    }
    *cur = value;
    Ok(())
}

// =====================================================================================
// Compiled model + simulation
// =====================================================================================

/// Built-in variables (slots 0..): `level`, `minute` (total minutes played), `session`
/// (1-based), `session_minute` (minute within the session), `xp`; then each currency
/// balance by name, then `[vars]`.
const BUILTINS: &[&str] = &["level", "minute", "session", "session_minute", "xp"];
const S_LEVEL: usize = 0;
const S_MINUTE: usize = 1;
const S_SESSION: usize = 2;
const S_SESSION_MINUTE: usize = 3;
const S_XP: usize = 4;

struct CFlow {
    label: String,
    currency: usize,
    per_minute: Option<Formula>,
    per_session: Option<Formula>,
    chance: f64,
    variance: f64,
}

struct CDrop {
    per_minute: Option<Formula>,
    per_session: Option<Formula>,
    pity: Option<(usize, u32)>, // (rarity index, after)
    entries: Vec<(f64, usize)>, // (cumulative weight, rarity index)
    total: f64,
    rarity_entries: Vec<Vec<(f64, usize)>>, // per rarity: (cumulative weight, entry index)
}

struct Compiled {
    slots: Vec<f64>,
    currencies: Vec<String>,
    max_level: u32,
    xp_to_next: Option<Formula>,
    xp_per_minute: Option<Formula>,
    xp_per_session: Option<Formula>,
    sources: Vec<CFlow>,
    sinks: Vec<CFlow>,
    drops: Vec<CDrop>,
}

fn check_name(n: &str) -> Result<()> {
    let ok = n.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !ok {
        bail!("`{n}` is not a valid variable name (letters, digits, _)");
    }
    if BUILTINS.contains(&n) || FUNCTIONS.contains(&n) {
        bail!("`{n}` is reserved");
    }
    Ok(())
}

impl Compiled {
    fn new(m: &BalanceModel) -> Result<Self> {
        let currencies = m.currencies();
        let mut names: Vec<String> = BUILTINS.iter().map(|s| s.to_string()).collect();
        for c in &currencies {
            check_name(c).with_context(|| format!("currency `{c}`"))?;
            names.push(c.clone());
        }
        for k in m.vars.keys() {
            check_name(k).with_context(|| format!("[vars] {k}"))?;
            if currencies.contains(k) {
                bail!("[vars] {k} has the same name as a currency");
            }
            names.push(k.clone());
        }
        let mut slots = vec![0.0; names.len()];
        let var_base = BUILTINS.len() + currencies.len();
        for (i, v) in m.vars.values().enumerate() {
            slots[var_base + i] = *v;
        }
        let resolve = |n: &str| names.iter().position(|x| x == n);
        let compile = |a: &Option<Amount>, what: &str| -> Result<Option<Formula>> {
            a.as_ref().map(|a| Formula::compile(&a.src(), &resolve).with_context(|| format!("{what}: `{}`", a.src()))).transpose()
        };
        let cur_idx = |c: &str| BUILTINS.len() + currencies.iter().position(|x| x == c).unwrap();
        let flow = |f: &Flow, kind: &str| -> Result<CFlow> {
            let what = format!("economy.{kind} `{}`", f.name);
            let per_minute = compile(&f.per_minute, &format!("{what} per_minute"))?;
            let per_session = compile(&f.per_session, &format!("{what} per_session"))?;
            if per_minute.is_none() && per_session.is_none() {
                bail!("{what}: set per_minute or per_session");
            }
            let chance = f.chance.unwrap_or(1.0);
            let variance = f.variance.unwrap_or(0.0);
            if !(0.0..=1.0).contains(&chance) {
                bail!("{what}: chance must be 0..1");
            }
            if !(0.0..=1.0).contains(&variance) {
                bail!("{what}: variance must be 0..1");
            }
            Ok(CFlow { label: what, currency: cur_idx(&f.currency), per_minute, per_session, chance, variance })
        };
        let sources = m.economy.sources.iter().map(|f| flow(f, "sources")).collect::<Result<Vec<_>>>()?;
        let sinks = m.economy.sinks.iter().map(|f| flow(f, "sinks")).collect::<Result<Vec<_>>>()?;
        for (c, v) in &m.economy.start {
            slots[cur_idx(c)] = *v;
        }

        let mut rarities: Vec<String> = vec![];
        let mut drops = vec![];
        for d in &m.drops {
            if d.entries.is_empty() {
                bail!("drops `{}` has no entries", d.name);
            }
            let per_minute = compile(&d.rolls_per_minute, &format!("drops `{}` rolls_per_minute", d.name))?;
            let per_session = compile(&d.rolls_per_session, &format!("drops `{}` rolls_per_session", d.name))?;
            if per_minute.is_none() && per_session.is_none() {
                bail!("drops `{}`: set rolls_per_minute or rolls_per_session", d.name);
            }
            let mut acc = 0.0;
            let mut entries = vec![];
            for e in &d.entries {
                if !(e.weight.is_finite() && e.weight >= 0.0) {
                    bail!("drops `{}` entry `{}`: weight must be ≥ 0", d.name, e.item);
                }
                let r = e.rarity.clone().unwrap_or_else(|| "common".into());
                let ri = match rarities.iter().position(|x| *x == r) {
                    Some(i) => i,
                    None => {
                        rarities.push(r);
                        rarities.len() - 1
                    }
                };
                acc += e.weight;
                entries.push((acc, ri));
            }
            if acc <= 0.0 {
                bail!("drops `{}`: total weight is 0", d.name);
            }
            let mut rarity_entries: Vec<Vec<(f64, usize)>> = vec![vec![]; rarities.len()];
            for (ei, e) in d.entries.iter().enumerate() {
                let ri = entries[ei].1;
                let prev = rarity_entries[ri].last().map(|x| x.0).unwrap_or(0.0);
                rarity_entries[ri].push((prev + e.weight, ei));
            }
            let pity = match &d.pity {
                Some(p) => {
                    let ri = rarities.iter().position(|x| *x == p.rarity).with_context(|| format!("drops `{}`: pity rarity `{}` has no entries", d.name, p.rarity))?;
                    if p.after == 0 {
                        bail!("drops `{}`: pity.after must be ≥ 1", d.name);
                    }
                    if rarity_entries[ri].last().map(|x| x.0).unwrap_or(0.0) <= 0.0 {
                        bail!("drops `{}`: pity rarity `{}` has zero weight", d.name, p.rarity);
                    }
                    Some((ri, p.after))
                }
                None => None,
            };
            drops.push(CDrop { per_minute, per_session, pity, entries, total: acc, rarity_entries });
        }
        // rarity_entries vectors were sized to the rarities known at that point
        for d in &mut drops {
            d.rarity_entries.resize(rarities.len(), vec![]);
        }

        let (max_level, xp_to_next, xp_per_minute, xp_per_session) = match &m.progression {
            Some(p) => {
                if p.max_level < 1 || p.max_level > 10_000 {
                    bail!("progression.max_level must be 1..10000");
                }
                let to_next = compile(&p.xp_to_next, "progression.xp_to_next")?;
                let xpm = compile(&p.xp_per_minute, "progression.xp_per_minute")?;
                let xps = compile(&p.xp_per_session, "progression.xp_per_session")?;
                if to_next.is_none() && (xpm.is_some() || xps.is_some()) {
                    bail!("progression: xp_to_next is required");
                }
                (p.max_level, to_next, xpm, xps)
            }
            None => (1, None, None, None),
        };
        Ok(Compiled { slots, currencies, max_level, xp_to_next, xp_per_minute, xp_per_session, sources, sinks, drops })
    }
}

/// Simulation run parameters (model defaults apply when `None`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SimOptions {
    pub players: Option<u32>,
    pub sessions: Option<u32>,
    pub seed: Option<u64>,
}

/// p10 / p25 / p50 / p75 / p90.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Percentiles {
    pub p10: f64,
    pub p25: f64,
    pub p50: f64,
    pub p75: f64,
    pub p90: f64,
    pub mean: f64,
}

impl Percentiles {
    pub fn of(values: &mut [f64]) -> Self {
        if values.is_empty() {
            return Self::default();
        }
        values.sort_by(|a, b| a.total_cmp(b));
        let q = |p: f64| {
            let idx = ((p * values.len() as f64).ceil() as usize).clamp(1, values.len()) - 1;
            round4(values[idx])
        };
        let mean = values.iter().sum::<f64>() / values.len() as f64;
        Self { p10: q(0.10), p25: q(0.25), p50: q(0.50), p75: q(0.75), p90: q(0.90), mean: round4(mean) }
    }
}

fn round4(v: f64) -> f64 {
    if v.is_finite() { (v * 10_000.0).round() / 10_000.0 } else { v }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LevelStat {
    pub level: u32,
    /// Share of players that reached this level (0..1).
    pub reached: f64,
    /// Minutes played when the level was reached (players that reached it).
    pub minutes: Percentiles,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CurrencyStat {
    pub currency: String,
    /// Balance at the end of each session.
    pub by_session: Vec<Percentiles>,
    /// Total earned / spent per player over the whole run.
    pub earned: Percentiles,
    pub spent: Percentiles,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ItemStat {
    pub item: String,
    pub rarity: String,
    /// Drops per player.
    pub per_player: Percentiles,
    /// Share of all rolls of this table (0..1).
    pub share: f64,
    /// Share of players that got at least one (0..1).
    pub players_with: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DropStat {
    pub table: String,
    pub rolls: Percentiles,
    pub items: Vec<ItemStat>,
    /// Rolls forced by the pity timer, per player.
    pub pity_hits: Option<Percentiles>,
    /// Share of pity-rarity drops that came from the pity timer.
    pub pity_share: Option<f64>,
    /// Rolls until the first pity-rarity drop (players that got one).
    pub rolls_to_first_pity_rarity: Option<Percentiles>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SimReport {
    pub name: String,
    pub players: u32,
    pub sessions: u32,
    pub seed: u64,
    pub max_level: u32,
    /// Minutes played per session (as sampled).
    pub session_minutes: Percentiles,
    /// Level at the end of each session.
    pub level_by_session: Vec<Percentiles>,
    pub levels: Vec<LevelStat>,
    pub currencies: Vec<CurrencyStat>,
    pub drops: Vec<DropStat>,
    pub warnings: Vec<String>,
}

fn sample_minutes(m: &Minutes, rng: &mut Rng) -> f64 {
    match m {
        Minutes::Fixed(v) => *v,
        Minutes::Range { min, max } => rng.range(*min, *max),
    }
}

fn finite(v: f64, what: &str) -> Result<f64> {
    if v.is_finite() { Ok(v) } else { bail!("{what} evaluated to {v} (check for division by zero or huge exponents)") }
}

/// Number of rolls for a (possibly fractional) expected count: floor + Bernoulli(frac).
fn roll_count(expected: f64, rng: &mut Rng) -> u64 {
    if expected <= 0.0 {
        return 0;
    }
    let whole = expected.floor();
    let frac = expected - whole;
    whole as u64 + u64::from(frac > 0.0 && rng.f64() < frac)
}

fn pick(cum: &[(f64, usize)], total: f64, rng: &mut Rng) -> usize {
    let x = rng.f64() * total;
    cum.iter().position(|(c, _)| x < *c).unwrap_or(cum.len() - 1)
}

/// Per drop table and player: (rolls, count per entry, pity hits, rolls to the first pity-rarity
/// drop, pity-rarity drops).
type DropTally = (f64, Vec<f64>, f64, Option<f64>, f64);

struct PlayerOut {
    level_end: Vec<f64>,
    level_reached_at: Vec<Option<f64>>, // index = level (0 and 1 unused)
    balance_end: Vec<Vec<f64>>,         // [currency][session]
    earned: Vec<f64>,
    spent: Vec<f64>,
    drops: Vec<DropTally>,
    minutes: Vec<f64>,
}

const MAX_ROLLS_PER_STEP: u64 = 10_000;
const MAX_LEVEL_UPS_PER_STEP: u32 = 10_000;

fn simulate_player(m: &BalanceModel, c: &Compiled, sessions: u32, seed: u64, player: u32) -> Result<PlayerOut> {
    let mut rng = Rng::new(seed ^ (u64::from(player) + 1).wrapping_mul(0xD1B5_4A32_D192_ED03));
    let mut s = c.slots.clone();
    s[S_LEVEL] = 1.0;
    let ncur = c.currencies.len();
    let cur0 = BUILTINS.len();
    let mut out = PlayerOut {
        level_end: Vec::with_capacity(sessions as usize),
        level_reached_at: vec![None; c.max_level as usize + 1],
        balance_end: vec![Vec::with_capacity(sessions as usize); ncur],
        earned: vec![0.0; ncur],
        spent: vec![0.0; ncur],
        drops: m.drops.iter().map(|d| (0.0, vec![0.0; d.entries.len()], 0.0, None, 0.0)).collect(),
        minutes: Vec::with_capacity(sessions as usize),
    };
    let mut pity_counter: Vec<u32> = vec![0; c.drops.len()];
    let mut total_minutes = 0.0f64;

    let gain_xp = |s: &mut Vec<f64>, amount: f64, out: &mut PlayerOut, at: f64| -> Result<()> {
        let Some(to_next) = &c.xp_to_next else { return Ok(()) };
        s[S_XP] += finite(amount, "xp gain")?;
        let mut ups = 0;
        while (s[S_LEVEL] as u32) < c.max_level {
            let need = finite(to_next.eval(s), "progression.xp_to_next")?;
            if need <= 0.0 {
                bail!("progression.xp_to_next must be > 0 (got {need} at level {})", s[S_LEVEL]);
            }
            if s[S_XP] < need {
                break;
            }
            s[S_XP] -= need;
            s[S_LEVEL] += 1.0;
            let lvl = s[S_LEVEL] as usize;
            if out.level_reached_at[lvl].is_none() {
                out.level_reached_at[lvl] = Some(at);
            }
            ups += 1;
            if ups > MAX_LEVEL_UPS_PER_STEP {
                bail!("more than {MAX_LEVEL_UPS_PER_STEP} level-ups in one minute — xp_to_next is too small");
            }
        }
        if s[S_LEVEL] as u32 >= c.max_level {
            s[S_XP] = 0.0;
        }
        Ok(())
    };

    // `raw` = the flow formula's value for this step (already scaled for partial minutes)
    let apply_flow = |s: &mut Vec<f64>, f: &CFlow, raw: f64, sink: bool, rng: &mut Rng, out: &mut PlayerOut, what: &str| -> Result<()> {
        if f.chance < 1.0 && rng.f64() >= f.chance {
            return Ok(());
        }
        let mut amount = finite(raw, what)?;
        if f.variance > 0.0 {
            amount *= rng.range(1.0 - f.variance, 1.0 + f.variance);
        }
        if amount <= 0.0 {
            return Ok(());
        }
        let ci = f.currency;
        let bal = &mut s[ci];
        if sink {
            let paid = amount.min(*bal).max(0.0);
            *bal -= paid;
            out.spent[ci - cur0] += paid;
        } else {
            *bal += amount;
            out.earned[ci - cur0] += amount;
        }
        Ok(())
    };

    let roll = |d: &CDrop, di: usize, expected: f64, rng: &mut Rng, out: &mut PlayerOut, pity_counter: &mut [u32]| -> Result<()> {
        let n = roll_count(finite(expected, "drop rolls")?, rng);
        if n > MAX_ROLLS_PER_STEP {
            bail!("more than {MAX_ROLLS_PER_STEP} drop rolls in one step");
        }
        for _ in 0..n {
            let rec = &mut out.drops[di];
            rec.0 += 1.0;
            let forced = d.pity.is_some_and(|(_, after)| pity_counter[di] + 1 >= after);
            let entry = if forced {
                let (ri, _) = d.pity.unwrap();
                let list = &d.rarity_entries[ri];
                let total = list.last().map(|x| x.0).unwrap_or(0.0);
                let k = pick(list, total, rng);
                rec.2 += 1.0;
                list[k].1
            } else {
                pick(&d.entries, d.total, rng)
            };
            rec.1[entry] += 1.0;
            if let Some((ri, _)) = d.pity {
                if d.entries[entry].1 == ri {
                    pity_counter[di] = 0;
                    rec.4 += 1.0;
                    if rec.3.is_none() {
                        rec.3 = Some(rec.0);
                    }
                } else {
                    pity_counter[di] += 1;
                }
            }
        }
        Ok(())
    };

    for session in 1..=sessions {
        s[S_SESSION] = f64::from(session);
        s[S_SESSION_MINUTE] = 0.0;
        let minutes = sample_minutes(&m.session_minutes, &mut rng).max(0.0);
        out.minutes.push(minutes);
        // per-session flows at the start of the session
        if let Some(f) = &c.xp_per_session {
            let v = f.eval(&s);
            gain_xp(&mut s, v, &mut out, total_minutes)?;
        }
        for f in &c.sources {
            if let Some(fm) = &f.per_session {
                let raw = fm.eval(&s);
                apply_flow(&mut s, f, raw, false, &mut rng, &mut out, &f.label)?;
            }
        }
        for f in &c.sinks {
            if let Some(fm) = &f.per_session {
                let raw = fm.eval(&s);
                apply_flow(&mut s, f, raw, true, &mut rng, &mut out, &f.label)?;
            }
        }
        for (di, d) in c.drops.iter().enumerate() {
            if let Some(fm) = &d.per_session {
                let e = fm.eval(&s);
                roll(d, di, e, &mut rng, &mut out, &mut pity_counter)?;
            }
        }
        // per-minute steps (the last partial minute is scaled)
        let mut left = minutes;
        while left > 0.0 {
            let step = left.min(1.0);
            left -= step;
            total_minutes += step;
            s[S_MINUTE] = total_minutes;
            s[S_SESSION_MINUTE] += step;
            if let Some(f) = &c.xp_per_minute {
                let v = f.eval(&s) * step;
                gain_xp(&mut s, v, &mut out, total_minutes)?;
            }
            for f in &c.sources {
                if let Some(fm) = &f.per_minute {
                    let raw = fm.eval(&s) * step;
                    apply_flow(&mut s, f, raw, false, &mut rng, &mut out, &f.label)?;
                }
            }
            for f in &c.sinks {
                if let Some(fm) = &f.per_minute {
                    let raw = fm.eval(&s) * step;
                    apply_flow(&mut s, f, raw, true, &mut rng, &mut out, &f.label)?;
                }
            }
            for (di, d) in c.drops.iter().enumerate() {
                if let Some(fm) = &d.per_minute {
                    let e = fm.eval(&s) * step;
                    roll(d, di, e, &mut rng, &mut out, &mut pity_counter)?;
                }
            }
        }
        out.level_end.push(s[S_LEVEL]);
        for ci in 0..ncur {
            out.balance_end[ci].push(s[cur0 + ci]);
        }
    }
    Ok(out)
}

/// Run the Monte Carlo simulation.
pub fn simulate(m: &BalanceModel, opts: &SimOptions) -> Result<SimReport> {
    let c = Compiled::new(m)?;
    let players = opts.players.or(m.players).unwrap_or(1_000);
    let sessions = opts.sessions.or(m.sessions).unwrap_or(20);
    let seed = opts.seed.or(m.seed).unwrap_or(1);
    if players == 0 || players > MAX_PLAYERS {
        bail!("players must be 1..={MAX_PLAYERS}");
    }
    if sessions == 0 || sessions > MAX_SESSIONS {
        bail!("sessions must be 1..={MAX_SESSIONS}");
    }
    let max_minutes = match &m.session_minutes {
        Minutes::Fixed(v) => *v,
        Minutes::Range { min, max } => {
            if !(min.is_finite() && max.is_finite() && *min >= 0.0 && max >= min) {
                bail!("session_minutes: need 0 ≤ min ≤ max");
            }
            *max
        }
    };
    if !(max_minutes.is_finite() && (0.0..=24.0 * 60.0).contains(&max_minutes)) {
        bail!("session_minutes must be 0..1440");
    }
    let work = f64::from(players) * f64::from(sessions) * max_minutes;
    if work > MAX_PLAYER_MINUTES {
        bail!("{players} players × {sessions} sessions × {max_minutes} min is too much work ({work:.0} player-minutes, max {MAX_PLAYER_MINUTES:.0}); lower players or sessions");
    }

    let outs = (0..players).map(|p| simulate_player(m, &c, sessions, seed, p)).collect::<Result<Vec<_>>>()?;
    Ok(aggregate(m, &c, outs, players, sessions, seed))
}

fn aggregate(m: &BalanceModel, c: &Compiled, outs: Vec<PlayerOut>, players: u32, sessions: u32, seed: u64) -> SimReport {
    let np = outs.len() as f64;
    let mut warnings = vec![];
    let mut level_by_session = vec![];
    for si in 0..sessions as usize {
        let mut v: Vec<f64> = outs.iter().map(|o| o.level_end[si]).collect();
        level_by_session.push(Percentiles::of(&mut v));
    }
    let mut levels = vec![];
    if c.xp_to_next.is_some() {
        for lvl in 2..=c.max_level as usize {
            let mut v: Vec<f64> = outs.iter().filter_map(|o| o.level_reached_at[lvl]).collect();
            if v.is_empty() {
                // one row for the first unreached level, then stop
                levels.push(LevelStat { level: lvl as u32, reached: 0.0, minutes: Percentiles::default() });
                break;
            }
            let reached = round4(v.len() as f64 / np);
            levels.push(LevelStat { level: lvl as u32, reached, minutes: Percentiles::of(&mut v) });
        }
        if let Some(first) = level_by_session.first() {
            if first.p50 >= f64::from(c.max_level) && c.max_level > 1 {
                warnings.push(format!("the median player hits the level cap ({}) in the first session — progression is too fast", c.max_level));
            }
        }
        if let Some(last) = level_by_session.last() {
            if last.p90 <= 1.0 && sessions > 1 {
                warnings.push("90 % of players are still level 1 after the last session — XP income is too low or xp_to_next too high".into());
            }
        }
    }
    let mut currencies = vec![];
    for (ci, name) in c.currencies.iter().enumerate() {
        let by_session: Vec<Percentiles> = (0..sessions as usize)
            .map(|si| {
                let mut v: Vec<f64> = outs.iter().map(|o| o.balance_end[ci][si]).collect();
                Percentiles::of(&mut v)
            })
            .collect();
        let mut earned: Vec<f64> = outs.iter().map(|o| o.earned[ci]).collect();
        let mut spent: Vec<f64> = outs.iter().map(|o| o.spent[ci]).collect();
        let earned = Percentiles::of(&mut earned);
        let spent = Percentiles::of(&mut spent);
        if sessions >= 4 {
            let first = by_session[0].p50.max(1.0);
            let last = by_session[sessions as usize - 1].p50;
            if last > first * 10.0 && earned.p50 > spent.p50 * 2.0 {
                warnings.push(format!("{name}: median balance grows {:.0}× from session 1 to {sessions} while players spend under half of what they earn — add sinks or lower sources (inflation)", last / first));
            }
        }
        if earned.p50 > 0.0 && spent.p50 >= earned.p50 * 0.99 && by_session.last().is_some_and(|p| p.p50 < 1.0) {
            warnings.push(format!("{name}: sinks absorb everything players earn — the median player is always broke"));
        }
        currencies.push(CurrencyStat { currency: name.clone(), by_session, earned, spent });
    }
    let mut drops = vec![];
    for (di, d) in m.drops.iter().enumerate() {
        let cd = &c.drops[di];
        let mut rolls: Vec<f64> = outs.iter().map(|o| o.drops[di].0).collect();
        let total_rolls: f64 = rolls.iter().sum();
        let mut items = vec![];
        for (ei, e) in d.entries.iter().enumerate() {
            let mut per: Vec<f64> = outs.iter().map(|o| o.drops[di].1[ei]).collect();
            let total: f64 = per.iter().sum();
            let with = per.iter().filter(|x| **x > 0.0).count() as f64 / np;
            let share = if total_rolls > 0.0 { round4(total / total_rolls) } else { 0.0 };
            if total_rolls > 1000.0 && share < 0.001 && e.weight > 0.0 {
                warnings.push(format!("drops `{}`: `{}` is {:.3} % of rolls — players will almost never see it", d.name, e.item, share * 100.0));
            }
            items.push(ItemStat {
                item: e.item.clone(),
                rarity: e.rarity.clone().unwrap_or_else(|| "common".into()),
                per_player: Percentiles::of(&mut per),
                share,
                players_with: round4(with),
            });
        }
        let (pity_hits, pity_share, rolls_to_first) = if cd.pity.is_some() {
            let mut hits: Vec<f64> = outs.iter().map(|o| o.drops[di].2).collect();
            let total_hits: f64 = hits.iter().sum();
            let total_rarity: f64 = outs.iter().map(|o| o.drops[di].4).sum();
            let share = if total_rarity > 0.0 { round4(total_hits / total_rarity) } else { 0.0 };
            if share > 0.5 {
                warnings.push(format!("drops `{}`: {:.0} % of {} drops come from the pity timer — the base rate is very low", d.name, share * 100.0, d.pity.as_ref().unwrap().rarity));
            }
            let mut first: Vec<f64> = outs.iter().filter_map(|o| o.drops[di].3).collect();
            (Some(Percentiles::of(&mut hits)), Some(share), Some(Percentiles::of(&mut first)))
        } else {
            (None, None, None)
        };
        drops.push(DropStat { table: d.name.clone(), rolls: Percentiles::of(&mut rolls), items, pity_hits, pity_share, rolls_to_first_pity_rarity: rolls_to_first });
    }
    let mut mins: Vec<f64> = outs.iter().flat_map(|o| o.minutes.iter().copied()).collect();
    SimReport {
        name: m.name.clone().unwrap_or_else(|| "balance model".into()),
        players,
        sessions,
        seed,
        max_level: c.max_level,
        session_minutes: Percentiles::of(&mut mins),
        level_by_session,
        levels,
        currencies,
        drops,
        warnings,
    }
}

/// `Design/balance/*.toml` models in a project (sorted).
pub fn list_models(project: &Path) -> Vec<PathBuf> {
    let dir = project.join(MODELS_DIR);
    let mut v: Vec<PathBuf> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("toml"))
        .collect();
    v.sort();
    v
}

/// Commented starter model written by "New model" in the Balance panel.
pub const STARTER_MODEL: &str = r#"# Balance model — simulated by the Balance panel and the `balance_simulate` tool.
# Formulas: + - * / % ^, comparisons, min max floor ceil round abs sqrt ln log10 exp clamp if.
# Variables: level, minute (total), session (1-based), session_minute, xp, each currency, [vars].
name = "Core loop"
players = 1000
sessions = 20
session_minutes = { min = 15, max = 40 }

[vars]
base_xp = 100
growth = 1.5

[progression]
max_level = 30
xp_to_next = "base_xp * level ^ growth"
xp_per_minute = "40 + 2 * level"

[economy.start]
gold = 0

[[economy.sources]]
name = "quests"
currency = "gold"
per_minute = "5 + level"
variance = 0.2

[[economy.sources]]
name = "daily bonus"
currency = "gold"
per_session = 50

[[economy.sinks]]
name = "upgrades"
currency = "gold"
per_minute = "if(gold > 150, 4 + level, 0)"

[[drops]]
name = "boss chest"
rolls_per_session = 2
pity = { rarity = "legendary", after = 40 }
entries = [
  { item = "common sword", rarity = "common", weight = 70 },
  { item = "rare shield", rarity = "rare", weight = 25 },
  { item = "legendary blade", rarity = "legendary", weight = 1.5 },
]
"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(src: &str) -> f64 {
        Formula::with_vars(src, &["level", "x"]).unwrap().eval(&[3.0, 10.0])
    }

    #[test]
    fn precedence_and_associativity() {
        assert_eq!(ev("1 + 2 * 3"), 7.0);
        assert_eq!(ev("(1 + 2) * 3"), 9.0);
        assert_eq!(ev("2 ^ 3 ^ 2"), 512.0, "^ is right-associative");
        assert_eq!(ev("-2 ^ 2"), -4.0, "unary minus binds looser than ^");
        assert_eq!(ev("2 ^ -1"), 0.5);
        assert_eq!(ev("10 - 4 - 3"), 3.0, "- is left-associative");
        assert_eq!(ev("100 / 10 / 5"), 2.0);
        assert_eq!(ev("7 % 4"), 3.0);
        assert_eq!(ev("1 + 2 < 4"), 1.0);
        assert_eq!(ev("level * x"), 30.0);
        assert_eq!(ev("100 * level ^ 1.5"), 100.0 * 3f64.powf(1.5));
        assert_eq!(ev("1e3 + .5"), 1000.5);
        assert_eq!(ev("--3"), 3.0);
    }

    #[test]
    fn functions() {
        assert_eq!(ev("min(5, level, 9)"), 3.0);
        assert_eq!(ev("max(level, x)"), 10.0);
        assert_eq!(ev("clamp(x, 0, 4)"), 4.0);
        assert_eq!(ev("floor(2.7) + ceil(2.1) + round(2.5)"), 2.0 + 3.0 + 3.0);
        assert_eq!(ev("if(level >= 3, 100, 1 / 0)"), 100.0, "only the chosen branch is evaluated");
        assert_eq!(ev("if(level == 2, 1, 2)"), 2.0);
        assert!((ev("ln(exp(2))") - 2.0).abs() < 1e-12);
        assert_eq!(ev("sqrt(16) + abs(-2) + log10(1000)"), 9.0);
    }

    #[test]
    fn errors_are_reported() {
        let names = ["level"];
        for (src, needle) in [
            ("", "empty"),
            ("1 +", "end of formula"),
            ("(1 + 2", "expected `)`"),
            ("1 + 2)", "unexpected `)`"),
            ("gold * 2", "unknown variable `gold`"),
            ("foo(1)", "unknown function `foo`"),
            ("clamp(1, 2)", "takes 3 argument"),
            ("min", "is a function"),
            ("1 $ 2", "unexpected character"),
            ("1 2", "unexpected number"),
            ("system(\"rm\")", "unexpected character"),
        ] {
            let e = Formula::with_vars(src, &names).unwrap_err().to_string();
            assert!(e.contains(needle), "{src:?}: {e}");
        }
    }

    #[test]
    fn hostile_inputs_are_bounded() {
        // deep nesting is rejected before it can exhaust the stack
        let deep = format!("{}1{}", "(".repeat(5_000), ")".repeat(5_000));
        assert!(Formula::with_vars(&deep, &[]).unwrap_err().to_string().contains("longer than"));
        let deep = format!("{}1{}", "(".repeat(200), ")".repeat(200));
        assert!(Formula::with_vars(&deep, &[]).unwrap_err().to_string().contains("deeper"));
        let negs = format!("{}1", "-".repeat(500));
        assert!(Formula::with_vars(&negs, &[]).is_err());
        let wide = vec!["1"; 450].join("+");
        assert!(Formula::with_vars(&wide, &[]).unwrap_err().to_string().contains("too large"));
        // huge values are just numbers (the simulator rejects non-finite results)
        assert!(ev("10 ^ 400").is_infinite());
        assert!(Formula::with_vars("level", &["level"]).unwrap().constant().is_none());
        assert_eq!(Formula::with_vars("2 * 21", &[]).unwrap().constant(), Some(42.0));
    }

    #[test]
    fn rng_is_deterministic_and_uniformish() {
        let mut a = Rng::new(7);
        let mut b = Rng::new(7);
        let xs: Vec<u64> = (0..5).map(|_| a.next_u64()).collect();
        let ys: Vec<u64> = (0..5).map(|_| b.next_u64()).collect();
        assert_eq!(xs, ys);
        assert_ne!(Rng::new(8).next_u64(), xs[0]);
        let mut r = Rng::new(1);
        let mean = (0..100_000).map(|_| r.f64()).sum::<f64>() / 100_000.0;
        assert!((mean - 0.5).abs() < 0.01, "{mean}");
    }

    #[test]
    fn starter_model_simulates_deterministically() {
        let m = BalanceModel::parse(STARTER_MODEL).unwrap();
        let opts = SimOptions { players: Some(200), sessions: Some(10), seed: Some(42) };
        let a = simulate(&m, &opts).unwrap();
        let b = simulate(&m, &opts).unwrap();
        assert_eq!(a, b, "same seed, same report");
        let c = simulate(&m, &SimOptions { seed: Some(43), ..opts.clone() }).unwrap();
        assert_ne!(a.currencies, c.currencies, "different seed, different noise");
        assert_eq!(a.level_by_session.len(), 10);
        assert!(a.level_by_session[9].p50 > a.level_by_session[0].p50, "players level up over time");
        assert_eq!(a.currencies[0].currency, "gold");
        let chest = &a.drops[0];
        assert_eq!(chest.rolls.p50, 20.0, "2 rolls × 10 sessions");
        let share: f64 = chest.items.iter().map(|i| i.share).sum();
        assert!((share - 1.0).abs() < 0.01, "{share}");
        assert!(chest.pity_hits.is_some() && chest.rolls_to_first_pity_rarity.is_some());
        // the report is JSON-serialisable for the MCP tool
        let j = serde_json::to_value(&a).unwrap();
        assert!(j["levels"].as_array().unwrap().len() > 1);
    }

    #[test]
    fn xp_curve_matches_hand_calculation() {
        // 10 xp/min, 100 xp per level, 30-minute sessions → level 4 after session 1
        let m = BalanceModel::parse(
            "players = 3\nsessions = 2\nsession_minutes = 30\n[progression]\nmax_level = 5\nxp_to_next = 100\nxp_per_minute = 10\n",
        )
        .unwrap();
        let r = simulate(&m, &SimOptions::default()).unwrap();
        assert_eq!(r.level_by_session[0].p50, 4.0);
        assert_eq!(r.level_by_session[1].p50, 5.0, "capped at max_level");
        let l2 = &r.levels[0];
        assert_eq!((l2.level, l2.reached, l2.minutes.p50), (2, 1.0, 10.0));
        assert_eq!(r.levels.last().unwrap().level, 5);
    }

    #[test]
    fn pity_guarantees_the_rarity() {
        // legendary weight 0.0001 → nearly every legendary comes from pity at roll 10
        let m = BalanceModel::parse(
            "players = 50\nsessions = 1\nsession_minutes = 0\n[[drops]]\nname = \"t\"\nrolls_per_session = 100\npity = { rarity = \"legendary\", after = 10 }\nentries = [ { item = \"a\", weight = 1 }, { item = \"L\", rarity = \"legendary\", weight = 0.00001 } ]\n",
        )
        .unwrap();
        let r = simulate(&m, &SimOptions::default()).unwrap();
        let d = &r.drops[0];
        assert_eq!(d.rolls_to_first_pity_rarity.as_ref().unwrap().p90, 10.0);
        assert_eq!(d.items[1].per_player.p50, 10.0, "100 rolls / pity 10");
        assert!(d.pity_share.unwrap() > 0.99);
        assert!(r.warnings.iter().any(|w| w.contains("pity timer")));
    }

    #[test]
    fn sinks_never_overdraw_and_overrides_apply() {
        let text = "players = 10\nsessions = 3\nsession_minutes = 10\n[[economy.sources]]\nname = \"s\"\ncurrency = \"gold\"\nper_minute = 1\n[[economy.sinks]]\nname = \"k\"\ncurrency = \"gold\"\nper_minute = 5\n";
        let r = simulate(&BalanceModel::parse(text).unwrap(), &SimOptions::default()).unwrap();
        let g = &r.currencies[0];
        assert_eq!(g.earned.p50, 30.0);
        assert_eq!(g.spent.p50, 30.0, "sinks only take what is there");
        assert!(g.by_session.iter().all(|p| p.p10 >= 0.0));
        let mut ov = serde_json::Map::new();
        ov.insert("economy.sinks.0.per_minute".into(), serde_json::json!(0));
        ov.insert("vars.bonus".into(), serde_json::json!(2.5));
        let m = BalanceModel::parse_with(text, &ov).unwrap();
        assert_eq!(m.vars["bonus"], 2.5);
        let r = simulate(&m, &SimOptions::default()).unwrap();
        assert_eq!(r.currencies[0].by_session[2].p50, 30.0);
        assert!(BalanceModel::parse_with(text, &[("economy.sinks.x".to_string(), serde_json::json!(1))].into_iter().collect()).is_err());
    }

    #[test]
    fn model_validation() {
        for (text, needle) in [
            ("[progression]\nxp_per_minute = 1\n", "xp_to_next is required"),
            ("[vars]\nlevel = 3\n", "reserved"),
            ("[[economy.sources]]\nname = \"a\"\ncurrency = \"gold\"\n", "per_minute or per_session"),
            ("[[economy.sources]]\nname = \"a\"\ncurrency = \"gold\"\nper_minute = \"gem * 2\"\n", "unknown variable `gem`"),
            ("[[drops]]\nname = \"d\"\nrolls_per_session = 1\nentries = []\n", "no entries"),
            ("[[drops]]\nname = \"d\"\nrolls_per_session = 1\npity = { rarity = \"epic\", after = 3 }\nentries = [ { item = \"a\", weight = 1 } ]\n", "has no entries"),
            ("bogus = 1\n", "unknown field"),
        ] {
            let e = BalanceModel::parse(text).and_then(|m| simulate(&m, &SimOptions { players: Some(1), sessions: Some(1), seed: None }));
            let msg = format!("{:#}", e.unwrap_err());
            assert!(msg.contains(needle), "{text:?}: {msg}");
        }
        let m = BalanceModel::parse("[progression]\nxp_to_next = \"1 / 0\"\nxp_per_minute = 1\n").unwrap();
        assert!(format!("{:#}", simulate(&m, &SimOptions { players: Some(1), sessions: Some(1), seed: None }).unwrap_err()).contains("inf"));
        let big = BalanceModel::parse("players = 100000\nsessions = 1000\nsession_minutes = 60\n").unwrap();
        assert!(simulate(&big, &SimOptions::default()).unwrap_err().to_string().contains("too much work"));
    }
}
