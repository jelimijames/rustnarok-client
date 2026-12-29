//! The passive tree window: a private server's own system (its NPC script `C4_Tree`), not the game's. The tree is
//! dragged, zoomed with the wheel and allocated by clicks; the panel beside it has the points and the ascendancy.
//!
//! Opening it sends the chat command `@tree ui`. The server then answers every change with one chat line
//! (`State::read`), which stays out of the log. The nodes and texts are `passive_tree.json` and `ascendancies.json`,
//! written by the same generators as the server's scripts.

use std::collections::BTreeMap;

use image::{Rgba, RgbaImage};
use rustnarok_client::text::Font;
use serde::Deserialize;

use crate::render::{Gpu, Texture};
use crate::window::{self, Chrome, Frame, TITLE_HEIGHT, TitleHit};
use crate::{Layer, contains, screen, screen_scale};

/// What the server's state lines start with.
const PREFIX: &str = "[C4T]|";
const TITLE: &str = "Passive Tree";
const PANEL: f32 = 250.0;
const BUTTON_HEIGHT: f32 = 20.0;
const LINE: f32 = 15.0;
/// A notable's row in the panel: its name and two lines of what it does.
const ROW: f32 = 48.0;
const PAD: f32 = 10.0;
/// How far the tree reaches from its middle, with some room.
const REACH: f32 = 495.0;
const ZOOMS: [f32; 2] = [0.45, 2.0];
/// How far the pointer goes before a press on the tree is a drag, not a click.
const SLACK: f32 = 4.0;

const TEXT: [u8; 3] = [225, 222, 210];
const DIM: [u8; 3] = [140, 138, 132];
const GOLD: [u8; 3] = [255, 205, 95];
const GREEN: [u8; 3] = [130, 220, 130];
const RED: [u8; 3] = [240, 120, 105];
/// Each branch's colour, in the tree's order.
const BRANCHES: [[u8; 3]; 6] = [[226, 86, 72], [240, 150, 60], [112, 200, 96], [120, 130, 250], [80, 205, 220], [222, 200, 110]];

#[derive(Deserialize)]
pub struct Tree {
    points_per_level: u32,
    stats: BTreeMap<String, String>,
    branches: Vec<[String; 2]>,
    nodes: Vec<Node>,
}

#[derive(Deserialize)]
struct Node {
    id: usize,
    name: String,
    th: String,
    kind: Kind,
    branch: String,
    stats: BTreeMap<String, i32>,
    /// The nodes next to it; 0 is the start in the middle.
    near: Vec<usize>,
    at: [f32; 2],
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Small,
    Notable,
    Keystone,
}

impl Kind {
    fn radius(self) -> f32 {
        match self {
            Self::Small => 11.0,
            Self::Notable => 17.0,
            Self::Keystone => 23.0,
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

impl Tree {
    fn load() -> Self {
        serde_json::from_str(include_str!("passive_tree.json")).expect("passive_tree.json")
    }

    fn node(&self, id: usize) -> Option<&Node> {
        self.nodes.get(id.checked_sub(1)?)
    }

    fn color(&self, node: &Node) -> [u8; 3] {
        self.branches.iter().position(|[name, _]| *name == node.branch).map_or(TEXT, |at| BRANCHES[at % BRANCHES.len()])
    }

    /// The fewest nodes to take to reach `goal`, in the order they can be taken. Empty when it's taken already.
    fn path(&self, taken: impl Fn(usize) -> bool, goal: usize) -> Vec<usize> {
        if taken(goal) {
            return Vec::new();
        }
        // Outward from the goal, so what's found first is the nearest taken node.
        let mut next = vec![None; self.nodes.len() + 1];
        let mut queue = std::collections::VecDeque::from([goal]);
        while let Some(id) = queue.pop_front() {
            let Some(node) = self.node(id) else { continue };
            for &near in &node.near {
                if near == 0 || taken(near) {
                    let mut path = vec![id];
                    while let Some(after) = next[path[path.len() - 1]] {
                        path.push(after);
                    }
                    return path;
                }
                if near != goal && next[near].is_none() {
                    next[near] = Some(id);
                    queue.push_back(near);
                }
            }
        }
        Vec::new()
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
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct State {
    pub free: i32,
    /// The taken nodes: bit `id - 1`.
    pub taken: u64,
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

impl State {
    /// A state line the server sent in the chat, and whether it asks to open the window. `None` for other chat.
    pub fn read(line: &str) -> Option<(Self, bool)> {
        let numbers: Vec<i64> = line.strip_prefix(PREFIX)?.split('|').map(|part| part.trim().parse().ok()).collect::<Option<_>>()?;
        let &[open, free, low, high, reset_price, ascend_free, ascendancy, notables, ascend_price, can_ascend] = &numbers[..] else { return None };
        let state = Self {
            free: free as i32,
            // Nodes 1 to 30, then the rest: a script variable has no more bits to use.
            taken: (low as u64 & 0x3FFF_FFFF) | (high as u64 & 0x3FFF_FFFF) << 30,
            reset_price: reset_price as u32,
            ascend_free: ascend_free as i32,
            ascendancy: ascendancy as usize,
            notables: notables as u32,
            ascend_price: ascend_price as u32,
            can_ascend: can_ascend != 0,
        };
        Some((state, open != 0))
    }

    pub fn has(&self, id: usize) -> bool {
        id == 0 || self.taken & (1 << (id - 1)) != 0
    }
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Hit {
    Title(TitleHit),
    Node(usize),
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
    path: Vec<usize>,
}

pub struct Window {
    pub frame: Frame,
    tree: Tree,
    classes: Vec<Ascendancy>,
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
}

impl Default for Window {
    fn default() -> Self {
        let mut window = Self {
            frame: Frame::new([0.0; 2], 0.0),
            tree: Tree::load(),
            classes: serde_json::from_str(include_str!("ascendancies.json")).expect("ascendancies.json"),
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

    /// The tree's place inside the window.
    fn canvas(&self) -> [f32; 4] {
        let [width, height] = self.size();
        [1.0, TITLE_HEIGHT, width - PANEL - 1.0, height - TITLE_HEIGHT - 1.0]
    }

    fn fit_zoom(&self) -> f32 {
        let [_, _, width, height] = self.canvas();
        (width.min(height) / (2.0 * REACH)).max(ZOOMS[0])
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
        kind.radius() * self.zoom.max(0.6)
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
                && let Some(at) = (0..self.classes.len()).find(|&at| inside(self.class_box(at)))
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
        if matches!(self.hit(cursor), Some(Hit::Canvas | Hit::Node(_))) {
            self.held = Some((cursor, self.center, false));
        }
    }

    pub fn drag_to(&mut self, cursor: [f32; 2]) {
        let Some((from, center, moved)) = &mut self.held else { return };
        let [x, y] = [cursor[0] - from[0], cursor[1] - from[1]];
        *moved |= x.hypot(y) > SLACK;
        if *moved {
            self.center = [center[0] - x / self.zoom, center[1] - y / self.zoom].map(|axis| axis.clamp(-REACH, REACH));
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
        self.zoom = (self.zoom * 1.15f32.powi(-rows)).clamp(ZOOMS[0], ZOOMS[1]);
        self.center = [0, 1].map(|axis| (under[axis] - from[axis] / self.zoom).clamp(-REACH, REACH));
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
            Hit::Node(id) => {
                let path = self.tree.path(|id| state.is_some_and(|state| state.has(id)), id);
                if !path.is_empty() && state.is_some_and(|state| state.free >= path.len() as i32) {
                    return Some(format!("@tree add {}", path.iter().map(usize::to_string).collect::<Vec<_>>().join(" ")));
                }
            }
            Hit::Reset if state.is_some_and(|state| state.taken != 0) => {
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

    /// The nodes a click on the one under the pointer takes, and whether there are points for them.
    fn planned(&self, cursor: [f32; 2]) -> (Vec<usize>, bool) {
        let (Some(state), Some(Hit::Node(id)), None) = (self.state, self.hit(cursor), self.held.filter(|held| held.2)) else { return (Vec::new(), false) };
        let path = self.tree.path(|id| state.has(id), id);
        let enough = state.free >= path.len() as i32;
        (path, enough)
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
            path: if on_top { self.planned(cursor).0 } else { Vec::new() },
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
        for ring in [120.0, 275.0, 430.0] {
            disc(&mut image, start, ring * drawn.scale, Some(1.2), [70, 66, 80], 0.45);
        }
        let planned = |id: usize| drawn.path.contains(&id);
        for node in &self.tree.nodes {
            for &near in &node.near {
                // Every link is listed at both ends, except the start's.
                if near > node.id {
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
        for node in &self.tree.nodes {
            let (spot, color, radius) = (at(node.at), self.tree.color(node), node.kind.radius() * grow);
            let has = state.has(node.id);
            let open = node.near.iter().any(|&near| state.has(near));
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
            if node.kind == Kind::Keystone {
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
        layer.sprites.push((&solids.panel, at([width - PANEL + 1.0, TITLE_HEIGHT]), [PANEL - 2.0, height - TITLE_HEIGHT - 1.0]));
        // Names on the tree: the keystones, and each branch by its first nodes.
        let canvas = layer.clipped(Some({
            let [x, y] = at([x, y]);
            [x, y, wide, high]
        }));
        let mut label = |text: &str, [x, y]: [f32; 2], color: [u8; 3]| {
            canvas.outlined_in(text, at([(x - font.width(text) / 2.0).round(), y.round()]), color);
        };
        for node in self.tree.nodes.iter().filter(|node| node.kind == Kind::Keystone) {
            let [x, y] = self.spot(node.at);
            label(&node.name, [x, y + self.radius(node.kind) * 1.25 + 3.0], if self.state.is_some_and(|state| state.has(node.id)) { GOLD } else { TEXT });
        }
        for (index, [_, name]) in self.tree.branches.iter().enumerate() {
            let turn = (index as f32 * 60.0 - 90.0 + 21.0).to_radians();
            let [x, y] = self.spot([turn.cos() * 135.0, turn.sin() * 135.0]);
            label(name, [x, y - 7.0], BRANCHES[index % BRANCHES.len()]);
        }
        let layer = layer.clipped(None);
        self.draw_panel(layer, solids, font, if on_top { cursor } else { [-1.0; 2] });
        if on_top && let Some(Hit::Node(id)) = self.hit(cursor) {
            self.draw_tip(tooltip, solids, font, id, cursor);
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
        let points = format!("แต้มเหลือ {}", state.free);
        layer.texts.push((points, at([x, top]), if state.free > 0 { GOLD } else { TEXT }));
        let used = format!("ใช้ไป {}  (ได้ 1 แต้มทุก {} เลเวล)", state.taken.count_ones(), self.tree.points_per_level);
        layer.texts.push((used, at([x, top + LINE + 2.0]), DIM));
        let reset = if self.sure == Some(Hit::Reset) {
            "กดอีกครั้งเพื่อล้าง".to_owned()
        } else {
            format!("ล้างผัง {}z", grouped(state.reset_price))
        };
        let color = if state.taken == 0 { DIM } else { RED };
        button(layer, self.reset_box(), &reset, color, hit == Some(Hit::Reset));

        layer.sprites.push((&solids.edge, at([x, TITLE_HEIGHT + 75.0]), [inner, 1.0]));
        let mut total = TITLE_HEIGHT + 104.0;
        if state.can_ascend {
            let chosen = state.ascendancy.checked_sub(1);
            let looked = chosen.unwrap_or(self.looked).min(self.classes.len() - 1);
            let class = &self.classes[looked];
            let heading = if chosen.is_some() {
                format!("Ascendancy: เลือกได้อีก {}", state.ascend_free)
            } else {
                "Ascendancy: เลือกหนึ่งสาย".to_owned()
            };
            layer.texts.push((heading, at([x, TITLE_HEIGHT + 80.0]), if state.ascend_free > 0 { GOLD } else { TEXT }));
            if chosen.is_none() {
                for (index, class) in self.classes.iter().enumerate() {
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
            layer.texts.push(("อาชีพนี้ยังไม่มี Ascendancy".to_owned(), at([x, TITLE_HEIGHT + 82.0]), DIM));
        }

        // What the taken nodes add up to, as many lines as there's room for.
        layer.sprites.push((&solids.edge, at([x, total]), [inner, 1.0]));
        layer.texts.push(("โบนัสรวมจากผัง".to_owned(), at([x, total + 5.0]), TEXT));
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

    fn draw_tip<'a>(&'a self, layer: &mut Layer<'a>, solids: &'a Solids, font: &Font, id: usize, cursor: [f32; 2]) {
        let Some(node) = self.tree.node(id) else { return };
        let kind = match node.kind {
            Kind::Small => "",
            Kind::Notable => "  (Notable)",
            Kind::Keystone => "  (Keystone)",
        };
        let mut lines = vec![(format!("{}{kind}", if node.kind == Kind::Keystone { &node.name } else { &node.th }), self.tree.color(node))];
        // What a keystone takes away reads red.
        lines.extend(self.tree.stat_lines(&node.stats).into_iter().map(|(text, good)| (text, if good { TEXT } else { RED })));
        if let Some(state) = self.state {
            let (path, enough) = self.planned(cursor);
            lines.push(match (state.has(id), enough) {
                (true, _) => ("เปิดแล้ว".to_owned(), GREEN),
                (_, true) => (format!("คลิกเพื่อเปิด ใช้ {} แต้ม", path.len()), GOLD),
                _ => (format!("แต้มไม่พอ ต้องใช้ {}", path.len()), RED),
            });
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
        boxes.push(("tree_fit".to_owned(), self.fit_box()));
        if let Some(state) = self.state {
            boxes.push(("tree_reset".to_owned(), self.reset_box()));
            if state.can_ascend {
                if state.ascendancy == 0 {
                    boxes.extend((0..self.classes.len()).map(|at| (format!("ascend_class_{}", at + 1), self.class_box(at))));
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

    const LINE_OF_52: &str = "[C4T]|0|47|15|16384|260000|3|2|1|520000|1";

    fn open(line: &str) -> Window {
        let mut window = Window { state: State::read(line).map(|(state, _)| state), ..Window::default() };
        window.show();
        window.fit();
        window
    }

    fn middle(window: &Window, name: &str) -> [f32; 2] {
        let [x, y, width, height] = window.button_boxes().into_iter().find(|(button, _)| button == name).unwrap_or_else(|| panic!("no {name}")).1;
        [x + width / 2.0, y + height / 2.0]
    }

    #[test]
    fn reads_the_servers_state() {
        let (state, open) = State::read(LINE_OF_52).unwrap();
        assert!(!open && state.can_ascend);
        assert_eq!((state.free, state.ascend_free, state.ascendancy, state.notables), (47, 3, 2, 1));
        assert_eq!((1..=56).filter(|&id| state.has(id)).collect::<Vec<_>>(), [1, 2, 3, 4, 45]);
        assert!(State::read("[C4T]|1|52|0|0|260000|4|0|0|520000|0").unwrap().1);
        assert_eq!(State::read("[Tree] hello"), None);
        assert_eq!(State::read("[C4T]|1|2"), None);
    }

    #[test]
    fn the_tree_is_whole() {
        let tree = Tree::load();
        for (index, node) in tree.nodes.iter().enumerate() {
            assert_eq!(node.id, index + 1);
            assert!(node.stats.keys().all(|key| tree.stats.contains_key(key)), "{}", node.name);
            assert!(node.at[0].hypot(node.at[1]) < REACH);
            assert!(!tree.path(|id| id == 0, node.id).is_empty(), "{} can't be reached", node.name);
            for other in &tree.nodes[..index] {
                let apart = (node.at[0] - other.at[0]).hypot(node.at[1] - other.at[1]);
                assert!(apart > node.kind.radius() + other.kind.radius(), "{} is on {}", node.name, other.name);
            }
        }
    }

    #[test]
    fn finds_the_shortest_way_in_the_order_it_can_be_taken() {
        let tree = Tree::load();
        assert_eq!(tree.path(|id| id == 0, 1), [1]);
        let path = tree.path(|id| id == 0, 6);
        assert_eq!((path.len(), path[0], path[4]), (5, 1, 6));
        // Node 5 is next to the next branch's 4 (12).
        assert_eq!(tree.path(|id| id == 0 || id == 5, 12), [12]);
        assert!(tree.path(|id| id <= 6, 6).is_empty());
    }

    #[test]
    fn a_click_takes_the_way_there_only_with_the_points_for_it() {
        let mut window = open("[C4T]|0|5|0|0|260000|4|0|0|520000|1");
        assert_eq!(window.click(middle(&window, "tree_node_2")).as_deref(), Some("@tree add 1 2"));
        assert_eq!(window.click(middle(&window, "tree_node_8")), None, "seven nodes, five points");
        // Nothing taken: nothing to reset.
        assert_eq!(window.click(middle(&window, "tree_reset")), None);
        assert_eq!(window.click(middle(&window, "tree_reset")), None);
    }

    #[test]
    fn a_reset_asks_twice() {
        let mut window = open(LINE_OF_52);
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
        let mut window = open("[C4T]|0|5|0|0|260000|1|0|0|520000|1");
        assert_eq!(window.click(middle(&window, "ascend_class_3")), None);
        assert_eq!(window.click(middle(&window, "ascend_choose")).as_deref(), Some("@ascend pick 3"));
        let mut window = open("[C4T]|0|5|0|0|260000|1|3|2|520000|1");
        assert_eq!(window.click(middle(&window, "ascend_notable_2")), None, "taken");
        assert_eq!(window.click(middle(&window, "ascend_notable_6")).as_deref(), Some("@ascend add 6"));
        // Another job has no ascendancy.
        let window = open("[C4T]|0|5|0|0|260000|1|0|0|520000|0");
        assert!(!window.button_boxes().iter().any(|(name, _)| name.starts_with("ascend")));
    }

    #[test]
    fn drags_and_zooms_on_the_pointer() {
        let mut window = open(LINE_OF_52);
        let from = middle(&window, "tree_node_9");
        window.press(from);
        window.drag_to([from[0] + 2.0, from[1]]);
        assert!(!window.drop_drag(), "a small slip is still a click");
        window.press(from);
        window.drag_to([from[0] + 40.0, from[1] + 10.0]);
        assert!(window.drop_drag());
        let to = middle(&window, "tree_node_9");
        assert!((to[0] - from[0] - 40.0).abs() < 0.1 && (to[1] - from[1] - 10.0).abs() < 0.1);
        let before = window.zoom();
        assert!(window.wheel(to, -2));
        assert!(window.zoom() > before);
        let after = middle(&window, "tree_node_9");
        assert!((after[0] - to[0]).abs() < 0.1 && (after[1] - to[1]).abs() < 0.1, "the node stays under the pointer");
        assert!(!window.wheel([0.0, 0.0], 1), "beside the window");
    }

    #[test]
    fn writes_stats_and_prices() {
        assert_eq!((stat_line("MaxHP %", 5), stat_line("CRI", -4)), ("MaxHP +5%".to_owned(), "CRI -4".to_owned()));
        assert_eq!([7, 1_000, 520_000, 1_234_567].map(grouped), ["7", "1,000", "520,000", "1,234,567"]);
    }
}
