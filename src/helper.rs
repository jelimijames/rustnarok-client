//! The hunting helper: it fights for the player by rules the player sets in its window (`ui/helper_window.rs`). In one mode it
//! plays by itself; in the other the player walks and it hits whatever comes in reach. Whoever walks by hand takes the walking
//! back until they turn it on again. It does only what a player can, through the game's own actions.
//!
//! `Brain::decide` picks the next thing to do from a `View` of the game (no game needed: the tests are at the end); `step` makes
//! the view and does what was decided; `trip.rs` goes to town and back.

pub mod data;
mod trip;

use std::collections::{HashMap, HashSet, VecDeque};
use web_time::{Duration, Instant};

use rustnarok_client::map::Gat;
use serde::{Deserialize, Serialize};

use crate::{CHAT_ERROR, Game, MONSTER, PLAYER, Pending, SkillTarget, control, map_key, net, settings_path, skill_in_reach, whole_ms, world};
use data::DATA;

const FLY_WING: u32 = 601;
const BUTTERFLY_WING: u32 = 602;
const TELEPORT: u16 = 26;
/// The status icon of the wait after a skill (EFST_POSTDELAY).
const POSTDELAY: u16 = 46;
/// Items memories, rifts, seals and Ymir leave.
pub const TREASURE: std::ops::RangeInclusive<u32> = 750041..=750099;
/// How far the helper sees (cells).
const SIGHT: i32 = 14;
const NEVER: Duration = Duration::from_secs(1_000_000);

// ---- what the player sets ----

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Mode {
    #[default]
    Off,
    /// The player walks, the helper fights.
    Assist,
    /// The helper does it all.
    Full,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Style {
    Plain,
    Skill,
    #[default]
    Both,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Wing {
    #[default]
    No,
    Fly,
    Teleport,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Loot {
    No,
    #[default]
    All,
    List,
}

/// Whom an attack rule is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Who {
    #[default]
    All,
    Mob(u16),
    /// This many or more on us.
    Crowd(u8),
    Boss,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Rule {
    pub skill: u16,
    pub level: u16,
    pub who: Who,
    /// How many times on one monster; 0: until it's dead.
    pub times: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Buff {
    pub skill: u16,
    pub level: u16,
    /// For a friend: only under this HP % (0: kept up by time).
    pub below: u8,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preset {
    /// Where to hunt; empty: where it's turned on.
    pub map: String,
    pub all: bool,
    pub targets: Vec<u16>,
    pub hit_back: bool,
    /// Also monsters somebody else fights.
    pub steal: bool,
    pub minibosses: bool,
    pub mvps: bool,

    pub style: Style,
    pub rules: Vec<Rule>,
    pub sp_stop: u8,

    pub buffs: Vec<Buff>,
    pub friend_buffs: Vec<Buff>,
    /// Whom to buff; empty: the whole party.
    pub friends: Vec<String>,
    pub eat: bool,
    pub foods: Vec<u32>,

    pub hp_items: Vec<u32>,
    pub hp_at: u8,
    pub sp_items: Vec<u32>,
    pub sp_at: u8,
    pub sit: bool,
    pub sit_hp: u8,
    pub sit_sp: u8,
    pub stand_hp: u8,
    pub stand_sp: u8,

    pub search: Wing,
    pub search_s: u8,
    pub flee: Wing,
    pub flee_hp: u8,
    pub flee_sp: u8,
    pub flee_mobs: Vec<u16>,
    pub flee_minibosses: bool,
    pub flee_mvps: bool,
    /// Flee with more than this many on us; 0: never.
    pub flee_crowd: u8,
    pub flee_assist: bool,

    pub loot: Loot,
    pub loot_items: Vec<u32>,
    pub loot_cards: bool,
    pub loot_treasure: bool,
    pub loot_weight: u8,
    pub loot_assist: bool,

    pub back_dead: bool,
    pub back_potions: bool,
    pub back_items: Vec<u32>,
    /// Back when this heavy, %; 0: never.
    pub back_weight: u8,
    /// In town: store, buy and go back to the hunt; else stay there.
    pub return_hunt: bool,
    pub store: bool,
    pub buy: Vec<(u32, u16)>,
}

impl Default for Preset {
    fn default() -> Self {
        Self {
            map: String::new(),
            all: true,
            targets: Vec::new(),
            hit_back: true,
            steal: false,
            minibosses: false,
            mvps: false,
            style: Style::Both,
            rules: Vec::new(),
            sp_stop: 20,
            buffs: Vec::new(),
            friend_buffs: Vec::new(),
            friends: Vec::new(),
            eat: false,
            foods: Vec::new(),
            hp_items: Vec::new(),
            hp_at: 60,
            sp_items: Vec::new(),
            sp_at: 20,
            sit: true,
            sit_hp: 40,
            sit_sp: 15,
            stand_hp: 90,
            stand_sp: 80,
            search: Wing::No,
            search_s: 10,
            flee: Wing::Fly,
            flee_hp: 25,
            flee_sp: 0,
            flee_mobs: Vec::new(),
            flee_minibosses: false,
            flee_mvps: true,
            flee_crowd: 0,
            flee_assist: false,
            loot: Loot::All,
            loot_items: Vec::new(),
            loot_cards: true,
            loot_treasure: true,
            loot_weight: 85,
            loot_assist: true,
            back_dead: true,
            back_potions: true,
            back_items: Vec::new(),
            back_weight: 88,
            return_hunt: true,
            store: true,
            buy: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub chosen: usize,
    pub presets: [Preset; 3],
}

impl Settings {
    fn path(character: &str) -> Option<std::path::PathBuf> {
        settings_path(&format!("helper_{character}.json"))
    }

    pub fn load(character: &str) -> Self {
        let text = Self::path(character).and_then(|path| rustnarok_client::files::read_to_string(path).ok()).unwrap_or_default();
        let mut settings: Self = serde_json::from_str(&text).unwrap_or_default();
        settings.chosen = settings.chosen.min(2);
        settings
    }

    pub fn save(&self, character: &str) {
        if let (Some(path), Ok(text)) = (Self::path(character), serde_json::to_string_pretty(self)) {
            let _ = path.parent().map_or(Ok(()), rustnarok_client::files::create_dir_all).and_then(|()| rustnarok_client::files::write(path, text));
        }
    }

    pub fn preset(&self) -> &Preset {
        &self.presets[self.chosen]
    }

    pub fn preset_mut(&mut self) -> &mut Preset {
        &mut self.presets[self.chosen]
    }
}

// ---- what it sees ----

#[derive(Debug, Clone, Default)]
pub struct Foe {
    pub id: u32,
    pub job: u16,
    pub cell: [i32; 2],
    pub cells: i32,
    /// Steps to walk there; none: no way near.
    pub steps: Option<i32>,
    /// A plain attack reaches it from here.
    pub plain: bool,
    /// So does the skill of each rule.
    pub reach: Vec<bool>,
    pub on_us: bool,
    /// Somebody else fights it, and we don't.
    pub theirs: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Friend {
    pub id: u32,
    pub hp: i32,
    /// The skill of each friend buff reaches them from here.
    pub reach: Vec<bool>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Known {
    pub kind: u32,
    pub level: u16,
    pub sp: i32,
    pub ready: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct Drop {
    pub id: u32,
    pub item: u32,
    pub steps: i32,
}

#[derive(Debug, Clone, Default)]
pub struct View {
    pub full: bool,
    /// Percent.
    pub hp: i32,
    pub sp: i32,
    pub weight: i32,
    pub sp_points: i32,
    /// Raw HP and SP, to see them rise.
    pub health: [i64; 2],
    pub foes: Vec<Foe>,
    pub friends: Vec<Friend>,
    pub skills: HashMap<u16, Known>,
    /// Status icons on us.
    pub icons: HashSet<u16>,
    pub items: HashMap<u32, (u16, u32)>,
    pub drops: Vec<Drop>,
    pub sitting: bool,
    pub walking: bool,
    /// Casting, in a motion, or waiting out a skill's delay.
    pub busy: bool,
    pub attacking: Option<u32>,
    pub noteleport: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Aim {
    Me,
    Unit(u32),
    Cell([i32; 2]),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Act {
    None,
    Item(u32),
    Skill {
        skill: u16,
        level: u16,
        aim: Aim,
    },
    Attack(u32),
    StopAttack,
    Approach([i32; 2]),
    PickUp(u32),
    Sit,
    Stand,
    /// Walk somewhere else to look for monsters.
    Roam,
}

// ---- how it decides ----

#[derive(Debug, Default)]
pub struct Brain {
    pub target: Option<u32>,
    target_since: Option<Instant>,
    /// Our last hit on it.
    pub last_hit: Option<Instant>,
    /// The attack we asked for (another one is the player's).
    pub attacked: Option<u32>,
    /// How often each rule was used on the target.
    used: HashMap<usize, u8>,
    last_rule: Option<usize>,
    /// Monsters that can't be got at, until when.
    left_alone: HashMap<u32, Instant>,
    /// Skills the server keeps refusing: how often in a row, and when last.
    refused: HashMap<u16, (u8, Instant)>,
    /// When a buff was last cast on whom (0: us), and whether its icon has shown since.
    cast: HashMap<(u16, u32), (Instant, bool)>,
    eaten: HashMap<u32, Instant>,
    drunk: Option<Instant>,
    fled: Option<Instant>,
    /// Sitting to rest: since when, and the HP and SP then.
    resting: Option<(Instant, [i64; 2])>,
    /// Sitting brought nothing: not again until then.
    restless: Option<Instant>,
    /// When there was last something to do here.
    pub busy_at: Option<Instant>,
    pub doing: String,
}

fn since(at: Option<Instant>, now: Instant) -> Duration {
    at.map_or(NEVER, |at| now.saturating_duration_since(at))
}

impl Brain {
    /// The server refused a skill: it didn't count, and one refused again and again is let be for a while.
    pub fn refuse(&mut self, skill: u16, now: Instant) {
        if let Some(used) = self.last_rule.take().and_then(|rule| self.used.get_mut(&rule)) {
            *used = used.saturating_sub(1);
        }
        self.cast.retain(|(cast, _), _| *cast != skill);
        let (times, at) = self.refused.entry(skill).or_insert((0, now));
        (*times, *at) = (times.saturating_add(1), now);
    }

    fn usable(&self, skill: u16, level: u16, view: &View, now: Instant) -> bool {
        let shunned = self.refused.get(&skill).is_some_and(|(times, at)| {
            let wait = if *times < 4 { 400 } else { 20_000 };
            now.saturating_duration_since(*at) < Duration::from_millis(wait)
        });
        // ponytail: the server tells the SP of the learnt level only; a lower level costs that or less.
        !shunned && view.skills.get(&skill).is_some_and(|known| known.ready && known.level >= level && known.sp <= view.sp_points)
    }

    fn forget_target(&mut self) {
        self.target = None;
        self.used.clear();
        self.last_rule = None;
    }

    fn say(&mut self, doing: impl Into<String>) {
        self.doing = doing.into();
    }

    /// A wing or Teleport, when it can be used now.
    fn away(&mut self, wing: Wing, view: &View, now: Instant) -> Option<Act> {
        if view.noteleport || since(self.fled, now) < Duration::from_millis(1500) {
            return None;
        }
        let act = match wing {
            Wing::No => return None,
            Wing::Teleport if self.usable(TELEPORT, 1, view, now) => Act::Skill { skill: TELEPORT, level: 1, aim: Aim::Me },
            // Without the skill (or its SP) a wing does.
            _ if view.items.contains_key(&FLY_WING) => Act::Item(FLY_WING),
            _ => return None,
        };
        // Neither goes off while sitting.
        if view.sitting && act != Act::Item(FLY_WING) {
            return Some(Act::Stand);
        }
        self.fled = Some(now);
        self.busy_at = Some(now);
        self.forget_target();
        Some(act)
    }

    fn danger(preset: &Preset, view: &View) -> Option<String> {
        let on_us = view.foes.iter().filter(|foe| foe.on_us).count();
        if on_us > 0 && view.hp < preset.flee_hp.into() {
            return Some(format!("HP เหลือ {}%", view.hp));
        }
        if on_us > 0 && view.sp < preset.flee_sp.into() {
            return Some(format!("SP เหลือ {}%", view.sp));
        }
        if preset.flee_crowd > 0 && on_us > preset.flee_crowd.into() {
            return Some(format!("มอนรุม {on_us} ตัว"));
        }
        let feared = |foe: &&Foe| {
            let rank = DATA.rank(foe.job);
            preset.flee_mobs.contains(&foe.job) || rank == 1 && preset.flee_minibosses || rank == 2 && preset.flee_mvps
        };
        view.foes.iter().filter(|foe| foe.cells <= SIGHT).find(feared).map(|foe| format!("เจอ {}", DATA.mob(foe.job)))
    }

    /// Whether a buff on somebody has run out: by its icon on us when it has one, else by its time.
    fn worn_off(&self, buff: &Buff, on: u32, view: &View, now: Instant) -> bool {
        let (icon, lasts, _) = DATA.skills.get(&buff.skill).cloned().unwrap_or_default();
        let shown = on == 0 && icon != 0 && view.icons.contains(&icon);
        let seconds = lasts.get(usize::from(buff.level.max(1)) - 1).or(lasts.last()).copied().unwrap_or(0).max(10);
        match self.cast.get(&(buff.skill, on)) {
            _ if shown => false,
            None => true,
            // Its icon came and went.
            Some((at, true)) => now.saturating_duration_since(*at) > Duration::from_secs(2),
            Some((at, false)) => now.saturating_duration_since(*at) > Duration::from_secs(u64::from(seconds).saturating_sub(3).max(8)),
        }
    }

    fn wanted(&self, preset: &Preset, foe: &Foe, now: Instant) -> bool {
        if self.left_alone.get(&foe.id).is_some_and(|until| now < *until) {
            return false;
        }
        let named = preset.targets.contains(&foe.job);
        let boss = match DATA.rank(foe.job) {
            0 => true,
            1 => preset.minibosses,
            _ => preset.mvps,
        };
        let listed = named || preset.all && boss;
        if foe.on_us { listed || preset.hit_back && boss } else { listed && (preset.steal || !foe.theirs) }
    }

    /// The first rule that can be used on a monster now; or, with none, whether one only waits (its cooldown).
    fn rule(&self, preset: &Preset, foe: &Foe, view: &View, now: Instant) -> (Option<usize>, bool) {
        if preset.style == Style::Plain || view.sp <= preset.sp_stop.into() {
            return (None, false);
        }
        let crowd = view.foes.iter().filter(|foe| foe.on_us).count();
        let mut waits = false;
        for (at, rule) in preset.rules.iter().enumerate() {
            let fits = match rule.who {
                Who::All => true,
                Who::Mob(job) => foe.job == job,
                Who::Crowd(many) => crowd >= many.into(),
                Who::Boss => DATA.rank(foe.job) > 0,
            };
            let used = if self.target == Some(foe.id) { self.used.get(&at).copied().unwrap_or(0) } else { 0 };
            if !fits || rule.times > 0 && used >= rule.times || !view.full && !foe.reach.get(at).copied().unwrap_or(false) {
                continue;
            }
            if self.usable(rule.skill, rule.level, view, now) {
                return (Some(at), false);
            }
            waits = true;
        }
        (None, waits)
    }

    /// Whether there is anything to do to a monster from here (standing still) or at all (walking by itself).
    fn workable(&self, preset: &Preset, foe: &Foe, view: &View, now: Instant) -> bool {
        if view.full {
            return foe.steps.is_some() || foe.plain;
        }
        foe.plain && (preset.style != Style::Skill || foe.on_us) || matches!(self.rule(preset, foe, view, now), (Some(_), _) | (_, true))
    }

    fn pick(&mut self, preset: &Preset, view: &View, now: Instant) -> Option<Foe> {
        // The player's own click goes first.
        let clicked = view.attacking.filter(|id| self.attacked != Some(*id));
        let best = view
            .foes
            .iter()
            .filter(|foe| Some(foe.id) == clicked || self.wanted(preset, foe, now) && self.workable(preset, foe, view, now))
            .min_by_key(|foe| (Some(foe.id) != clicked, self.target != Some(foe.id), !foe.on_us, foe.steps.unwrap_or(99).max(foe.cells), foe.id))?
            .clone();
        // One we chase gives way to one that hits us.
        let best = if !best.on_us && Some(best.id) != clicked && since(self.last_hit, now) > Duration::from_secs(3) {
            let near =
                view.foes.iter().filter(|foe| foe.on_us && self.wanted(preset, foe, now) && self.workable(preset, foe, view, now)).min_by_key(|foe| foe.cells);
            near.cloned().unwrap_or(best)
        } else {
            best
        };
        if self.target != Some(best.id) {
            self.forget_target();
            (self.target, self.target_since, self.last_hit) = (Some(best.id), Some(now), None);
        }
        Some(best)
    }

    fn fight(&mut self, preset: &Preset, foe: &Foe, view: &View, now: Instant) -> Act {
        self.busy_at = Some(now);
        self.say(format!("สู้กับ {}", DATA.mob(foe.job)));
        // No hit for long: it can't be got at.
        if since(self.target_since, now).min(since(self.last_hit, now)) > Duration::from_secs(9) {
            self.left_alone.insert(foe.id, now + Duration::from_secs(20));
            self.forget_target();
            return Act::StopAttack;
        }
        if view.busy {
            return Act::None;
        }
        let (rule, waits) = self.rule(preset, foe, view, now);
        if let Some(at) = rule {
            let rule = &preset.rules[at];
            let kind = view.skills[&rule.skill].kind;
            if kind == net::Skill::SELF && foe.cells > 2 {
                return Act::Approach(foe.cell);
            }
            *self.used.entry(at).or_insert(0) += 1;
            self.last_rule = Some(at);
            let aim = match kind {
                net::Skill::SELF => Aim::Me,
                net::Skill::GROUND => Aim::Cell(foe.cell),
                _ => Aim::Unit(foe.id),
            };
            return Act::Skill { skill: rule.skill, level: rule.level, aim };
        }
        // Skills alone: wait for the next one, though not while being hit with none to come.
        if preset.style == Style::Skill && (waits || !foe.on_us) {
            if !waits && view.sp > preset.sp_stop.into() {
                self.left_alone.insert(foe.id, now + Duration::from_secs(20));
                self.forget_target();
            }
            return if view.attacking.is_some() && view.attacking == self.attacked { Act::StopAttack } else { Act::None };
        }
        if !view.full && !foe.plain {
            return Act::None;
        }
        // Under way already; asked again when nothing came of it.
        if view.attacking == Some(foe.id) && since(self.last_hit, now).min(since(self.target_since, now)) < Duration::from_secs(4) {
            return Act::None;
        }
        self.attacked = Some(foe.id);
        Act::Attack(foe.id)
    }

    fn drink(&mut self, preset: &Preset, view: &View, now: Instant) -> Option<Act> {
        if since(self.drunk, now) < Duration::from_millis(350) {
            return None;
        }
        let needs = [(view.hp < preset.hp_at.into(), &preset.hp_items), (view.sp < preset.sp_at.into(), &preset.sp_items)];
        let item = needs.into_iter().filter(|(needs, _)| *needs).find_map(|(_, items)| items.iter().find(|item| view.items.contains_key(item)))?;
        self.drunk = Some(now);
        Some(Act::Item(*item))
    }

    fn rest(&mut self, preset: &Preset, view: &View, now: Instant) -> Option<Act> {
        let on_us = view.foes.iter().any(|foe| foe.on_us);
        if let Some((from, was)) = self.resting {
            let rested = view.hp >= preset.stand_hp.into() && view.sp >= preset.stand_sp.into();
            // Some curses and dances keep HP and SP from coming back.
            let idle = now.saturating_duration_since(from) > Duration::from_secs(25);
            if idle && view.health[0] <= was[0] && view.health[1] <= was[1] {
                self.restless = Some(now + Duration::from_secs(120));
            } else if idle {
                self.resting = Some((now, view.health));
            }
            if on_us || rested || !preset.sit || self.restless.is_some_and(|until| now < until) {
                self.resting = None;
                return Some(if view.sitting { Act::Stand } else { Act::None });
            }
            self.busy_at = Some(now);
            self.say("นั่งพัก");
            return Some(if view.sitting || view.busy { Act::None } else { Act::Sit });
        }
        let tired = view.hp < preset.sit_hp.into() || view.sp < preset.sit_sp.into();
        if preset.sit && tired && !on_us && self.restless.is_none_or(|until| now >= until) && !view.busy {
            self.resting = Some((now, view.health));
            self.forget_target();
            return Some(Act::StopAttack);
        }
        view.sitting.then_some(Act::Stand)
    }

    fn picks(preset: &Preset, item: u32) -> bool {
        match preset.loot {
            Loot::No => false,
            Loot::All => true,
            Loot::List => {
                preset.loot_items.contains(&item) || preset.loot_cards && DATA.cards.contains(&item) || preset.loot_treasure && TREASURE.contains(&item)
            }
        }
    }

    /// The next thing to do: flee > potions > friends' HP > buffs > what hits us > loot > rest > hunt > look around.
    pub fn decide(&mut self, preset: &Preset, view: &View, now: Instant) -> Act {
        for ((skill, on), (_, seen)) in &mut self.cast {
            *seen |= *on == 0 && DATA.skills.get(skill).is_some_and(|known| view.icons.contains(&known.0));
        }
        self.left_alone.retain(|_, until| now < *until);
        if view.foes.iter().all(|foe| Some(foe.id) != self.target) {
            self.forget_target();
        }
        if (view.full || preset.flee_assist)
            && let Some(why) = Self::danger(preset, view)
            && let Some(act) = self.away(preset.flee, view, now)
        {
            self.say(format!("หนี: {why}"));
            return act;
        }
        if let Some(act) = self.drink(preset, view, now) {
            return act;
        }
        // The player's walk goes first; in a motion nothing goes out anyway.
        if !view.full && view.walking {
            self.say("เดินอยู่");
            return Act::None;
        }
        // Skills need standing.
        if !view.sitting && !view.busy && view.sp > preset.sp_stop.into() {
            let reaches = |friend: &&Friend, at: usize| friend.reach.get(at).copied().unwrap_or(false);
            for heals in [true, false] {
                for (at, buff) in preset.friend_buffs.iter().enumerate().filter(|(_, buff)| (buff.below > 0) == heals) {
                    if !self.usable(buff.skill, buff.level, view, now) {
                        continue;
                    }
                    let needs = |friend: &&Friend| {
                        if heals { friend.hp > 0 && friend.hp < buff.below.into() } else { friend.hp > 0 && self.worn_off(buff, friend.id, view, now) }
                    };
                    if let Some(friend) = view.friends.iter().filter(|friend| reaches(friend, at)).filter(needs).min_by_key(|friend| friend.hp) {
                        self.cast.insert((buff.skill, friend.id), (now, false));
                        self.say("ใส่สกิลให้เพื่อน");
                        return Act::Skill { skill: buff.skill, level: buff.level, aim: Aim::Unit(friend.id) };
                    }
                }
            }
            if let Some(buff) = preset.buffs.iter().find(|buff| self.usable(buff.skill, buff.level, view, now) && self.worn_off(buff, 0, view, now)) {
                self.cast.insert((buff.skill, 0), (now, false));
                self.say("ใส่บัฟ");
                return Act::Skill { skill: buff.skill, level: buff.level, aim: Aim::Me };
            }
        }
        if preset.eat {
            let lasts = |item: &u32| Duration::from_secs(DATA.items.get(item).map_or(0, |known| known.2).max(60).into());
            let due = preset.foods.iter().find(|item| view.items.contains_key(item) && since(self.eaten.get(item).copied(), now) > lasts(item));
            if let Some(&item) = due {
                self.eaten.insert(item, now);
                return Act::Item(item);
            }
        }
        let hit = view.foes.iter().any(|foe| foe.on_us && self.wanted(preset, foe, now));
        if (hit || self.target.is_some())
            && self.resting.is_none()
            && !view.sitting
            && let Some(foe) = self.pick(preset, view, now)
        {
            return self.fight(preset, &foe, view, now);
        }
        if view.weight < preset.loot_weight.into() && (view.full || preset.loot_assist) && !view.sitting && self.resting.is_none() {
            // The player walks: only what lies at their feet.
            let most = if view.full { SIGHT } else { 1 };
            let drop = view.drops.iter().filter(|drop| drop.steps <= most && Self::picks(preset, drop.item)).min_by_key(|drop| (drop.steps, drop.id));
            if let Some(drop) = drop {
                self.busy_at = Some(now);
                self.say("เก็บของ");
                return Act::PickUp(drop.id);
            }
        }
        if view.full {
            if let Some(act) = self.rest(preset, view, now) {
                return act;
            }
        } else if view.sitting {
            self.say("ผู้เล่นนั่งอยู่");
            return Act::None;
        }
        if let Some(foe) = self.pick(preset, view, now) {
            return self.fight(preset, &foe, view, now);
        }
        if !view.full {
            self.say("รอมอนเข้าระยะ");
            return Act::None;
        }
        let from = *self.busy_at.get_or_insert(now);
        if preset.search != Wing::No && now.saturating_duration_since(from) >= Duration::from_secs(preset.search_s.max(2).into()) {
            self.say("วิงหามอน");
            if let Some(act) = self.away(preset.search, view, now) {
                return act;
            }
        }
        self.say("เดินหามอน");
        Act::Roam
    }
}

// ---- in the game ----

impl Game {
    /// What the helper's window shows of the game, while it's open.
    pub(crate) fn helper_sheet(&mut self) {
        if !self.helper_window.frame.open {
            return;
        }
        let party = self.party.iter().flat_map(|party| &party.members).filter(|member| member.info.account != self.account_id);
        let friends = party.map(|member| member.info.name.clone()).collect();
        let sheet = &mut self.helper_window.sheet;
        sheet.map = map_key(&self.map);
        sheet.level = self.status.get(&net::STATUS_BASE_LEVEL).copied().unwrap_or(1) as u16;
        sheet.skills.clone_from(&self.skills);
        sheet.friends = friends;
        sheet.items = self.inventory.items.iter().filter(|item| item.worn == 0).map(|item| item.id).collect();
    }
}

/// A walk of the helper's own on this map.
struct Way {
    map: String,
    to: [i32; 2],
    path: Vec<[i32; 2]>,
    asked: Instant,
    cell: [i32; 2],
    moved: Instant,
    stuck: u8,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Going {
    Walking,
    There,
    NoWay,
}

#[derive(Default)]
pub struct Helper {
    pub settings: Settings,
    pub mode: Mode,
    pub brain: Brain,
    /// Where the hunt is: the preset's map, else where it was turned on.
    hunt: String,
    trip: Option<trip::Trip>,
    way: Option<Way>,
    /// Places walked to while looking for monsters.
    been: VecDeque<[i32; 2]>,
    next: Option<Instant>,
    acted: Option<Instant>,
    /// The skill asked for last, waiting on its walk.
    aimed: Option<(u16, SkillTarget)>,
    /// Who hits us, and whom others hit: since when.
    hits: HashMap<u32, Instant>,
    theirs: HashMap<u32, Instant>,
    /// What was carried when it was turned on: that's not loot.
    carried: HashSet<u32>,
    /// Watched items carried since the last time in town.
    had: HashSet<u32>,
    deaths: VecDeque<Instant>,
    dead_since: Option<Instant>,
    /// Monsters hit by us and still up.
    struck: HashSet<u32>,
    /// Drops the server wouldn't give, and since when; and since when the bag takes no more.
    kept_back: HashMap<u32, Instant>,
    bag_full: Option<Instant>,
    /// When it last went to town because of what it carries.
    unloaded: Option<Instant>,
    pub kills: u32,
    pub began: Option<Instant>,
    /// Why it was last turned off, or gave the walking up.
    pub note: String,
}

impl Helper {
    pub fn new(character: &str) -> Self {
        Self { settings: Settings::load(character), ..Self::default() }
    }

    /// Whether an attack or skill under way is the helper's while the player does the walking: it must not walk for it.
    pub fn stays(&self, attack: Option<u32>, skill: Option<(u16, SkillTarget)>) -> bool {
        self.mode == Mode::Assist && (attack.is_some() && attack == self.brain.attacked || skill.is_some() && skill == self.aimed)
    }

    pub fn doing(&self) -> &str {
        match (self.mode, &self.trip) {
            (Mode::Off, _) => &self.note,
            (_, Some(trip)) => &trip.doing,
            _ => &self.brain.doing,
        }
    }

    /// A unit left the view: one we hit that died is a kill.
    pub fn gone(&mut self, id: u32, died: bool) {
        self.kills += u32::from(self.struck.remove(&id) && died);
    }

    /// A pickup's answer: what was refused isn't asked for again for a while.
    pub fn picked(&mut self, result: u8, asked: &HashSet<u32>) {
        const TOO_HEAVY: u8 = 2;
        const NO_ROOM: u8 = 4;
        if result == 0 {
            self.bag_full = None;
            return;
        }
        let now = Instant::now();
        self.kept_back.extend(asked.iter().map(|id| (*id, now)));
        if matches!(result, TOO_HEAVY | NO_ROOM) {
            self.bag_full = Some(now);
        }
    }

    /// Kills and minutes since it was turned on.
    pub fn tally(&self) -> String {
        format!("{} ตัว {} นาที", self.kills, self.began.map_or(0, |began| began.elapsed().as_secs() / 60))
    }

    pub fn refused(&mut self, skill: u16) {
        if self.mode != Mode::Off {
            self.brain.refuse(skill, Instant::now());
        }
    }
}

/// Which cells can be walked to within `reach` steps from `from`, round the doors.
fn around(gat: &Gat, from: [i32; 2], reach: i32, door: impl Fn([i32; 2]) -> bool) -> HashMap<[i32; 2], i32> {
    let mut steps = HashMap::from([(from, 0)]);
    let mut open = VecDeque::from([from]);
    while let Some(cell) = open.pop_front() {
        let next = steps[&cell] + 1;
        if next > reach {
            break;
        }
        for to in neighbours(gat, cell) {
            if !door(to) && !steps.contains_key(&to) {
                steps.insert(to, next);
                open.push_back(to);
            }
        }
    }
    steps
}

/// The cells a step leads to: a diagonal one needs both its sides open.
fn neighbours(gat: &Gat, [x, y]: [i32; 2]) -> impl Iterator<Item = [i32; 2]> + '_ {
    const STEPS: [[i32; 2]; 8] = [[1, 1], [1, -1], [-1, -1], [-1, 1], [0, 1], [1, 0], [0, -1], [-1, 0]];
    STEPS
        .into_iter()
        .filter(move |[dx, dy]| gat.walkable([x + dx, y + dy]) && gat.walkable([x + dx, y]) && gat.walkable([x, y + dy]))
        .map(move |[dx, dy]| [x + dx, y + dy])
}

/// The whole way over a map to within `reach` of a cell, round the doors but for those next to it.
fn path(gat: &Gat, from: [i32; 2], to: [i32; 2], reach: i32, door: impl Fn([i32; 2]) -> bool) -> Option<Vec<[i32; 2]>> {
    let index = |[x, y]: [i32; 2]| y as usize * gat.width + x as usize;
    let mut came = vec![u32::MAX; gat.width * gat.height];
    let inside = |[x, y]: [i32; 2]| x >= 0 && y >= 0 && (x as usize) < gat.width && (y as usize) < gat.height;
    if !inside(from) {
        return None;
    }
    came[index(from)] = index(from) as u32;
    let mut open = VecDeque::from([from]);
    while let Some(cell) = open.pop_front() {
        if apart(cell, to) <= reach {
            let (mut back, mut at) = (vec![cell], index(cell));
            while came[at] as usize != at {
                at = came[at] as usize;
                back.push([(at % gat.width) as i32, (at / gat.width) as i32]);
            }
            back.reverse();
            return Some(back);
        }
        for next in neighbours(gat, cell) {
            if came[index(next)] == u32::MAX && (!door(next) || apart(next, to) <= 3) {
                came[index(next)] = index(cell) as u32;
                open.push_back(next);
            }
        }
    }
    None
}

fn apart(a: [i32; 2], b: [i32; 2]) -> i32 {
    (a[0] - b[0]).abs().max((a[1] - b[1]).abs())
}

/// Whether nothing shuts off a shot between two cells: a wall does, a gap doesn't.
fn sees(gat: &Gat, from: [i32; 2], to: [i32; 2]) -> bool {
    let steps = apart(from, to);
    (1..steps).all(|step| {
        let at = [0, 1].map(|axis| from[axis] + ((to[axis] - from[axis]) as f32 * step as f32 / steps as f32).round() as i32);
        let cell = usize::try_from(at[1]).ok().zip(usize::try_from(at[0]).ok()).and_then(|(y, x)| gat.cells.get(y * gat.width + x));
        cell.is_some_and(|cell| cell.1 != 1)
    })
}

fn percent(game: &Game, of: u16, most: u16) -> i32 {
    let value = |id: u16| game.status.get(&id).copied().unwrap_or(0);
    if value(most) > 0 { (value(of) * 100 / value(most)) as i32 } else { 100 }
}

/// How many of an item are carried, what is worn aside, and in which slot.
fn carried(game: &Game) -> HashMap<u32, (u16, u32)> {
    let mut items: HashMap<u32, (u16, u32)> = HashMap::new();
    for item in game.inventory.items.iter().filter(|item| item.worn == 0) {
        items.entry(item.id).or_insert((item.index, 0)).1 += u32::from(item.amount);
    }
    items
}

fn doors(game: &Game) -> impl Fn([i32; 2]) -> bool + use<> {
    let doors = DATA.doors(&map_key(&game.map));
    move |cell| doors.iter().any(|(at, side)| (cell[0] - at[0]).abs() <= side[0] && (cell[1] - at[1]).abs() <= side[1])
}

fn look(game: &Game, now: Instant) -> View {
    let clock = control::now();
    let helper = &game.helper;
    let preset = helper.settings.preset();
    let gat = &game.world.gat;
    let me = game.player.cell;
    let steps = around(gat, me, SIGHT + 4, doors(game));
    let from = world::drawn_point(game.player.position(clock));
    let recent = |at: Option<&Instant>, seconds: u64| at.is_some_and(|at| now.saturating_duration_since(*at) < Duration::from_secs(seconds));
    let distance = |unit: &crate::actor::Actor| {
        let drawn = world::drawn_point(unit.position(clock));
        crate::reach_to(world::attack_distance(gat, from, drawn), unit.job, game.location_radius(unit.job))
    };
    let mut foes = Vec::new();
    for (&id, unit) in game.units.iter().filter(|(_, unit)| unit.kind == MONSTER && !unit.dead && !unit.hidden && !unit.cloaked) {
        if unit.remove_at.is_some() || unit.vanish.is_some() || apart(me, unit.cell) > SIGHT + 4 {
            continue;
        }
        let (distance, clear) = (distance(unit), sees(gat, me, unit.cell));
        foes.push(Foe {
            id,
            job: unit.job,
            cell: unit.cell,
            cells: apart(me, unit.cell),
            steps: steps.get(&unit.cell).copied(),
            plain: clear && world::in_attack_reach(distance, game.attack_range),
            reach: preset
                .rules
                .iter()
                .map(|rule| {
                    let itself = game.skills.iter().any(|skill| skill.id == rule.skill && skill.kind == net::Skill::SELF);
                    clear && if itself { apart(me, unit.cell) <= 2 } else { skill_in_reach(distance, game.skill_range(rule.skill, rule.level)) }
                })
                .collect(),
            on_us: recent(helper.hits.get(&id), 6),
            theirs: recent(helper.theirs.get(&id), 10) && helper.brain.target != Some(id),
        });
    }
    let chosen = |name: &String| preset.friends.is_empty() || preset.friends.contains(name);
    let party =
        game.party.iter().flat_map(|party| &party.members).filter(|member| member.info.account != game.account_id && !member.dead && chosen(&member.info.name));
    let friends = party
        .filter_map(|member| {
            let unit = game.units.get(&member.info.account)?;
            let (distance, clear) = (distance(unit), sees(gat, me, unit.cell));
            let hp = member.hp.filter(|hp| hp[1] > 0).map_or(100, |hp| (i64::from(hp[0]) * 100 / i64::from(hp[1])) as i32);
            let reach = preset.friend_buffs.iter().map(|buff| clear && skill_in_reach(distance, game.skill_range(buff.skill, buff.level))).collect();
            Some(Friend { id: member.info.account, hp, reach })
        })
        .collect();
    let blocked: HashSet<u16> = game.cooldowns.blocked(clock).map(|(id, _)| id).collect();
    let icons: HashSet<u16> =
        game.status_icons.iter().chain(&game.quiet_statuses).filter(|icon| icon.2.is_none_or(|end| end > now)).map(|icon| icon.0).collect();
    // One that is another's for now is asked for again later; with no room in the bag, none is.
    let refused = |id: &u32| since(helper.kept_back.get(id).copied(), now) < Duration::from_secs(20);
    let room = since(helper.bag_full, now) > Duration::from_secs(60);
    let drops = game.ground.iter().filter(|(id, _)| room && !game.pickups_asked.contains(id) && !refused(id));
    let value = |id: u16| game.status.get(&id).copied().unwrap_or(0);
    View {
        full: helper.mode == Mode::Full,
        hp: percent(game, net::STATUS_HP, net::STATUS_MAX_HP),
        sp: percent(game, net::STATUS_SP, net::STATUS_MAX_SP),
        weight: if value(net::STATUS_MAX_WEIGHT) > 0 { percent(game, net::STATUS_WEIGHT, net::STATUS_MAX_WEIGHT) } else { 0 },
        sp_points: value(net::STATUS_SP) as i32,
        health: [value(net::STATUS_HP), value(net::STATUS_SP)],
        foes,
        friends,
        skills: game
            .skills
            .iter()
            .map(|skill| (skill.id, Known { kind: skill.kind, level: skill.level, sp: skill.sp.into(), ready: !blocked.contains(&skill.id) }))
            .collect(),
        busy: game.casts.contains_key(&None) || game.player.busy(clock) && !game.player.sitting || icons.contains(&POSTDELAY),
        icons,
        items: carried(game),
        drops: drops.filter_map(|(&id, item)| Some(Drop { id, item: item.item, steps: *steps.get(&item.at)? })).collect(),
        sitting: game.player.sitting,
        walking: game.walk_held || game.player.moving(),
        attacking: game.attack.map(|attack| attack.target),
        noteleport: DATA.noteleport.contains(&map_key(&game.map)),
    }
}

/// Steps toward a cell on this map, a stretch at a time as the server takes them.
fn go(game: &mut Game, to: [i32; 2], reach: i32, now: Instant) -> Going {
    let me = game.player.cell;
    if apart(me, to) <= reach && !game.player.moving() {
        game.helper.way = None;
        return Going::There;
    }
    if game.player.sitting {
        stand(game, now);
        return Going::Walking;
    }
    let door = doors(game);
    let fresh = |way: &Way| way.map == game.map && way.to == to;
    let mut way = match game.helper.way.take().filter(fresh) {
        Some(way) => way,
        None => {
            let Some(path) = path(&game.world.gat, me, to, reach, &door) else { return Going::NoWay };
            Way { map: game.map.clone(), to, path, asked: now - Duration::from_secs(1), cell: me, moved: now, stuck: 0 }
        }
    };
    if way.cell != me {
        (way.cell, way.moved, way.stuck) = (me, now, 0);
    } else if now.saturating_duration_since(way.moved) > Duration::from_secs(3) {
        (way.moved, way.stuck) = (now, way.stuck + 1);
        if way.stuck > 4 {
            return Going::NoWay;
        }
    }
    // The place on the way nearest to us; off it, a new way.
    let at = way.path.iter().enumerate().rev().min_by_key(|(_, cell)| apart(**cell, me)).map_or(0, |(at, _)| at);
    if way.path.get(at).is_none_or(|cell| apart(*cell, me) > 3) {
        return Going::Walking;
    }
    let bound = game.player.destination();
    let nearly = !game.player.moving() || apart(me, bound) <= 4 && apart(bound, to) > reach;
    if nearly && now.saturating_duration_since(way.asked) > Duration::from_millis(300) && !game.player.busy(control::now()) {
        let most = (14 >> way.stuck.min(3)).max(1);
        let gat = &game.world.gat;
        let safe = |cell: &[i32; 2]| {
            let gate = |cell: &[i32; 2]| door(*cell) && apart(*cell, to) > 3;
            world::find_path(gat, me, *cell).is_some_and(|path| path.len() <= 30 && !path.iter().any(gate))
        };
        let last = (at + most).min(way.path.len() - 1);
        if let Some(cell) = way.path[at..=last].iter().rev().find(|cell| **cell != me && safe(cell)).copied() {
            way.asked = now;
            game.attack = None;
            game.pending = None;
            game.send_walk(cell, now);
        }
    }
    game.helper.way = Some(way);
    Going::Walking
}

fn stand(game: &mut Game, now: Instant) {
    if game.player.sitting && since(game.helper.acted, now) > Duration::from_millis(600) {
        game.helper.acted = Some(now);
        game.toggle_sit();
    }
}

/// Walks about to find monsters: to a place some way off, not where it has just been.
fn roam(game: &mut Game, now: Instant) {
    if let Some(way) = &game.helper.way
        && way.map == game.map
    {
        let to = way.to;
        if go(game, to, 2, now) == Going::Walking {
            return;
        }
        game.helper.way = None;
    }
    let me = game.player.cell;
    let mut seed = whole_ms(now).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut random = |below: i32| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % below.max(1) as u64) as i32
    };
    let gat = &game.world.gat;
    let (width, height) = (gat.width as i32, gat.height as i32);
    let mut spots: Vec<[i32; 2]> = (0..200)
        .map(|_| [me[0] - 60 + random(121), me[1] - 60 + random(121)])
        .filter(|spot| spot[0] > 3 && spot[1] > 3 && spot[0] < width - 3 && spot[1] < height - 3 && gat.walkable(*spot) && apart(*spot, me) >= 12)
        .collect();
    let been = &game.helper.been;
    spots.sort_by_key(|spot| -been.iter().map(|old| apart(*old, *spot)).min().unwrap_or(0).min(40));
    for spot in spots.into_iter().take(4) {
        if go(game, spot, 2, now) != Going::NoWay {
            let been = &mut game.helper.been;
            been.push_back(spot);
            if been.len() > 12 {
                been.pop_front();
            }
            return;
        }
    }
}

/// The news of a hit (`events.rs`): who hits us, whom we hit, and whom others do.
pub fn hit(game: &mut Game, act: &net::Act) {
    if game.helper.mode == Mode::Off || act.source == act.target {
        return;
    }
    let now = Instant::now();
    let kind = |id: u32| game.units.get(&id).map(|unit| unit.kind);
    let ours = |id: u32| id == game.account_id || game.party.as_ref().is_some_and(|party| party.members.iter().any(|member| member.info.account == id));
    if act.target == game.account_id && kind(act.source) == Some(MONSTER) {
        game.helper.hits.insert(act.source, now);
    } else if kind(act.target) == Some(MONSTER) {
        if act.source == game.account_id {
            game.helper.struck.insert(act.target);
            if game.helper.brain.target == Some(act.target) {
                game.helper.brain.last_hit = Some(now);
            }
        } else if kind(act.source) == Some(PLAYER) && !ours(act.source) {
            game.helper.theirs.insert(act.target, now);
        }
    }
}

/// Turns it on (or to another mode), or off.
pub fn set_mode(game: &mut Game, mode: Mode, note: &str) {
    let now = Instant::now();
    let was = std::mem::replace(&mut game.helper.mode, mode);
    game.helper.note = note.to_owned();
    if mode == Mode::Off || mode == Mode::Assist && was == Mode::Full {
        // The attack is let go; a walk under way ends by itself.
        if game.attack.is_some_and(|attack| Some(attack.target) == game.helper.brain.attacked) {
            game.attack = None;
            let _ = game.session.stop_attack();
        }
        (game.helper.trip, game.helper.way) = (None, None);
        if !note.is_empty() {
            game.chat_line(format!("ผู้ช่วยล่า: {note}"), CHAT_ERROR);
        }
    }
    if mode == Mode::Off {
        return;
    }
    let map = game.helper.settings.preset().map.clone();
    let here = map_key(&game.map);
    game.helper.hunt = if map.is_empty() { here } else { map };
    if was == Mode::Off {
        let carried = game.inventory.items.iter().map(|item| item.id).collect();
        let helper = &mut game.helper;
        (helper.brain, helper.kills, helper.began) = (Brain::default(), 0, Some(now));
        (helper.carried, helper.deaths, helper.dead_since) = (carried, VecDeque::new(), None);
        (helper.unloaded, helper.bag_full) = (None, None);
        helper.kept_back.clear();
        helper.struck.clear();
        helper.hits.clear();
        helper.theirs.clear();
        helper.been.clear();
        helper.had.clear();
    }
}

/// The settings were changed in the window: kept, and in force at once.
pub fn changed(game: &mut Game) {
    game.helper.settings.save(&game.me.name);
    let map = game.helper.settings.preset().map.clone();
    if game.helper.mode != Mode::Off && !map.is_empty() && map != game.helper.hunt {
        game.helper.hunt = map;
        game.helper.trip = None;
    }
}

/// The player walked: the walking is theirs until they turn it on again.
pub fn player_walked(game: &mut Game) {
    if game.helper.mode == Mode::Full {
        set_mode(game, Mode::Assist, "ผู้เล่นเดินเอง บอทเลิกเดินแล้ว (กด \"ให้บอทเดินต่อ\" เมื่อต้องการ)");
    }
}

const HEAVY: &str = "ของหนัก";
const BAG_FULL: &str = "กระเป๋าเต็ม";

/// Why it's time for town, if it is.
fn homesick(game: &Game, view: &View, now: Instant) -> Option<String> {
    let preset = game.helper.settings.preset();
    let had = |item: &u32| game.helper.had.contains(item);
    let out = |items: &[u32]| !items.is_empty() && items.iter().any(had) && !items.iter().any(|item| view.items.contains_key(item));
    if preset.back_potions && (out(&preset.hp_items) || out(&preset.sp_items)) {
        return Some("ยาหมด".into());
    }
    if let Some(item) = preset.back_items.iter().find(|item| had(item) && !view.items.contains_key(item)) {
        return Some(format!("{} หมด", DATA.items.get(item).map_or("ของที่ตั้งไว้", |known| &known.0)));
    }
    if preset.back_weight == 0 || since(game.helper.unloaded, now) < Duration::from_secs(600) {
        return None;
    }
    if view.weight >= preset.back_weight.into() {
        return Some(HEAVY.into());
    }
    // No room for more kinds of items: worth the way only when they're put away there.
    let full = since(game.helper.bag_full, now) < Duration::from_secs(60);
    (full && preset.store && preset.loot != Loot::No && !trip::spare(game).is_empty()).then(|| BAG_FULL.into())
}

/// Dead: up again in town when asked to, unless it keeps happening.
fn lie(game: &mut Game, now: Instant) {
    let since = *game.helper.dead_since.get_or_insert_with(|| {
        game.helper.deaths.push_back(now);
        now
    });
    game.helper.brain.doing = "ตาย".into();
    (game.helper.trip, game.helper.way) = (None, None);
    game.helper.deaths.retain(|at| now.saturating_duration_since(*at) < Duration::from_secs(600));
    if game.helper.deaths.len() >= 3 {
        return set_mode(game, Mode::Off, "ตาย 3 ครั้งใน 10 นาที หยุดล่า");
    }
    if game.helper.mode == Mode::Full && game.helper.settings.preset().back_dead && now.saturating_duration_since(since) > Duration::from_secs(3) {
        // Asked again if nothing comes of it.
        game.helper.dead_since = Some(now);
        let _ = game.session.restart(false);
    }
}

/// Each frame: looks and acts a few times a second.
pub fn step(game: &mut Game, now: Instant, messages: &[String]) {
    if game.helper.mode == Mode::Off || game.helper.next.is_some_and(|next| now < next) {
        return;
    }
    game.helper.next = Some(now + Duration::from_millis(100));
    if game.player.dead {
        return lie(game, now);
    }
    if game.helper.dead_since.take().is_some() {
        // The buffs are gone with the life.
        (game.helper.brain.cast, game.helper.brain.eaten) = Default::default();
        if game.helper.mode == Mode::Full {
            game.helper.trip = Some(trip::Trip::new("ตาย", game.helper.settings.preset().return_hunt));
        }
    }
    if game.helper.mode == Mode::Full && crate::memory_look::fog_line(game.marks.iter().map(|(id, _)| *id)).is_some() {
        return set_mode(game, Mode::Assist, "ในรอยแยก บอทไม่เดินเอง ผู้เล่นเดิน บอทช่วยตี");
    }
    // Teleport asks where to: anywhere.
    if let Some(dialog) = &mut game.dialog
        && dialog.warp.as_ref().is_some_and(|(skill, _)| *skill == TELEPORT)
        && since(game.helper.brain.fled, now) < Duration::from_secs(5)
    {
        if let Some(menu) = &mut dialog.menu {
            menu.selected = 0;
        }
        return game.choose(false);
    }
    let view = look(game, now);
    game.helper.had.extend(view.items.keys());
    if view.full && game.helper.trip.is_some() {
        // On the way only potions go down.
        if let Some(act) = game.helper.brain.drink(&game.helper.settings.preset().clone(), &view, now) {
            perform(game, act, now);
        }
        return trip::step(game, now, messages);
    }
    // A window with an NPC, a trade or a shop is the player's; so is aiming a skill, or a walk to use one or pick something up.
    if game.talk_blocks() || game.dialog.is_some() || game.world_locked() && !game.casts.contains_key(&None) || game.targeting.is_some() {
        game.helper.brain.doing = "รอหน้าต่างที่เปิดอยู่".into();
        game.helper.brain.busy_at = Some(now);
        return;
    }
    if view.full {
        if let Some(why) = homesick(game, &view, now) {
            if why == HEAVY || why == BAG_FULL {
                (game.helper.unloaded, game.helper.bag_full) = (Some(now), None);
            }
            game.helper.trip = Some(trip::Trip::new(&why, game.helper.settings.preset().return_hunt));
            return;
        }
        if map_key(&game.map) != game.helper.hunt {
            game.helper.trip = Some(trip::Trip::to_hunt());
            return;
        }
    }
    let waits = match &game.pending {
        Some((Pending::Skill { id, target, .. }, _)) => game.helper.aimed != Some((*id, *target)) || view.busy,
        Some((Pending::PickUp(..), _)) => !view.foes.iter().any(|foe| foe.on_us),
        None => false,
    };
    // A skill just asked for has a moment to begin.
    if waits || since(game.helper.acted, now) < Duration::from_millis(250) {
        return;
    }
    let preset = game.helper.settings.preset().clone();
    let act = game.helper.brain.decide(&preset, &view, now);
    if !matches!(act, Act::Roam | Act::None) {
        game.helper.way = None;
    }
    perform(game, act, now);
}

fn perform(game: &mut Game, act: Act, now: Instant) {
    match act {
        Act::None => {}
        Act::Item(item) => {
            if let Some((index, _)) = carried(game).get(&item) {
                game.use_item(*index, &[]);
            }
        }
        Act::Skill { skill, level, aim } => {
            game.helper.acted = Some(now);
            let supports = game.skills.iter().any(|known| known.id == skill && known.kind != net::Skill::SELF);
            let target = match aim {
                Aim::Me if supports => SkillTarget::Unit(game.account_id),
                Aim::Me => return game.use_skill(skill, level),
                Aim::Unit(id) => SkillTarget::Unit(id),
                Aim::Cell(cell) => SkillTarget::Cell(cell),
            };
            game.helper.aimed = Some((skill, target));
            game.targeting = Some((skill, level));
            game.aim_skill(target);
        }
        Act::Attack(id) => game.attack(id),
        Act::StopAttack => {
            if game.attack.take().is_some() {
                let _ = game.session.stop_attack();
            }
        }
        Act::Approach(cell) => drop(go(game, cell, 1, now)),
        Act::PickUp(id) => {
            game.attack = None;
            game.pick_up(id);
        }
        Act::Sit | Act::Stand => {
            if since(game.helper.acted, now) > Duration::from_millis(700) && game.player.sitting == (act == Act::Stand) {
                game.helper.acted = Some(now);
                game.toggle_sit();
            }
        }
        Act::Roam => roam(game, now),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PORING: u16 = 1002;
    const BOLT: u16 = 19;
    const BLESSING: u16 = 34;

    fn foe(id: u32, cells: i32) -> Foe {
        Foe { id, job: PORING, cell: [100 + cells, 100], cells, steps: Some(cells), plain: cells <= 1, reach: vec![cells <= 9; 4], ..Foe::default() }
    }

    fn view(full: bool, foes: Vec<Foe>) -> View {
        let skill = |kind| Known { kind, level: 10, sp: 10, ready: true };
        let skills = HashMap::from([(BOLT, skill(net::Skill::ENEMY)), (BLESSING, skill(net::Skill::FRIEND)), (TELEPORT, skill(net::Skill::SELF))]);
        View { full, hp: 100, sp: 100, sp_points: 500, health: [1000, 500], foes, skills, ..View::default() }
    }

    fn bolt(who: Who, times: u8) -> Rule {
        Rule { skill: BOLT, level: 10, who, times }
    }

    fn cast_at(id: u32) -> Act {
        Act::Skill { skill: BOLT, level: 10, aim: Aim::Unit(id) }
    }

    #[test]
    fn beside_a_walking_player_it_hits_only_what_is_in_reach() {
        let (mut brain, now) = (Brain::default(), Instant::now());
        let preset = Preset::default();
        assert_eq!(brain.decide(&preset, &view(false, vec![foe(1, 5)]), now), Act::None);
        assert_eq!(brain.decide(&preset, &view(false, vec![foe(1, 5), foe(2, 1)]), now), Act::Attack(2));
        // A skill reaches further.
        let preset = Preset { rules: vec![bolt(Who::All, 0)], ..Preset::default() };
        assert_eq!(Brain::default().decide(&preset, &view(false, vec![foe(1, 5)]), now), cast_at(1));
        assert_eq!(Brain::default().decide(&preset, &view(false, vec![foe(1, 12)]), now), Act::None);
        // Not while the player walks.
        let walking = View { walking: true, ..view(false, vec![foe(1, 1)]) };
        assert_eq!(Brain::default().decide(&preset, &walking, now), Act::None);
        // By itself it goes there.
        assert_eq!(Brain::default().decide(&Preset::default(), &view(true, vec![foe(1, 12)]), now), Act::Attack(1));
    }

    #[test]
    fn uses_rules_top_to_bottom_and_counts_them() {
        let (mut brain, now) = (Brain::default(), Instant::now());
        let preset = Preset { rules: vec![bolt(Who::Mob(PORING), 2)], ..Preset::default() };
        let seen = view(true, vec![foe(1, 5)]);
        assert_eq!(brain.decide(&preset, &seen, now), cast_at(1));
        assert_eq!(brain.decide(&preset, &seen, now), cast_at(1));
        assert_eq!(brain.decide(&preset, &seen, now), Act::Attack(1));
        // One the server refused doesn't count.
        let mut brain = Brain::default();
        brain.decide(&preset, &seen, now);
        brain.decide(&preset, &seen, now);
        brain.refuse(BOLT, now);
        assert_eq!(brain.decide(&preset, &seen, now + Duration::from_secs(1)), cast_at(1));
        // For a crowd only, and none under the SP limit.
        let crowd = Preset { rules: vec![bolt(Who::Crowd(2), 0)], ..Preset::default() };
        assert_eq!(Brain::default().decide(&crowd, &seen, now), Act::Attack(1));
        let on_us = |id| Foe { on_us: true, ..foe(id, 1) };
        assert_eq!(Brain::default().decide(&crowd, &view(true, vec![on_us(1), on_us(2)]), now), cast_at(1));
        let tired = View { sp: 20, ..seen };
        assert_eq!(Brain::default().decide(&preset, &tired, now), Act::Attack(1));
    }

    #[test]
    fn leaves_bosses_and_other_peoples_monsters() {
        let now = Instant::now();
        let decide = |preset: &Preset, foe: Foe| Brain::default().decide(preset, &view(true, vec![foe]), now);
        let theirs = Foe { theirs: true, ..foe(1, 3) };
        assert_eq!(decide(&Preset::default(), theirs.clone()), Act::Roam);
        assert_eq!(decide(&Preset { steal: true, ..Preset::default() }, theirs.clone()), Act::Attack(1));
        assert_eq!(decide(&Preset::default(), Foe { on_us: true, ..theirs }), Act::Attack(1));
        let mvp = Foe { job: 1039, ..foe(1, 3) };
        let calm = Preset { flee_mvps: false, ..Preset::default() };
        assert_eq!(decide(&calm, mvp.clone()), Act::Roam);
        assert_eq!(decide(&Preset { mvps: true, ..calm }, mvp), Act::Attack(1));
        let listed = Preset { all: false, targets: vec![1031], hit_back: false, ..Preset::default() };
        assert_eq!(decide(&listed, Foe { on_us: true, ..foe(1, 1) }), Act::Roam);
    }

    #[test]
    fn flees_and_drinks_before_all_else() {
        let now = Instant::now();
        let items = HashMap::from([(FLY_WING, (3, 10)), (502, (4, 20))]);
        let preset = Preset { hp_items: vec![501, 502], ..Preset::default() };
        let hurt = |hp| View { hp, items: items.clone(), ..view(true, vec![Foe { on_us: true, ..foe(1, 1) }]) };
        assert_eq!(Brain::default().decide(&preset, &hurt(20), now), Act::Item(FLY_WING));
        assert_eq!(Brain::default().decide(&preset, &hurt(50), now), Act::Item(502));
        assert_eq!(Brain::default().decide(&preset, &hurt(80), now), Act::Attack(1));
        assert_eq!(Brain::default().decide(&preset, &View { noteleport: true, ..hurt(20) }, now), Act::Item(502));
        // Beside the player it stays unless told otherwise.
        assert_eq!(Brain::default().decide(&preset, &View { full: false, ..hurt(20) }, now), Act::Item(502));
        // An MVP in sight, by Teleport.
        let skill = Preset { flee: Wing::Teleport, ..preset };
        let mvp = View { items: HashMap::new(), ..view(true, vec![Foe { job: 1039, ..foe(1, 9) }]) };
        assert_eq!(Brain::default().decide(&skill, &mvp, now), Act::Skill { skill: TELEPORT, level: 1, aim: Aim::Me });
    }

    #[test]
    fn keeps_buffs_up_and_heals_friends_first() {
        let (mut brain, now) = (Brain::default(), Instant::now());
        let own = Buff { skill: BLESSING, level: 10, below: 0 };
        let preset = Preset { buffs: vec![own.clone()], friend_buffs: vec![own], ..Preset::default() };
        let friend = Friend { id: 7, hp: 90, reach: vec![true] };
        let mut seen = View { friends: vec![friend], ..view(false, Vec::new()) };
        let blessing = |aim| Act::Skill { skill: BLESSING, level: 10, aim };
        assert_eq!(brain.decide(&preset, &seen, now), blessing(Aim::Unit(7)));
        assert_eq!(brain.decide(&preset, &seen, now), blessing(Aim::Me));
        assert_eq!(brain.decide(&preset, &seen, now), Act::None);
        // Its icon shows, then goes: cast again.
        seen.icons.insert(DATA.skills[&BLESSING].0);
        assert_eq!(brain.decide(&preset, &seen, now + Duration::from_secs(5)), Act::None);
        seen.icons.clear();
        assert_eq!(brain.decide(&preset, &seen, now + Duration::from_secs(9)), blessing(Aim::Me));
        // The friend's by time: 240 seconds at level 10.
        assert_eq!(brain.decide(&preset, &seen, now + Duration::from_secs(238)), blessing(Aim::Unit(7)));
    }

    #[test]
    fn rests_until_well_and_gives_up_when_nothing_comes_back() {
        let (mut brain, now) = (Brain::default(), Instant::now());
        let preset = Preset::default();
        let tired = View { hp: 30, ..view(true, Vec::new()) };
        assert_eq!(brain.decide(&preset, &tired, now), Act::StopAttack);
        assert_eq!(brain.decide(&preset, &tired, now), Act::Sit);
        let sat = View { sitting: true, ..tired.clone() };
        assert_eq!(brain.decide(&preset, &sat, now + Duration::from_secs(5)), Act::None);
        assert_eq!(brain.decide(&preset, &sat, now + Duration::from_secs(30)), Act::Stand);
        assert_eq!(brain.decide(&preset, &tired, now + Duration::from_secs(31)), Act::Roam);
        // Hit while sitting: up at once.
        let mut brain = Brain::default();
        brain.decide(&preset, &tired, now);
        let hit = View { sitting: true, foes: vec![Foe { on_us: true, ..foe(1, 1) }], ..tired };
        assert_eq!(brain.decide(&preset, &hit, now), Act::Stand);
    }

    #[test]
    fn picks_up_what_was_asked_and_looks_around() {
        let now = Instant::now();
        let drops = vec![Drop { id: 5, item: 909, steps: 4 }, Drop { id: 6, item: 750061, steps: 6 }];
        let seen = View { drops, ..view(true, Vec::new()) };
        let decide = |preset: &Preset, seen: &View| Brain::default().decide(preset, seen, now);
        assert_eq!(decide(&Preset::default(), &seen), Act::PickUp(5));
        let list = Preset { loot: Loot::List, ..Preset::default() };
        assert_eq!(decide(&list, &seen), Act::PickUp(6));
        assert_eq!(decide(&list, &View { weight: 90, ..seen.clone() }), Act::Roam);
        // Beside the player: nothing out of reach.
        assert_eq!(decide(&list, &View { full: false, ..seen }), Act::None);
        // A wing after so long with nothing to hunt.
        let winged = Preset { search: Wing::Fly, ..Preset::default() };
        let empty = View { items: HashMap::from([(FLY_WING, (3, 10))]), ..view(true, Vec::new()) };
        let mut brain = Brain::default();
        assert_eq!(brain.decide(&winged, &empty, now), Act::Roam);
        assert_eq!(brain.decide(&winged, &empty, now + Duration::from_secs(11)), Act::Item(FLY_WING));
    }

    #[test]
    fn gives_up_a_monster_it_cannot_hit() {
        let (mut brain, now) = (Brain::default(), Instant::now());
        let seen = view(true, vec![foe(1, 5)]);
        assert_eq!(brain.decide(&Preset::default(), &seen, now), Act::Attack(1));
        assert_eq!(brain.decide(&Preset::default(), &seen, now + Duration::from_secs(10)), Act::StopAttack);
        assert_eq!(brain.decide(&Preset::default(), &seen, now + Duration::from_secs(11)), Act::Roam);
    }

    #[test]
    fn walks_round_doors_and_sees_over_gaps() {
        // A wall down the middle with a gap at the top, and a door in the only straight way.
        let cells = (0..400).map(|index| ([0.0; 4], u8::from(index % 20 == 10 && index / 20 < 15))).collect();
        let gat = Gat { width: 20, height: 20, cells };
        let door = |cell: [i32; 2]| cell[0] == 10 && cell[1] < 18;
        let way = path(&gat, [5, 5], [15, 5], 0, door).unwrap();
        assert!(way.iter().any(|cell| cell[1] >= 18) && way[0] == [5, 5] && *way.last().unwrap() == [15, 5]);
        assert!(path(&gat, [5, 5], [15, 5], 0, |cell| cell[0] == 10).is_none());
        assert!(!sees(&gat, [5, 5], [15, 5]) && sees(&gat, [5, 5], [9, 9]));
        assert_eq!(around(&gat, [5, 5], 3, |_| false).get(&[8, 8]), Some(&3));
    }

    #[test]
    fn settings_survive_a_file_and_an_older_one() {
        let mut settings = Settings::default();
        settings.presets[1].rules.push(bolt(Who::Mob(PORING), 3));
        let text = serde_json::to_string(&settings).unwrap();
        assert_eq!(serde_json::from_str::<Settings>(&text).unwrap(), settings);
        assert_eq!(serde_json::from_str::<Settings>(r#"{"chosen": 1}"#).unwrap().presets[1], Preset::default());
    }
}
