//! What the hunting helper knows of this server (`helper_data.json`, written by dev/tools/gen_helper.py): where monsters live,
//! what potions do, the shops, and the ways between maps.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::sync::LazyLock;

use serde::Deserialize;

/// A connected piece of a map's ground; 0 when it isn't known.
type Piece = i32;

/// A warp in the file: its map and cell, where it leads, its reach each way, and the pieces of the maps it joins.
type WarpRow = (String, u16, u16, String, u16, u16, u16, u16, Piece, Piece);
/// One who takes you somewhere: map and cell, where to, and the pieces of the maps.
type ShipRow = (String, u16, u16, String, u16, u16, Piece, Piece);

#[derive(Deserialize)]
pub struct Data {
    /// The hunting maps and their monsters.
    pub maps: HashMap<String, Vec<u16>>,
    pub noteleport: HashSet<String>,
    pub noreturn: HashSet<String>,
    /// Name, level, and 0 ordinary, 1 a miniboss, 2 an MVP.
    pub mobs: HashMap<u16, (String, u16, u8)>,
    pub cards: HashSet<u32>,
    /// The status icon (0: none), seconds it lasts by level, and bits: 1 harmless, 2 heals.
    pub skills: HashMap<u16, (u16, Vec<u32>, u8)>,
    /// Name, bits (1 HP, 2 SP), seconds a buff lasts, the price in a shop (0: not sold).
    pub items: HashMap<u32, (String, u8, u32, u32)>,
    warps: Vec<WarpRow>,
    traps: Vec<(String, u16, u16, u16, u16)>,
    warpers: Vec<(String, u16, u16, Piece)>,
    warper: HashMap<String, (Vec<u8>, [u16; 2], Piece)>,
    ships: Vec<ShipRow>,
    pub shops: Vec<(String, u16, u16, Piece, Vec<u32>)>,
    pub kafras: Vec<(String, u16, u16, Piece)>,
    pub healers: Vec<(String, u16, u16, Piece)>,
}

pub static DATA: LazyLock<Data> = LazyLock::new(|| serde_json::from_str(include_str!("../helper_data.json")).expect("helper_data.json"));

/// One step of a way between maps.
#[derive(Debug, Clone, PartialEq)]
pub enum Leg {
    /// Walk into a warp.
    Warp { at: [i32; 2], span: i32, to: String },
    /// Ask the NPC there, picking the menu's lines (from 1) in turn.
    Npc { at: [i32; 2], menu: Vec<u8>, to: String },
}

impl Leg {
    pub fn to(&self) -> &str {
        match self {
            Self::Warp { to, .. } | Self::Npc { to, .. } => to,
        }
    }
}

// What a leg costs, in cells walked.
const WARP: u32 = 10;
const NPC: u32 = 50;
const DEADLY: u32 = 5000;

fn cells([x, y]: [u16; 2]) -> [i32; 2] {
    [x.into(), y.into()]
}

fn far(a: [i32; 2], b: [i32; 2]) -> i32 {
    (a[0] - b[0]).abs().max((a[1] - b[1]).abs())
}

impl Data {
    pub fn mob(&self, id: u16) -> &str {
        self.mobs.get(&id).map_or("?", |mob| &mob.0)
    }

    pub fn rank(&self, id: u16) -> u8 {
        self.mobs.get(&id).map_or(0, |mob| mob.2)
    }

    /// A town: a Warper stands there.
    pub fn town(&self, map: &str) -> bool {
        self.warpers.iter().any(|(town, ..)| town == map)
    }

    /// The cells of a map that take away whoever steps on them: the middle and how far to the sides.
    pub fn doors(&self, map: &str) -> Vec<([i32; 2], [i32; 2])> {
        let warps = self.warps.iter().filter(|warp| warp.0 == map).map(|warp| (cells([warp.1, warp.2]), cells([warp.6, warp.7])));
        warps.chain(self.traps.iter().filter(|trap| trap.0 == map).map(|trap| (cells([trap.1, trap.2]), cells([trap.3, trap.4])))).collect()
    }

    /// Whether a level isn't up to a map: its ordinary monsters are far above it.
    fn deadly(&self, map: &str, level: u16) -> bool {
        self.maps.get(map).is_some_and(|mobs| {
            let levels: Vec<u16> = mobs.iter().filter_map(|mob| self.mobs.get(mob)).filter(|mob| mob.2 == 0).map(|mob| mob.1).collect();
            !levels.is_empty() && levels.iter().sum::<u16>() / levels.len() as u16 > level + 25
        })
    }

    /// The way from here to a place `there` accepts (a map, and the piece of its ground arrived on). `steps` tells how far a cell
    /// of this map is to walk (none: no way). Empty when we're there already.
    pub fn route(&self, map: &str, steps: impl Fn([i32; 2]) -> Option<u32>, there: impl Fn(&str, Option<Piece>) -> bool, level: u16) -> Option<Vec<Leg>> {
        struct Stop {
            map: String,
            cell: [i32; 2],
            piece: Piece,
            from: Option<(usize, Leg)>,
        }
        if there(map, None) {
            return Some(Vec::new());
        }
        let mut stops = vec![Stop { map: map.to_owned(), cell: [0; 2], piece: 0, from: None }];
        let mut costs = vec![0u32];
        let mut known: HashMap<(String, [i32; 2]), usize> = HashMap::new();
        let mut open = BinaryHeap::from([(Reverse(0u32), 0usize)]);
        let mut done = HashSet::new();
        while let Some((Reverse(cost), at)) = open.pop() {
            if !done.insert(at) {
                continue;
            }
            let (here, cell, piece) = (stops[at].map.clone(), stops[at].cell, stops[at].piece);
            if at != 0 && there(&here, Some(piece)) {
                let (mut legs, mut at) = (Vec::new(), at);
                while let Some((before, leg)) = stops[at].from.take() {
                    legs.push(leg);
                    at = before;
                }
                legs.reverse();
                return Some(legs);
            }
            // How far something on this map is: walked for real here, as the crow flies on the maps after.
            let walk = |to: [i32; 2], ground: Piece| if at == 0 { steps(to) } else { (ground == piece || ground == 0).then(|| far(cell, to) as u32) };
            let mut ways: Vec<(u32, Leg, [i32; 2], Piece)> = Vec::new();
            for (_, x, y, to, tx, ty, wide, high, ground, arrives) in self.warps.iter().filter(|warp| warp.0 == here) {
                if let Some(steps) = walk(cells([*x, *y]), *ground) {
                    let leg = Leg::Warp { at: cells([*x, *y]), span: i32::from(*wide.min(high)), to: to.clone() };
                    ways.push((steps + WARP, leg, cells([*tx, *ty]), *arrives));
                }
            }
            for (_, x, y, to, tx, ty, ground, arrives) in self.ships.iter().filter(|ship| ship.0 == here) {
                if let Some(steps) = walk(cells([*x, *y]), *ground) {
                    ways.push((steps + NPC, Leg::Npc { at: cells([*x, *y]), menu: vec![1], to: to.clone() }, cells([*tx, *ty]), *arrives));
                }
            }
            for (_, x, y, ground) in self.warpers.iter().filter(|warper| warper.0 == here) {
                let Some(steps) = walk(cells([*x, *y]), *ground) else { continue };
                for (to, (menu, lands, arrives)) in &self.warper {
                    ways.push((steps + NPC, Leg::Npc { at: cells([*x, *y]), menu: menu.clone(), to: to.clone() }, cells(*lands), *arrives));
                }
            }
            for (more, leg, lands, arrives) in ways {
                let to = leg.to().to_owned();
                // Round what would kill us on the way, if there's another.
                let total = cost + more + if self.deadly(&to, level) && !there(&to, Some(arrives)) { DEADLY } else { 0 };
                let next = *known.entry((to.clone(), lands)).or_insert_with(|| {
                    stops.push(Stop { map: to, cell: lands, piece: arrives, from: None });
                    costs.push(u32::MAX);
                    stops.len() - 1
                });
                if total < costs[next] {
                    costs[next] = total;
                    stops[next].from = Some((at, leg));
                    open.push((Reverse(total), next));
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_way_to_a_hunting_map_and_back_to_a_town() {
        let way = DATA.route("prontera", |_| Some(5), |map, _| map == "moc_pryd03", 260).unwrap();
        assert!(matches!(&way[..], [Leg::Npc { to, .. }] if to == "moc_pryd03"), "{way:?}");
        assert_eq!(DATA.route("prontera", |_| Some(5), |map, _| map == "prontera", 260), Some(Vec::new()));
        let way = DATA.route("moc_pryd02", |_| Some(5), |map, _| DATA.town(map), 260).unwrap();
        assert!(way.last().is_some_and(|leg| DATA.town(leg.to())), "{way:?}");
        assert!(DATA.route("prontera", |_| Some(5), |map, _| map == "no_such_map", 260).is_none());
        // Shut in: no way out.
        assert!(DATA.route("prontera", |_| None, |map, _| map == "moc_pryd03", 260).is_none());
    }

    #[test]
    fn knows_the_monsters_and_the_shops() {
        assert_eq!(DATA.mob(1002), "Poring");
        assert_eq!(DATA.rank(1039), 2, "Baphomet");
        assert_eq!(DATA.items[&502].1, 1);
        assert_eq!(DATA.items[&505].1, 2);
        assert!(DATA.shops.iter().any(|shop| shop.0 == "prontera" || shop.0.starts_with("prt_")));
        assert!(DATA.town("izlude") && !DATA.doors("moc_pryd03").is_empty());
    }
}
