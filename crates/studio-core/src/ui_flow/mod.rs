//! UI flow designer: the game's screen graph (`Design/ui/flow.toml`) — main menu, settings,
//! pause, HUD, game over, … with navigation edges (buttons, back, input actions, game events),
//! per-screen wireframes (elements on a 32 × 18 grid), checks (unreachable screens, dead ends,
//! missing back navigation, controller/d-pad reachability) and generation of UI Toolkit screens
//! ([`gen`]: UXML + USS from the project's style tokens, a C# controller per screen, and the
//! runtime `flow.json` + `UIFlowConfig.asset` read by the `ui-flow` starter kit's router).
//!
//! ```toml
//! version = 1
//! start = "main_menu"
//!
//! [[screens]]
//! id = "main_menu"
//! title = "Main Menu"
//! kind = "full"            # full | modal | hud | overlay
//! transition = "fade"      # none | fade | slide_left | slide_up | scale
//! back = "none"            # pop (default) | none | to:<screen>
//!
//! [[screens.elements]]
//! id = "play"
//! kind = "button"          # title label text button toggle slider dropdown list image panel input
//! text = "Play"
//! rect = [12, 7, 8, 2]     # x, y, w, h in grid cells (32 × 18)
//! focus = true             # default-focused element
//! action = "navigate:hud"  # navigate:<id> | open:<id> (modal) | back | quit | event:<Name>
//!
//! [[edges]]                # transitions not driven by a button
//! from = "hud"
//! to = "pause"
//! trigger = "action:Pause" # action:<InputAction> | event:<GameEvent> | timer:<seconds>
//! ```

pub mod gen;
pub mod nav;

use crate::narrative::graph::{sort_findings, Finding, Graph, Severity};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;

pub const FLOW_PATH: &str = "Design/ui/flow.toml";
pub const GRID_W: u16 = 32;
pub const GRID_H: u16 = 18;
pub const MAX_SCREENS: usize = 64;
pub const MAX_ELEMENTS: usize = 80;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenKind {
    #[default]
    Full,
    Modal,
    Hud,
    Overlay,
}

impl ScreenKind {
    pub const ALL: [ScreenKind; 4] = [ScreenKind::Full, ScreenKind::Modal, ScreenKind::Hud, ScreenKind::Overlay];

    pub fn as_str(self) -> &'static str {
        match self {
            ScreenKind::Full => "full",
            ScreenKind::Modal => "modal",
            ScreenKind::Hud => "hud",
            ScreenKind::Overlay => "overlay",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ScreenKind::Full => "Full screen",
            ScreenKind::Modal => "Modal (over the previous screen)",
            ScreenKind::Hud => "HUD (in-game overlay, no focus)",
            ScreenKind::Overlay => "Overlay (toast / banner)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Transition {
    None,
    #[default]
    Fade,
    SlideLeft,
    SlideUp,
    Scale,
}

impl Transition {
    pub const ALL: [Transition; 5] = [Transition::None, Transition::Fade, Transition::SlideLeft, Transition::SlideUp, Transition::Scale];

    pub fn as_str(self) -> &'static str {
        match self {
            Transition::None => "none",
            Transition::Fade => "fade",
            Transition::SlideLeft => "slide_left",
            Transition::SlideUp => "slide_up",
            Transition::Scale => "scale",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ElementKind {
    Title,
    Label,
    Text,
    Button,
    Toggle,
    Slider,
    Dropdown,
    List,
    Image,
    Panel,
    Input,
}

impl ElementKind {
    pub const ALL: [ElementKind; 11] = [
        ElementKind::Button,
        ElementKind::Title,
        ElementKind::Label,
        ElementKind::Text,
        ElementKind::Toggle,
        ElementKind::Slider,
        ElementKind::Dropdown,
        ElementKind::List,
        ElementKind::Image,
        ElementKind::Panel,
        ElementKind::Input,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ElementKind::Title => "title",
            ElementKind::Label => "label",
            ElementKind::Text => "text",
            ElementKind::Button => "button",
            ElementKind::Toggle => "toggle",
            ElementKind::Slider => "slider",
            ElementKind::Dropdown => "dropdown",
            ElementKind::List => "list",
            ElementKind::Image => "image",
            ElementKind::Panel => "panel",
            ElementKind::Input => "input",
        }
    }

    pub fn parse(s: &str) -> Result<ElementKind> {
        let t = s.trim().to_ascii_lowercase();
        ElementKind::ALL.into_iter().find(|k| k.as_str() == t).with_context(|| {
            format!("unknown element kind `{s}` ({})", ElementKind::ALL.iter().map(|k| k.as_str()).collect::<Vec<_>>().join(", "))
        })
    }

    /// Receives keyboard/gamepad focus.
    pub fn focusable(self) -> bool {
        matches!(self, ElementKind::Button | ElementKind::Toggle | ElementKind::Slider | ElementKind::Dropdown | ElementKind::List | ElementKind::Input)
    }

    /// Default wireframe size (cells) when an element is dropped on the canvas.
    pub fn default_size(self) -> (u16, u16) {
        match self {
            ElementKind::Title => (14, 2),
            ElementKind::Button => (8, 2),
            ElementKind::Panel => (12, 8),
            ElementKind::List => (10, 8),
            ElementKind::Image => (6, 4),
            ElementKind::Text => (12, 3),
            _ => (10, 1),
        }
    }
}

/// What a button does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Replace the current screen (modals above it close).
    Navigate(String),
    /// Push a modal/overlay over the current screen.
    Open(String),
    Back,
    Quit,
    /// Raise a game event (`UIFlowRouter.FlowEvent`) for gameplay code.
    Event(String),
}

impl Action {
    pub fn parse(s: &str) -> Result<Action> {
        let s = s.trim();
        let (verb, arg) = s.split_once(':').map(|(a, b)| (a.trim(), b.trim())).unwrap_or((s, ""));
        let need = |what: &str| -> Result<String> {
            if arg.is_empty() || !valid_id(arg) && what == "screen" {
                bail!("`{s}`: {verb} needs a {what} (e.g. {verb}:settings)");
            }
            Ok(arg.to_string())
        };
        Ok(match verb.to_ascii_lowercase().as_str() {
            "navigate" | "go" | "goto" => Action::Navigate(need("screen")?),
            "open" | "push" => Action::Open(need("screen")?),
            "back" | "close" => Action::Back,
            "quit" | "exit" => Action::Quit,
            "event" => {
                let e = need("event name")?;
                if !e.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                    bail!("event names are letters, digits and _ (got `{e}`)");
                }
                Action::Event(e)
            }
            _ => bail!("unknown action `{s}` (navigate:<screen>, open:<screen>, back, quit, event:<Name>)"),
        })
    }

    pub fn target(&self) -> Option<&str> {
        match self {
            Action::Navigate(t) | Action::Open(t) => Some(t),
            _ => None,
        }
    }

    pub fn describe(&self) -> String {
        match self {
            Action::Navigate(t) => format!("→ {t}"),
            Action::Open(t) => format!("opens {t}"),
            Action::Back => "back".into(),
            Action::Quit => "quit".into(),
            Action::Event(e) => format!("event {e}"),
        }
    }
}

/// What a non-button edge reacts to.
#[derive(Debug, Clone, PartialEq)]
pub enum Trigger {
    /// Input System action name (game code calls `UIFlowRouter.TriggerAction`).
    InputAction(String),
    /// Gameplay event (`UIFlowRouter.TriggerEvent`).
    GameEvent(String),
    Timer(f32),
    /// Explicit edge for a button (`button:<element id>`).
    Button(String),
}

impl Trigger {
    pub fn parse(s: &str) -> Result<Trigger> {
        let (verb, arg) = s.trim().split_once(':').with_context(|| format!("trigger `{s}` must be action:<Name>, event:<Name>, timer:<seconds> or button:<element>"))?;
        let arg = arg.trim();
        if arg.is_empty() {
            bail!("trigger `{s}` needs a value after ':'");
        }
        Ok(match verb.trim().to_ascii_lowercase().as_str() {
            "action" | "input" => Trigger::InputAction(arg.into()),
            "event" => Trigger::GameEvent(arg.into()),
            "timer" | "after" => {
                let secs: f32 = arg.trim_end_matches('s').parse().with_context(|| format!("timer `{arg}` must be seconds"))?;
                if !(0.0..=600.0).contains(&secs) {
                    bail!("timer must be 0..=600 seconds");
                }
                Trigger::Timer(secs)
            }
            "button" => Trigger::Button(arg.into()),
            other => bail!("unknown trigger kind `{other}` (action, event, timer, button)"),
        })
    }

    pub fn label(&self) -> String {
        match self {
            Trigger::InputAction(a) => format!("input {a}"),
            Trigger::GameEvent(e) => format!("on {e}"),
            Trigger::Timer(s) => format!("after {s}s"),
            Trigger::Button(b) => format!("button {b}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Element {
    pub id: String,
    pub kind: ElementKind,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// `[x, y, w, h]` in grid cells.
    pub rect: [u16; 4],
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub focus: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    /// Value binding for sliders/toggles/dropdowns/lists/inputs (a name for the controller).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bind: Option<String>,
}

impl Element {
    pub fn new(id: &str, kind: ElementKind, text: &str, rect: [u16; 4]) -> Self {
        Self { id: id.into(), kind, text: text.into(), rect, focus: false, action: None, bind: None }
    }

    pub fn action(&self) -> Option<Result<Action>> {
        self.action.as_deref().filter(|a| !a.trim().is_empty()).map(Action::parse)
    }

    pub fn center(&self) -> (f32, f32) {
        (self.rect[0] as f32 + self.rect[2] as f32 / 2.0, self.rect[1] as f32 + self.rect[3] as f32 / 2.0)
    }

    pub fn contains(&self, other: &Element) -> bool {
        let [ax, ay, aw, ah] = self.rect;
        let [bx, by, bw, bh] = other.rect;
        bx >= ax && by >= ay && bx + bw <= ax + aw && by + bh <= ay + ah
    }

    pub fn overlaps(&self, other: &Element) -> bool {
        let [ax, ay, aw, ah] = self.rect;
        let [bx, by, bw, bh] = other.rect;
        ax < bx + bw && bx < ax + aw && ay < by + bh && by < ay + ah
    }
}

/// `pop` (default for full/modal/overlay screens), `none` (default for HUDs) or `to:<screen>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Back {
    Pop,
    None,
    To(String),
}

impl Back {
    pub fn parse(s: &str) -> Result<Back> {
        let t = s.trim();
        Ok(match t.to_ascii_lowercase().as_str() {
            "pop" | "previous" | "" => Back::Pop,
            "none" | "no" | "disabled" => Back::None,
            _ => match t.split_once(':') {
                Some((v, id)) if v.trim().eq_ignore_ascii_case("to") && valid_id(id.trim()) => Back::To(id.trim().to_string()),
                _ => bail!("back must be pop, none or to:<screen> (got `{s}`)"),
            },
        })
    }

    pub fn as_string(&self) -> String {
        match self {
            Back::Pop => "pop".into(),
            Back::None => "none".into(),
            Back::To(t) => format!("to:{t}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Screen {
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub kind: ScreenKind,
    #[serde(default)]
    pub transition: Transition,
    /// Raw back behaviour (see [`Back`]); empty = the kind's default.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub back: String,
    /// Also an entry point (e.g. a HUD shown by gameplay code).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub root: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub notes: String,
    #[serde(default)]
    pub elements: Vec<Element>,
}

impl Screen {
    pub fn new(id: &str, title: &str, kind: ScreenKind) -> Self {
        Self { id: id.into(), title: title.into(), kind, transition: Transition::Fade, back: String::new(), root: false, notes: String::new(), elements: vec![] }
    }

    /// Effective back behaviour (HUDs default to none).
    pub fn back(&self) -> Result<Back> {
        if self.back.trim().is_empty() {
            return Ok(if self.kind == ScreenKind::Hud { Back::None } else { Back::Pop });
        }
        Back::parse(&self.back)
    }

    pub fn display_title(&self) -> &str {
        if self.title.trim().is_empty() {
            &self.id
        } else {
            &self.title
        }
    }

    pub fn element(&self, id: &str) -> Option<&Element> {
        self.elements.iter().find(|e| e.id == id)
    }

    /// A fresh element id `<kind>_<n>` not used on this screen.
    pub fn next_element_id(&self, kind: ElementKind) -> String {
        (1..).map(|n| format!("{}_{n}", kind.as_str())).find(|id| self.element(id).is_none()).unwrap()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Edge {
    pub from: String,
    pub to: String,
    pub trigger: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Flow {
    #[serde(default = "one")]
    pub version: u32,
    pub start: String,
    #[serde(default)]
    pub screens: Vec<Screen>,
    #[serde(default)]
    pub edges: Vec<Edge>,
}

fn one() -> u32 {
    1
}

pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 48 && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_') && !id.starts_with(|c: char| c.is_ascii_digit())
}

/// `Main Menu!` → `main_menu`.
pub fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.trim().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('_') && !out.is_empty() {
            out.push('_');
        }
    }
    let out = out.trim_end_matches('_').to_string();
    let out = if out.starts_with(|c: char| c.is_ascii_digit()) { format!("s_{out}") } else { out };
    if out.is_empty() {
        "screen".into()
    } else {
        out.chars().take(48).collect()
    }
}

/// One step through the flow (for the graph and reachability).
#[derive(Debug, Clone, PartialEq)]
pub struct Link {
    pub from: String,
    pub to: String,
    pub label: String,
    /// Back navigation / timers (drawn dimmer).
    pub weak: bool,
}

impl Flow {
    /// The starter flow offered for an empty project.
    pub fn starter() -> Flow {
        let btn = |id: &str, text: &str, y: u16, action: &str| Element { action: Some(action.into()), ..Element::new(id, ElementKind::Button, text, [12, y, 8, 2]) };
        let mut main = Screen::new("main_menu", "Main Menu", ScreenKind::Full);
        main.back = "none".into();
        main.elements = vec![
            Element::new("title", ElementKind::Title, "My Game", [8, 2, 16, 3]),
            Element { focus: true, ..btn("play", "Play", 7, "navigate:hud") },
            btn("settings", "Settings", 10, "open:settings"),
            btn("credits", "Credits", 13, "navigate:credits"),
            btn("quit", "Quit", 16, "quit"),
        ];
        let mut settings = Screen::new("settings", "Settings", ScreenKind::Modal);
        settings.elements = vec![
            Element::new("panel", ElementKind::Panel, "", [6, 2, 20, 14]),
            Element::new("heading", ElementKind::Title, "Settings", [8, 3, 16, 2]),
            Element { focus: true, bind: Some("MasterVolume".into()), ..Element::new("volume", ElementKind::Slider, "Volume", [8, 6, 16, 1]) },
            Element { bind: Some("Fullscreen".into()), ..Element::new("fullscreen", ElementKind::Toggle, "Fullscreen", [8, 8, 16, 1]) },
            Element { bind: Some("Quality".into()), ..Element::new("quality", ElementKind::Dropdown, "Quality", [8, 10, 16, 1]) },
            btn("close", "Back", 13, "back"),
        ];
        let mut hud = Screen::new("hud", "HUD", ScreenKind::Hud);
        hud.transition = Transition::None;
        hud.elements = vec![Element::new("health", ElementKind::Label, "HP 100", [1, 1, 6, 1]), Element::new("score", ElementKind::Label, "Score 0", [25, 1, 6, 1])];
        let mut pause = Screen::new("pause", "Paused", ScreenKind::Modal);
        pause.elements = vec![
            Element::new("panel", ElementKind::Panel, "", [9, 3, 14, 12]),
            Element::new("heading", ElementKind::Title, "Paused", [10, 4, 12, 2]),
            Element { focus: true, ..btn("resume", "Resume", 7, "back") },
            Element { rect: [12, 10, 8, 2], ..btn("options", "Settings", 10, "open:settings") },
            Element { rect: [12, 13, 8, 2], ..btn("to_menu", "Main Menu", 13, "navigate:main_menu") },
        ];
        let mut over = Screen::new("game_over", "Game Over", ScreenKind::Full);
        over.back = "to:main_menu".into();
        over.elements = vec![
            Element::new("heading", ElementKind::Title, "Game Over", [8, 3, 16, 3]),
            Element { focus: true, ..btn("retry", "Retry", 8, "navigate:hud") },
            btn("menu", "Main Menu", 11, "navigate:main_menu"),
        ];
        let mut credits = Screen::new("credits", "Credits", ScreenKind::Full);
        credits.elements = vec![
            Element::new("heading", ElementKind::Title, "Credits", [8, 1, 16, 2]),
            Element::new("names", ElementKind::List, "", [8, 4, 16, 10]),
            Element { focus: true, ..btn("back", "Back", 15, "back") },
        ];
        Flow {
            version: 1,
            start: "main_menu".into(),
            screens: vec![main, settings, hud, pause, over, credits],
            edges: vec![
                Edge { from: "hud".into(), to: "pause".into(), trigger: "action:Pause".into() },
                Edge { from: "hud".into(), to: "game_over".into(), trigger: "event:PlayerDied".into() },
            ],
        }
    }

    pub fn screen(&self, id: &str) -> Option<&Screen> {
        self.screens.iter().find(|s| s.id == id)
    }

    pub fn screen_mut(&mut self, id: &str) -> Option<&mut Screen> {
        self.screens.iter_mut().find(|s| s.id == id)
    }

    pub fn next_screen_id(&self, base: &str) -> String {
        let base = slug(base);
        if self.screen(&base).is_none() {
            return base;
        }
        (2..).map(|n| format!("{base}_{n}")).find(|id| self.screen(id).is_none()).unwrap()
    }

    /// Every navigation step: element actions, explicit edges and `back = "to:…"`.
    pub fn links(&self) -> Vec<Link> {
        let mut out = vec![];
        for s in &self.screens {
            for e in &s.elements {
                if let Some(Ok(a)) = e.action() {
                    if let Some(t) = a.target() {
                        let label = match &a {
                            Action::Open(_) => format!("{} (open)", e.id),
                            _ => e.id.clone(),
                        };
                        out.push(Link { from: s.id.clone(), to: t.to_string(), label, weak: false });
                    }
                }
            }
            if let Ok(Back::To(t)) = s.back() {
                out.push(Link { from: s.id.clone(), to: t, label: "back".into(), weak: true });
            }
        }
        for e in &self.edges {
            let label = Trigger::parse(&e.trigger).map(|t| t.label()).unwrap_or_else(|_| e.trigger.clone());
            let weak = matches!(Trigger::parse(&e.trigger), Ok(Trigger::Timer(_)));
            out.push(Link { from: e.from.clone(), to: e.to.clone(), label, weak });
        }
        out
    }

    /// Graph for the studio's graph view (kinds: start, screen, modal, hud, overlay).
    pub fn graph(&self, findings: &[Finding]) -> Graph {
        let mut g = Graph::default();
        for s in &self.screens {
            let kind = if s.id == self.start {
                "start"
            } else {
                match s.kind {
                    ScreenKind::Full => "screen",
                    ScreenKind::Modal => "modal",
                    ScreenKind::Hud => "hud",
                    ScreenKind::Overlay => "overlay",
                }
            };
            g.add_node(s.id.clone(), s.display_title().to_string(), kind);
        }
        for l in self.links() {
            if self.screen(&l.from).is_some() && self.screen(&l.to).is_some() {
                g.add_edge(l.from, l.to, l.label, l.weak);
            }
        }
        g.mark(findings);
        g
    }

    /// Screens reachable from the start screen and any `root = true` screen.
    pub fn reachable(&self) -> BTreeSet<String> {
        let links = self.links();
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let mut q: VecDeque<String> = self.screens.iter().filter(|s| s.id == self.start || s.root).map(|s| s.id.clone()).collect();
        while let Some(id) = q.pop_front() {
            if !seen.insert(id.clone()) {
                continue;
            }
            for l in links.iter().filter(|l| l.from == id) {
                if !seen.contains(&l.to) {
                    q.push_back(l.to.clone());
                }
            }
            // a modal/overlay returns to whatever opened it; that is not a new screen
        }
        seen
    }
}

/// Every problem in the flow, errors first.
pub fn check(flow: &Flow) -> Vec<Finding> {
    let mut f = vec![];
    let err = |kind: &str, subject: &str, msg: String, hint: &str| Finding::new(Severity::Error, kind, subject, msg, hint);
    let warn = |kind: &str, subject: &str, msg: String, hint: &str| Finding::new(Severity::Warning, kind, subject, msg, hint);
    if flow.screens.len() > MAX_SCREENS {
        f.push(err("too-many", "flow", format!("{} screens (max {MAX_SCREENS})", flow.screens.len()), "split the flow"));
    }
    let mut ids = BTreeSet::new();
    for s in &flow.screens {
        if !valid_id(&s.id) {
            f.push(err("bad-id", &s.id, format!("screen id `{}` must be lowercase letters, digits and _", s.id), "rename it (e.g. main_menu)"));
        }
        if !ids.insert(s.id.as_str()) {
            f.push(err("duplicate", &s.id, format!("screen `{}` is defined twice", s.id), "give every screen a unique id"));
        }
    }
    if flow.screen(&flow.start).is_none() {
        f.push(err("no-start", "flow", format!("start screen `{}` does not exist", flow.start), "set start to the first screen players see"));
    }
    let exists = |id: &str| flow.screen(id).is_some();
    for s in &flow.screens {
        if s.elements.len() > MAX_ELEMENTS {
            f.push(err("too-many", &s.id, format!("{} elements (max {MAX_ELEMENTS})", s.elements.len()), "split the screen"));
        }
        let mut eids = BTreeSet::new();
        let mut has_back_button = false;
        let mut leaves = false;
        for e in &s.elements {
            if !valid_id(&e.id) {
                f.push(err("bad-id", &s.id, format!("element id `{}` must be lowercase letters, digits and _", e.id), "rename it"));
            }
            if !eids.insert(e.id.as_str()) {
                f.push(err("duplicate", &s.id, format!("element `{}` appears twice", e.id), "give every element a unique id"));
            }
            let [x, y, w, h] = e.rect;
            if w == 0 || h == 0 || x + w > GRID_W || y + h > GRID_H {
                f.push(err("bad-rect", &s.id, format!("`{}` rect {:?} is outside the {GRID_W}×{GRID_H} grid or empty", e.id, e.rect), "move or resize it"));
            }
            match e.action() {
                Some(Err(er)) => f.push(err("bad-action", &s.id, format!("`{}`: {er:#}", e.id), "use navigate:<screen>, open:<screen>, back, quit or event:<Name>")),
                Some(Ok(a)) => {
                    if e.kind != ElementKind::Button {
                        f.push(warn("action-ignored", &s.id, format!("`{}` is a {} — only buttons run actions", e.id, e.kind.as_str()), "make it a button"));
                    }
                    if let Some(t) = a.target() {
                        if !exists(t) {
                            f.push(err("unknown-target", &s.id, format!("`{}` goes to unknown screen `{t}`", e.id), "add that screen or fix the action"));
                        }
                        leaves = true;
                    }
                    if matches!(a, Action::Back) {
                        has_back_button = true;
                    }
                    if matches!(a, Action::Quit | Action::Event(_)) {
                        leaves = true;
                    }
                }
                None if e.kind == ElementKind::Button => {
                    f.push(warn("no-action", &s.id, format!("button `{}` does nothing", e.id), "set an action (navigate/open/back/quit/event)"));
                }
                None => {}
            }
        }
        // overlaps (an element inside a panel is fine)
        for (i, a) in s.elements.iter().enumerate() {
            for b in &s.elements[i + 1..] {
                let nested = (a.kind == ElementKind::Panel && a.contains(b)) || (b.kind == ElementKind::Panel && b.contains(a));
                if a.overlaps(b) && !nested {
                    f.push(warn("overlap", &s.id, format!("`{}` overlaps `{}`", a.id, b.id), "move one of them (or put both inside a panel)"));
                }
            }
        }
        let back = match s.back() {
            Ok(b) => b,
            Err(e) => {
                f.push(err("bad-back", &s.id, format!("{e:#}"), "use pop, none or to:<screen>"));
                Back::Pop
            }
        };
        if let Back::To(t) = &back {
            if !exists(t) {
                f.push(err("unknown-target", &s.id, format!("back goes to unknown screen `{t}`"), "fix back = \"to:<screen>\""));
            }
        }
        let out_edges = flow.edges.iter().any(|e| e.from == s.id);
        if s.kind == ScreenKind::Modal && back == Back::None && !has_back_button && !leaves && !out_edges {
            f.push(warn("no-close", &s.id, format!("modal `{}` can't be closed", s.id), "add a Back button or set back = \"pop\""));
        } else if back == Back::None && !leaves && !out_edges && !has_back_button {
            f.push(warn("dead-end", &s.id, format!("players can't leave `{}`", s.id), "add a button, an edge (action:/event:) or a back target"));
        }
        if s.id == flow.start && back == Back::Pop && s.kind != ScreenKind::Hud {
            f.push(Finding::new(Severity::Info, "start-back", &s.id, "Back on the start screen has nothing to return to".to_string(), "set back = \"none\" (or open a quit confirmation)"));
        }
        if s.kind != ScreenKind::Hud && s.kind != ScreenKind::Overlay && back != Back::None && !has_back_button && s.id != flow.start && s.kind == ScreenKind::Modal {
            f.push(Finding::new(Severity::Info, "no-back-button", &s.id, format!("`{}` closes only with Esc / B — mouse users need a visible Back button", s.id), "add a button with action = \"back\""));
        }
        f.extend(nav::check(s));
    }
    for e in &flow.edges {
        if !exists(&e.from) || !exists(&e.to) {
            f.push(err("unknown-target", if exists(&e.from) { &e.from } else { "flow" }, format!("edge {} → {} uses an unknown screen", e.from, e.to), "fix the edge"));
        }
        match Trigger::parse(&e.trigger) {
            Err(er) => f.push(err("bad-trigger", &e.from, format!("{er:#}"), "use action:<Name>, event:<Name>, timer:<seconds> or button:<element>")),
            Ok(Trigger::Button(b)) => {
                if flow.screen(&e.from).is_some_and(|s| s.element(&b).is_none()) {
                    f.push(err("unknown-element", &e.from, format!("edge trigger button `{b}` is not on `{}`", e.from), "fix the element id"));
                }
            }
            Ok(_) => {}
        }
    }
    let reach = flow.reachable();
    for s in &flow.screens {
        if !reach.contains(&s.id) {
            f.push(warn("unreachable", &s.id, format!("no way to reach `{}` from `{}`", s.id, flow.start), "add a button/edge that leads here, or mark it root = true if gameplay code shows it"));
        }
    }
    sort_findings(&mut f);
    f
}

pub fn has_errors(f: &[Finding]) -> bool {
    f.iter().any(|x| x.severity == Severity::Error)
}

// ------------------------------------------------------------------ files

pub fn path(root: &Path) -> std::path::PathBuf {
    root.join(FLOW_PATH)
}

pub fn parse(text: &str) -> Result<Flow> {
    let flow: Flow = toml::from_str(text).context("Design/ui/flow.toml is not a valid flow")?;
    Ok(flow)
}

pub fn to_toml(flow: &Flow) -> Result<String> {
    Ok(format!(
        "# UI screen flow — edited by GameDev Agent Studio's UI flow tab and the ui_flow tool.\n# Grid: {GRID_W} × {GRID_H} cells. See docs/ui-flow.md.\n\n{}",
        toml::to_string_pretty(flow)?
    ))
}

/// The project's flow, or `None` when there is none yet.
pub fn load(root: &Path) -> Result<Option<Flow>> {
    match std::fs::read_to_string(path(root)) {
        Ok(t) => parse(&t).map(Some),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub fn save(root: &Path, flow: &Flow) -> Result<std::path::PathBuf> {
    let p = path(root);
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(&p, to_toml(flow)?)?;
    Ok(p)
}

// ------------------------------------------------------------------ image → wireframe proposal

/// Output schema for "propose the wireframe of this sketch" (2D/UI agent with the image attached).
pub fn proposal_schema() -> Value {
    let el = crate::blueprint::strict_object(serde_json::json!({
        "kind": {"type": "string", "enum": ElementKind::ALL.iter().map(|k| k.as_str()).collect::<Vec<_>>()},
        "text": {"type": "string"},
        "x": {"type": "integer"}, "y": {"type": "integer"}, "w": {"type": "integer"}, "h": {"type": "integer"},
        "action": {"type": "string", "description": "buttons: navigate:<screen>, open:<screen>, back, quit, event:<Name>; empty otherwise"}
    }));
    crate::blueprint::strict_object(serde_json::json!({
        "title": {"type": "string"},
        "elements": {"type": "array", "items": el},
        "notes": {"type": "string"}
    }))
}

pub fn proposal_prompt(screen: &Screen, flow: &Flow) -> String {
    format!(
        "The attached image is a sketch / mock-up of the game screen `{id}` (\"{title}\", {kind}). Turn it into a wireframe on a \
         {GRID_W}×{GRID_H} cell grid (x right, y down, cells, whole numbers; keep elements inside the grid and avoid overlaps except \
         elements inside a panel). Element kinds: {kinds}. Read the visible text for labels/buttons. For buttons choose an action: \
         navigate:<screen> or open:<screen> using these screen ids: {screens}; back; quit; or event:<Name>. Leave action empty for non-buttons.",
        id = screen.id,
        title = screen.display_title(),
        kind = screen.kind.as_str(),
        kinds = ElementKind::ALL.iter().map(|k| k.as_str()).collect::<Vec<_>>().join(", "),
        screens = flow.screens.iter().map(|s| s.id.as_str()).collect::<Vec<_>>().join(", "),
    )
}

/// Parse a proposal (`{elements:[{kind,text,x,y,w,h,action}]}` or `[{… rect:[…]}]`) into
/// clamped elements with unique ids; the first focusable element gets default focus.
pub fn parse_elements(v: &Value) -> Result<Vec<Element>> {
    let arr = v.get("elements").and_then(Value::as_array).or_else(|| v.as_array()).context("expected {elements: [...]}")?;
    if arr.len() > MAX_ELEMENTS {
        bail!("{} elements (max {MAX_ELEMENTS})", arr.len());
    }
    let mut out: Vec<Element> = vec![];
    for (i, e) in arr.iter().enumerate() {
        let kind = ElementKind::parse(e["kind"].as_str().unwrap_or("label")).with_context(|| format!("elements[{i}]"))?;
        let num = |k: &str, idx: usize| -> u16 {
            e.get(k).and_then(Value::as_f64).or_else(|| e["rect"].get(idx).and_then(Value::as_f64)).unwrap_or(0.0).round().clamp(0.0, 999.0) as u16
        };
        let (dw, dh) = kind.default_size();
        let mut w = num("w", 2).max(1);
        let mut h = num("h", 3).max(1);
        if e.get("w").is_none() && e["rect"].get(2).is_none() {
            w = dw;
            h = dh;
        }
        let w = w.min(GRID_W);
        let h = h.min(GRID_H);
        let x = num("x", 0).min(GRID_W - w);
        let y = num("y", 1).min(GRID_H - h);
        let text: String = e["text"].as_str().unwrap_or_default().chars().take(120).collect();
        let base = e["id"].as_str().map(slug).filter(|s| valid_id(s)).unwrap_or_else(|| {
            let t = slug(&text);
            if t == "screen" || text.trim().is_empty() {
                kind.as_str().to_string()
            } else {
                t
            }
        });
        let mut id = base.clone();
        let mut n = 2;
        while out.iter().any(|o| o.id == id) {
            id = format!("{base}_{n}");
            n += 1;
        }
        let action = e["action"].as_str().map(str::trim).filter(|a| !a.is_empty() && kind == ElementKind::Button).map(String::from);
        out.push(Element { id, kind, text, rect: [x, y, w, h], focus: e["focus"].as_bool().unwrap_or(false), action, bind: e["bind"].as_str().map(String::from) });
    }
    if !out.iter().any(|e| e.focus) {
        if let Some(first) = out.iter_mut().filter(|e| e.kind.focusable()).min_by_key(|e| (e.rect[1], e.rect[0])) {
            first.focus = true;
        }
    }
    Ok(out)
}

/// Apply a JSON patch-like edit used by the `ui_flow {action:"set"}` tool: whole flow, or
/// `{screen: {...}}` to upsert one screen, or `{edges: [...]}`.
pub fn upsert_screen(flow: &mut Flow, screen: Screen) {
    match flow.screens.iter_mut().find(|s| s.id == screen.id) {
        Some(s) => *s = screen,
        None => flow.screens.push(screen),
    }
}

/// Summary for tool results / UI headers.
pub fn summary(flow: &Flow, findings: &[Finding]) -> String {
    let count = |sev| findings.iter().filter(|f| f.severity == sev).count();
    format!(
        "{} screens, {} links, start {} — {} error(s), {} warning(s)",
        flow.screens.len(),
        flow.links().len(),
        flow.start,
        count(Severity::Error),
        count(Severity::Warning)
    )
}

/// Screens grouped by kind (for the inspector list).
pub fn by_kind(flow: &Flow) -> BTreeMap<&'static str, Vec<&Screen>> {
    let mut m: BTreeMap<&'static str, Vec<&Screen>> = BTreeMap::new();
    for s in &flow.screens {
        m.entry(s.kind.as_str()).or_default().push(s);
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(f: &[Finding]) -> Vec<String> {
        f.iter().map(|x| format!("{}:{}", x.kind, x.subject)).collect()
    }

    #[test]
    fn starter_flow_is_clean_and_roundtrips() {
        let flow = Flow::starter();
        let f = check(&flow);
        assert!(!has_errors(&f), "{:?}", f);
        assert!(f.iter().all(|x| x.severity != Severity::Warning), "{:?}", kinds(&f));
        let text = to_toml(&flow).unwrap();
        assert_eq!(parse(&text).unwrap(), flow);
        assert_eq!(flow.reachable().len(), flow.screens.len());
        let g = flow.graph(&f);
        assert_eq!(g.nodes.len(), 6);
        assert!(g.nodes.iter().any(|n| n.id == "main_menu" && n.kind == "start"));
        assert!(g.edges.iter().any(|e| e.from == "hud" && e.to == "pause" && e.label == "input Pause"));
    }

    #[test]
    fn detects_unreachable_dead_ends_and_missing_back() {
        let mut flow = Flow::starter();
        // an orphan screen nobody links to
        flow.screens.push(Screen::new("shop", "Shop", ScreenKind::Full));
        // a modal with no way out
        let mut trap = Screen::new("trap", "Trap", ScreenKind::Modal);
        trap.back = "none".into();
        trap.elements.push(Element::new("msg", ElementKind::Label, "You are stuck", [10, 8, 12, 1]));
        flow.screens.push(trap);
        flow.screen_mut("main_menu").unwrap().elements.push(Element { action: Some("open:trap".into()), ..Element::new("trap_btn", ElementKind::Button, "Trap", [1, 16, 6, 2]) });
        // a full screen with back none and no exits
        let mut end = Screen::new("the_end", "The End", ScreenKind::Full);
        end.back = "none".into();
        flow.screens.push(end);
        flow.edges.push(Edge { from: "credits".into(), to: "the_end".into(), trigger: "timer:5".into() });
        // broken references
        flow.screen_mut("pause").unwrap().elements[2].action = Some("navigate:nowhere".into());
        flow.edges.push(Edge { from: "hud".into(), to: "pause".into(), trigger: "keyboard:P".into() });
        let f = check(&flow);
        let k = kinds(&f);
        assert!(k.contains(&"unreachable:shop".to_string()), "{k:?}");
        assert!(k.contains(&"no-close:trap".to_string()), "{k:?}");
        assert!(k.contains(&"dead-end:the_end".to_string()), "{k:?}");
        assert!(k.contains(&"unknown-target:pause".to_string()), "{k:?}");
        assert!(k.contains(&"bad-trigger:hud".to_string()), "{k:?}");
        assert!(has_errors(&f));
        assert!(f.first().unwrap().severity == Severity::Error, "errors first");
    }

    #[test]
    fn actions_backs_and_triggers_parse() {
        assert_eq!(Action::parse("navigate:settings").unwrap(), Action::Navigate("settings".into()));
        assert_eq!(Action::parse("open: pause").unwrap(), Action::Open("pause".into()));
        assert_eq!(Action::parse("back").unwrap(), Action::Back);
        assert_eq!(Action::parse("event:StartGame").unwrap(), Action::Event("StartGame".into()));
        assert!(Action::parse("navigate:").is_err());
        assert!(Action::parse("explode").is_err());
        assert_eq!(Back::parse("to:main_menu").unwrap(), Back::To("main_menu".into()));
        assert!(Back::parse("sideways").is_err());
        assert_eq!(Trigger::parse("timer:3s").unwrap(), Trigger::Timer(3.0));
        assert!(Trigger::parse("event:").is_err());
        assert_eq!(slug("Main Menu!"), "main_menu");
        assert_eq!(slug("2nd screen"), "s_2nd_screen");
        let hud = Screen::new("hud", "HUD", ScreenKind::Hud);
        assert_eq!(hud.back().unwrap(), Back::None, "HUDs default to no back");
    }

    #[test]
    fn overlaps_respect_panels() {
        let mut s = Screen::new("x", "X", ScreenKind::Full);
        s.back = "none".into();
        s.elements = vec![
            Element::new("panel", ElementKind::Panel, "", [2, 2, 10, 10]),
            Element { focus: true, action: Some("quit".into()), ..Element::new("inside", ElementKind::Button, "Quit", [3, 3, 4, 2]) },
            Element::new("a", ElementKind::Label, "A", [20, 2, 6, 2]),
            Element::new("b", ElementKind::Label, "B", [22, 3, 6, 2]),
        ];
        let flow = Flow { version: 1, start: "x".into(), screens: vec![s], edges: vec![] };
        let k = kinds(&check(&flow));
        assert!(k.iter().filter(|x| x.starts_with("overlap")).count() == 1, "{k:?}");
    }

    #[test]
    fn proposals_are_clamped_and_unique() {
        let v = serde_json::json!({"title": "Menu", "notes": "", "elements": [
            {"kind": "title", "text": "Grapple Knight", "x": 8, "y": 1, "w": 16, "h": 3, "action": ""},
            {"kind": "button", "text": "Play", "x": 12, "y": 7, "w": 8, "h": 2, "action": "navigate:hud"},
            {"kind": "button", "text": "Play", "x": 40, "y": 30, "w": 50, "h": 2, "action": "quit"},
            {"kind": "label", "text": "", "x": 0, "y": 0, "w": 3, "h": 1, "action": "back"}
        ]});
        let els = parse_elements(&v).unwrap();
        assert_eq!(els.len(), 4);
        assert_eq!(els[1].id, "play");
        assert_eq!(els[2].id, "play_2");
        assert_eq!(els[2].rect, [0, 16, 32, 2], "clamped into the grid");
        assert!(els[1].focus && !els[2].focus, "first button (top-most) gets focus");
        assert_eq!(els[3].action, None, "labels don't keep actions");
        assert!(parse_elements(&serde_json::json!({"elements": [{"kind": "spaceship"}]})).is_err());
        let schema = proposal_schema();
        assert_eq!(schema["additionalProperties"], false);
    }
}
