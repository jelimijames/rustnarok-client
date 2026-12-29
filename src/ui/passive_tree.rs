//! The passive tree window: a private server's own system (its NPC script `C4_Tree`), not the game's. The tree is
//! dragged, zoomed with the wheel and allocated by clicks; the panel beside it has the points and the ascendancy.
//!
//! Opening it sends the chat command `@tree ui`. The server then answers every change with one chat line
//! (`State::read`), which stays out of the log. The nodes and texts are `passive_tree.json`, written by the same
//! generator as the server's scripts: a core that every class shares, and each class line's skills around it.

use std::collections::{BTreeMap, HashMap};
use std::sync::LazyLock;

use image::{Rgba, RgbaImage};
use rustnarok_client::lua::SkillInfo;
use rustnarok_client::text::Font;
use serde::Deserialize;

use crate::render::{Gpu, Texture};
use crate::window::{self, Chrome, Frame, TITLE_HEIGHT, TitleHit};
use crate::{Layer, contains, screen, screen_scale, skills};

/// What the server's state lines start with.
const PREFIX: &str = "[C4T]|";
const TITLE: &str = "Passive Tree";
const PANEL: f32 = 250.0;
const BUTTON_HEIGHT: f32 = 20.0;
const LINE: f32 = 15.0;
/// A notable's row in the panel: its name and two lines of what it does.
const ROW: f32 = 48.0;
const PAD: f32 = 10.0;
/// How far the core reaches from the middle, and the whole tree with its rings of skills, with some room.
const REACH: [f32; 2] = [495.0, 1075.0];
const MOST_ZOOM: f32 = 2.0;
/// From this zoom the names show, and a skill's two choices can be pressed.
const CLOSE: f32 = 0.62;
/// How far beside a skill its choices are, and their radius.
const CHOICE: [f32; 2] = [40.0, 12.0];
/// How far the pointer goes before a press on the tree is a drag, not a click.
const SLACK: f32 = 4.0;

const TEXT: [u8; 3] = [225, 222, 210];
const DIM: [u8; 3] = [140, 138, 132];
const GOLD: [u8; 3] = [255, 205, 95];
const GREEN: [u8; 3] = [130, 220, 130];
const RED: [u8; 3] = [240, 120, 105];
/// Each sector's colour, in the tree's order.
const SECTORS: [[u8; 3]; 5] = [[232, 92, 78], [112, 162, 250], [242, 152, 62], [224, 202, 112], [116, 206, 104]];
/// Each branch's colour, in the tree's order.
const BRANCHES: [[u8; 3]; 6] = [[226, 86, 72], [240, 150, 60], [112, 200, 96], [120, 130, 250], [80, 205, 220], [222, 200, 110]];

static FILE: LazyLock<File> = LazyLock::new(|| serde_json::from_str(include_str!("passive_tree.json")).expect("passive_tree.json"));

#[derive(Deserialize)]
struct File {
    stats: BTreeMap<String, String>,
    branches: Vec<[String; 2]>,
    nodes: Vec<CoreNode>,
    /// How far out each ring of skills is.
    radius: Vec<f32>,
    key_cost: i32,
    key_limit: usize,
    trade_cost: i32,
    lines: Vec<Line>,
}

/// A class line's part: from the class's change to its first class to its last.
#[derive(Deserialize)]
struct Line {
    /// `State::line`.
    number: u8,
    title: String,
    /// The rings' classes.
    rings: Vec<String>,
    sectors: Vec<String>,
    /// What opens each gate, for a node that is still closed.
    gates: Vec<String>,
    skills: Vec<SkillNode>,
    trades: Vec<TradeNode>,
    ascendancies: Vec<Ascendancy>,
}

#[derive(Deserialize, Clone)]
struct CoreNode {
    id: usize,
    name: String,
    th: String,
    kind: Kind,
    branch: String,
    stats: BTreeMap<String, i32>,
    near: Vec<usize>,
    at: [f32; 2],
    gate: usize,
}

#[derive(Deserialize, Clone)]
struct SkillNode {
    id: usize,
    sid: u16,
    name: String,
    ring: usize,
    sector: usize,
    ranks: u8,
    cost: i32,
    rank: String,
    a: String,
    b: String,
    near: Vec<usize>,
    at: [f32; 2],
}

#[derive(Deserialize, Clone)]
struct TradeNode {
    id: usize,
    name: String,
    ring: usize,
    sector: usize,
    good: String,
    bad: String,
    near: Vec<usize>,
    at: [f32; 2],
}

pub struct Tree {
    stats: &'static BTreeMap<String, String>,
    branches: &'static [[String; 2]],
    /// None for a class with the core alone.
    line: Option<&'static Line>,
    /// By id, from 1: the core's nodes, then the skills'.
    nodes: Vec<Node>,
    /// How far out each ring of skills is.
    rings: &'static [f32],
    key_cost: i32,
    key_limit: usize,
    trade_cost: i32,
}

struct Node {
    id: usize,
    name: String,
    kind: Kind,
    color: [u8; 3],
    stats: BTreeMap<String, i32>,
    /// The nodes next to it; 0 is the start in the middle.
    near: Vec<usize>,
    at: [f32; 2],
    /// The bit of `State::gates` that opens it.
    gate: usize,
    skill: Option<Skill>,
    /// What a trade gives, and what it takes for that.
    trade: Option<[String; 2]>,
}

struct Skill {
    id: u16,
    ranks: u8,
    /// The points its choice costs.
    cost: i32,
    /// What a rank does, then the choices A and B.
    texts: [String; 3],
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Small,
    Notable,
    Keystone,
    Skill,
    /// Something good for something bad.
    Trade,
}

impl Kind {
    fn radius(self) -> f32 {
        match self {
            Self::Small => 11.0,
            Self::Notable => 17.0,
            Self::Keystone => 23.0,
            Self::Skill => 25.0,
            Self::Trade => 17.0,
        }
    }
}

#[derive(Deserialize)]
struct Ascendancy {
    name: String,
    th: String,
    skills: String,
    notables: Vec<[String; 2]>,
}

/// Taking a node: what to ask the server for, on the way there too, and the points it costs.
#[derive(Debug, PartialEq, Default, Clone)]
struct Plan {
    nodes: Vec<usize>,
    cost: i32,
    /// The choice at the end: 0 none, 1 A, 2 B.
    side: usize,
}

#[derive(Debug, PartialEq, Clone, Copy)]
enum Refusal {
    Taken,
    /// The other choice was made.
    Other,
    /// A gate that's still closed.
    Gate(usize),
    Keystones,
}

impl Plan {
    fn command(&self) -> String {
        let last = self.nodes.len() - 1;
        let ids = self.nodes.iter().enumerate().map(|(at, id)| if at == last { format!("{id}{}", ["", "a", "b"][self.side]) } else { id.to_string() });
        format!("@tree add {}", ids.collect::<Vec<_>>().join(" "))
    }
}

impl Tree {
    /// The tree of the class line with this number (`State::line`).
    fn of(number: u8) -> Self {
        let file = &*FILE;
        let line = file.lines.iter().find(|line| line.number == number);
        let branch = |name: &String| file.branches.iter().position(|[other, _]| other == name).map_or(TEXT, |at| BRANCHES[at % BRANCHES.len()]);
        let core = file.nodes.iter().cloned().map(|node| Node {
            id: node.id,
            color: branch(&node.branch),
            name: if node.kind == Kind::Keystone { node.name } else { node.th },
            kind: node.kind,
            stats: node.stats,
            near: node.near,
            at: node.at,
            gate: node.gate,
            skill: None,
            trade: None,
        });
        let skills = line.iter().flat_map(|line| line.skills.iter().cloned()).map(|node| Node {
            id: node.id,
            name: node.name,
            kind: Kind::Skill,
            color: SECTORS[node.sector % SECTORS.len()],
            stats: BTreeMap::new(),
            near: node.near,
            at: node.at,
            gate: node.ring,
            skill: Some(Skill { id: node.sid, ranks: node.ranks, cost: node.cost, texts: [node.rank, node.a, node.b] }),
            trade: None,
        });
        let trades = line.iter().flat_map(|line| line.trades.iter().cloned()).map(|node| Node {
            id: node.id,
            name: node.name,
            kind: Kind::Trade,
            color: SECTORS[node.sector % SECTORS.len()],
            stats: BTreeMap::new(),
            near: node.near,
            at: node.at,
            gate: node.ring,
            skill: None,
            trade: Some([node.good, node.bad]),
        });
        Self {
            nodes: core.chain(skills).chain(trades).collect(),
            stats: &file.stats,
            branches: &file.branches,
            rings: &file.radius[..line.map_or(0, |line| line.rings.len())],
            line,
            key_cost: file.key_cost,
            key_limit: file.key_limit,
            trade_cost: file.trade_cost,
        }
    }

    fn node(&self, id: usize) -> Option<&Node> {
        self.nodes.get(id.checked_sub(1)?)
    }

    /// What opens a gate.
    fn gate(&self, gate: usize) -> &str {
        self.line.map_or("", |line| &line.gates[gate])
    }

    /// The line's ascendancies.
    fn classes(&self) -> &'static [Ascendancy] {
        self.line.map_or(&[], |line| &line.ascendancies)
    }

    fn price(&self, node: &Node, state: &State) -> i32 {
        match node.kind {
            Kind::Keystone if state.has_skills() => self.key_cost,
            Kind::Trade => self.trade_cost,
            _ => 1,
        }
    }

    /// The fewest nodes to take to reach `goal`, in the order they can be taken. Empty when it's taken already, or
    /// closed gates are in the way.
    fn path(&self, state: &State, goal: usize) -> Vec<usize> {
        if state.has(goal) {
            return Vec::new();
        }
        // Outward from the goal, so what's found first is the nearest taken node.
        let mut next = vec![None; self.nodes.len() + 1];
        let mut queue = std::collections::VecDeque::from([goal]);
        while let Some(id) = queue.pop_front() {
            let Some(node) = self.node(id).filter(|node| state.open(node.gate)) else { continue };
            if node.near.iter().any(|&near| state.has(near)) {
                let mut path = vec![id];
                while let Some(after) = next[path[path.len() - 1]] {
                    path.push(after);
                }
                return path;
            }
            for &near in &node.near {
                if near != goal && next[near].is_none() {
                    next[near] = Some(id);
                    queue.push_back(near);
                }
            }
        }
        Vec::new()
    }

    /// What a click on a node takes: the way there, one rank more, or (`side` 1 or 2) all its ranks and a choice.
    fn plan(&self, state: &State, id: usize, side: usize) -> Result<Plan, Refusal> {
        let Some(node) = self.node(id) else { return Err(Refusal::Taken) };
        let level = state.levels[id];
        if level > 6 && side != 0 && usize::from(level) != 6 + side {
            return Err(Refusal::Other);
        }
        let most = node.skill.as_ref().map_or(1, |skill| skill.ranks);
        if level > 6 || side == 0 && level >= most {
            return Err(Refusal::Taken);
        }
        if !state.open(node.gate) {
            return Err(Refusal::Gate(node.gate));
        }
        let keystones = self.nodes.iter().filter(|node| node.kind == Kind::Keystone && state.has(node.id)).count();
        if node.kind == Kind::Keystone && state.has_skills() && keystones >= self.key_limit {
            return Err(Refusal::Keystones);
        }
        let mut nodes = self.path(state, id);
        if level > 0 {
            nodes = vec![id];
        } else if nodes.is_empty() {
            // Its own gate is open, but not the way there.
            return Err(Refusal::Gate(node.near.iter().filter_map(|&near| self.node(near)).map(|near| near.gate).find(|&gate| !state.open(gate)).unwrap_or(0)));
        }
        let way: i32 = nodes[..nodes.len() - 1].iter().filter_map(|&id| self.node(id)).map(|node| self.price(node, state)).sum();
        let own = match &node.skill {
            Some(skill) if side != 0 => i32::from(skill.ranks - level) + skill.cost,
            _ => self.price(node, state),
        };
        Ok(Plan { nodes, cost: way + own, side })
    }

    /// The points in the taken nodes.
    fn used(&self, state: &State) -> i32 {
        let points = |node: &Node| match (&node.skill, state.levels[node.id]) {
            (_, 0) => 0,
            (Some(skill), 7..) => i32::from(skill.ranks) + skill.cost,
            (Some(_), level) => i32::from(level),
            _ => self.price(node, state),
        };
        self.nodes.iter().map(points).sum()
    }

    /// Each stat as a line, and whether it's one to be glad of.
    fn stat_lines(&self, stats: &BTreeMap<String, i32>) -> Vec<(String, bool)> {
        let label = |key: &String| self.stats.get(key).cloned().unwrap_or_else(|| key.clone());
        // SP use, cast time and delay are better lower.
        let good = |key: &str, value: i32| (value > 0) != matches!(key, "spcost" | "cast" | "delay");
        stats.iter().filter(|&(_, &value)| value != 0).map(|(key, &value)| (stat_line(&label(key), value), good(key, value))).collect()
    }
}

/// "MaxHP %" and 5 make "MaxHP +5%".
fn stat_line(label: &str, value: i32) -> String {
    match label.strip_suffix(" %") {
        Some(label) => format!("{label} {value:+}%"),
        None => format!("{label} {value:+}"),
    }
}

/// How the tree and the ascendancy stand, as the server last said.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct State {
    pub free: i32,
    /// Whose tree: 0 a Novice, with no points yet; 1 the core alone, at a point every 5 levels; from 2 a class line.
    pub line: u8,
    /// By node id: a core node's 0 or 1, a skill's ranks, 7 for all of them and choice A, 8 for choice B.
    pub levels: [u8; 256],
    /// What is open, a bit for each `Node::gate`.
    pub gates: u32,
    reset_price: u32,
    pub ascend_free: i32,
    /// Which ascendancy, from 1; 0 for none yet.
    pub ascendancy: usize,
    /// Its taken notables, a bit each.
    pub notables: u32,
    ascend_price: u32,
    /// The job has ascendancies.
    can_ascend: bool,
}

impl Default for State {
    fn default() -> Self {
        Self { free: 0, line: 0, levels: [0; 256], gates: 0, reset_price: 0, ascend_free: 0, ascendancy: 0, notables: 0, ascend_price: 0, can_ascend: false }
    }
}

impl State {
    /// A state line the server sent in the chat, and whether it asks to open the window. `None` for other chat.
    pub fn read(line: &str) -> Option<(Self, bool)> {
        let parts: Vec<&str> = line.strip_prefix(PREFIX)?.split('|').map(str::trim).collect();
        let &[open, free, tree, taken, gates, reset_price, ascend_free, ascendancy, notables, ascend_price, can_ascend] = &parts[..] else { return None };
        let mut levels = [0; 256];
        for (level, digit) in levels.iter_mut().zip(taken.bytes()) {
            *level = digit.checked_sub(b'0').filter(|&digit| digit <= 8)?;
        }
        let state = Self {
            free: free.parse().ok()?,
            line: tree.parse().ok()?,
            levels,
            gates: gates.parse().ok()?,
            reset_price: reset_price.parse().ok()?,
            ascend_free: ascend_free.parse().ok()?,
            ascendancy: ascendancy.parse().ok()?,
            notables: notables.parse().ok()?,
            ascend_price: ascend_price.parse().ok()?,
            can_ascend: can_ascend != "0",
        };
        Some((state, open != "0"))
    }

    pub fn has(&self, id: usize) -> bool {
        id == 0 || self.levels[id] > 0
    }

    fn open(&self, gate: usize) -> bool {
        self.gates & (1 << gate) != 0
    }

    /// The tree has this character's skills.
    fn has_skills(&self) -> bool {
        self.line > 1
    }
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Hit {
    Title(TitleHit),
    Node(usize),
    /// A skill's choice: 1 is A, 2 is B.
    Choice(usize, usize),
    /// The tree beside its nodes.
    Canvas,
    Fit,
    Reset,
    Class(usize),
    Choose,
    Notable(usize),
    ResetAscendancy,
    Window,
}

/// What was last rasterized: the picture is drawn again only when this changes.
#[derive(Clone, PartialEq)]
struct Drawn {
    size: [u32; 2],
    center: [f32; 2],
    scale: f32,
    state: Option<State>,
    plan: Plan,
}

pub struct Window {
    pub frame: Frame,
    tree: Tree,
    pub state: Option<State>,
    /// The tree's point in the canvas's middle, and screen pixels per tree unit (0: fit it at the next frame).
    center: [f32; 2],
    zoom: f32,
    /// A press on the tree: where, the middle then, and whether it has become a drag.
    held: Option<([f32; 2], [f32; 2], bool)>,
    /// The ascendancy looked at before one is chosen.
    looked: usize,
    /// The reset pressed once, waiting for the second press.
    sure: Option<Hit>,
    picture: Option<(Drawn, Texture)>,
    solids: Option<Solids>,
}

struct Solids {
    panel: Texture,
    row: Texture,
    lit: Texture,
    edge: Texture,
    tip: Texture,
    /// Over the icon of a skill without ranks, and of one whose ring is closed.
    shade: [Texture; 2],
}

impl Default for Window {
    fn default() -> Self {
        let mut window = Self {
            frame: Frame::new([0.0; 2], 0.0),
            tree: Tree::of(0),
            state: None,
            center: [0.0; 2],
            zoom: 0.0,
            held: None,
            looked: 0,
            sure: None,
            picture: None,
            solids: None,
        };
        let [width, height] = window.size();
        window.frame.position = [((screen()[0] - width) / 2.0).floor(), ((screen()[1] - height) / 2.0).floor()];
        window.frame.set_width(width);
        window
    }
}

impl Window {
    fn size(&self) -> [f32; 2] {
        [(screen()[0] - 20.0).clamp(640.0, 1100.0).floor(), (screen()[1] - 40.0).clamp(520.0, 820.0).floor()]
    }

    pub fn height(&self) -> f32 {
        self.size()[1]
    }

    /// The server's word on the tree. Another tree than before is shown whole.
    pub fn set_state(&mut self, state: State) {
        if self.state.is_none_or(|last| last.line != state.line) {
            self.zoom = 0.0;
            self.looked = 0;
            self.tree = Tree::of(state.line);
        }
        self.state = Some(state);
    }

    fn has_skills(&self) -> bool {
        self.state.is_some_and(|state| state.has_skills())
    }

    fn reach(&self) -> f32 {
        REACH[usize::from(self.has_skills())]
    }

    /// The tree's place inside the window.
    fn canvas(&self) -> [f32; 4] {
        let [width, height] = self.size();
        [1.0, TITLE_HEIGHT, width - PANEL - 1.0, height - TITLE_HEIGHT - 1.0]
    }

    fn fit_zoom(&self) -> f32 {
        let [_, _, width, height] = self.canvas();
        width.min(height) / (2.0 * self.reach())
    }

    fn fit(&mut self) {
        self.center = [0.0; 2];
        self.zoom = self.fit_zoom();
    }

    pub fn show(&mut self) {
        self.frame.open = true;
        self.frame.minimized = false;
        self.sure = None;
    }

    pub fn close(&mut self) {
        self.frame.open = false;
        self.held = None;
        self.sure = None;
    }

    /// A tree point, inside the window.
    fn spot(&self, at: [f32; 2]) -> [f32; 2] {
        let [x, y, width, height] = self.canvas();
        [x + width / 2.0 + (at[0] - self.center[0]) * self.zoom, y + height / 2.0 + (at[1] - self.center[1]) * self.zoom]
    }

    /// A node's radius on screen: a small zoom doesn't make it too small to press.
    fn radius(&self, kind: Kind) -> f32 {
        kind.radius() * self.zoom.max(if self.has_skills() { 0.5 } else { 0.6 })
    }

    /// Where a skill's choice is, inside the window; none while it's zoomed out too far to tell them apart.
    fn choice_spot(&self, node: &Node, side: usize) -> Option<[f32; 2]> {
        let away = if side == 1 { -CHOICE[0] } else { CHOICE[0] };
        (node.skill.is_some() && self.zoom >= CLOSE).then(|| self.spot([node.at[0] + away, node.at[1]]))
    }

    // The panel, top to bottom.
    fn panel_x(&self) -> f32 {
        self.size()[0] - PANEL + PAD
    }

    fn reset_box(&self) -> [f32; 4] {
        [self.panel_x(), TITLE_HEIGHT + 46.0, 146.0, BUTTON_HEIGHT]
    }

    fn fit_box(&self) -> [f32; 4] {
        [self.panel_x() + 152.0, TITLE_HEIGHT + 46.0, PANEL - 2.0 * PAD - 152.0, BUTTON_HEIGHT]
    }

    fn class_box(&self, at: usize) -> [f32; 4] {
        let width = (PANEL - 2.0 * PAD - 6.0) / 2.0;
        [self.panel_x() + (at % 2) as f32 * (width + 6.0), TITLE_HEIGHT + 98.0 + (at / 2) as f32 * (BUTTON_HEIGHT + 4.0), width, BUTTON_HEIGHT]
    }

    fn notable_box(&self, at: usize) -> [f32; 4] {
        [self.panel_x(), TITLE_HEIGHT + 150.0 + at as f32 * (ROW + 3.0), PANEL - 2.0 * PAD, ROW]
    }

    /// Choosing the ascendancy looked at, or resetting the chosen one.
    fn ascend_box(&self) -> [f32; 4] {
        [self.panel_x(), TITLE_HEIGHT + 150.0 + 6.0 * (ROW + 3.0) + 2.0, PANEL - 2.0 * PAD, BUTTON_HEIGHT]
    }

    pub fn hit(&self, cursor: [f32; 2]) -> Option<Hit> {
        let local = self.frame.local(cursor, self.height())?;
        if let Some(hit) = self.frame.title_hit(local) {
            return Some(Hit::Title(hit));
        }
        let inside = |[x, y, width, height]: [f32; 4]| contains([x, y], [width, height], local);
        if inside(self.canvas()) {
            let near = |node: &&Node| {
                let [x, y] = self.spot(node.at);
                (x - local[0]).hypot(y - local[1]) <= self.radius(node.kind) + 1.0
            };
            for node in self.tree.nodes.iter() {
                for side in [1, 2] {
                    if self.choice_spot(node, side).is_some_and(|[x, y]| (x - local[0]).hypot(y - local[1]) <= CHOICE[1] * self.zoom + 1.0) {
                        return Some(Hit::Choice(node.id, side));
                    }
                }
            }
            return Some(self.tree.nodes.iter().find(near).map_or(Hit::Canvas, |node| Hit::Node(node.id)));
        }
        if inside(self.fit_box()) {
            return Some(Hit::Fit);
        }
        let Some(state) = self.state else { return Some(Hit::Window) };
        if inside(self.reset_box()) {
            return Some(Hit::Reset);
        }
        if state.can_ascend {
            if state.ascendancy == 0
                && let Some(at) = (0..self.tree.classes().len()).find(|&at| inside(self.class_box(at)))
            {
                return Some(Hit::Class(at));
            }
            if state.ascendancy != 0
                && let Some(at) = (0..6).find(|&at| inside(self.notable_box(at)))
            {
                return Some(Hit::Notable(at));
            }
            if inside(self.ascend_box()) {
                return Some(if state.ascendancy == 0 { Hit::Choose } else { Hit::ResetAscendancy });
            }
        }
        Some(Hit::Window)
    }

    /// A press on the tree takes hold of it.
    pub fn press(&mut self, cursor: [f32; 2]) {
        if matches!(self.hit(cursor), Some(Hit::Canvas | Hit::Node(_) | Hit::Choice(..))) {
            self.held = Some((cursor, self.center, false));
        }
    }

    pub fn drag_to(&mut self, cursor: [f32; 2]) {
        let reach = self.reach();
        let Some((from, center, moved)) = &mut self.held else { return };
        let [x, y] = [cursor[0] - from[0], cursor[1] - from[1]];
        *moved |= x.hypot(y) > SLACK;
        if *moved {
            self.center = [center[0] - x / self.zoom, center[1] - y / self.zoom].map(|axis| axis.clamp(-reach, reach));
        }
    }

    /// Lets the tree go. True when it was dragged, so the release is no click.
    pub fn drop_drag(&mut self) -> bool {
        self.held.take().is_some_and(|(_, _, moved)| moved)
    }

    /// The wheel over the window zooms the tree on the point under the pointer. False when it's not over it.
    pub fn wheel(&mut self, cursor: [f32; 2], rows: i32) -> bool {
        let Some(local) = self.frame.local(cursor, self.height()) else { return false };
        let [x, y, width, height] = self.canvas();
        if self.frame.minimized || !contains([x, y], [width, height], local) {
            return true;
        }
        let from = [local[0] - x - width / 2.0, local[1] - y - height / 2.0];
        let under = [0, 1].map(|axis| self.center[axis] + from[axis] / self.zoom);
        self.zoom = (self.zoom * 1.15f32.powi(-rows)).clamp(self.fit_zoom(), MOST_ZOOM);
        self.center = [0, 1].map(|axis| (under[axis] - from[axis] / self.zoom).clamp(-self.reach(), self.reach()));
        true
    }

    /// What a click does: a chat command for the server, if it takes one.
    pub fn click(&mut self, cursor: [f32; 2]) -> Option<String> {
        let hit = self.hit(cursor)?;
        let sure = self.sure.take() == Some(hit);
        let state = self.state;
        match hit {
            Hit::Title(TitleHit::Close) => self.close(),
            Hit::Title(title) => self.frame.click_title(title),
            Hit::Fit => self.fit(),
            Hit::Class(at) => self.looked = at,
            Hit::Node(_) | Hit::Choice(..) => {
                if let Some(Ok(plan)) = self.plan(hit).filter(|_| state.is_some())
                    && state.is_some_and(|state| state.free >= plan.cost)
                {
                    return Some(plan.command());
                }
            }
            Hit::Reset if state.is_some_and(|state| state.levels != [0; 256]) => {
                if sure {
                    return Some("@tree reset".to_owned());
                }
                self.sure = Some(hit);
            }
            Hit::ResetAscendancy => {
                if sure {
                    return Some("@ascend reset".to_owned());
                }
                self.sure = Some(hit);
            }
            Hit::Choose => return Some(format!("@ascend pick {}", self.looked + 1)),
            Hit::Notable(at) if state.is_some_and(|state| state.notables & (1 << at) == 0 && state.ascend_free > 0) => {
                return Some(format!("@ascend add {}", at + 1));
            }
            _ => {}
        }
        None
    }

    /// What a click there takes; none away from the nodes, or before the server's first word.
    fn plan(&self, hit: Hit) -> Option<Result<Plan, Refusal>> {
        let state = self.state.as_ref()?;
        match hit {
            Hit::Node(id) => Some(self.tree.plan(state, id, 0)),
            Hit::Choice(id, side) => Some(self.tree.plan(state, id, side)),
            _ => None,
        }
    }

    /// What a click under the pointer would take, to light it up.
    fn planned(&self, cursor: [f32; 2]) -> Plan {
        if self.held.is_some_and(|held| held.2) {
            return Plan::default();
        }
        self.hit(cursor).and_then(|hit| self.plan(hit)).and_then(Result::ok).unwrap_or_default()
    }

    /// The skills' icons, when they show.
    pub fn icons(&self, info: &HashMap<u16, SkillInfo>) -> Vec<String> {
        let shown = self.frame.open && self.has_skills();
        let skills = self.tree.nodes.iter().filter(|_| shown).filter_map(|node| node.skill.as_ref());
        skills.filter_map(|skill| info.get(&skill.id).map(skills::icon_path)).collect()
    }

    /// Before the frame borrows the window: follows the screen's size, and rasterizes the tree when it looks different.
    pub fn prepare(&mut self, gpu: &Gpu, cursor: [f32; 2], on_top: bool) {
        if !self.frame.open {
            self.picture = None;
            return;
        }
        let width = self.size()[0];
        self.frame.set_width(width);
        if self.zoom == 0.0 {
            self.fit();
        }
        self.solids.get_or_insert_with(|| Solids {
            panel: gpu.solid([26, 25, 32, 255]),
            row: gpu.solid([44, 42, 52, 255]),
            lit: gpu.solid([66, 62, 76, 255]),
            edge: gpu.solid([92, 84, 66, 255]),
            tip: gpu.solid([14, 13, 18, 240]),
            shade: [gpu.solid([15, 15, 21, 120]), gpu.solid([15, 15, 21, 190])],
        });
        if self.frame.minimized {
            return;
        }
        let [_, _, width, height] = self.canvas();
        let drawn = Drawn {
            size: [width, height].map(|side| (side * screen_scale()).round().max(1.0) as u32),
            center: self.center,
            scale: self.zoom * screen_scale(),
            state: self.state,
            plan: if on_top { self.planned(cursor) } else { Plan::default() },
        };
        if self.picture.as_ref().is_none_or(|(last, _)| *last != drawn) {
            let picture = gpu.texture(&self.rasterize(&drawn), false);
            self.picture = Some((drawn, picture));
        }
    }

    fn rasterize(&self, drawn: &Drawn) -> RgbaImage {
        let [width, height] = drawn.size;
        let middle = [width as f32 / 2.0, height as f32 / 2.0];
        let at = |[x, y]: [f32; 2]| [middle[0] + (x - drawn.center[0]) * drawn.scale, middle[1] + (y - drawn.center[1]) * drawn.scale];
        let grow = self.radius(Kind::Small) / Kind::Small.radius() * screen_scale();
        let mut image = RgbaImage::from_pixel(width, height, Rgba([15, 15, 21, 255]));
        let state = drawn.state.unwrap_or_default();
        let start = at([0.0; 2]);
        for (index, color) in BRANCHES.iter().enumerate() {
            // A faint light behind each branch.
            let turn = (index as f32 * 60.0 - 90.0).to_radians();
            glow(&mut image, at([turn.cos() * 270.0, turn.sin() * 270.0]), 190.0 * drawn.scale, *color, 0.10);
        }
        let mut circles = [120.0, 275.0, 430.0].map(|radius| (radius * drawn.scale, 0.45)).to_vec();
        if state.has_skills() {
            for (index, color) in SECTORS.iter().enumerate() {
                let turn = (index as f32 * 72.0 - 90.0).to_radians();
                glow(&mut image, at([turn.cos() * 740.0, turn.sin() * 740.0]), 330.0 * drawn.scale, *color, 0.09);
            }
            circles.extend(self.tree.rings.iter().enumerate().map(|(ring, radius)| (radius * drawn.scale, if state.open(ring) { 0.8 } else { 0.3 })));
        }
        rings(&mut image, start, &circles, [84, 79, 96]);
        let planned = |id: usize| drawn.plan.nodes.contains(&id);
        for node in self.tree.nodes.iter() {
            for &near in &node.near {
                // Every link is listed at both ends, except the start's; the inner skills start from their ring.
                if near > node.id || near == 0 && node.skill.is_some() {
                    continue;
                }
                let other = self.tree.node(near).map_or([0.0; 2], |node| node.at);
                let (has, had) = (state.has(node.id), state.has(near));
                let on_path = (planned(node.id) || has) && (planned(near) || had) && (planned(node.id) || planned(near));
                let (color, wide) = match (has && had, on_path) {
                    (true, _) => (GOLD, 4.0),
                    (_, true) => ([235, 235, 240], 3.0),
                    _ => ([78, 75, 88], 2.4),
                };
                line(&mut image, at(node.at), at(other), wide * grow, color);
            }
        }
        glow(&mut image, start, 60.0 * grow, GOLD, 0.35);
        disc(&mut image, start, 26.0 * grow, None, [40, 36, 30], 1.0);
        disc(&mut image, start, 26.0 * grow, Some(3.0 * grow), GOLD, 1.0);
        disc(&mut image, start, 15.0 * grow, None, GOLD, 0.9);
        for node in self.tree.nodes.iter() {
            let (spot, color, radius) = (at(node.at), node.color, node.kind.radius() * grow);
            let level = state.levels[node.id];
            let has = level > 0;
            let open = state.open(node.gate) && node.near.iter().any(|&near| state.has(near));
            if let Some(skill) = &node.skill {
                self.rasterize_skill(&mut image, drawn, node, skill, spot, radius, open);
                continue;
            }
            if has {
                glow(&mut image, spot, radius * 2.1, color, 0.55);
            }
            let fill = if has { color } else { color.map(|part| part / 5 + 12) };
            let edge = match (has, planned(node.id), open) {
                (true, ..) => GOLD,
                (_, true, _) => [240, 240, 245],
                (_, _, true) => color,
                _ => color.map(|part| part / 3 + 35),
            };
            if node.kind == Kind::Trade {
                square(&mut image, spot, radius, [edge; 2]);
                let halves = [GREEN, RED].map(|color| if has { color } else { color.map(|part| part / 3 + 10) });
                square(&mut image, spot, radius - 3.0 * grow, halves);
            } else if node.kind == Kind::Keystone {
                diamond(&mut image, spot, radius * 1.25, edge);
                diamond(&mut image, spot, radius * 1.25 - 3.0 * grow, fill);
                disc(&mut image, spot, radius * 0.45, None, if has { [255, 250, 235] } else { edge }, 1.0);
            } else {
                disc(&mut image, spot, radius, None, fill, 1.0);
                disc(&mut image, spot, radius, Some(2.2 * grow), edge, 1.0);
                if node.kind == Kind::Notable {
                    disc(&mut image, spot, radius * 0.6, Some(2.0 * grow), if has { [255, 250, 235] } else { edge }, 1.0);
                }
            }
        }
        image
    }

    #[allow(clippy::too_many_arguments)]
    fn rasterize_skill(&self, image: &mut RgbaImage, drawn: &Drawn, node: &Node, skill: &Skill, spot: [f32; 2], radius: f32, open: bool) {
        let level = drawn.state.map_or(0, |state| state.levels[node.id]);
        let planned = drawn.plan.nodes.contains(&node.id);
        let dark = node.color.map(|part| part / 3 + 25);
        let grow = radius / Kind::Skill.radius();
        if level > 0 {
            glow(image, spot, radius * 1.9, node.color, 0.5);
        }
        disc(image, spot, radius, None, node.color.map(|part| part / 6 + 12), 1.0);
        let edge = match (planned, open || level > 0) {
            (true, _) => [240, 240, 245],
            (_, true) => node.color,
            _ => dark,
        };
        disc(image, spot, radius, Some(3.0 * grow), edge, 1.0);
        // The ranks go round it in gold.
        arc(image, spot, radius + 1.5 * grow, 4.5 * grow, f32::from(level.min(skill.ranks)) / f32::from(skill.ranks), GOLD);
        if self.zoom < CLOSE {
            return;
        }
        for side in [1, 2] {
            let away = if side == 1 { -CHOICE[0] } else { CHOICE[0] } * drawn.scale;
            let (at, radius) = ([spot[0] + away, spot[1]], CHOICE[1] * drawn.scale);
            let taken = usize::from(level) == 6 + side;
            if taken {
                glow(image, at, radius * 2.0, GOLD, 0.6);
            }
            disc(image, at, radius, None, if taken { GOLD } else { [30, 28, 36] }, 1.0);
            let edge = match (taken, planned && drawn.plan.side == side, level > 6) {
                (true, ..) => [255, 250, 235],
                (_, true, _) => [240, 240, 245],
                (_, _, true) => [60, 58, 68],
                _ => edge.map(|part| part / 2 + 40),
            };
            disc(image, at, radius, Some(2.0 * grow), edge, 1.0);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw<'a>(
        &'a self,
        layer: &mut Layer<'a>,
        tooltip: &mut Layer<'a>,
        chrome: &'a Chrome,
        (icons, info): (&'a HashMap<String, Option<Texture>>, &HashMap<u16, SkillInfo>),
        font: &Font,
        cursor: [f32; 2],
        on_top: bool,
    ) {
        self.frame.draw_title(layer, chrome, TITLE, cursor);
        let (Some(solids), false) = (&self.solids, self.frame.minimized) else { return };
        let [width, height] = self.size();
        let at = |local: [f32; 2]| self.frame.at(local);
        layer.sprites.push((&solids.edge, at([0.0, TITLE_HEIGHT]), [width, height - TITLE_HEIGHT]));
        let [x, y, wide, high] = self.canvas();
        if let Some((_, picture)) = &self.picture {
            layer.sprites.push((picture, at([x, y]), [wide, high]));
        }
        layer.sprites.push((&solids.panel, at([width - PANEL + 1.0, TITLE_HEIGHT]), [PANEL - 2.0, height - TITLE_HEIGHT - 1.0]));
        // Names on the tree: the keystones, and each branch by its first nodes.
        let canvas = layer.clipped(Some({
            let [x, y] = at([x, y]);
            [x, y, wide, high]
        }));
        let has_skills = self.has_skills();
        let state = self.state.unwrap_or_default();
        for node in self.tree.nodes.iter() {
            let Some(skill) = &node.skill else { continue };
            let Some(icon) = info.get(&skill.id).and_then(|info| icons.get(&skills::icon_path(info))?.as_ref()) else { continue };
            let side = (self.radius(node.kind) * 1.25).round();
            let [x, y] = self.spot(node.at);
            let place = at([(x - side / 2.0).round(), (y - side / 2.0).round()]);
            canvas.sprites.push((icon, place, [side; 2]));
            if !state.has(node.id) {
                canvas.sprites.push((&solids.shade[usize::from(!state.open(node.gate))], place, [side; 2]));
            }
        }
        let mut label = |text: &str, [x, y]: [f32; 2], color: [u8; 3]| {
            canvas.outlined_in(text, at([(x - font.width(text) / 2.0).round(), y.round()]), color);
        };
        let near = !has_skills || self.zoom >= CLOSE;
        for node in self.tree.nodes.iter().filter(|_| near) {
            let [x, y] = self.spot(node.at);
            let has = state.has(node.id);
            if matches!(node.kind, Kind::Keystone | Kind::Trade) {
                // A trade's name goes on its far side from the skill, whose choices are beside it.
                let above = node.kind == Kind::Trade && node.near.iter().any(|&host| self.tree.node(host).is_some_and(|host| host.at[1] > node.at[1]));
                let offset = if above { -self.radius(node.kind) - LINE } else { self.radius(node.kind) * 1.25 + 3.0 };
                let aside = if node.kind == Kind::Trade { -24.0 } else { 0.0 };
                label(&node.name, [x + aside, y + offset], if has { GOLD } else { TEXT });
            } else if let Some(skill) = &node.skill {
                let level = state.levels[node.id];
                let below = y + self.radius(node.kind) + 4.0;
                let color = if has {
                    GOLD
                } else if state.open(node.gate) {
                    TEXT
                } else {
                    DIM
                };
                let ranks = format!("{}/{}", level.min(skill.ranks), skill.ranks);
                let names = window::wrap(font, &node.name, 118.0, 2);
                for (row, text) in names.iter().chain([&ranks]).enumerate() {
                    label(text, [x, below + row as f32 * (LINE - 2.0)], color);
                }
                for (side, letter) in [(1, "A"), (2, "B")] {
                    if let Some([x, y]) = self.choice_spot(node, side) {
                        label(letter, [x, y - 7.0], if usize::from(level) == 6 + side { [255, 255, 255] } else { DIM });
                    }
                }
            }
        }
        for (index, [_, name]) in self.tree.branches.iter().enumerate().filter(|_| near) {
            let turn = (index as f32 * 60.0 - 90.0 + 21.0).to_radians();
            let [x, y] = self.spot([turn.cos() * 135.0, turn.sin() * 135.0]);
            label(name, [x, y - 7.0], BRANCHES[index % BRANCHES.len()]);
        }
        if let Some(line) = self.tree.line {
            for (index, name) in line.sectors.iter().enumerate() {
                let turn = (index as f32 * 72.0 - 90.0).to_radians();
                let [x, y] = self.spot([turn.cos() * 1030.0, turn.sin() * 1030.0]);
                label(name, [x, y - 7.0], SECTORS[index % SECTORS.len()]);
            }
            // Each ring's class and level, where no sector has its skills.
            for (ring, radius) in self.tree.rings.iter().enumerate() {
                let turn = -54.0f32.to_radians();
                let [x, y] = self.spot([turn.cos() * radius, turn.sin() * radius]);
                label(self.tree.gate(ring), [x, y - 7.0], if state.open(ring) { TEXT } else { DIM });
            }
        }
        let layer = layer.clipped(None);
        self.draw_panel(layer, solids, font, if on_top { cursor } else { [-1.0; 2] });
        if on_top && let Some(hit @ (Hit::Node(_) | Hit::Choice(..))) = self.hit(cursor) {
            self.draw_tip(tooltip, solids, font, hit, cursor);
        }
    }

    fn draw_panel<'a>(&'a self, layer: &mut Layer<'a>, solids: &'a Solids, font: &Font, cursor: [f32; 2]) {
        let at = |local: [f32; 2]| self.frame.at(local);
        let hit = self.hit(cursor);
        let x = self.panel_x();
        let inner = PANEL - 2.0 * PAD;
        let button = |layer: &mut Layer<'a>, [x, y, width, height]: [f32; 4], label: &str, color: [u8; 3], lit: bool| {
            layer.sprites.push((&solids.edge, at([x, y]), [width, height]));
            layer.sprites.push((if lit { &solids.lit } else { &solids.row }, at([x + 1.0, y + 1.0]), [width - 2.0, height - 2.0]));
            layer.texts.push((label.to_owned(), at([(x + (width - font.width(label)) / 2.0).round(), y + 4.0]), color));
        };
        button(layer, self.fit_box(), "ดูทั้งผัง", TEXT, hit == Some(Hit::Fit));
        let top = TITLE_HEIGHT + 8.0;
        let Some(state) = self.state else {
            layer.texts.push(("กำลังรอข้อมูลจากเซิร์ฟเวอร์...".to_owned(), at([x, top]), DIM));
            return;
        };
        let points = match self.tree.line {
            Some(line) => format!("แต้มเหลือ {}  (ผัง {})", state.free, line.title),
            None => format!("แต้มเหลือ {}", state.free),
        };
        layer.texts.push((points, at([x, top]), if state.free > 0 { GOLD } else { TEXT }));
        let used = match state.line {
            0 => "Novice ยังไม่ได้แต้ม เริ่มที่คลาส 1".to_owned(),
            1 => format!("ใช้ไป {}  (ได้ 1 แต้มทุก 5 เลเวล)", self.tree.used(&state)),
            _ => format!("ใช้ไป {}  (ได้ 1 แต้มทุกเลเวล)", self.tree.used(&state)),
        };
        layer.texts.push((used, at([x, top + LINE + 2.0]), DIM));
        let reset = if self.sure == Some(Hit::Reset) {
            "กดอีกครั้งเพื่อล้าง".to_owned()
        } else {
            format!("ล้างผัง {}z", grouped(state.reset_price))
        };
        let color = if state.levels == [0; 256] { DIM } else { RED };
        button(layer, self.reset_box(), &reset, color, hit == Some(Hit::Reset));

        layer.sprites.push((&solids.edge, at([x, TITLE_HEIGHT + 75.0]), [inner, 1.0]));
        let mut total = TITLE_HEIGHT + 104.0;
        if state.can_ascend {
            let chosen = state.ascendancy.checked_sub(1);
            let looked = chosen.unwrap_or(self.looked).min(self.tree.classes().len() - 1);
            let class = &self.tree.classes()[looked];
            let heading = if chosen.is_some() {
                format!("Ascendancy: เลือกได้อีก {}", state.ascend_free)
            } else {
                "Ascendancy: เลือกหนึ่งสาย".to_owned()
            };
            layer.texts.push((heading, at([x, TITLE_HEIGHT + 80.0]), if state.ascend_free > 0 { GOLD } else { TEXT }));
            if chosen.is_none() {
                for (index, class) in self.tree.classes().iter().enumerate() {
                    let color = if index == looked { GOLD } else { TEXT };
                    button(layer, self.class_box(index), &class.name, color, index == looked || hit == Some(Hit::Class(index)));
                }
            } else {
                layer.texts.push((format!("{} ({})", class.name, class.th), at([x, TITLE_HEIGHT + 98.0]), TEXT));
                for (row, text) in window::wrap(font, &class.skills, inner, 2).into_iter().enumerate() {
                    layer.texts.push((text, at([x, TITLE_HEIGHT + 98.0 + LINE * (row + 1) as f32]), DIM));
                }
            }
            for (index, [name, what]) in class.notables.iter().enumerate() {
                let [x, y, width, height] = self.notable_box(index);
                let has = chosen.is_some() && state.notables & (1 << index) != 0;
                let can = chosen.is_some() && !has && state.ascend_free > 0;
                let lit = has || can && hit == Some(Hit::Notable(index));
                layer.sprites.push((if lit { &solids.lit } else { &solids.row }, at([x, y]), [width, height]));
                if has {
                    layer.sprites.push((&solids.edge, at([x, y]), [3.0, height]));
                }
                layer.texts.push((
                    name.clone(),
                    at([x + 8.0, y + 2.0]),
                    if has {
                        GOLD
                    } else if can {
                        GREEN
                    } else {
                        TEXT
                    },
                ));
                for (row, text) in window::wrap(font, what, width - 14.0, 2).into_iter().enumerate() {
                    layer.texts.push((text, at([x + 8.0, y + 2.0 + LINE * (row + 1) as f32]), if has { TEXT } else { DIM }));
                }
            }
            let (label, color) = match (chosen, self.sure) {
                (None, _) => (format!("เลือก {}", class.name), GOLD),
                (_, Some(Hit::ResetAscendancy)) => ("กดอีกครั้งเพื่อล้าง".to_owned(), RED),
                _ => (format!("เปลี่ยนสาย {}z", grouped(state.ascend_price)), RED),
            };
            let boxed = self.ascend_box();
            button(layer, boxed, &label, color, matches!(hit, Some(Hit::Choose | Hit::ResetAscendancy)));
            total = boxed[1] + BUTTON_HEIGHT + 8.0;
        } else {
            let why = if self.has_skills() {
                "Ascendancy เลือกได้เมื่อเป็นคลาส 2"
            } else {
                "อาชีพนี้ไม่มี Ascendancy"
            };
            layer.texts.push((why.to_owned(), at([x, TITLE_HEIGHT + 82.0]), DIM));
        }

        // What the taken nodes add up to, as many lines as there's room for.
        layer.sprites.push((&solids.edge, at([x, total]), [inner, 1.0]));
        layer.texts.push(("โบนัสจากแกนกลาง".to_owned(), at([x, total + 5.0]), TEXT));
        let mut sum = BTreeMap::new();
        for (key, value) in self.tree.nodes.iter().filter(|node| state.has(node.id)).flat_map(|node| &node.stats) {
            *sum.entry(key.clone()).or_insert(0) += value;
        }
        let mut lines = self.tree.stat_lines(&sum);
        if lines.is_empty() {
            lines.push(("ยังไม่ได้ลงแต้ม".to_owned(), true));
        }
        // One column while they fit, so nothing is cut short; else two.
        let first = total + 5.0 + LINE + 2.0;
        let rows = ((self.height() - 6.0 - first) / LINE).floor().max(1.0) as usize;
        let columns = if lines.len() > rows { 2 } else { 1 };
        if lines.len() > rows * columns {
            lines.truncate(rows * columns - 1);
            lines.push(("...".to_owned(), true));
        }
        let wide = inner / columns as f32;
        for (index, (text, good)) in lines.into_iter().enumerate() {
            let place = [x + (index % columns) as f32 * wide, first + (index / columns) as f32 * LINE];
            layer.texts.push((window::fit(font, &text, wide - 4.0), at(place), if good { GREEN } else { RED }));
        }
    }

    fn draw_tip<'a>(&'a self, layer: &mut Layer<'a>, solids: &'a Solids, font: &Font, hit: Hit, cursor: [f32; 2]) {
        let (id, side) = match hit {
            Hit::Node(id) => (id, 0),
            Hit::Choice(id, side) => (id, side),
            _ => return,
        };
        let Some(node) = self.tree.node(id) else { return };
        let level = self.state.map_or(0, |state| state.levels[id]);
        let mut lines = Vec::new();
        let mut add = |text: &str, color: [u8; 3]| lines.extend(window::wrap(font, text, 330.0, 3).into_iter().map(|line| (line, color)));
        if let Some(skill) = &node.skill {
            let [rank, choices @ ..] = &skill.texts;
            if side == 0 {
                add(&format!("{}  ({}/{})", node.name, level.min(skill.ranks), skill.ranks), node.color);
                add(&format!("ต่อแรงก์: {rank}"), TEXT);
            } else {
                add(&format!("{}  ทาง {}", node.name, ["A", "B"][side - 1]), node.color);
            }
            for (at, text) in choices.iter().enumerate().filter(|(at, _)| side == 0 || side == at + 1) {
                let color = if usize::from(level) == 7 + at {
                    GOLD
                } else if side == 0 {
                    DIM
                } else {
                    TEXT
                };
                add(&format!("{}: {text}", ["A", "B"][at]), color);
            }
        } else {
            let kind = match node.kind {
                Kind::Notable => "  (Notable)",
                Kind::Keystone => "  (Keystone)",
                Kind::Trade => "  (โหนดแลก)",
                _ => "",
            };
            add(&format!("{}{kind}", node.name), node.color);
            // What a keystone takes away reads red.
            for (text, good) in self.tree.stat_lines(&node.stats) {
                add(&text, if good { TEXT } else { RED });
            }
            if let Some([good, bad]) = &node.trade {
                add(&format!("ได้: {good}"), GREEN);
                add(&format!("เสีย: {bad}"), RED);
            }
        }
        if let (Some(state), Some(plan)) = (self.state, self.plan(hit)) {
            let (text, color) = match plan {
                Ok(plan) if state.free < plan.cost => (format!("แต้มไม่พอ ต้องใช้ {}", plan.cost), RED),
                Ok(plan) if side != 0 => (format!("คลิกเพื่อลงจนเต็มแล้วเลือก ใช้ {} แต้ม", plan.cost), GOLD),
                Ok(plan) if level > 0 => (format!("คลิกเพื่อเพิ่ม 1 แรงก์ ใช้ {} แต้ม", plan.cost), GOLD),
                Ok(plan) => (format!("คลิกเพื่อเปิด ใช้ {} แต้ม", plan.cost), GOLD),
                Err(Refusal::Gate(gate)) => (format!("ยังไม่เปิด ต้องถึง {}", self.tree.gate(gate)), RED),
                Err(Refusal::Keystones) => (format!("Keystone เลือกได้ {} อัน", self.tree.key_limit), RED),
                Err(Refusal::Other) => ("เลือกอีกทางไปแล้ว".to_owned(), RED),
                Err(Refusal::Taken) if node.skill.is_some() && level <= 6 => ("แรงก์เต็มแล้ว เลือกทาง A หรือ B ได้".to_owned(), GREEN),
                Err(Refusal::Taken) => ("เปิดแล้ว".to_owned(), GREEN),
            };
            add(&text, color);
        }
        let size = [lines.iter().map(|(text, _)| font.width(text)).fold(0.0, f32::max).ceil() + 16.0, lines.len() as f32 * (LINE + 1.0) + 12.0];
        let corner = window::tooltip_corner([cursor[0] + 16.0, cursor[1] + 12.0], size, screen());
        layer.sprites.push((&solids.edge, corner, size));
        layer.sprites.push((&solids.tip, crate::offset(corner, [1.0, 1.0]), [size[0] - 2.0, size[1] - 2.0]));
        for (row, (text, color)) in lines.into_iter().enumerate() {
            layer.texts.push((text, crate::offset(corner, [8.0, 6.0 + row as f32 * (LINE + 1.0)]), color));
        }
    }

    /// The nodes in view and the panel's buttons, for the test driver.
    pub fn button_boxes(&self) -> Vec<(String, [f32; 4])> {
        if !self.frame.open || self.frame.minimized {
            return Vec::new();
        }
        let [left, top, wide, high] = self.canvas();
        let nodes = self.tree.nodes.iter().filter_map(|node| {
            let ([x, y], radius) = (self.spot(node.at), self.radius(node.kind));
            contains([left, top], [wide, high], [x, y]).then(|| (format!("tree_node_{}", node.id), [x - radius, y - radius, radius * 2.0, radius * 2.0]))
        });
        let mut boxes: Vec<_> = nodes.collect();
        for node in self.tree.nodes.iter() {
            for (side, letter) in [(1, 'a'), (2, 'b')] {
                if let Some([x, y]) = self.choice_spot(node, side).filter(|spot| contains([left, top], [wide, high], *spot)) {
                    let radius = CHOICE[1] * self.zoom;
                    boxes.push((format!("tree_node_{}{letter}", node.id), [x - radius, y - radius, radius * 2.0, radius * 2.0]));
                }
            }
        }
        boxes.push(("tree_fit".to_owned(), self.fit_box()));
        if let Some(state) = self.state {
            boxes.push(("tree_reset".to_owned(), self.reset_box()));
            if state.can_ascend {
                if state.ascendancy == 0 {
                    boxes.extend((0..self.tree.classes().len()).map(|at| (format!("ascend_class_{}", at + 1), self.class_box(at))));
                    boxes.push(("ascend_choose".to_owned(), self.ascend_box()));
                } else {
                    boxes.extend((0..6).map(|at| (format!("ascend_notable_{}", at + 1), self.notable_box(at))));
                    boxes.push(("ascend_reset".to_owned(), self.ascend_box()));
                }
            }
        }
        for (_, area) in &mut boxes {
            let [x, y] = self.frame.at([area[0], area[1]]);
            [area[0], area[1]] = [x, y];
        }
        boxes
    }

    pub fn zoom(&self) -> f32 {
        self.zoom
    }

    pub fn center(&self) -> [f32; 2] {
        self.center
    }
}

/// 260000 as "260,000".
fn grouped(number: u32) -> String {
    let digits = number.to_string();
    let mut text = String::new();
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

/// Blends `color` into the pixels of the box [x0, y0, x1, y1] by how much `cover` says each one has of it.
fn paint(image: &mut RgbaImage, [x0, y0, x1, y1]: [f32; 4], color: [u8; 3], cover: impl Fn([f32; 2]) -> f32) {
    let (width, height) = image.dimensions();
    let span = |from: f32, to: f32, side: u32| (from.floor().clamp(0.0, side as f32) as u32)..(to.ceil().clamp(0.0, side as f32) as u32);
    for y in span(y0, y1, height) {
        for x in span(x0, x1, width) {
            let part = cover([x as f32 + 0.5, y as f32 + 0.5]).clamp(0.0, 1.0);
            if part > 0.0 {
                let pixel = image.get_pixel_mut(x, y);
                for (channel, wanted) in pixel.0.iter_mut().zip(color) {
                    *channel = (f32::from(*channel) + (f32::from(wanted) - f32::from(*channel)) * part).round() as u8;
                }
            }
        }
    }
}

/// A smooth-edged disc, or its rim `ring` wide.
fn disc(image: &mut RgbaImage, [cx, cy]: [f32; 2], radius: f32, ring: Option<f32>, color: [u8; 3], alpha: f32) {
    let reach = radius + 1.0;
    paint(image, [cx - reach, cy - reach, cx + reach, cy + reach], color, |[x, y]| {
        let far = (x - cx).hypot(y - cy);
        let outer = (radius - far + 0.5).clamp(0.0, 1.0);
        let inner = ring.map_or(1.0, |ring| (far - (radius - ring) + 0.5).clamp(0.0, 1.0));
        outer * inner * alpha
    });
}

/// Thin circles round one middle: each one's radius and how strong it is.
fn rings(image: &mut RgbaImage, [cx, cy]: [f32; 2], circles: &[(f32, f32)], color: [u8; 3]) {
    let reach = circles.iter().map(|&(radius, _)| radius).fold(0.0, f32::max) + 1.0;
    paint(image, [cx - reach, cy - reach, cx + reach, cy + reach], color, |[x, y]| {
        let far = (x - cx).hypot(y - cy);
        circles.iter().map(|&(radius, alpha)| (1.1 - (far - radius).abs()).clamp(0.0, 1.0) * alpha).sum()
    });
}

/// The first `part` (0 to 1) of a rim `wide` wide, clockwise from the top.
fn arc(image: &mut RgbaImage, [cx, cy]: [f32; 2], radius: f32, wide: f32, part: f32, color: [u8; 3]) {
    let reach = radius + 1.0;
    paint(image, [cx - reach, cy - reach, cx + reach, cy + reach], color, |[x, y]| {
        let far = (x - cx).hypot(y - cy);
        let turn = (x - cx).atan2(cy - y).rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU;
        if turn > part { 0.0 } else { (radius - far + 0.5).clamp(0.0, 1.0) * (far - (radius - wide) + 0.5).clamp(0.0, 1.0) }
    });
}

/// A square, its left and right halves in their own colours.
fn square(image: &mut RgbaImage, [cx, cy]: [f32; 2], half: f32, colors: [[u8; 3]; 2]) {
    for (color, [from, to]) in colors.into_iter().zip([[cx - half, cx], [cx, cx + half]]) {
        paint(image, [from, cy - half, to, cy + half], color, |[x, y]| (half - (y - cy).abs() + 0.5).min(x - from + 0.5).min(to - x + 0.5));
    }
}

fn diamond(image: &mut RgbaImage, [cx, cy]: [f32; 2], radius: f32, color: [u8; 3]) {
    let reach = radius + 1.0;
    paint(image, [cx - reach, cy - reach, cx + reach, cy + reach], color, |[x, y]| {
        (radius - (x - cx).abs() - (y - cy).abs()) * std::f32::consts::FRAC_1_SQRT_2 + 0.5
    });
}

fn glow(image: &mut RgbaImage, [cx, cy]: [f32; 2], radius: f32, color: [u8; 3], alpha: f32) {
    paint(image, [cx - radius, cy - radius, cx + radius, cy + radius], color, |[x, y]| {
        let far = (x - cx).hypot(y - cy) / radius;
        (1.0 - far).max(0.0).powi(2) * alpha
    });
}

fn line(image: &mut RgbaImage, [ax, ay]: [f32; 2], [bx, by]: [f32; 2], wide: f32, color: [u8; 3]) {
    let reach = wide / 2.0 + 1.0;
    let long = ((bx - ax).powi(2) + (by - ay).powi(2)).max(1.0);
    paint(image, [ax.min(bx) - reach, ay.min(by) - reach, ax.max(bx) + reach, ay.max(by) + reach], color, |[x, y]| {
        let along = (((x - ax) * (bx - ax) + (y - ay) * (by - ay)) / long).clamp(0.0, 1.0);
        wide / 2.0 - (x - ax - along * (bx - ax)).hypot(y - ay - along * (by - ay)) + 0.5
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Dragon Knight's state line with these nodes at these levels.
    fn knight(free: i32, taken: &[(usize, u8)]) -> String {
        line_of(free, 2, 127, taken, "4|0|0")
    }

    fn line_of(free: i32, line: u8, gates: u32, taken: &[(usize, u8)], ascend: &str) -> String {
        let mut levels = vec!['0'; 122];
        for &(id, level) in taken {
            levels[id] = char::from(b'0' + level);
        }
        format!("[C4T]|0|{free}|{line}|{}|{gates}|260000|{ascend}|520000|{}", levels.iter().collect::<String>(), u8::from(line > 1))
    }

    fn open(line: &str) -> Window {
        let mut window = Window::default();
        window.set_state(State::read(line).unwrap().0);
        window.show();
        window.fit();
        window
    }

    /// Close enough to node `id` for its choices.
    fn close_to(window: &mut Window, id: usize) {
        window.zoom = 1.0;
        window.center = window.tree.node(id).unwrap().at;
    }

    fn middle(window: &Window, name: &str) -> [f32; 2] {
        let [x, y, width, height] = window.button_boxes().into_iter().find(|(button, _)| button == name).unwrap_or_else(|| panic!("no {name}")).1;
        [x + width / 2.0, y + height / 2.0]
    }

    fn id_of(tree: &Tree, name: &str) -> usize {
        tree.nodes.iter().find(|node| node.name == name).unwrap().id
    }

    #[test]
    fn reads_the_servers_state() {
        let (state, open) = State::read(&line_of(47, 2, 33, &[(1, 1), (57, 3), (111, 8)], "3|2|1")).unwrap();
        assert!(!open && state.can_ascend && state.has_skills() && state.open(0) && state.open(5) && !state.open(1));
        assert_eq!((state.free, state.ascend_free, state.ascendancy, state.notables), (47, 3, 2, 1));
        assert_eq!((state.levels[1], state.levels[57], state.levels[111], state.levels[2]), (1, 3, 8, 0));
        assert!(State::read("[C4T]|1|52|1|000|96|260000|4|0|0|520000|0").unwrap().1);
        assert_eq!(State::read("[Tree] hello"), None);
        assert_eq!(State::read("[C4T]|1|2"), None);
        assert_eq!(State::read("[C4T]|1|52|1|00x|96|260000|4|0|0|520000|0"), None);
    }

    #[test]
    fn every_lines_tree_is_whole() {
        assert_eq!((Tree::of(0).nodes.len(), Tree::of(1).nodes.len(), Tree::of(2).nodes.len()), (56, 56, 121));
        assert_eq!(FILE.lines.len(), 21);
        for line in &FILE.lines {
            let tree = Tree::of(line.number);
            assert!(line.title == tree.line.unwrap().title && line.gates.len() == 7 && line.sectors.len() == SECTORS.len());
            assert!(line.ascendancies.len() == 4 && line.ascendancies.iter().all(|class| class.notables.len() == 6), "{}", line.title);
            assert_eq!(tree.nodes.iter().position(|node| node.skill.is_some()), Some(56));
            let everything = State { gates: 127, line: line.number, ..State::default() };
            assert!(tree.nodes.len() < everything.levels.len());
            for (index, node) in tree.nodes.iter().enumerate() {
                let name = format!("{}: {}", line.title, node.name);
                assert_eq!(node.id, index + 1);
                assert!(node.stats.keys().all(|key| tree.stats.contains_key(key)), "{name}");
                assert!(node.at[0].hypot(node.at[1]) < REACH[usize::from(node.id > 56)], "{name}");
                assert!(!tree.gate(node.gate).is_empty() || node.gate == 0, "{name}");
                assert!(!tree.path(&everything, node.id).is_empty(), "{name} can't be reached");
                for &near in node.near.iter().filter(|&&near| near != 0 && node.id > 56) {
                    assert!(tree.node(near).unwrap().near.contains(&node.id), "{name} and {near}");
                }
                for other in &tree.nodes[..index] {
                    let apart = (node.at[0] - other.at[0]).hypot(node.at[1] - other.at[1]);
                    // Two skills also need room for the choices beside them.
                    let room = if node.skill.is_some() && other.skill.is_some() { 2.0 * (CHOICE[0] + CHOICE[1]) } else { 0.0 };
                    let level = (node.at[1] - other.at[1]).abs() < 2.0 * CHOICE[1];
                    assert!(apart > node.kind.radius() + other.kind.radius() && (!level || apart > room), "{name} is on {}", other.name);
                }
            }
        }
    }

    #[test]
    fn another_line_brings_its_own_tree() {
        let mut window = open(&line_of(5, 4, 127, &[], "1|0|0"));
        assert_eq!((window.tree.line.unwrap().title.as_str(), window.tree.classes()[0].name.as_str()), ("Wizard", "Pyromancer"));
        window.looked = 3;
        window.set_state(State::read(&line_of(5, 9, 127, &[], "1|0|0")).unwrap().0);
        assert_eq!((window.tree.line.unwrap().title.as_str(), window.looked), ("Priest", 0));
    }

    #[test]
    fn finds_the_shortest_way_in_the_order_it_can_be_taken() {
        let tree = Tree::of(2);
        let mut state = State { gates: 127, line: 2, ..State::default() };
        assert_eq!(tree.path(&state, 1), [1]);
        let path = tree.path(&state, 6);
        assert_eq!((path.len(), path[0], path[4]), (5, 1, 6));
        // Node 5 is next to the next branch's 4 (12).
        state.levels[5] = 1;
        assert_eq!(tree.path(&state, 12), [12]);
        assert!(tree.path(&state, 5).is_empty());
        // The inner skills are open from the start, the outer ones through them.
        let bash = id_of(&tree, "Bash");
        assert_eq!(tree.path(&state, bash), [bash]);
        let path = tree.path(&state, id_of(&tree, "Storm Slash"));
        assert_eq!(path.len(), 5, "a skill a ring");
    }

    #[test]
    fn closed_gates_stop_the_way() {
        let tree = Tree::of(2);
        let (bash, pierce, storm) = (id_of(&tree, "Bash"), id_of(&tree, "Pierce"), id_of(&tree, "Storm Slash"));
        let state = State { gates: 1, line: 2, free: 30, ..State::default() };
        assert_eq!(tree.plan(&state, pierce, 0), Err(Refusal::Gate(1)));
        assert_eq!(tree.plan(&state, storm, 1), Err(Refusal::Gate(4)));
        assert_eq!(tree.plan(&state, 6, 0), Err(Refusal::Gate(5)));
        assert_eq!(tree.plan(&state, bash, 0).unwrap().cost, 1);
    }

    #[test]
    fn plans_ranks_choices_and_keystones() {
        let tree = Tree::of(2);
        let bash = id_of(&tree, "Bash");
        let mut state = State { gates: 127, line: 2, free: 100, ..State::default() };
        // Three ranks and one for the choice.
        let plan = tree.plan(&state, bash, 2).unwrap();
        assert_eq!((plan.cost, plan.command()), (4, format!("@tree add {bash}b")));
        state.levels[bash] = 2;
        assert_eq!(tree.plan(&state, bash, 0).unwrap().command(), format!("@tree add {bash}"));
        assert_eq!(tree.plan(&state, bash, 1).unwrap().cost, 2);
        state.levels[bash] = 3;
        assert_eq!(tree.plan(&state, bash, 0), Err(Refusal::Taken));
        state.levels[bash] = 7;
        assert_eq!((tree.plan(&state, bash, 1), tree.plan(&state, bash, 2)), (Err(Refusal::Taken), Err(Refusal::Other)));
        assert_eq!(tree.used(&state), 4);
        // A keystone: seven nodes on the way, then three points. Two at most.
        assert_eq!(tree.plan(&state, 49, 0).unwrap().cost, 10);
        (state.levels[51], state.levels[52]) = (1, 1);
        assert_eq!(tree.plan(&state, 49, 0), Err(Refusal::Keystones));
        assert_eq!(tree.used(&state), 10);
        // For the other classes it's a node like the others.
        state.line = 1;
        assert_eq!(tree.plan(&state, 49, 0).unwrap().cost, 8);
    }

    #[test]
    fn a_trade_hangs_on_its_skill() {
        let tree = Tree::of(2);
        let (trade, host) = (id_of(&tree, "Reckless Edge"), id_of(&tree, "Twohand Quicken"));
        let mut state = State { gates: 127, line: 2, free: 100, ..State::default() };
        state.levels[host] = 1;
        let plan = tree.plan(&state, trade, 0).unwrap();
        assert_eq!((plan.cost, plan.command()), (2, format!("@tree add {trade}")));
        state.levels[trade] = 1;
        assert_eq!((tree.plan(&state, trade, 0), tree.used(&state)), (Err(Refusal::Taken), 3));
        for node in tree.nodes.iter().filter(|node| node.kind == Kind::Trade) {
            assert_eq!(node.near.len(), 1, "{} is on the way to something", node.name);
        }
        state.gates = 1;
        assert_eq!(tree.plan(&state, id_of(&tree, "Stone Skin"), 0), Err(Refusal::Gate(3)));
    }

    #[test]
    fn a_click_takes_the_way_there_only_with_the_points_for_it() {
        let mut window = open(&line_of(5, 1, 97, &[], "4|0|0"));
        assert_eq!(window.click(middle(&window, "tree_node_2")).as_deref(), Some("@tree add 1 2"));
        assert_eq!(window.click(middle(&window, "tree_node_8")), None, "six nodes, five points");
        assert!(!window.button_boxes().iter().any(|(name, _)| name == "tree_node_57"), "the core alone has no skills");
        // Nothing taken: nothing to reset.
        assert_eq!(window.click(middle(&window, "tree_reset")), None);
        assert_eq!(window.click(middle(&window, "tree_reset")), None);
    }

    #[test]
    fn a_skills_choices_are_beside_it_up_close() {
        let mut window = open(&knight(3, &[]));
        let bash = id_of(&window.tree, "Bash");
        assert!(!window.button_boxes().iter().any(|(name, _)| *name == format!("tree_node_{bash}a")), "too small from afar");
        assert_eq!(window.click(middle(&window, &format!("tree_node_{bash}"))), Some(format!("@tree add {bash}")));
        close_to(&mut window, bash);
        assert_eq!(window.click(middle(&window, &format!("tree_node_{bash}a"))), None, "four points");
        window.set_state(State::read(&knight(4, &[])).unwrap().0);
        assert_eq!(window.click(middle(&window, &format!("tree_node_{bash}a"))), Some(format!("@tree add {bash}a")));
    }

    #[test]
    fn a_reset_asks_twice() {
        let mut window = open(&line_of(47, 2, 127, &[(1, 1)], "3|2|1"));
        let (reset, ascend) = (middle(&window, "tree_reset"), middle(&window, "ascend_reset"));
        assert_eq!(window.click(reset), None);
        assert_eq!(window.click(ascend), None, "another button is another question");
        assert_eq!(window.click(reset), None);
        assert_eq!(window.click(reset).as_deref(), Some("@tree reset"));
        assert_eq!(window.click(ascend), None);
        assert_eq!(window.click(ascend).as_deref(), Some("@ascend reset"));
    }

    #[test]
    fn picks_an_ascendancy_and_its_notables() {
        let mut window = open(&line_of(5, 2, 127, &[], "1|0|0"));
        assert_eq!(window.click(middle(&window, "ascend_class_3")), None);
        assert_eq!(window.click(middle(&window, "ascend_choose")).as_deref(), Some("@ascend pick 3"));
        let mut window = open(&line_of(5, 2, 127, &[], "1|3|2"));
        assert_eq!(window.click(middle(&window, "ascend_notable_2")), None, "taken");
        assert_eq!(window.click(middle(&window, "ascend_notable_6")).as_deref(), Some("@ascend add 6"));
        // Another job has no ascendancy.
        let window = open(&line_of(5, 1, 97, &[], "1|0|0"));
        assert!(!window.button_boxes().iter().any(|(name, _)| name.starts_with("ascend")));
    }

    #[test]
    fn drags_and_zooms_on_the_pointer() {
        let mut window = open(&knight(47, &[(1, 1)]));
        let from = middle(&window, "tree_node_60");
        window.press(from);
        window.drag_to([from[0] + 2.0, from[1]]);
        assert!(!window.drop_drag(), "a small slip is still a click");
        window.press(from);
        window.drag_to([from[0] + 40.0, from[1] + 10.0]);
        assert!(window.drop_drag());
        let to = middle(&window, "tree_node_60");
        assert!((to[0] - from[0] - 40.0).abs() < 0.1 && (to[1] - from[1] - 10.0).abs() < 0.1);
        let before = window.zoom();
        assert!(window.wheel(to, -2));
        assert!(window.zoom() > before);
        let after = middle(&window, "tree_node_60");
        assert!((after[0] - to[0]).abs() < 0.1 && (after[1] - to[1]).abs() < 0.1, "the node stays under the pointer");
        assert!(!window.wheel([0.0, 0.0], 1), "beside the window");
    }

    #[test]
    fn writes_stats_and_prices() {
        assert_eq!((stat_line("MaxHP %", 5), stat_line("CRI", -4)), ("MaxHP +5%".to_owned(), "CRI -4".to_owned()));
        assert_eq!([7, 1_000, 520_000, 1_234_567].map(grouped), ["7", "1,000", "520,000", "1,234,567"]);
    }
}
