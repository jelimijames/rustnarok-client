//! The passive tree window: a private server's own system (its NPC script `C4_Tree`), not the game's. The tree is
//! dragged, zoomed with the wheel and allocated by clicks; the panel beside it has the points and the ascendancy.
//!
//! Opening it sends the chat command `@tree ui`. The server then answers every change with one chat line
//! (`State::read`), which stays out of the log. The nodes and texts are `passive_tree.json`, written by the same
//! generator as the server's scripts: a core that every class shares, and each class line's skills around it.

use std::collections::{BTreeMap, HashMap};
use std::sync::LazyLock;

use image::{Rgba, RgbaImage};
use rustnarok_client::grf::Grf;
use rustnarok_client::lua::SkillInfo;
use rustnarok_client::text::Font;
use serde::Deserialize;

use crate::render::{Gpu, Texture, load_image};
use crate::window::{self, Chrome, Frame, TITLE_HEIGHT, TitleHit};
use crate::{Layer, contains, screen, screen_scale, skills};

/// What the server's state lines start with.
const PREFIX: &str = "[C4T]|";
pub const TITLE: &str = "Passive Tree";
const PANEL: f32 = 250.0;
const BUTTON_HEIGHT: f32 = 20.0;
const LINE: f32 = 15.0;
/// A notable's row in the panel: its name and two lines of what it does.
const ROW: f32 = 48.0;
const PAD: f32 = 10.0;
/// Between two lines of a name on the tree.
const ROW_STEP: f32 = LINE - 2.0;
/// How far the core reaches from the middle, with some room.
const REACH: f32 = 495.0;
const MOST_ZOOM: f32 = 2.0;
/// From this zoom the names show, and a skill's two choices can be pressed.
const CLOSE: f32 = 0.62;
/// The circle round the core, where the innermost skills hang, and the band with the sectors' names,
/// from the outermost skills.
const CORE_EDGE: f32 = 474.0;
const BAND: [f32; 2] = [44.0, 106.0];
/// How many threads draw the tree, a strip of it each.
const STRIPS: u32 = 12;
/// Half a sector's width, in degrees.
const SECTOR_HALF: f32 = 32.0;
/// How far beside a skill its choices are, and their radius.
const CHOICE: [f32; 2] = [40.0, 12.0];
/// How far the pointer goes before a press on the tree is a drag, not a click.
const SLACK: f32 = 4.0;

const TEXT: [u8; 3] = [225, 222, 210];
const DIM: [u8; 3] = [140, 138, 132];
const GOLD: [u8; 3] = [255, 205, 95];
const GREEN: [u8; 3] = [130, 220, 130];
const RED: [u8; 3] = [240, 120, 105];
/// The frames' metal: of what's still closed, what can be taken, and the ornaments.
const IRON: [u8; 3] = [98, 97, 112];
const BRONZE: [u8; 3] = [150, 122, 80];
const PALE: [u8; 3] = [240, 240, 248];
const NIGHT: [u8; 3] = [9, 9, 14];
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

    /// The band round the skills, from and to how far out; none round the core alone.
    fn band(&self) -> Option<[f32; 2]> {
        self.rings.last().map(|ring| BAND.map(|out| ring + out))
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
    /// The node under the pointer.
    hover: Option<usize>,
}

/// The same for the panel.
#[derive(Clone, PartialEq)]
struct DrawnPanel {
    size: [u32; 2],
    state: Option<State>,
    looked: usize,
    hit: Option<Hit>,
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
    /// The panel's cards and buttons, and how wide its big number is.
    panel: Option<(DrawnPanel, Texture, f32)>,
    /// What is behind the tree (`backdrop`), in the picture's size.
    sky: Option<RgbaImage>,
    /// The skills' icons, for the tree last shown.
    icons: HashMap<u16, RgbaImage>,
    solids: Option<Solids>,
}

/// A node's name: its lines, and the middle of their top.
struct Label {
    node: usize,
    lines: Vec<String>,
    at: [f32; 2],
}

struct Solids {
    edge: Texture,
    tip: Texture,
    /// The strip over a tooltip, by its node's colour.
    strips: Vec<([u8; 3], Texture)>,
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
            panel: None,
            sky: None,
            icons: HashMap::new(),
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
            self.icons.clear();
            self.sky = None;
        }
        self.state = Some(state);
    }

    fn has_skills(&self) -> bool {
        self.state.is_some_and(|state| state.has_skills())
    }

    fn reach(&self) -> f32 {
        self.tree.band().map_or(REACH, |band| band[1] + 9.0)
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

    /// Before the frame borrows the window: follows the screen's size, and rasterizes the tree and the panel when they
    /// look different.
    pub fn prepare(&mut self, gpu: &Gpu, (grf, info): (&Grf, &HashMap<u16, SkillInfo>), font: &Font, cursor: [f32; 2], on_top: bool) {
        if !self.frame.open {
            (self.picture, self.panel, self.sky) = (None, None, None);
            return;
        }
        let width = self.size()[0];
        self.frame.set_width(width);
        if self.zoom == 0.0 {
            self.fit();
        }
        self.solids.get_or_insert_with(|| Solids {
            edge: gpu.solid([112, 94, 62, 255]),
            tip: gpu.solid([14, 13, 20, 244]),
            strips: SECTORS.iter().chain(&BRANCHES).map(|&[r, g, b]| ([r, g, b], gpu.solid([r, g, b, 255]))).collect(),
        });
        if self.frame.minimized {
            return;
        }
        if self.icons.is_empty() {
            let skills = self.tree.nodes.iter().filter_map(|node| node.skill.as_ref());
            self.icons = skills.filter_map(|skill| Some((skill.id, load_image(grf, &skills::icon_path(info.get(&skill.id)?)).ok()?))).collect();
        }
        let hit = if on_top { self.hit(cursor) } else { None };
        let pixels = |side: f32| (side * screen_scale()).round().max(1.0) as u32;
        let [_, _, width, height] = self.canvas();
        let drawn = Drawn {
            size: [width, height].map(pixels),
            center: self.center,
            scale: self.zoom * screen_scale(),
            state: self.state,
            plan: if on_top { self.planned(cursor) } else { Plan::default() },
            hover: hit.and_then(|hit| if let Hit::Node(id) | Hit::Choice(id, _) = hit { Some(id) } else { None }),
        };
        if self.picture.as_ref().is_none_or(|(last, _)| *last != drawn) {
            let sky = self
                .sky
                .take()
                .filter(|sky| [sky.width(), sky.height()] == drawn.size)
                .unwrap_or_else(|| backdrop(drawn.state.map_or(0, |state| state.line), drawn.size, screen_scale()));
            let picture = gpu.texture(&self.rasterize(&drawn, sky.clone(), font), false);
            self.sky = Some(sky);
            self.picture = Some((drawn, picture));
        }
        let drawn = DrawnPanel {
            size: [PANEL - 1.0, height].map(pixels),
            state: self.state,
            looked: self.looked,
            hit: hit.filter(|hit| !matches!(hit, Hit::Title(_) | Hit::Node(_) | Hit::Choice(..) | Hit::Canvas | Hit::Window)),
        };
        if self.panel.as_ref().is_none_or(|(last, ..)| *last != drawn) {
            let (picture, number) = self.rasterize_panel(&drawn, font);
            self.panel = Some((drawn, gpu.texture(&picture, false), number));
        }
    }

    /// The tree on the sky: drawn in strips, each on its own thread, so that dragging it stays smooth.
    fn rasterize(&self, drawn: &Drawn, mut sky: RgbaImage, font: &Font) -> RgbaImage {
        let grow = self.radius(Kind::Small) / Kind::Small.radius() * screen_scale();
        let brush = &Brush { tree: &self.tree, icons: &self.icons, close: self.zoom >= CLOSE, grow };
        let width = sky.width();
        let rows = sky.height().div_ceil(STRIPS).max(1);
        side_by_side(sky.chunks_mut((rows * width * 4) as usize).enumerate().map(|(index, pixels)| {
            move || {
                let mut strip = RgbaImage::from_raw(width, pixels.len() as u32 / 4 / width, pixels.to_vec()).unwrap();
                brush.rasterize_strip(&mut strip, index as u32 * rows, drawn, font);
                pixels.copy_from_slice(&strip);
            }
        }));
        sky
    }

    /// The panel's backs: the points, the buttons, the cards and the headings' lines. Also how wide the big number is.
    fn rasterize_panel(&self, drawn: &DrawnPanel, font: &Font) -> (RgbaImage, f32) {
        let scale = screen_scale();
        let [width, height] = drawn.size;
        let mut image = RgbaImage::new(width, height);
        every_pixel(&mut image, |[x, y], pixel| {
            let down = y / height as f32;
            let grain = cloud([x, y * 0.35], 90.0 * scale, 90) * 7.0;
            pixel.copy_from_slice(&[(31.0 - 14.0 * down + grain) as u8, (28.0 - 13.0 * down + grain) as u8, (38.0 - 16.0 * down + grain) as u8, 255]);
            // Its left edge is a strip of metal.
            for (from, to, color) in [(0.0, 1.0, NIGHT), (1.0, 3.0, lit(BRONZE, 1.1 - 0.6 * (down - 0.3).abs())), (3.0, 4.0, NIGHT)] {
                blend(pixel, color, ((x / scale - from + 0.5).min(to - x / scale + 0.5)).clamp(0.0, 1.0));
            }
        });
        // From the window's own pixels to the picture's.
        let left = self.size()[0] - PANEL;
        let place = |[x, y, width, height]: [f32; 4]| [x - left, y - TITLE_HEIGHT, width, height].map(|side| side * scale);
        let inner = PANEL - 2.0 * PAD;
        let button = |image: &mut RgbaImage, area: [f32; 4], hit: Hit, chosen: bool, rim: [u8; 3]| {
            let bright = if drawn.hit == Some(hit) { 1.45 } else { 1.0 };
            let fill = if chosen { [[92, 74, 44], [58, 46, 30]] } else { [[62, 58, 74], [38, 36, 48]] };
            card(image, place(area), 4.0 * scale, fill.map(|color| lit(color, bright)), (if chosen { GOLD } else { rim }, scale));
        };
        // A heading lies between two lines that end in a diamond.
        let heading = |image: &mut RgbaImage, text: &str, y: f32| {
            let half = font.width(text) / 2.0 + 10.0;
            let middle = self.panel_x() + inner / 2.0;
            for side in [-1.0, 1.0] {
                let [x, y, ..] = place([middle + side * half, y, 0.0, 0.0]);
                let end = x + side * (inner / 2.0 - half) * scale;
                shade(image, [x.min(end), y - scale, x.max(end), y + scale], |[px, py]| {
                    (BRONZE, (scale * 0.5 - (py - y).abs() + 0.5).clamp(0.0, 1.0) * (1.0 - (px - x).abs() / (end - x).abs()))
                });
                diamond(image, [x, y], 3.5 * scale, BRONZE, 1.0);
            }
        };
        button(&mut image, self.fit_box(), Hit::Fit, false, BRONZE);
        let Some(state) = drawn.state else { return (image, 0.0) };
        let number = font.render_bold(&state.free.to_string(), if state.free > 0 { GOLD } else { DIM }, 27.0 * scale);
        let [x, y, ..] = place([self.panel_x(), TITLE_HEIGHT + 4.0, 0.0, 0.0]);
        if state.free > 0 {
            glow(&mut image, [x + number.width() as f32 / 2.0, y + number.height() as f32 / 2.0], number.width() as f32 * 0.9, GOLD, 0.2);
        }
        stamp(&mut image, &number, [x, y]);
        button(&mut image, self.reset_box(), Hit::Reset, false, [128, 66, 58]);

        let mut total = TITLE_HEIGHT + 104.0;
        if state.can_ascend {
            let chosen = state.ascendancy != 0;
            let title = if chosen {
                format!("Ascendancy: เลือกได้อีก {}", state.ascend_free)
            } else {
                "Ascendancy: เลือกหนึ่งสาย".to_owned()
            };
            heading(&mut image, &title, TITLE_HEIGHT + 84.0);
            for index in (0..self.tree.classes().len()).filter(|_| !chosen) {
                button(&mut image, self.class_box(index), Hit::Class(index), index == drawn.looked, BRONZE);
            }
            for index in 0..6 {
                let has = chosen && state.notables & (1 << index) != 0;
                let can = chosen && !has && state.ascend_free > 0;
                let bright = if can && drawn.hit == Some(Hit::Notable(index)) { 1.5 } else { 1.0 };
                let area = place(self.notable_box(index));
                let (fill, rim, mark) = match (has, can) {
                    (true, _) => ([[84, 66, 40], [44, 36, 30]], [196, 154, 74], GOLD),
                    (_, true) => ([[50, 50, 62], [36, 35, 46]], [84, 112, 88], [92, 158, 98]),
                    _ => ([[42, 40, 52], [32, 30, 40]], [62, 58, 72], [84, 80, 96]),
                };
                card(&mut image, area, 5.0 * scale, fill.map(|color| lit(color, bright)), (rim, scale));
                let spot = [area[0] + 12.0 * scale, area[1] + 10.0 * scale];
                if has {
                    glow(&mut image, spot, 14.0 * scale, GOLD, 0.6);
                }
                diamond(&mut image, spot, 6.5 * scale, mark, 1.0);
                diamond(&mut image, spot, 3.0 * scale, if has { [255, 248, 224] } else { NIGHT }, 1.0);
            }
            let (hit, rim) = if chosen { (Hit::ResetAscendancy, [128, 66, 58]) } else { (Hit::Choose, GOLD) };
            button(&mut image, self.ascend_box(), hit, false, rim);
            total = self.ascend_box()[1] + BUTTON_HEIGHT + 6.0;
        }
        heading(&mut image, "โบนัสจากแกนกลาง", total + 10.0);
        (image, number.width() as f32 / scale)
    }

    pub fn draw<'a>(&'a self, layer: &mut Layer<'a>, tooltip: &mut Layer<'a>, chrome: &'a Chrome, font: &Font, cursor: [f32; 2], on_top: bool) {
        self.frame.draw_title(layer, chrome, TITLE, cursor);
        let (Some(solids), false) = (&self.solids, self.frame.minimized) else { return };
        let [width, height] = self.size();
        let at = |local: [f32; 2]| self.frame.at(local);
        layer.sprites.push((&solids.edge, at([0.0, TITLE_HEIGHT]), [width, height - TITLE_HEIGHT]));
        let [x, y, wide, high] = self.canvas();
        if let Some((_, picture)) = &self.picture {
            layer.sprites.push((picture, at([x, y]), [wide, high]));
        }
        if let Some((_, panel, _)) = &self.panel {
            layer.sprites.push((panel, at([width - PANEL, TITLE_HEIGHT]), [PANEL - 1.0, height - TITLE_HEIGHT - 1.0]));
        }
        // Names on the tree: the keystones, and each branch by its first nodes.
        let canvas = layer.clipped(Some({
            let [x, y] = at([x, y]);
            [x, y, wide, high]
        }));
        let has_skills = self.has_skills();
        let state = self.state.unwrap_or_default();
        let mut label = |text: &str, [x, y]: [f32; 2], color: [u8; 3]| {
            canvas.outlined_in(text, at([(x - font.width(text) / 2.0).round(), y.round()]), color);
        };
        let near = !has_skills || self.zoom >= CLOSE;
        for Label { node, lines, at } in if near { self.labels(font) } else { Vec::new() } {
            let Some(node) = self.tree.node(node) else { continue };
            let color = match (state.has(node.id), node.skill.is_none() || state.open(node.gate)) {
                (true, _) => GOLD,
                (_, true) => TEXT,
                _ => DIM,
            };
            for (row, text) in lines.iter().enumerate() {
                label(text, [at[0], at[1] + row as f32 * ROW_STEP], color);
            }
            for (side, letter) in [(1, "A"), (2, "B")] {
                if let Some([x, y]) = self.choice_spot(node, side) {
                    label(letter, [x, y - 7.0], if usize::from(state.levels[node.id]) == 6 + side { [255, 255, 255] } else { DIM });
                }
            }
        }
        for (index, [_, name]) in self.tree.branches.iter().enumerate().filter(|_| near) {
            let turn = (index as f32 * 60.0 - 90.0 + 21.0).to_radians();
            let [x, y] = self.spot([turn.cos() * 135.0, turn.sin() * 135.0]);
            label(name, [x, y - 7.0], BRANCHES[index % BRANCHES.len()]);
        }
        if has_skills {
            // Each ring's class and level, straight below the middle, where no sector has its skills.
            for (ring, radius) in self.tree.rings.iter().enumerate() {
                let [x, y] = self.spot([0.0, *radius]);
                let color = if state.open(ring) { [236, 226, 204] } else { DIM };
                // As much of it as there's room for between the sectors.
                let wide = self.gap(ring);
                let rows: &[&str] = match self.tree.gate(ring).rsplit_once(" Lv ") {
                    Some((class, level)) => &[class, &format!("Lv {level}")],
                    None => &[self.tree.gate(ring)],
                };
                let rows = if font.width(rows[0]) <= wide { rows } else { &rows[1..] };
                for (row, text) in rows.iter().enumerate() {
                    label(text, [x, y - 1.0 - ROW_STEP * (rows.len() as f32 / 2.0 - row as f32)], color);
                }
            }
        }
        let layer = layer.clipped(None);
        self.draw_panel(layer, font);
        if on_top && let Some(hit @ (Hit::Node(_) | Hit::Choice(..))) = self.hit(cursor) {
            self.draw_tip(tooltip, solids, font, hit, cursor);
        }
    }

    /// The names on the tree, each where it covers the least of the nodes and of the names before it. Where they go
    /// doesn't change when the tree is dragged.
    fn labels(&self, font: &Font) -> Vec<Label> {
        let square = |[x, y]: [f32; 2], radius: f32| [x - radius, y - radius, radius * 2.0, radius * 2.0];
        let mut taken: Vec<[f32; 4]> = Vec::new();
        for node in self.tree.nodes.iter() {
            taken.push(square(self.spot(node.at), self.radius(node.kind)));
            taken.extend([1, 2].iter().filter_map(|&side| self.choice_spot(node, side)).map(|spot| square(spot, CHOICE[1] * self.zoom)));
        }
        let state = self.state.unwrap_or_default();
        let named = |kinds: [Kind; 2]| self.tree.nodes.iter().filter(move |node| kinds.contains(&node.kind));
        let mut labels = Vec::new();
        // A trade's name has the most places to go, so it's last.
        for node in named([Kind::Skill, Kind::Keystone]).chain(named([Kind::Trade; 2])) {
            let ([x, y], radius) = (self.spot(node.at), self.radius(node.kind));
            let lines = match &node.skill {
                Some(skill) => {
                    let mut lines = window::wrap(font, &node.name, 118.0, 2);
                    lines.push(format!("{}/{}", state.levels[node.id].min(skill.ranks), skill.ranks));
                    lines
                }
                None => vec![node.name.clone()],
            };
            let wide = lines.iter().map(|line| font.width(line)).fold(0.0, f32::max);
            let high = lines.len() as f32 * ROW_STEP;
            let reach = radius * if node.kind == Kind::Keystone { 1.3 } else { 1.0 } + 4.0;
            let (below, above, beside) = (y + reach, y - reach - high - 2.0, y - high / 2.0 - 1.0);
            let mut places = vec![[x, below], [x, above], [x - 24.0, below], [x + 24.0, below], [x - 24.0, above], [x + 24.0, above]];
            if node.kind == Kind::Trade {
                let aside = reach + wide / 2.0 + 1.0;
                places.extend([[x + aside, beside], [x - aside, beside]]);
            }
            let covered = |&[x, y]: &[f32; 2]| -> f32 {
                let shared = |from: f32, side: f32, other: f32, wide: f32| ((from + side).min(other + wide) - from.max(other)).max(0.0);
                taken.iter().map(|area| shared(x - wide / 2.0, wide, area[0], area[2]) * shared(y, high, area[1], area[3])).sum()
            };
            // The first place wins unless another is clearly better.
            let mut best = (places[0], covered(&places[0]));
            for place in &places[1..] {
                let covers = covered(place);
                if covers + 4.0 < best.1 {
                    best = (*place, covers);
                }
            }
            taken.push([best.0[0] - wide / 2.0, best.0[1], wide, high]);
            labels.push(Label { node: node.id, lines, at: best.0 });
        }
        labels
    }

    /// How wide a text straight below the middle can be on a ring before it touches a node.
    fn gap(&self, ring: usize) -> f32 {
        let [middle, y] = self.spot([0.0, self.tree.rings[ring]]);
        let outer = self.tree.nodes.iter().filter(|node| matches!(node.kind, Kind::Skill | Kind::Trade)).filter_map(|node| {
            let ([x, spot], radius) = (self.spot(node.at), self.radius(node.kind) + 5.0);
            let choice = if self.zoom >= CLOSE && node.skill.is_some() { (CHOICE[0] + CHOICE[1]) * self.zoom } else { 0.0 };
            ((spot - y).abs() < radius + ROW_STEP).then(|| (x - middle).abs() - radius.max(choice))
        });
        outer.fold(f32::INFINITY, f32::min) * 2.0
    }

    fn draw_panel(&self, layer: &mut Layer<'_>, font: &Font) {
        let at = |local: [f32; 2]| self.frame.at(local);
        let x = self.panel_x();
        let inner = PANEL - 2.0 * PAD;
        let button = |layer: &mut Layer<'_>, [x, y, width, _]: [f32; 4], label: &str, color: [u8; 3]| {
            layer.texts.push((label.to_owned(), at([(x + (width - font.width(label)) / 2.0).round(), y + 4.0]), color));
        };
        // A heading's lines are in the picture.
        let heading = |layer: &mut Layer<'_>, text: &str, y: f32, color: [u8; 3]| {
            layer.texts.push((text.to_owned(), at([(x + (inner - font.width(text)) / 2.0).round(), y]), color));
        };
        button(layer, self.fit_box(), "ดูทั้งผัง", TEXT);
        let top = TITLE_HEIGHT + 8.0;
        let Some(state) = self.state else {
            layer.texts.push(("กำลังรอข้อมูลจากเซิร์ฟเวอร์...".to_owned(), at([x, top]), DIM));
            return;
        };
        let points = match self.tree.line {
            Some(line) => format!("แต้มเหลือ · ผัง {}", line.title),
            None => "แต้มเหลือ".to_owned(),
        };
        let aside = self.panel.as_ref().map_or(0.0, |panel| panel.2) + 10.0;
        layer.texts.push((window::fit(font, &points, inner - aside), at([x + aside, top]), if state.free > 0 { GOLD } else { TEXT }));
        let used = match state.line {
            0 => "Novice ยังไม่ได้แต้ม เริ่มที่คลาส 1".to_owned(),
            1 => format!("ใช้ไป {}  (ได้ 1 แต้มทุก 5 เลเวล)", self.tree.used(&state)),
            _ => format!("ใช้ไป {}  (ได้ 1 แต้มทุกเลเวล)", self.tree.used(&state)),
        };
        layer.texts.push((window::fit(font, &used, inner - aside), at([x + aside, top + LINE + 1.0]), DIM));
        let reset = if self.sure == Some(Hit::Reset) {
            "กดอีกครั้งเพื่อล้าง".to_owned()
        } else {
            format!("ล้างผัง {}z", grouped(state.reset_price))
        };
        let color = if state.levels == [0; 256] { DIM } else { RED };
        button(layer, self.reset_box(), &reset, color);

        let mut total = TITLE_HEIGHT + 104.0;
        if state.can_ascend {
            let chosen = state.ascendancy.checked_sub(1);
            let looked = chosen.unwrap_or(self.looked).min(self.tree.classes().len() - 1);
            let class = &self.tree.classes()[looked];
            let title = if chosen.is_some() {
                format!("Ascendancy: เลือกได้อีก {}", state.ascend_free)
            } else {
                "Ascendancy: เลือกหนึ่งสาย".to_owned()
            };
            heading(layer, &title, TITLE_HEIGHT + 77.0, if state.ascend_free > 0 { GOLD } else { TEXT });
            if chosen.is_none() {
                for (index, class) in self.tree.classes().iter().enumerate() {
                    let color = if index == looked { GOLD } else { TEXT };
                    button(layer, self.class_box(index), &class.name, color);
                }
            } else {
                layer.texts.push((format!("{} ({})", class.name, class.th), at([x, TITLE_HEIGHT + 98.0]), TEXT));
                for (row, text) in window::wrap(font, &class.skills, inner, 2).into_iter().enumerate() {
                    layer.texts.push((text, at([x, TITLE_HEIGHT + 98.0 + LINE * (row + 1) as f32]), DIM));
                }
            }
            for (index, [name, what]) in class.notables.iter().enumerate() {
                let [x, y, width, _] = self.notable_box(index);
                let has = chosen.is_some() && state.notables & (1 << index) != 0;
                let can = chosen.is_some() && !has && state.ascend_free > 0;
                layer.texts.push((
                    name.clone(),
                    at([x + 22.0, y + 2.0]),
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
            button(layer, boxed, &label, color);
            total = boxed[1] + BUTTON_HEIGHT + 6.0;
        } else {
            let why = if self.has_skills() {
                "Ascendancy เลือกได้เมื่อเป็นคลาส 2"
            } else {
                "อาชีพนี้ไม่มี Ascendancy"
            };
            layer.texts.push((why.to_owned(), at([x, TITLE_HEIGHT + 82.0]), DIM));
        }

        // What the taken nodes add up to, as many lines as there's room for.
        heading(layer, "โบนัสจากแกนกลาง", total + 3.0, TEXT);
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
        let strip = solids.strips.iter().find(|(color, _)| *color == node.color).map_or(&solids.edge, |(_, strip)| strip);
        let size = [
            lines.iter().map(|(text, _)| font.width(text)).fold(font.bold_width(&lines[0].0), f32::max).ceil() + 16.0,
            lines.len() as f32 * (LINE + 1.0) + 12.0,
        ];
        let corner = window::tooltip_corner([cursor[0] + 16.0, cursor[1] + 12.0], size, screen());
        layer.sprites.push((&solids.edge, corner, size));
        layer.sprites.push((&solids.tip, crate::offset(corner, [1.0, 1.0]), [size[0] - 2.0, size[1] - 2.0]));
        layer.sprites.push((strip, crate::offset(corner, [1.0, 1.0]), [size[0] - 2.0, 2.0]));
        layer.bold.push(layer.texts.len());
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

/// What the threads that draw the tree need of the window, whose textures stay on their own.
struct Brush<'a> {
    tree: &'a Tree,
    icons: &'a HashMap<u16, RgbaImage>,
    /// Close enough for a skill's choices.
    close: bool,
    /// Pixels per unit of a node's size.
    grow: f32,
}

impl Brush<'_> {
    /// The part of the tree that's on `image`, which starts `top` rows down in the whole picture.
    fn rasterize_strip(&self, image: &mut RgbaImage, top: u32, drawn: &Drawn, font: &Font) {
        let middle = [drawn.size[0] as f32 / 2.0, drawn.size[1] as f32 / 2.0 - top as f32];
        let at = |[x, y]: [f32; 2]| [middle[0] + (x - drawn.center[0]) * drawn.scale, middle[1] + (y - drawn.center[1]) * drawn.scale];
        let grow = self.grow;
        let state = drawn.state.unwrap_or_default();
        let start = at([0.0; 2]);
        self.rasterize_dial(image, drawn, start, &state);
        if let (Some(line), Some(band)) = (self.tree.line, self.tree.band()) {
            let size = (40.0 * drawn.scale).clamp(12.0 * screen_scale(), 34.0 * screen_scale());
            for (index, name) in line.sectors.iter().enumerate() {
                let turn = (index as f32 * 72.0 - 90.0).to_radians();
                let text = font.render_bold(name, lit(SECTORS[index % SECTORS.len()], 1.1), size);
                bend_text(image, start, (band[0] + band[1]) / 2.0 * drawn.scale, turn, &text);
            }
        }

        let planned = |id: usize| drawn.plan.nodes.contains(&id);
        for node in self.tree.nodes.iter() {
            for &near in &node.near {
                // Every link is listed at both ends, except the start's.
                if near > node.id {
                    continue;
                }
                let far = node.at[0].hypot(node.at[1]);
                let other = match self.tree.node(near) {
                    Some(other) => other.at,
                    // The inner skills start from the core's edge.
                    None if node.skill.is_some() => node.at.map(|side| side / far * CORE_EDGE),
                    None => [0.0; 2],
                };
                let (has, had) = (state.has(node.id), state.has(near));
                let on_path = (planned(node.id) || has) && (planned(near) || had) && (planned(node.id) || planned(near));
                let bend = ((other[0].hypot(other[1]) - far).abs() < 2.0).then_some(start);
                let strokes: &[Stroke] = match (has && had, on_path) {
                    (true, _) => &[(18.0, GOLD, 0.32, true), (5.4, NIGHT, 0.8, false), (3.4, [214, 158, 62], 1.0, false), (1.3, [255, 240, 190], 0.9, false)],
                    (_, true) => &[(16.0, [150, 190, 255], 0.35, true), (4.6, NIGHT, 0.7, false), (2.6, PALE, 1.0, false)],
                    // The way on from what's taken shows a little.
                    _ if (has || had) && state.open(node.gate) => &[(4.8, NIGHT, 0.7, false), (2.6, [160, 138, 98], 1.0, false)],
                    _ => &[(4.6, NIGHT, 0.65, false), (2.4, [92, 90, 110], 1.0, false)],
                };
                let strokes: Vec<Stroke> = strokes.iter().map(|&(wide, color, alpha, soft)| (wide * grow, color, alpha, soft)).collect();
                link(image, at(node.at), at(other), bend, &strokes);
            }
        }

        // The start: a sun.
        glow(image, start, 85.0 * grow, GOLD, 0.45);
        for ray in 0..8 {
            let (sin, cos) = (ray as f32 * 45.0f32).to_radians().sin_cos();
            let long = if ray % 2 == 0 { 40.0 } else { 34.0 } * grow;
            link(image, start, [start[0] + cos * long, start[1] + sin * long], None, &[(3.4 * grow, BRONZE, 1.0, false)]);
        }
        disc(image, start, 27.0 * grow, None, [28, 24, 22], 1.0);
        bevel(image, start, 28.0 * grow, 4.5 * grow, GOLD);
        gem(image, start, 16.0 * grow, [255, 206, 100]);
        glow(image, start, 15.0 * grow, [255, 250, 225], 0.8);

        for node in self.tree.nodes.iter() {
            let (spot, color, radius) = (at(node.at), node.color, node.kind.radius() * grow);
            // Nothing of it, its light included, reaches the picture.
            if [0, 1].iter().any(|&axis| spot[axis] < -radius * 4.0 || spot[axis] > [image.width(), image.height()][axis] as f32 + radius * 4.0) {
                continue;
            }
            let has = state.has(node.id);
            let open = state.open(node.gate) && node.near.iter().any(|&near| state.has(near));
            let metal = match (has, planned(node.id), open) {
                (true, ..) => GOLD,
                (_, true, _) => PALE,
                (_, _, true) => mix(color, BRONZE, 0.35),
                _ => IRON,
            };
            if has {
                glow(image, spot, radius * 2.3, color, 0.6);
            } else if planned(node.id) {
                glow(image, spot, radius * 2.0, [150, 190, 255], 0.5);
            }
            if drawn.hover == Some(node.id) {
                glow(image, spot, radius * 2.4, PALE, 0.45);
            }
            let shadow = [spot[0] + 1.0 * grow, spot[1] + 2.5 * grow];
            glow(image, shadow, radius * 1.6, [0, 0, 0], 0.9);
            // What's under a node that isn't taken is dim, in its branch's colour.
            let fill = if has { color } else { lit(color, if open { 0.42 } else { 0.22 }) };
            if let Some(skill) = &node.skill {
                self.rasterize_skill(image, drawn, node, skill, spot, radius, metal, open);
                continue;
            }
            match node.kind {
                Kind::Trade => {
                    let sides = [[84, 190, 104], [214, 74, 66]].map(|side| if has { side } else { lit(side, if open { 0.55 } else { 0.3 }) });
                    halves(image, spot, radius, sides);
                    bevel(image, spot, radius, 3.4 * grow, metal);
                }
                Kind::Keystone => {
                    let wide = radius * 1.3;
                    diamond(image, spot, wide + 1.5 * grow, NIGHT, 0.9);
                    diamond(image, spot, wide, metal, 1.0);
                    diamond(image, spot, wide - 4.0 * grow, NIGHT, 1.0);
                    diamond(image, spot, wide - 5.5 * grow, fill, 1.0);
                    gem(image, spot, radius * 0.42, if has { [255, 244, 214] } else { metal });
                }
                Kind::Notable => {
                    // Four points stand out behind its rim.
                    diamond(image, spot, radius * 1.42, NIGHT, 0.9);
                    diamond(image, spot, radius * 1.42 - 1.5 * grow, metal, 1.0);
                    gem(image, spot, radius, fill);
                    bevel(image, spot, radius, 3.2 * grow, metal);
                    gem(image, spot, radius * 0.42, if has { [255, 244, 214] } else { lit(metal, 0.8) });
                }
                _ => {
                    gem(image, spot, radius, fill);
                    bevel(image, spot, radius, 2.6 * grow, metal);
                }
            }
        }
    }

    /// The dial the tree lies on: the sectors' light, the rings, and the band with the sectors' names.
    fn rasterize_dial(&self, image: &mut RgbaImage, drawn: &Drawn, start: [f32; 2], state: &State) {
        let skills = state.has_skills();
        let scale = drawn.scale;
        let line = screen_scale();
        let toward = |count: usize| -> Vec<[f32; 2]> {
            (0..count).map(|at| (at as f32 * 360.0 / count as f32 - 90.0).to_radians()).map(|turn| [turn.cos(), turn.sin()]).collect()
        };
        let (branches, sectors) = (toward(BRANCHES.len()), toward(SECTORS.len()));
        // The nearest of the directions, and the cosine of how far off it is.
        let nearest = |toward: &[[f32; 2]], [x, y]: [f32; 2], far: f32| {
            let near = toward.iter().map(|way| way[0] * x + way[1] * y).enumerate().max_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
            (near.0, near.1 / far.max(0.001))
        };
        let (half_sin, half_cos) = SECTOR_HALF.to_radians().sin_cos();
        let band = self.tree.band().unwrap_or([CORE_EDGE; 2]);
        let last = band[1];
        let mut circles = vec![(CORE_EDGE, BRONZE, 0.8), (CORE_EDGE - 9.0, BRONZE, 0.35)];
        circles.extend([120.0, 275.0].map(|radius| (radius, [92, 88, 112], 0.35)));
        if skills {
            circles.extend(self.tree.rings.iter().enumerate().map(|(ring, &radius)| (radius, [104, 98, 122], if state.open(ring) { 0.6 } else { 0.22 })));
        }
        let width = image.width() as usize;
        each_pixel(image, width, 0, |[x, y], pixel| {
            let spot = [(x - start[0]) / scale, (y - start[1]) / scale];
            let far = spot[0].hypot(spot[1]);
            if far > last + 4.0 / scale {
                return;
            }
            if far < CORE_EDGE {
                let (index, cos) = nearest(&branches, spot, far);
                blend(pixel, NIGHT, 0.3);
                blend(pixel, BRANCHES[index], 0.2 * step(0.86, 1.0, cos) * step(20.0, 260.0, far) * (1.0 - step(300.0, CORE_EDGE, far)));
            } else if skills {
                let (index, cos) = nearest(&sectors, spot, far);
                let color = SECTORS[index];
                // How far inside the sector's edge, in pixels.
                let inside = (half_sin * cos - half_cos * (1.0 - cos * cos).max(0.0).sqrt()) * far * scale;
                let within = (inside + 0.5).clamp(0.0, 1.0);
                if far < band[0] {
                    blend(pixel, NIGHT, 0.35);
                    blend(pixel, color, within * (0.05 + 0.12 * step(CORE_EDGE, band[0], far) * step(half_cos, 1.0, cos)));
                    blend(pixel, color, (1.2 * line - inside.abs()).clamp(0.0, 1.0) * 0.4);
                } else {
                    // The band: a plate over each sector, joined by a thin line.
                    let edge = (far - band[0]).min(band[1] - far) * scale;
                    blend(pixel, [17, 16, 24], within * 0.85 * (edge + 0.5).clamp(0.0, 1.0));
                    blend(pixel, color, within * 0.10 * (edge + 0.5).clamp(0.0, 1.0));
                    let rim = (1.5 * line - edge.min(inside).abs()).clamp(0.0, 1.0) * within;
                    blend(pixel, mix(BRONZE, color, 0.35), rim * 0.9);
                    let middle = ((band[0] + band[1]) / 2.0 - far).abs() * scale;
                    blend(pixel, BRONZE, (1.2 * line - middle).clamp(0.0, 1.0) * (1.0 - within) * 0.6);
                }
            }
            for &(radius, color, alpha) in &circles {
                let part = (1.1 * line - (far - radius).abs() * scale).clamp(0.0, 1.0);
                if part > 0.0 {
                    blend(pixel, color, part * alpha);
                }
            }
        });
        // A stud between each two plates.
        for index in (0..SECTORS.len()).filter(|_| skills) {
            let turn = (index as f32 * 72.0 - 54.0).to_radians();
            let radius = (band[0] + band[1]) / 2.0 * scale;
            let spot = [start[0] + turn.cos() * radius, start[1] + turn.sin() * radius];
            diamond(image, spot, 22.0 * scale.max(0.3), NIGHT, 1.0);
            diamond(image, spot, 18.0 * scale.max(0.3), BRONZE, 1.0);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn rasterize_skill(&self, image: &mut RgbaImage, drawn: &Drawn, node: &Node, skill: &Skill, spot: [f32; 2], radius: f32, metal: [u8; 3], open: bool) {
        let level = drawn.state.map_or(0, |state| state.levels[node.id]);
        let grow = radius / Kind::Skill.radius();
        let planned = drawn.plan.nodes.contains(&node.id);
        if self.close {
            for side in [1, 2] {
                let away = if side == 1 { -CHOICE[0] } else { CHOICE[0] } * drawn.scale;
                let (at, radius) = ([spot[0] + away, spot[1]], CHOICE[1] * drawn.scale);
                let taken = usize::from(level) == 6 + side;
                if taken {
                    glow(image, at, radius * 2.2, GOLD, 0.7);
                }
                gem(image, at, radius, if taken { [206, 146, 48] } else { [44, 42, 54] });
                let rim = match (taken, planned && drawn.plan.side == side, level > 6) {
                    (true, ..) => [255, 232, 170],
                    (_, true, _) => PALE,
                    (_, _, true) => [58, 56, 66],
                    _ => mix(metal, IRON, 0.5),
                };
                bevel(image, at, radius, 2.4 * grow, rim);
            }
        }
        disc(image, spot, radius, None, lit(node.color, 0.16), 1.0);
        if let Some(icon) = self.icons.get(&skill.id) {
            let look = match (level > 0, open) {
                (true, _) => [1.1, 1.0],
                (_, true) => [0.9, 0.85],
                _ => [0.6, 0.3],
            };
            face(image, icon, spot, radius - 2.0 * grow, look);
        }
        // The ranks go round it, and the metal round those.
        ranks(image, spot, radius + 0.5 * grow, 4.0 * grow, (level.min(skill.ranks), skill.ranks));
        bevel(image, spot, radius + 3.4 * grow, 2.8 * grow, if level > 6 { [255, 224, 140] } else { metal });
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

/// The menu button's picture on the plate of `button`, another button's: a gold node and the six branches' round it.
pub fn menu_icon(mut button: RgbaImage) -> RgbaImage {
    const MIDDLE: [f32; 2] = [15.0, 15.0];
    let plate = button.get_pixel_checked(3, 6).map_or(NIGHT, |pixel| [pixel[0], pixel[1], pixel[2]]);
    // Whole pixels, as the game's own are.
    let mut fill = |[cx, cy]: [f32; 2], reach: f32, color: [u8; 3]| {
        paint(&mut button, around([cx, cy], reach + 1.0), color, |[x, y]| f32::from((x - 0.5 - cx).hypot(y - 0.5 - cy) <= reach));
    };
    for y in 3..28 {
        for x in 3..28 {
            fill([x as f32, y as f32], 0.4, plate);
        }
    }
    let nodes: Vec<_> = BRANCHES.iter().zip([[15.0, 6.0], [23.0, 10.5], [23.0, 19.5], [15.0, 24.0], [7.0, 19.5], [7.0, 10.5]]).collect();
    for (_, node) in &nodes {
        for at in 0..=20 {
            let part = at as f32 / 20.0;
            fill([MIDDLE[0] + (node[0] - MIDDLE[0]) * part, MIDDLE[1] + (node[1] - MIDDLE[1]) * part], 0.75, BRONZE);
        }
    }
    for (color, node, radius) in nodes.into_iter().map(|(color, node)| (*color, node, 2.3)).chain([(GOLD, MIDDLE, 3.6)]) {
        fill(node, radius + 1.0, NIGHT);
        fill(node, radius, lit(color, 0.7));
        fill([node[0] - 0.5, node[1] - 0.5], radius - 0.7, color);
        fill([node[0] - radius * 0.35, node[1] - radius * 0.35], radius * 0.33, PALE);
    }
    button
}

/// Blends into the pixels of the box [x0, y0, x1, y1] the colour `look` gives each, by how much it says.
fn shade(image: &mut RgbaImage, [x0, y0, x1, y1]: [f32; 4], look: impl Fn([f32; 2]) -> ([u8; 3], f32)) {
    let (width, height) = image.dimensions();
    let span = |from: f32, to: f32, side: u32| (from.floor().clamp(0.0, side as f32) as u32)..(to.ceil().clamp(0.0, side as f32) as u32);
    for y in span(y0, y1, height) {
        for x in span(x0, x1, width) {
            let (color, part) = look([x as f32 + 0.5, y as f32 + 0.5]);
            if part > 0.0 {
                blend(&mut image.get_pixel_mut(x, y).0, color, part.min(1.0));
            }
        }
    }
}

fn blend(pixel: &mut [u8], color: [u8; 3], part: f32) {
    for (channel, wanted) in pixel.iter_mut().zip(color) {
        *channel = (f32::from(*channel) + (f32::from(wanted) - f32::from(*channel)) * part).round() as u8;
    }
}

/// `shade` in one colour.
fn paint(image: &mut RgbaImage, area: [f32; 4], color: [u8; 3], cover: impl Fn([f32; 2]) -> f32) {
    shade(image, area, |spot| (color, cover(spot)));
}

fn around([cx, cy]: [f32; 2], reach: f32) -> [f32; 4] {
    [cx - reach, cy - reach, cx + reach, cy + reach]
}

/// A colour so many times as bright.
fn lit(color: [u8; 3], by: f32) -> [u8; 3] {
    color.map(|part| (f32::from(part) * by).clamp(0.0, 255.0) as u8)
}

fn mix(from: [u8; 3], to: [u8; 3], part: f32) -> [u8; 3] {
    [0, 1, 2].map(|at| (f32::from(from[at]) + (f32::from(to[at]) - f32::from(from[at])) * part.clamp(0.0, 1.0)) as u8)
}

/// 0 up to `from`, 1 from `to` on, smooth between.
fn step(from: f32, to: f32, value: f32) -> f32 {
    let part = ((value - from) / (to - from)).clamp(0.0, 1.0);
    part * part * (3.0 - 2.0 * part)
}

/// How much of a pixel `far` from the middle a disc covers, or its rim `ring` wide.
fn cover(far: f32, radius: f32, ring: Option<f32>) -> f32 {
    let inner = ring.map_or(1.0, |ring| (far - (radius - ring) + 0.5).clamp(0.0, 1.0));
    (radius - far + 0.5).clamp(0.0, 1.0) * inner
}

/// A smooth-edged disc, or its rim `ring` wide.
fn disc(image: &mut RgbaImage, [cx, cy]: [f32; 2], radius: f32, ring: Option<f32>, color: [u8; 3], alpha: f32) {
    paint(image, around([cx, cy], radius + 1.0), color, |[x, y]| cover((x - cx).hypot(y - cy), radius, ring) * alpha);
}

/// A rim of metal, the light falling on it from the top left, with a dark line on both its sides.
fn bevel(image: &mut RgbaImage, [cx, cy]: [f32; 2], radius: f32, wide: f32, color: [u8; 3]) {
    disc(image, [cx, cy], radius + 1.0, Some(wide + 2.0), NIGHT, 0.85);
    shade(image, around([cx, cy], radius + 1.0), |[x, y]| {
        let far = (x - cx).hypot(y - cy).max(0.1);
        let light = ((cy - y) * 0.9 + (cx - x) * 0.45) / far;
        // The rim's inside falls the other way, so it looks round.
        let turn = if far < radius - wide * 0.55 { -0.35 } else { 0.5 };
        (lit(color, 0.95 + light * turn), cover(far, radius, Some(wide)))
    });
}

/// A round gem: bright at the top left, dark at the rim.
fn gem(image: &mut RgbaImage, [cx, cy]: [f32; 2], radius: f32, color: [u8; 3]) {
    shade(image, around([cx, cy], radius + 1.0), |[x, y]| {
        let far = (x - cx).hypot(y - cy);
        let shine = 1.0 - (x - cx + radius * 0.35).hypot(y - cy + radius * 0.4) / (radius * 1.5);
        (lit(color, 0.55 + 0.85 * shine.max(0.0)), cover(far, radius, None))
    });
}

/// An icon cut round, dimmed to `bright` with `vivid` of its colour left.
fn face(image: &mut RgbaImage, icon: &RgbaImage, [cx, cy]: [f32; 2], radius: f32, [bright, vivid]: [f32; 2]) {
    shade(image, around([cx, cy], radius + 1.0), |[x, y]| {
        let far = (x - cx).hypot(y - cy);
        // The icon's own corners stay outside the circle.
        let [r, g, b, a] = sample(icon, [(x - cx) / radius, (y - cy) / radius].map(|side| side * 0.47 + 0.5));
        let grey = r * 0.3 + g * 0.59 + b * 0.11;
        let rim = 1.0 - 0.55 * step(0.6, 1.0, far / radius);
        ([r, g, b].map(|part| ((grey + (part - grey) * vivid) * bright * rim).clamp(0.0, 255.0) as u8), cover(far, radius, None) * a / 255.0)
    });
}

/// The picture's colour at a place from 0 to 1 across and down, smoothed between its pixels.
fn sample(image: &RgbaImage, [u, v]: [f32; 2]) -> [f32; 4] {
    let (x, y) = (u * image.width() as f32 - 0.5, v * image.height() as f32 - 0.5);
    let mut sum = [0.0; 4];
    for (dx, dy) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
        let (px, py) = (x.floor() + dx, y.floor() + dy);
        let share = (1.0 - (x - px).abs()) * (1.0 - (y - py).abs());
        if px >= 0.0 && py >= 0.0 && px < image.width() as f32 && py < image.height() as f32 {
            let pixel = image.get_pixel(px as u32, py as u32).0;
            let alpha = f32::from(pixel[3]) / 255.0;
            for at in 0..3 {
                sum[at] += f32::from(pixel[at]) * alpha * share;
            }
            sum[3] += f32::from(pixel[3]) * share;
        }
    }
    let alpha = (sum[3] / 255.0).max(0.001);
    [sum[0] / alpha, sum[1] / alpha, sum[2] / alpha, sum[3]]
}

/// The ranks round a node, a piece of the rim each: the taken ones in gold.
fn ranks(image: &mut RgbaImage, [cx, cy]: [f32; 2], radius: f32, wide: f32, (taken, all): (u8, u8)) {
    shade(image, around([cx, cy], radius + 1.0), |[x, y]| {
        let far = (x - cx).hypot(y - cy);
        let covered = cover(far, radius, Some(wide));
        if covered <= 0.0 {
            return (GOLD, 0.0);
        }
        let turn = (x - cx).atan2(cy - y).rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU * f32::from(all);
        // A pixel and a half between two pieces.
        let gap = if all > 1 { (turn.fract().min(1.0 - turn.fract()) / f32::from(all) * std::f32::consts::TAU * far - 0.5).clamp(0.0, 1.0) } else { 1.0 };
        let light = 1.0 + 0.25 * (cy - y) / far.max(0.1);
        if turn < f32::from(taken) { (lit(GOLD, light), covered * gap) } else { ([38, 36, 46], covered * gap * 0.9) }
    });
}

/// A disc in two halves: what a trade gives, and what it takes.
fn halves(image: &mut RgbaImage, [cx, cy]: [f32; 2], radius: f32, colors: [[u8; 3]; 2]) {
    shade(image, around([cx, cy], radius + 1.0), |[x, y]| {
        let side = (x - cx) + (y - cy) * 0.35;
        let shine = 1.15 - 0.45 * ((y - cy) / radius + 1.0) / 2.0;
        (lit(mix(colors[0], colors[1], side + 0.5), shine), cover((x - cx).hypot(y - cy), radius, None))
    });
}

/// A diamond, its upper left faces lighter.
fn diamond(image: &mut RgbaImage, [cx, cy]: [f32; 2], radius: f32, color: [u8; 3], alpha: f32) {
    shade(image, around([cx, cy], radius + 1.0), |[x, y]| {
        let light = 1.0 + if y < cy { 0.22 } else { -0.22 } + if x < cx { 0.1 } else { -0.1 };
        (lit(color, light), ((radius - (x - cx).abs() - (y - cy).abs()) * std::f32::consts::FRAC_1_SQRT_2 + 0.5).clamp(0.0, 1.0) * alpha)
    });
}

fn glow(image: &mut RgbaImage, [cx, cy]: [f32; 2], radius: f32, color: [u8; 3], alpha: f32) {
    paint(image, around([cx, cy], radius), color, |[x, y]| (1.0 - (x - cx).hypot(y - cy) / radius).max(0.0).powi(2) * alpha);
}

/// One pass of a link: its width, its colour, how strong, and whether it fades out to its sides.
type Stroke = (f32, [u8; 3], f32, bool);

/// A link between two spots: straight, or bent round a middle that both are as far from.
fn link(image: &mut RgbaImage, a: [f32; 2], b: [f32; 2], middle: Option<[f32; 2]>, strokes: &[Stroke]) {
    let long = ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).max(1.0);
    let ends = |[x, y]: [f32; 2]| (x - a[0]).hypot(y - a[1]).min((x - b[0]).hypot(y - b[1]));
    let cross = |from: [f32; 2], to: [f32; 2]| from[0] * to[1] - from[1] * to[0];
    let bend = middle.map(|[cx, cy]| {
        let (from, to) = ([a[0] - cx, a[1] - cy], [b[0] - cx, b[1] - cy]);
        let (from, to) = if cross(from, to) < 0.0 { (to, from) } else { (from, to) };
        ([cx, cy], from, to, from[0].hypot(from[1]))
    });
    let away = |[x, y]: [f32; 2]| match bend {
        Some(([cx, cy], from, to, radius)) => {
            let spot = [x - cx, y - cy];
            if cross(from, spot) >= 0.0 && cross(spot, to) >= 0.0 { (spot[0].hypot(spot[1]) - radius).abs() } else { ends([x, y]) }
        }
        None => {
            let along = (((x - a[0]) * (b[0] - a[0]) + (y - a[1]) * (b[1] - a[1])) / long).clamp(0.0, 1.0);
            (x - a[0] - along * (b[0] - a[0])).hypot(y - a[1] - along * (b[1] - a[1]))
        }
    };
    // How far the bend goes out beyond the straight line.
    let out = bend.map_or(0.0, |(.., radius)| radius - (radius * radius - long / 4.0).max(0.0).sqrt());
    for &(wide, color, alpha, soft) in strokes {
        let reach = wide / 2.0 + 1.0 + out;
        paint(image, [a[0].min(b[0]) - reach, a[1].min(b[1]) - reach, a[0].max(b[0]) + reach, a[1].max(b[1]) + reach], color, |spot| {
            let far = away(spot);
            alpha * if soft { (1.0 - far / (wide / 2.0)).max(0.0).powi(2) } else { (wide / 2.0 - far + 0.5).clamp(0.0, 1.0) }
        });
    }
}

/// A box with round corners, from one colour at its top to another at its bottom, with a rim.
fn card(image: &mut RgbaImage, [x, y, width, height]: [f32; 4], round: f32, [top, bottom]: [[u8; 3]; 2], (rim, wide): ([u8; 3], f32)) {
    shade(image, [x, y, x + width, y + height], |[px, py]| {
        let far = |at: f32, from: f32, side: f32| ((at - from - side / 2.0).abs() - side / 2.0 + round).max(0.0);
        let edge = [(px - x).min(x + width - px), (py - y).min(y + height - py)];
        let inside = round - far(px, x, width).hypot(far(py, y, height));
        let depth = if inside < round { inside } else { edge[0].min(edge[1]) };
        let fill = mix(top, bottom, (py - y) / height);
        (mix(rim, fill, depth - wide + 0.5), (depth + 0.5).clamp(0.0, 1.0))
    });
}

/// Puts a picture on another, its top left corner at `at`.
fn stamp(image: &mut RgbaImage, picture: &RgbaImage, [left, top]: [f32; 2]) {
    let (left, top) = (left.round(), top.round());
    shade(image, [left, top, left + picture.width() as f32, top + picture.height() as f32], |[x, y]| {
        let [r, g, b, a] = picture.get_pixel((x - left) as u32, (y - top) as u32).0;
        ([r, g, b], f32::from(a) / 255.0)
    });
}

/// Bends a line of text round a middle, at `angle` (radians, clockwise from the right). It reads from outside above
/// the middle, and from inside below it, so it's never upside down.
fn bend_text(image: &mut RgbaImage, [cx, cy]: [f32; 2], radius: f32, angle: f32, text: &RgbaImage) {
    let [wide, high] = [text.width() as f32, text.height() as f32];
    let up = if angle.sin() > 0.1 { -1.0 } else { 1.0 };
    shade(image, around([cx + angle.cos() * radius, cy + angle.sin() * radius], wide / 2.0 + high), |[x, y]| {
        let far = (x - cx).hypot(y - cy) - radius;
        if far.abs() > high / 2.0 {
            return (TEXT, 0.0);
        }
        let turn = ((y - cy).atan2(x - cx) - angle + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
        let [r, g, b, a] = sample(text, [0.5 + up * turn * radius / wide, 0.5 - up * far / high]);
        ([r, g, b].map(|part| part as u8), a / 255.0)
    });
}

/// Runs `look` on every pixel, a share of the rows on each of a few threads.
fn every_pixel(image: &mut RgbaImage, look: impl Fn([f32; 2], &mut [u8]) + Sync) {
    let width = image.width() as usize;
    let rows = (image.height() as usize).div_ceil(4).max(1);
    let look = &look;
    side_by_side(image.chunks_mut(rows * width * 4).enumerate().map(|(part, pixels)| move || each_pixel(pixels, width, part * rows, look)));
}

/// Does the parts of a picture each on a thread of its own, or in a browser (without threads) one after the other.
fn side_by_side(parts: impl Iterator<Item = impl FnOnce() + Send>) {
    #[cfg(target_arch = "wasm32")]
    parts.for_each(|part| part());
    #[cfg(not(target_arch = "wasm32"))]
    std::thread::scope(|scope| {
        for part in parts {
            scope.spawn(part);
        }
    });
}

/// Runs `look` on every pixel of some rows, the first of them row `top`.
fn each_pixel(pixels: &mut [u8], width: usize, top: usize, look: impl Fn([f32; 2], &mut [u8])) {
    for (at, pixel) in pixels.chunks_exact_mut(4).enumerate() {
        look([(at % width) as f32 + 0.5, (top + at / width) as f32 + 0.5], pixel);
    }
}

/// A number from 0 to 1 that looks random, always the same for the same three.
fn chance(x: i32, y: i32, seed: i32) -> f32 {
    let mut mixed = (x.wrapping_mul(374_761_393) ^ y.wrapping_mul(668_265_263) ^ seed.wrapping_mul(1_274_126_177)) as u32;
    mixed = (mixed ^ (mixed >> 13)).wrapping_mul(1_274_126_177);
    mixed = (mixed ^ (mixed >> 16)).wrapping_mul(2_246_822_519);
    (mixed ^ (mixed >> 15)) as f32 / u32::MAX as f32
}

/// Clouds from 0 to 1, `size` pixels a lump.
fn cloud([x, y]: [f32; 2], size: f32, seed: i32) -> f32 {
    let (mut sum, mut share, mut size) = (0.0, 0.5, size);
    for octave in 0..4 {
        let (u, v) = (x / size, y / size);
        let (left, top) = (u.floor(), v.floor());
        let [across, down] = [step(0.0, 1.0, u - left), step(0.0, 1.0, v - top)];
        let corner = |dx: i32, dy: i32| chance(left as i32 + dx, top as i32 + dy, seed + octave);
        let row = |dy: i32| corner(0, dy) + (corner(1, dy) - corner(0, dy)) * across;
        sum += (row(0) + (row(1) - row(0)) * down) * share;
        (share, size) = (share / 2.0, size / 2.0);
    }
    sum
}

/// What is behind a class line's tree: its own painting, or the night sky.
fn backdrop(line: u8, size: [u32; 2], scale: f32) -> RgbaImage {
    painting(line).and_then(|file| image::load_from_memory(file).ok()).map_or_else(|| night(size, scale), |picture| spread(&picture, size))
}

/// The class lines' paintings: square, dark in the middle, their motifs in the corners the wheel leaves free.
fn painting(line: u8) -> Option<&'static [u8]> {
    match line {
        2 => Some(include_bytes!("../../assets/passive_tree/knight.jpg")),
        3 => Some(include_bytes!("../../assets/passive_tree/crusader.jpg")),
        4 => Some(include_bytes!("../../assets/passive_tree/wizard.jpg")),
        5 => Some(include_bytes!("../../assets/passive_tree/sage.jpg")),
        6 => Some(include_bytes!("../../assets/passive_tree/hunter.jpg")),
        7 => Some(include_bytes!("../../assets/passive_tree/bard.jpg")),
        8 => Some(include_bytes!("../../assets/passive_tree/dancer.jpg")),
        9 => Some(include_bytes!("../../assets/passive_tree/priest.jpg")),
        10 => Some(include_bytes!("../../assets/passive_tree/monk.jpg")),
        11 => Some(include_bytes!("../../assets/passive_tree/blacksmith.jpg")),
        12 => Some(include_bytes!("../../assets/passive_tree/alchemist.jpg")),
        13 => Some(include_bytes!("../../assets/passive_tree/assassin.jpg")),
        14 => Some(include_bytes!("../../assets/passive_tree/rogue.jpg")),
        15 => Some(include_bytes!("../../assets/passive_tree/gunslinger.jpg")),
        16 => Some(include_bytes!("../../assets/passive_tree/kagerou.jpg")),
        17 => Some(include_bytes!("../../assets/passive_tree/oboro.jpg")),
        18 => Some(include_bytes!("../../assets/passive_tree/star.jpg")),
        19 => Some(include_bytes!("../../assets/passive_tree/soul.jpg")),
        20 => Some(include_bytes!("../../assets/passive_tree/summoner.jpg")),
        21 => Some(include_bytes!("../../assets/passive_tree/supernovice.jpg")),
        22 => Some(include_bytes!("../../assets/passive_tree/druid.jpg")),
        _ => None,
    }
}

/// A square picture over a canvas: as high (or as wide) as the shorter side, its corners in the canvas's corners and its
/// plain middle drawn out between them.
fn spread(picture: &image::DynamicImage, [width, height]: [u32; 2]) -> RgbaImage {
    let side = width.min(height);
    let picture = picture.resize_exact(side, side, image::imageops::FilterType::CatmullRom).to_rgba8();
    let half = side / 2;
    let from = |at: u32, length: u32| if at < half { at } else { half.max((at + side).saturating_sub(length)) };
    RgbaImage::from_fn(width, height, |x, y| *picture.get_pixel(from(x, width), from(y, height)))
}

/// The night sky behind the tree: clouds, stars, darker to the edges.
fn night([width, height]: [u32; 2], scale: f32) -> RgbaImage {
    let mut image = RgbaImage::from_pixel(width, height, Rgba([0, 0, 0, 255]));
    let (wide, high) = (width as f32, height as f32);
    every_pixel(&mut image, |spot, pixel| {
        let far = ((spot[0] / wide - 0.5) * 2.0).hypot((spot[1] / high - 0.5) * 2.0);
        let dark = 1.0 - 0.6 * step(0.35, 1.35, far);
        let blue = step(0.42, 0.8, cloud(spot, 260.0 * scale, 7));
        let red = step(0.45, 0.85, cloud(spot, 320.0 * scale, 40));
        let color = [13.0 + 8.0 * blue + 26.0 * red, 14.0 + 16.0 * blue + 8.0 * red, 23.0 + 34.0 * blue + 20.0 * red];
        for (channel, part) in pixel.iter_mut().zip(color) {
            *channel = (part * dark) as u8;
        }
    });
    for star in 0..(wide * high / (scale * scale) / 2600.0) as i32 {
        let spot = [chance(star, 1, 3) * wide, chance(star, 2, 3) * high];
        let bright = chance(star, 3, 3).powi(3);
        disc(&mut image, spot, (0.5 + 0.8 * bright) * scale, None, mix([150, 170, 230], [255, 240, 215], chance(star, 4, 3)), 0.2 + 0.6 * bright);
        if bright > 0.7 {
            glow(&mut image, spot, 7.0 * scale, [170, 190, 255], 0.35);
        }
    }
    image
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

    #[test]
    fn a_painting_keeps_its_corners() {
        for line in &FILE.lines {
            let file = painting(line.number).unwrap_or_else(|| panic!("line {} has no painting", line.number));
            let picture = image::load_from_memory(file).unwrap();
            assert_eq!(picture.width(), picture.height(), "line {}", line.number);
        }
        // Red, green, blue and white corners: still there on a wide, a high and a square canvas.
        let colors = [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [255; 4]].map(Rgba);
        let picture = image::DynamicImage::from(RgbaImage::from_fn(40, 40, |x, y| colors[(x / 20 + y / 20 * 2) as usize]));
        for [width, height] in [[90, 40], [40, 75], [61, 61]] {
            let canvas = spread(&picture, [width, height]);
            assert_eq!(canvas.dimensions(), (width, height));
            assert_eq!([(0, 0), (width - 1, 0), (0, height - 1), (width - 1, height - 1)].map(|(x, y)| *canvas.get_pixel(x, y)), colors);
        }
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
                assert!(node.at[0].hypot(node.at[1]) < if node.id > 56 { tree.band().unwrap()[0] - node.kind.radius() } else { REACH }, "{name}");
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
    fn names_stay_off_the_nodes() {
        let font = Font::load();
        let mut covered = Vec::new();
        for line in &FILE.lines {
            let mut window = open(&line_of(5, line.number, 127, &[], "1|0|0"));
            window.zoom = 1.0;
            for label in window.labels(&font).iter().filter(|label| label.node > 56) {
                let wide = label.lines.iter().map(|line| font.width(line)).fold(0.0, f32::max);
                let high = label.lines.len() as f32 * ROW_STEP;
                for node in &window.tree.nodes {
                    let ([x, y], radius) = (window.spot(node.at), window.radius(node.kind));
                    let away = |at: f32, from: f32, side: f32| (from - at).max(at - from - side).max(0.0);
                    let far = away(x, label.at[0] - wide / 2.0, wide).hypot(away(y, label.at[1], high));
                    // A corner of a name may touch a rim, no more.
                    if far <= radius * 0.5 {
                        covered.push(format!("{}: {:?} is on {}", line.title, label.lines, node.name));
                    }
                }
            }
        }
        assert!(covered.is_empty(), "{covered:#?}");
    }

    #[test]
    fn writes_stats_and_prices() {
        assert_eq!((stat_line("MaxHP %", 5), stat_line("CRI", -4)), ("MaxHP +5%".to_owned(), "CRI -4".to_owned()));
        assert_eq!([7, 1_000, 520_000, 1_234_567].map(grouped), ["7", "1,000", "520,000", "1,234,567"]);
    }
}
