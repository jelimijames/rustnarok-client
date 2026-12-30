//! The helper's trip to town: home, the healer, the storage, the shops, and back to the hunt.

use std::collections::{HashSet, VecDeque};
use std::time::{Duration, Instant};

use super::data::{DATA, Leg};
use super::{BUTTERFLY_WING, FLY_WING, Going, Mode, apart, carried, go, percent, set_mode, since};
use crate::{DialogButton, Game, MONSTER, PLAYER, WARP_JOB, map_key, net, world};

#[derive(Debug, Clone, Copy, PartialEq)]
enum Goal {
    Town,
    Heal,
    Store,
    Buy,
    Hunt,
}

/// What an NPC is talked to for.
enum Want<'a> {
    /// These lines of its menus, one after another (from 1).
    Lines(&'a [u8]),
    Storage,
    Shop,
    /// Just a word.
    Word,
}

pub struct Trip {
    pub doing: String,
    why: String,
    goals: VecDeque<Goal>,
    /// The way worked out last: on which map, and when.
    route: Option<(String, Vec<Leg>, Instant)>,
    /// Standing in a warp or before an NPC with nothing happening, since when.
    waits: Option<Instant>,
    fails: u8,
    wings: u8,
    winged: Option<Instant>,
    /// The talk under way: when we last spoke up, when we last answered, how often we began, and the menu lines picked.
    talked: Option<Instant>,
    answered: Option<Instant>,
    talks: u8,
    line: usize,
    /// Slots already put in the storage.
    put: HashSet<u16>,
    buys: u8,
    bought: Option<Instant>,
}

impl Trip {
    fn with(why: &str, goals: &[Goal]) -> Self {
        Self {
            doing: String::new(),
            why: why.to_owned(),
            goals: goals.iter().copied().collect(),
            route: None,
            waits: None,
            fails: 0,
            wings: 0,
            winged: None,
            talked: None,
            answered: None,
            talks: 0,
            line: 0,
            put: HashSet::new(),
            buys: 0,
            bought: None,
        }
    }

    pub fn new(why: &str, back: bool) -> Self {
        if back {
            Self::with(why, &[Goal::Town, Goal::Heal, Goal::Store, Goal::Buy, Goal::Hunt])
        } else {
            Self::with(why, &[Goal::Town, Goal::Heal, Goal::Store])
        }
    }

    pub fn to_hunt() -> Self {
        Self::with("", &[Goal::Hunt])
    }

    /// On to the next errand.
    fn next(&mut self) {
        self.goals.pop_front();
        (self.route, self.waits, self.fails) = (None, None, 0);
        (self.talked, self.answered, self.talks, self.line) = (None, None, 0, 0);
    }
}

/// Shuts what an errand left open. True when nothing is.
fn shut(game: &mut Game) -> bool {
    if game.shop.is_some() {
        game.close_shop();
    } else if game.deal_choice.is_some() {
        game.close_deal_choice();
    } else if game.storage.frame.open {
        let _ = game.session.close_storage();
    } else if let Some(dialog) = &game.dialog {
        if dialog.menu.is_some() {
            game.choose(true);
        } else if dialog.button != DialogButton::None {
            game.press_dialog_button(true);
        } else {
            game.dismiss_dialog();
        }
    } else {
        return true;
    }
    false
}

/// Talks to the NPC at a cell, a step at a time.
fn converse(game: &mut Game, trip: &mut Trip, at: [i32; 2], want: &Want, now: Instant, messages: &[String]) {
    if since(trip.answered, now) < Duration::from_millis(450) {
        return;
    }
    if game.deal_choice.is_some() {
        trip.answered = Some(now);
        return if matches!(want, Want::Shop) { game.choose_deal(false) } else { game.close_deal_choice() };
    }
    if let Some(dialog) = &mut game.dialog {
        trip.answered = Some(now);
        if let Some(menu) = &mut dialog.menu {
            let picked = match want {
                Want::Lines(lines) => lines.get(trip.line).map(|line| usize::from(*line) - 1),
                Want::Storage => menu.items.iter().position(|line| line.contains("คลัง") || line.to_lowercase().contains("storage")),
                _ => None,
            };
            trip.line += 1;
            let picked = picked.filter(|at| *at < menu.items.len());
            menu.selected = picked.unwrap_or(0);
            game.choose(picked.is_none());
        } else if dialog.button != DialogButton::None {
            game.press_dialog_button(true);
        } else if since(trip.talked, now) > Duration::from_secs(6) {
            game.dismiss_dialog();
        }
        return;
    }
    if since(trip.talked, now) < Duration::from_secs(3) {
        return;
    }
    let near = game.units.iter().filter(|(_, unit)| !matches!(unit.kind, MONSTER | PLAYER) && unit.job != WARP_JOB && apart(unit.cell, at) <= 1);
    if let Some((&id, _)) = near.min_by_key(|(id, unit)| (apart(unit.cell, at), **id)) {
        (trip.talked, trip.answered, trip.line) = (Some(now), Some(now), 0);
        trip.talks += 1;
        game.talk_to(id, messages);
    }
}

/// Goes by warps and Warpers to where `there` says.
fn travel(game: &mut Game, trip: &mut Trip, there: impl Fn(&str) -> bool, now: Instant, messages: &[String]) -> Going {
    let here = map_key(&game.map);
    if there(&here) {
        return Going::There;
    }
    if trip.route.as_ref().is_none_or(|(map, _, at)| *map != here || now.saturating_duration_since(*at) > Duration::from_secs(40)) {
        let counts = world::walk_counts(&game.world.gat, game.player.cell);
        let steps = |cell: [i32; 2]| (-2..=2).flat_map(|x| (-2..=2).map(move |y| [cell[0] + x, cell[1] + y])).filter_map(&counts).min();
        let level = game.status.get(&net::STATUS_BASE_LEVEL).copied().unwrap_or(1) as u16;
        let Some(legs) = DATA.route(&here, steps, |map, _| there(map), level) else { return Going::NoWay };
        if trip.route.as_ref().is_none_or(|(map, ..)| *map != here) {
            (trip.talked, trip.talks, trip.line, trip.waits) = (None, 0, 0, None);
        }
        trip.route = Some((here, legs, now));
    }
    let Some(leg) = trip.route.as_ref().and_then(|(_, legs, _)| legs.first()).cloned() else { return Going::NoWay };
    let (at, reach) = match &leg {
        Leg::Warp { at, .. } => (*at, i32::from(!game.world.gat.walkable(*at))),
        Leg::Npc { at, .. } => (*at, 3),
    };
    // A talk under way isn't walked off from.
    let going =
        if matches!(leg, Leg::Npc { .. }) && apart(game.player.cell, at) <= 4 && !game.player.moving() { Going::There } else { go(game, at, reach, now) };
    match (going, &leg) {
        (Going::There, Leg::Npc { menu, .. }) => {
            converse(game, trip, at, &Want::Lines(menu), now, messages);
            if trip.talks > 4 {
                return Going::NoWay;
            }
        }
        (Going::There, Leg::Warp { .. }) => {
            if now.saturating_duration_since(*trip.waits.get_or_insert(now)) > Duration::from_secs(5) {
                return Going::NoWay;
            }
        }
        (Going::NoWay, _) => return Going::NoWay,
        (Going::Walking, _) => trip.waits = None,
    }
    Going::Walking
}

/// The slots to put away: what was picked up on the hunt, but nothing the preset uses.
pub(super) fn spare(game: &Game) -> Vec<(u16, u32)> {
    let helper = &game.helper;
    let preset = helper.settings.preset();
    let used = |item: &u32| {
        [&preset.hp_items, &preset.sp_items, &preset.foods, &preset.back_items].iter().any(|items| items.contains(item))
            || preset.buy.iter().any(|(bought, _)| bought == item)
            || [FLY_WING, BUTTERFLY_WING].contains(item)
    };
    let items = game.inventory.items.iter().filter(|item| item.worn == 0 && item.switch == 0 && !item.favorite && item.kind != net::ITEM_AMMO);
    items
        .filter(|item| !used(&item.id) && (!helper.carried.contains(&item.id) || preset.loot_items.contains(&item.id)))
        .map(|item| (item.index, item.amount.into()))
        .collect()
}

/// What is still to buy: only what shops have.
fn needs(game: &Game) -> Vec<(u32, u32)> {
    let items = carried(game);
    let sold = |item: &u32| DATA.shops.iter().any(|shop| shop.4.contains(item));
    let list = game.helper.settings.preset().buy.iter().map(|&(item, want)| (item, u32::from(want).saturating_sub(items.get(&item).map_or(0, |have| have.1))));
    list.filter(|(item, short)| *short > 0 && sold(item)).collect()
}

/// The nearest of some places on this map.
fn nearest<'a>(game: &Game, places: impl Iterator<Item = (&'a String, u16, u16)>) -> Option<[i32; 2]> {
    let here = map_key(&game.map);
    places.filter(|(map, ..)| **map == here).map(|(_, x, y)| [i32::from(x), i32::from(y)]).min_by_key(|at| apart(*at, game.player.cell))
}

pub fn step(game: &mut Game, now: Instant, messages: &[String]) {
    let Some(mut trip) = game.helper.trip.take() else { return };
    let end = run(game, &mut trip, now, messages);
    if game.helper.mode != Mode::Full {
        return;
    }
    match end {
        None => game.helper.trip = Some(trip),
        Some(End::Done) => {
            game.helper.had.clear();
            game.helper.way = None;
            game.helper.brain.busy_at = Some(now);
        }
        Some(End::Stop(why)) => set_mode(game, Mode::Off, &why),
    }
}

enum End {
    Done,
    Stop(String),
}

fn run(game: &mut Game, trip: &mut Trip, now: Instant, messages: &[String]) -> Option<End> {
    let Some(goal) = trip.goals.front().copied() else {
        return Some(End::Stop(format!("กลับเมืองแล้ว ({})", trip.why)));
    };
    let here = map_key(&game.map);
    let why = if trip.why.is_empty() { String::new() } else { format!(" ({})", trip.why) };
    match goal {
        Goal::Town => {
            trip.doing = format!("กลับเมือง{why}");
            if DATA.town(&here) {
                trip.next();
                return None;
            }
            if since(trip.winged, now) < Duration::from_secs(5) {
                return None;
            }
            if let Some(&(wing, _)) = carried(game).get(&BUTTERFLY_WING)
                && !DATA.noreturn.contains(&here)
                && trip.wings < 2
            {
                (trip.wings, trip.winged) = (trip.wings + 1, Some(now));
                game.use_item(wing, &[]);
                return None;
            }
            match travel(game, trip, |map| DATA.town(map), now, messages) {
                Going::NoWay => return retry(trip, "หาทางกลับเมืองไม่ได้ (ไม่มี Butterfly Wing)"),
                Going::There => trip.next(),
                Going::Walking => {}
            }
        }
        Goal::Heal => {
            trip.doing = "ไปหา Healer".into();
            let well = percent(game, net::STATUS_HP, net::STATUS_MAX_HP) >= 95 && percent(game, net::STATUS_SP, net::STATUS_MAX_SP) >= 95;
            let healer = nearest(game, DATA.healers.iter().map(|npc| (&npc.0, npc.1, npc.2)));
            // Buffs raise the most HP at the same time, so a word is enough even when it isn't all back.
            let healed = trip.talks > 0 && since(trip.talked, now) > Duration::from_millis(1500);
            let Some(at) = healer.filter(|_| !well && !healed) else {
                if shut(game) {
                    trip.next();
                }
                return None;
            };
            match approach(game, at, now) {
                Going::There => converse(game, trip, at, &Want::Word, now, messages),
                Going::NoWay => trip.next(),
                Going::Walking => {}
            }
        }
        Goal::Store => {
            trip.doing = "ฝากของเข้าคลัง".into();
            let items: Vec<(u16, u32)> = spare(game).into_iter().filter(|(index, _)| !trip.put.contains(index)).collect();
            let kafra = nearest(game, DATA.kafras.iter().map(|npc| (&npc.0, npc.1, npc.2)));
            let done = items.is_empty() || !game.helper.settings.preset().store || trip.talks > 3;
            let Some(at) = kafra.filter(|_| !done) else {
                if since(trip.answered, now) > Duration::from_millis(500) {
                    trip.answered = Some(now);
                    if shut(game) {
                        trip.next();
                    }
                }
                return None;
            };
            if game.storage.frame.open {
                if since(trip.answered, now) > Duration::from_millis(200) && !game.storage.loading {
                    trip.answered = Some(now);
                    let (index, amount) = items[0];
                    trip.put.insert(index);
                    let _ = game.session.put_in_storage(index, amount);
                }
                return None;
            }
            match approach(game, at, now) {
                Going::There => converse(game, trip, at, &Want::Storage, now, messages),
                Going::NoWay => trip.next(),
                Going::Walking => {}
            }
        }
        Goal::Buy => return shopping(game, trip, now, messages),
        Goal::Hunt => {
            let hunt = game.helper.hunt.clone();
            trip.doing = format!("ไปที่ล่า {hunt}");
            if !trip.why.is_empty() && here != hunt {
                // Setting out as badly off as it came would only bring it back.
                let (preset, items) = (game.helper.settings.preset(), carried(game));
                let none = |list: &[u32]| !list.is_empty() && !list.iter().any(|item| items.contains_key(item));
                if preset.back_potions && (none(&preset.hp_items) || none(&preset.sp_items)) {
                    return Some(End::Stop("ยาหมดและซื้อเพิ่มไม่ได้ (เช็กรายการซื้อ เงิน และช่องว่างในกระเป๋า)".into()));
                }
                if preset.back_weight > 0 && percent(game, net::STATUS_WEIGHT, net::STATUS_MAX_WEIGHT) >= preset.back_weight.into() {
                    return Some(End::Stop("ของยังหนักอยู่หลังฝากแล้ว".into()));
                }
                trip.why.clear();
            }
            match travel(game, trip, |map| map == hunt, now, messages) {
                Going::There => {
                    shut(game);
                    return Some(End::Done);
                }
                Going::NoWay => return retry(trip, &format!("หาทางไป {hunt} ไม่ได้")),
                Going::Walking => {}
            }
        }
    }
    None
}

/// Walks up to an NPC, close enough to talk.
fn approach(game: &mut Game, at: [i32; 2], now: Instant) -> Going {
    if apart(game.player.cell, at) <= 4 && !game.player.moving() { Going::There } else { go(game, at, 3, now) }
}

/// No way just now: worked out again a few times, then it stops.
fn retry(trip: &mut Trip, why: &str) -> Option<End> {
    (trip.route, trip.waits, trip.talks) = (None, None, 0);
    trip.fails += 1;
    (trip.fails > 3).then(|| End::Stop(why.to_owned()))
}

fn shopping(game: &mut Game, trip: &mut Trip, now: Instant, messages: &[String]) -> Option<End> {
    trip.doing = "ซื้อของ".into();
    if since(trip.bought, now) < Duration::from_millis(1500) {
        return None;
    }
    let list = needs(game);
    let Some(&(first, _)) = list.first().filter(|_| trip.buys < 6) else {
        if since(trip.answered, now) > Duration::from_millis(500) {
            trip.answered = Some(now);
            if shut(game) {
                trip.next();
            }
        }
        return None;
    };
    if let Some(shop) = &game.shop {
        let mut zeny = shop.zeny;
        let mut basket: Vec<(u32, u16)> = Vec::new();
        for (item, short) in &list {
            if let Some(offer) = shop.offers.iter().find(|offer| offer.item == *item) {
                let price = u64::from(offer.price).max(1);
                let count = u64::from(*short).min(zeny / price).min(30_000);
                zeny -= count * price;
                if count > 0 {
                    basket.push((*item, count as u16));
                }
            }
        }
        (trip.bought, trip.buys) = (Some(now), trip.buys + 1);
        (trip.talked, trip.talks) = (None, 0);
        if basket.is_empty() {
            trip.buys = u8::MAX;
            game.chat_line("ผู้ช่วยล่า: เงินไม่พอซื้อของตามรายการ".to_owned(), crate::CHAT_ERROR);
            return None;
        }
        let _ = game.session.buy(&basket);
        return None;
    }
    // One that has the most of the list, on this map; else on another.
    let sells = |goods: &Vec<u32>| goods.contains(&first);
    let here = map_key(&game.map);
    let shop =
        DATA.shops.iter().filter(|shop| shop.0 == here && sells(&shop.4)).max_by_key(|shop| list.iter().filter(|(item, _)| shop.4.contains(item)).count());
    if let Some((_, x, y, ..)) = shop {
        let at = [i32::from(*x), i32::from(*y)];
        match approach(game, at, now) {
            Going::There => converse(game, trip, at, &Want::Shop, now, messages),
            Going::NoWay => trip.fails += 4,
            Going::Walking => {}
        }
        if trip.fails > 3 || trip.talks > 4 {
            trip.next();
        }
        return None;
    }
    match travel(game, trip, |map| DATA.shops.iter().any(|shop| shop.0 == map && sells(&shop.4)), now, messages) {
        Going::NoWay => retry(trip, "หาทางไปร้านไม่ได้"),
        _ => None,
    }
}
