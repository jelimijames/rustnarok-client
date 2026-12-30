//! The hunting helper's window: what to hunt, with what, and when to stop (`helper.rs`), on six pages; its button by the cash
//! shop's, and the strip under it that tells what the helper does now. Every part is a plain button big enough for a finger:
//! no right click, hover or shortcut is needed.

use std::collections::HashMap;

use image::RgbaImage;
use rustnarok_client::grf::Grf;
use rustnarok_client::lua::{ItemInfo, SkillInfo};
use rustnarok_client::text::Font;

use crate::helper::data::DATA;
use crate::helper::{Buff, Loot, Mode, Preset, Rule, Settings, Style, Who, Wing};
use crate::render::{Gpu, Texture};
use crate::window::{Chrome, Frame, TITLE_HEIGHT, TitleHit, fit};
use crate::{Layer, UI, contains, net, screen};

pub const TITLE: &str = "ผู้ช่วยล่า";
const TABS: [&str; 6] = ["เป้าหมาย", "สกิลโจมตี", "บัฟ", "ยาและพัก", "วิงและหนี", "ของและกลับเมือง"];
const WIDTH: f32 = 620.0;
/// A button's and a row's height.
const TALL: f32 = 26.0;
const GAP: f32 = 6.0;
const PAD: f32 = 12.0;
const HEAD: f32 = TITLE_HEIGHT + GAP + 2.0 * TALL + GAP + 8.0;
/// The footer strip, the game's 29 px one.
const FOOT: f32 = 29.0;
/// The page's scroll buttons.
const RAIL: f32 = 34.0;

// The game's own colours: black on white, headings in the quest window's blue.
const TEXT: [u8; 3] = [0, 0, 0];
const DIM: [u8; 3] = [0x70, 0x70, 0x70];
const HEADING: [u8; 3] = [0x22, 0x53, 0x95];
/// The band behind a heading, and the row under the pointer.
const BAND: [u8; 4] = [222, 232, 250, 255];
const OUTLINE: [u8; 4] = [0xCE, 0xCE, 0xCE, 0xFF];
/// A tick's or a radio's picture, and the room to its words.
const MARK: f32 = 17.0;

// ---- the button and the strip by it ----

const ICON: f32 = 43.0;
const ICON_FROM_RIGHT: f32 = 238.0;

pub fn icon_box() -> [f32; 4] {
    [screen()[0] - ICON_FROM_RIGHT, 16.0, ICON, ICON]
}

/// Where the strip is on the screen, its button that has the bot walk on (when there is one), and the one that stops it.
pub type Strip = ([f32; 4], Option<[f32; 4]>, [f32; 4]);

/// The strip under the button: its box, and its buttons' (walk again, stop).
pub fn strip(mode: Mode) -> Option<Strip> {
    if mode == Mode::Off {
        return None;
    }
    let [x, y, width, height] = icon_box();
    let again = mode == Mode::Assist;
    let wide = if again { 330.0 } else { 270.0 };
    let bar = [(x + width - wide).max(0.0), y + height + 6.0, wide, 42.0];
    let stop = [bar[0] + wide - 56.0, bar[1] + 8.0, 50.0, TALL];
    Some((bar, again.then(|| [stop[0] - 98.0, stop[1], 92.0, TALL]), stop))
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Quick {
    Open,
    WalkAgain,
    Stop,
    Strip,
}

/// What of the button and the strip is under the pointer.
pub fn quick(mode: Mode, cursor: [f32; 2]) -> Option<Quick> {
    let on = |[x, y, width, height]: [f32; 4]| contains([x, y], [width, height], cursor);
    if on(icon_box()) {
        return Some(Quick::Open);
    }
    let (bar, again, stop) = strip(mode)?;
    if again.is_some_and(on) {
        Some(Quick::WalkAgain)
    } else if on(stop) {
        Some(Quick::Stop)
    } else {
        on(bar).then_some(Quick::Strip)
    }
}

/// The button's pictures side by side, one a mode (dev/tools/helper_icon.py): crossed swords, the rim in the mode's colour.
static ICONS: &[u8] = include_bytes!("../../assets/helper.png");

fn icons() -> [RgbaImage; 3] {
    let strip = image::load_from_memory(ICONS).map(|strip| strip.to_rgba8()).unwrap_or_default();
    let side = strip.height();
    [0, 1, 2].map(|mode| image::imageops::crop_imm(&strip, mode * side, 0, side, side).to_image())
}

// ---- the window ----

/// A list of the preset something is added to or taken from.
#[derive(Debug, Clone, Copy, PartialEq)]
enum List {
    Targets,
    FleeMobs,
    Rules,
    Buffs,
    FriendBuffs,
    Foods,
    HpItems,
    SpItems,
    Loot,
    Back,
    Buy,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum For {
    List(List),
    Map,
    /// Whom a rule is for.
    Who(usize),
}

#[derive(Debug, Clone, PartialEq)]
enum Choice {
    Mob(u16),
    Item(u32),
    Skill(u16, u16),
    Map(String),
    Who(Who),
}

type Flag = fn(&mut Preset) -> &mut bool;
type Number = fn(&mut Preset) -> &mut u8;

#[derive(Clone)]
enum Do {
    Tab(usize),
    Preset(usize),
    Start(Mode),
    Scroll(f32),
    Put(fn(&mut Preset)),
    Flip(Flag),
    /// A number up or down by a step, within limits.
    Step(Number, i32, [i32; 2]),
    Pick(For),
    Choose(Choice),
    Back,
    Search,
    Remove(List, usize),
    /// A rule a place up.
    Up(usize),
    Times(usize, i32),
    Level(List, usize, i32),
    Below(usize, i32),
    Amount(usize, i32),
    Friend(String),
}

#[derive(Clone, Copy, PartialEq)]
enum Look {
    Text([u8; 3]),
    Heading,
    /// A button, held down while what it starts is on.
    Button(bool),
    Tab(bool),
    /// One of several, and a switch: the game's own round and square marks.
    Radio(bool),
    Check(bool),
    /// A value in its box.
    Box,
    /// A line of a list to pick from.
    Row,
}

#[derive(Clone)]
struct Widget {
    at: [f32; 4],
    look: Look,
    text: String,
    does: Option<Do>,
    /// Part of the page that scrolls.
    page: bool,
}

/// What a click asks of the game.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Asks {
    Nothing,
    /// The settings changed: keep them.
    Save,
    Start(Mode),
}

/// What the window has to know of the game.
#[derive(Default)]
pub struct Sheet {
    pub map: String,
    pub level: u16,
    pub skills: Vec<net::Skill>,
    pub skill_names: HashMap<u16, String>,
    pub friends: Vec<String>,
    /// Carried items that aren't worn.
    pub items: Vec<u32>,
    pub item_names: HashMap<u32, String>,
}

struct Looks {
    outline: Texture,
    band: Texture,
    radio: [Texture; 2],
    check: [Texture; 2],
    icons: [Texture; 3],
}

pub struct Window {
    pub frame: Frame,
    tab: usize,
    scroll: f32,
    picker: Option<For>,
    search: String,
    typing: bool,
    /// The picker's choices, and what they were listed for.
    found: Vec<(Choice, String)>,
    listed: Option<(For, String)>,
    pub sheet: Sheet,
    looks: Option<Looks>,
}

impl Default for Window {
    fn default() -> Self {
        Self {
            frame: Frame::new([150.0, 90.0], WIDTH),
            tab: 0,
            scroll: 0.0,
            picker: None,
            search: String::new(),
            typing: false,
            found: Vec::new(),
            listed: None,
            sheet: Sheet::default(),
            looks: None,
        }
    }
}

/// Lays a page out: parts go on in a line, and on the next one where they don't fit.
struct Page<'a> {
    font: &'a Font,
    out: Vec<Widget>,
    at: [f32; 2],
    wide: f32,
}

impl Page<'_> {
    fn put(&mut self, text: &str, wide: f32, look: Look, does: Option<Do>) {
        if self.at[0] > 0.0 && self.at[0] + wide > self.wide {
            self.line();
        }
        let wide = wide.min(self.wide);
        self.out.push(Widget { at: [self.at[0], self.at[1], wide, TALL], look, text: text.to_owned(), does, page: true });
        self.at[0] += wide + GAP;
    }

    fn line(&mut self) {
        if self.at[0] > 0.0 {
            self.at = [0.0, self.at[1] + TALL + GAP];
        }
    }

    fn head(&mut self, text: &str) {
        self.line();
        if self.at[1] > 0.0 {
            self.at[1] += GAP;
        }
        self.put(text, self.wide, Look::Heading, None);
        self.line();
    }

    fn note(&mut self, text: &str) {
        self.put(text, self.font.width(text) + 4.0, Look::Text(DIM), None);
    }

    fn label(&mut self, text: &str) {
        self.put(text, self.font.width(text) + 4.0, Look::Text(TEXT), None);
    }

    fn button(&mut self, text: &str, does: Do) {
        self.put(text, (self.font.width(text) + 20.0).max(TALL), Look::Button(false), Some(does));
    }

    fn choice(&mut self, text: &str, on: bool, does: Do) {
        self.put(text, self.font.width(text) + MARK + 10.0, Look::Radio(on), Some(does));
    }

    fn flag(&mut self, preset: &Preset, text: &str, flag: Flag) {
        let on = *flag(&mut preset.clone());
        self.put(text, self.font.width(text) + MARK + 10.0, Look::Check(on), Some(Do::Flip(flag)));
    }

    /// − value +
    fn stepper(&mut self, value: &str, less: Do, more: Do) {
        let wide = (self.font.width(value) + 14.0).max(48.0);
        if self.at[0] + wide + 2.0 * (TALL + GAP) > self.wide {
            self.line();
        }
        self.put("-", TALL, Look::Button(false), Some(less));
        self.at[0] -= GAP - 1.0;
        self.put(value, wide, Look::Box, None);
        self.at[0] -= GAP - 1.0;
        self.put("+", TALL, Look::Button(false), Some(more));
    }

    fn number(&mut self, preset: &Preset, label: &str, number: Number, step: i32, limits: [i32; 2], unit: &str) {
        let value = *number(&mut preset.clone());
        self.label(label);
        let shown = if value == 0 && limits[0] == 0 { "ปิด".to_owned() } else { format!("{value}{unit}") };
        self.stepper(&shown, Do::Step(number, -step, limits), Do::Step(number, step, limits));
    }

    /// A list's entries, each taken out by a tap, and the button that adds one.
    fn chips(&mut self, list: List, names: impl Iterator<Item = String>, add: &str) {
        for (at, name) in names.enumerate() {
            self.button(&format!("{name}  x"), Do::Remove(list, at));
        }
        self.button(add, Do::Pick(For::List(list)));
        self.line();
    }
}

fn item_list(preset: &mut Preset, list: List) -> Option<&mut Vec<u32>> {
    Some(match list {
        List::Foods => &mut preset.foods,
        List::HpItems => &mut preset.hp_items,
        List::SpItems => &mut preset.sp_items,
        List::Loot => &mut preset.loot_items,
        List::Back => &mut preset.back_items,
        _ => return None,
    })
}

fn remove(preset: &mut Preset, list: List, at: usize) {
    fn take<T>(list: &mut Vec<T>, at: usize) {
        if at < list.len() {
            list.remove(at);
        }
    }
    match list {
        List::Targets => take(&mut preset.targets, at),
        List::FleeMobs => take(&mut preset.flee_mobs, at),
        List::Rules => take(&mut preset.rules, at),
        List::Buffs => take(&mut preset.buffs, at),
        List::FriendBuffs => take(&mut preset.friend_buffs, at),
        List::Buy => take(&mut preset.buy, at),
        _ => take(item_list(preset, list).unwrap(), at),
    }
}

/// Puts what was picked where it was picked for.
fn choose(preset: &mut Preset, what: For, choice: Choice) {
    fn add<T: PartialEq>(list: &mut Vec<T>, new: T) {
        if !list.contains(&new) {
            list.push(new);
        }
    }
    match (what, choice) {
        (For::Map, Choice::Map(map)) => preset.map = map,
        (For::Who(at), Choice::Who(who)) => {
            if let Some(rule) = preset.rules.get_mut(at) {
                rule.who = who;
            }
        }
        (For::List(List::Targets), Choice::Mob(mob)) => add(&mut preset.targets, mob),
        (For::List(List::FleeMobs), Choice::Mob(mob)) => add(&mut preset.flee_mobs, mob),
        (For::List(List::Rules), Choice::Skill(skill, level)) => preset.rules.push(Rule { skill, level, ..Rule::default() }),
        (For::List(List::Buffs), Choice::Skill(skill, level)) => add(&mut preset.buffs, Buff { skill, level, below: 0 }),
        (For::List(List::FriendBuffs), Choice::Skill(skill, level)) => {
            let heals = DATA.skills.get(&skill).is_some_and(|known| known.2 & 2 != 0);
            add(&mut preset.friend_buffs, Buff { skill, level, below: if heals { 70 } else { 0 } });
        }
        (For::List(List::Buy), Choice::Item(item)) => {
            if preset.buy.iter().all(|(bought, _)| *bought != item) {
                preset.buy.push((item, 50));
            }
        }
        (For::List(list), Choice::Item(item)) => {
            if let Some(items) = item_list(preset, list) {
                add(items, item);
            }
        }
        _ => {}
    }
}

/// Whether a skill is one to hit with: aimed at an enemy or the ground, or round oneself and not harmless.
fn hits(skill: &net::Skill) -> bool {
    let harmless = DATA.skills.get(&skill.id).is_some_and(|known| known.2 & 1 != 0);
    matches!(skill.kind, net::Skill::ENEMY | net::Skill::GROUND) || skill.kind == net::Skill::SELF && !harmless
}

impl Window {
    pub fn height(&self) -> f32 {
        (screen()[1] - 60.0).clamp(380.0, 500.0).floor()
    }

    pub fn toggle(&mut self) {
        self.frame.open = !self.frame.open;
        self.frame.minimized = false;
        self.typing = false;
        if self.frame.open {
            // Whole on the screen, wherever it was.
            self.frame.position = [self.frame.position[0].min(screen()[0] - WIDTH).max(0.0), self.frame.position[1].min(screen()[1] - self.height()).max(0.0)];
        }
    }

    pub fn close(&mut self) {
        self.frame.open = false;
        self.typing = false;
    }

    /// The search box has the keys.
    pub fn typing(&self) -> bool {
        self.frame.open && !self.frame.minimized && self.picker.is_some() && self.typing
    }

    pub fn stop_typing(&mut self) {
        self.typing = false;
    }

    /// A key for the search box: text, or none for Backspace.
    pub fn type_text(&mut self, text: Option<&str>) {
        match text {
            Some(text) => self.search.extend(text.chars().filter(|letter| !letter.is_control())),
            None => drop(self.search.pop()),
        }
        self.scroll = 0.0;
    }

    fn view_box(&self) -> [f32; 4] {
        [PAD, HEAD, WIDTH - 2.0 * PAD - RAIL - GAP, self.height() - HEAD - FOOT - 6.0]
    }

    fn item(&self, id: u32) -> String {
        self.sheet.item_names.get(&id).cloned().unwrap_or_else(|| DATA.items.get(&id).map_or_else(|| id.to_string(), |known| known.0.clone()))
    }

    fn skill(&self, id: u16) -> String {
        self.sheet.skill_names.get(&id).cloned().unwrap_or_else(|| id.to_string())
    }

    fn who(who: Who) -> String {
        match who {
            Who::All => "มอนทุกตัว".into(),
            Who::Mob(job) => DATA.mob(job).to_owned(),
            Who::Crowd(many) => format!("มีรุม {many} ตัวขึ้นไป"),
            Who::Boss => "บอส".into(),
        }
    }

    /// Lists the picker's choices when what it is for, or the search, changed.
    fn list_choices(&mut self, settings: &Settings, items: &HashMap<u32, ItemInfo>) {
        let Some(what) = self.picker else { return };
        let search = self.search.to_lowercase();
        if self.listed.as_ref().is_some_and(|(was, text)| *was == what && *text == search) {
            return;
        }
        let preset = settings.preset();
        let here = if preset.map.is_empty() { &self.sheet.map } else { &preset.map };
        let matches = |name: &str| search.is_empty() || name.to_lowercase().contains(&search);
        // Those of the hunting map first; more of them by searching.
        let mobs = || {
            let on_map = DATA.maps.get(here).cloned().unwrap_or_default();
            let mut mobs: Vec<u16> = if search.is_empty() && !on_map.is_empty() { on_map.clone() } else { DATA.mobs.keys().copied().collect() };
            mobs.retain(|mob| matches(DATA.mob(*mob)));
            mobs.sort_by_key(|mob| (!on_map.contains(mob), DATA.mob(*mob).to_owned(), *mob));
            mobs.into_iter().map(|mob| {
                let (name, level, rank) = &DATA.mobs[&mob];
                (mob, format!("{name}  Lv {level}{}", ["", "  Miniboss", "  MVP"][usize::from(*rank).min(2)]))
            })
        };
        let skills = |fits: &dyn Fn(&net::Skill) -> bool| -> Vec<(Choice, String)> {
            let known = self.sheet.skills.iter().filter(|skill| skill.level > 0 && fits(skill));
            known.map(|skill| (Choice::Skill(skill.id, skill.level), self.skill(skill.id))).filter(|(_, name)| matches(name)).collect()
        };
        let goods = |fits: &dyn Fn(u32) -> bool, all: bool| -> Vec<(Choice, String)> {
            let carried = |id: &u32| self.sheet.items.contains(id);
            let mut ids: Vec<u32> =
                if all && !search.is_empty() { items.keys().copied().collect() } else { DATA.items.keys().chain(&self.sheet.items).copied().collect() };
            ids.sort_unstable();
            ids.dedup();
            let named = ids.into_iter().filter(|id| fits(*id)).map(|id| (id, items.get(&id).map_or_else(|| self.item(id), |info| info.name(true).to_owned())));
            let mut found: Vec<(u32, String)> = named.filter(|(_, name)| matches(name)).collect();
            found.sort_by_key(|(id, _)| (!carried(id), DATA.items.get(id).is_none_or(|known| known.3 == 0), *id));
            found.into_iter().map(|(id, name)| (Choice::Item(id), if carried(&id) { format!("{name}  (มีอยู่)") } else { name })).collect()
        };
        let known = |id: u32| DATA.items.get(&id);
        self.found = match what {
            For::Map => {
                let level = i32::from(self.sheet.level);
                let mut maps: Vec<(i32, Choice, String)> = Vec::new();
                for (map, mobs) in &DATA.maps {
                    let plain: Vec<&(String, u16, u8)> = mobs.iter().filter_map(|mob| DATA.mobs.get(mob)).filter(|mob| mob.2 == 0).collect();
                    let names: Vec<&str> = plain.iter().map(|mob| mob.0.as_str()).collect();
                    if plain.is_empty() || !(matches(map) || names.iter().any(|name| matches(name))) {
                        continue;
                    }
                    let average = plain.iter().map(|mob| i32::from(mob.1)).sum::<i32>() / plain.len() as i32;
                    maps.push(((average - level).abs(), Choice::Map(map.clone()), format!("{map}  Lv {average}  {}", names.join(", "))));
                }
                maps.sort_by(|a, b| (a.0, &a.2).cmp(&(b.0, &b.2)));
                maps.into_iter().map(|(_, choice, text)| (choice, text)).collect()
            }
            For::Who(_) => {
                let common = [Who::All, Who::Crowd(2), Who::Crowd(3), Who::Crowd(5), Who::Boss].map(|who| (Choice::Who(who), Self::who(who)));
                let common = common.into_iter().filter(|(_, name)| matches(name));
                common.chain(mobs().map(|(mob, text)| (Choice::Who(Who::Mob(mob)), text))).collect()
            }
            For::List(List::Targets | List::FleeMobs) => mobs().map(|(mob, text)| (Choice::Mob(mob), text)).collect(),
            For::List(List::Rules) => skills(&hits),
            For::List(List::Buffs) => skills(&|skill| !hits(skill) && matches!(skill.kind, net::Skill::SELF | net::Skill::FRIEND)),
            For::List(List::FriendBuffs) => skills(&|skill| skill.kind == net::Skill::FRIEND),
            For::List(List::Foods) => goods(&|id| known(id).is_some_and(|item| item.2 > 0), false),
            For::List(List::HpItems) => goods(&|id| known(id).is_some_and(|item| item.1 & 1 != 0), false),
            For::List(List::SpItems) => goods(&|id| known(id).is_some_and(|item| item.1 & 2 != 0), false),
            For::List(List::Buy) => goods(&|id| known(id).is_some_and(|item| item.3 > 0), false),
            For::List(List::Loot | List::Back) => goods(&|id| self.sheet.items.contains(&id) || !search.is_empty(), true),
        };
        self.found.truncate(200);
        self.listed = Some((what, search));
    }

    fn page(&self, preset: &Preset, font: &Font) -> (Vec<Widget>, f32) {
        let mut page = Page { font, out: Vec::new(), at: [0.0; 2], wide: self.view_box()[2] };
        if self.picker.is_some() {
            for (choice, text) in &self.found {
                let text = fit(font, text, page.wide - 20.0);
                page.put(&text, page.wide, Look::Row, Some(Do::Choose(choice.clone())));
            }
            if self.found.is_empty() {
                page.note("ไม่พบ ลองพิมพ์ค้นหาคำอื่น");
            }
            let tall = page.at[1] + TALL;
            return (page.out, tall);
        }
        let mob = |id: &u16| DATA.mob(*id).to_owned();
        let item = |id: &u32| self.item(*id);
        match self.tab {
            0 => {
                page.head("แผนที่ล่า");
                let map = if preset.map.is_empty() { "ที่ยืนอยู่ตอนเริ่ม".to_owned() } else { preset.map.clone() };
                page.put(&map, 150.0, Look::Box, Some(Do::Pick(For::Map)));
                page.button("เลือกแผนที่", Do::Pick(For::Map));
                if !preset.map.is_empty() {
                    page.button("ใช้ที่ยืนอยู่", Do::Put(|preset| preset.map.clear()));
                }
                page.head("ตีตัวไหน");
                page.choice("ทุกตัว", preset.all, Do::Put(|preset| preset.all = true));
                page.choice("เฉพาะที่เลือก", !preset.all, Do::Put(|preset| preset.all = false));
                page.line();
                if !preset.all {
                    page.chips(List::Targets, preset.targets.iter().map(mob), "+ เพิ่มมอน");
                }
                page.head("ตัวอื่นๆ");
                page.flag(preset, "มอนตัวอื่นมาตี ให้ตีกลับ", |preset| &mut preset.hit_back);
                page.flag(preset, "ตีตัวที่คนอื่นกำลังสู้", |preset| &mut preset.steal);
                page.flag(preset, "ตี Miniboss", |preset| &mut preset.minibosses);
                page.flag(preset, "ตี MVP", |preset| &mut preset.mvps);
            }
            1 => {
                page.head("ตีด้วย");
                page.choice("ตีธรรมดา", preset.style == Style::Plain, Do::Put(|preset| preset.style = Style::Plain));
                page.choice("สกิลอย่างเดียว", preset.style == Style::Skill, Do::Put(|preset| preset.style = Style::Skill));
                page.choice("ทั้งสองอย่าง", preset.style == Style::Both, Do::Put(|preset| preset.style = Style::Both));
                page.line();
                page.number(preset, "หยุดใช้สกิลเมื่อ SP เหลือ", |preset| &mut preset.sp_stop, 5, [0, 95], "%");
                page.head("กฎสกิล (ไล่จากบนลงล่าง)");
                for (at, rule) in preset.rules.iter().enumerate() {
                    page.line();
                    page.label(&format!("{}. {}", at + 1, self.skill(rule.skill)));
                    page.stepper(&format!("Lv {}", rule.level), Do::Level(List::Rules, at, -1), Do::Level(List::Rules, at, 1));
                    page.line();
                    page.at[0] = 18.0;
                    page.label("ใส่");
                    page.button(&Self::who(rule.who), Do::Pick(For::Who(at)));
                    let times = if rule.times == 0 { "จนตาย".to_owned() } else { format!("{} ที", rule.times) };
                    page.stepper(&times, Do::Times(at, -1), Do::Times(at, 1));
                    if at > 0 {
                        page.button("เลื่อนขึ้น", Do::Up(at));
                    }
                    page.button("ลบ", Do::Remove(List::Rules, at));
                }
                page.line();
                page.button("+ เพิ่มสกิล", Do::Pick(For::List(List::Rules)));
            }
            2 => {
                page.head("บัฟตัวเอง");
                for (at, buff) in preset.buffs.iter().enumerate() {
                    page.line();
                    page.label(&self.skill(buff.skill));
                    page.stepper(&format!("Lv {}", buff.level), Do::Level(List::Buffs, at, -1), Do::Level(List::Buffs, at, 1));
                    page.button("ลบ", Do::Remove(List::Buffs, at));
                }
                page.line();
                page.button("+ เพิ่มบัฟ", Do::Pick(For::List(List::Buffs)));
                page.head("สกิลใส่เพื่อน");
                for (at, buff) in preset.friend_buffs.iter().enumerate() {
                    page.line();
                    page.label(&self.skill(buff.skill));
                    page.stepper(&format!("Lv {}", buff.level), Do::Level(List::FriendBuffs, at, -1), Do::Level(List::FriendBuffs, at, 1));
                    let when =
                        if buff.below == 0 { "เมื่อหมดเวลา".to_owned() } else { format!("HP ต่ำกว่า {}%", buff.below) };
                    page.stepper(&when, Do::Below(at, -5), Do::Below(at, 5));
                    page.button("ลบ", Do::Remove(List::FriendBuffs, at));
                }
                page.line();
                page.button("+ เพิ่มสกิลให้เพื่อน", Do::Pick(For::List(List::FriendBuffs)));
                page.line();
                page.label("ใส่ให้");
                page.choice("ทั้งปาร์ตี้", preset.friends.is_empty(), Do::Put(|preset| preset.friends.clear()));
                let others = self.sheet.friends.iter().filter(|name| !preset.friends.contains(name));
                for name in preset.friends.iter().chain(others) {
                    page.put(name, font.width(name) + MARK + 10.0, Look::Check(preset.friends.contains(name)), Some(Do::Friend(name.clone())));
                }
                page.head("ไอเท็มบัฟและอาหาร");
                page.flag(preset, "กินเองเมื่อหมดเวลา", |preset| &mut preset.eat);
                page.line();
                page.chips(List::Foods, preset.foods.iter().map(item), "+ เพิ่มของกิน");
            }
            3 => {
                page.head("ยาฟื้น HP (ใช้ตัวแรกที่มี)");
                page.number(preset, "กินเมื่อ HP ต่ำกว่า", |preset| &mut preset.hp_at, 5, [0, 95], "%");
                page.line();
                page.chips(List::HpItems, preset.hp_items.iter().map(item), "+ เพิ่มยา HP");
                page.head("ยาฟื้น SP");
                page.number(preset, "กินเมื่อ SP ต่ำกว่า", |preset| &mut preset.sp_at, 5, [0, 95], "%");
                page.line();
                page.chips(List::SpItems, preset.sp_items.iter().map(item), "+ เพิ่มยา SP");
                page.head("นั่งพัก (เฉพาะโหมดบอทเล่นเอง)");
                page.flag(preset, "นั่งพัก", |preset| &mut preset.sit);
                page.line();
                page.number(preset, "นั่งเมื่อ HP ต่ำกว่า", |preset| &mut preset.sit_hp, 5, [0, 95], "%");
                page.number(preset, "หรือ SP ต่ำกว่า", |preset| &mut preset.sit_sp, 5, [0, 95], "%");
                page.line();
                page.number(preset, "ลุกเมื่อ HP ถึง", |preset| &mut preset.stand_hp, 5, [5, 100], "%");
                page.number(preset, "และ SP ถึง", |preset| &mut preset.stand_sp, 5, [0, 100], "%");
            }
            4 => {
                page.head("วิงหามอน (เฉพาะโหมดบอทเล่นเอง)");
                page.choice("ไม่ใช้", preset.search == Wing::No, Do::Put(|preset| preset.search = Wing::No));
                page.choice("Fly Wing", preset.search == Wing::Fly, Do::Put(|preset| preset.search = Wing::Fly));
                page.choice("Teleport", preset.search == Wing::Teleport, Do::Put(|preset| preset.search = Wing::Teleport));
                page.line();
                page.number(preset, "เมื่อไม่เจอมอนที่ล่านาน", |preset| &mut preset.search_s, 1, [2, 120], " วิ");
                page.head("หนีด้วย");
                page.choice("ไม่หนี", preset.flee == Wing::No, Do::Put(|preset| preset.flee = Wing::No));
                page.choice("Fly Wing", preset.flee == Wing::Fly, Do::Put(|preset| preset.flee = Wing::Fly));
                page.choice("Teleport", preset.flee == Wing::Teleport, Do::Put(|preset| preset.flee = Wing::Teleport));
                page.flag(preset, "หนีในโหมดผู้เล่นเดินด้วย", |preset| &mut preset.flee_assist);
                page.head("หนีเมื่อ");
                page.number(preset, "HP ต่ำกว่า", |preset| &mut preset.flee_hp, 5, [0, 95], "%");
                page.number(preset, "SP ต่ำกว่า", |preset| &mut preset.flee_sp, 5, [0, 95], "%");
                page.line();
                page.number(preset, "มอนรุมเกิน", |preset| &mut preset.flee_crowd, 1, [0, 30], " ตัว");
                page.flag(preset, "เจอ Miniboss", |preset| &mut preset.flee_minibosses);
                page.flag(preset, "เจอ MVP", |preset| &mut preset.flee_mvps);
                page.line();
                page.label("เจอมอนเหล่านี้");
                page.line();
                page.chips(List::FleeMobs, preset.flee_mobs.iter().map(mob), "+ เพิ่มมอนที่ต้องหนี");
            }
            _ => {
                page.head("เก็บของ");
                page.choice("ไม่เก็บ", preset.loot == Loot::No, Do::Put(|preset| preset.loot = Loot::No));
                page.choice("ทั้งหมด", preset.loot == Loot::All, Do::Put(|preset| preset.loot = Loot::All));
                page.choice("เฉพาะรายการ", preset.loot == Loot::List, Do::Put(|preset| preset.loot = Loot::List));
                page.line();
                if preset.loot == Loot::List {
                    page.flag(preset, "การ์ดทุกใบ", |preset| &mut preset.loot_cards);
                    page.flag(preset, "Memory, Ymir, Rift Key", |preset| &mut preset.loot_treasure);
                    page.line();
                    page.chips(List::Loot, preset.loot_items.iter().map(item), "+ เพิ่มของที่เก็บ");
                }
                page.number(preset, "หยุดเก็บเมื่อน้ำหนักถึง", |preset| &mut preset.loot_weight, 5, [5, 100], "%");
                page.flag(preset, "เก็บของใกล้ตัวตอนผู้เล่นเดิน", |preset| &mut preset.loot_assist);
                page.head("กลับเมืองเมื่อ (เฉพาะโหมดบอทเล่นเอง)");
                page.flag(preset, "ตาย", |preset| &mut preset.back_dead);
                page.flag(preset, "ยาหมด", |preset| &mut preset.back_potions);
                page.number(preset, "น้ำหนักถึง", |preset| &mut preset.back_weight, 2, [0, 98], "%");
                page.line();
                page.label("ของเหล่านี้หมด");
                page.line();
                page.chips(List::Back, preset.back_items.iter().map(item), "+ เพิ่มของที่ต้องมี");
                page.head("ในเมือง");
                page.flag(preset, "ฝากของที่ล่าได้เข้าคลัง", |preset| &mut preset.store);
                page.flag(preset, "ซื้อของแล้วกลับไปล่าต่อ", |preset| &mut preset.return_hunt);
                page.line();
                if preset.return_hunt {
                    page.label("ซื้อเติมให้ครบ");
                    for (at, (id, amount)) in preset.buy.iter().enumerate() {
                        page.line();
                        page.label(&self.item(*id));
                        page.stepper(&amount.to_string(), Do::Amount(at, -10), Do::Amount(at, 10));
                        page.button("+100", Do::Amount(at, 100));
                        page.button("ลบ", Do::Remove(List::Buy, at));
                    }
                    page.line();
                    page.button("+ เพิ่มของที่ซื้อ", Do::Pick(For::List(List::Buy)));
                }
            }
        }
        let tall = page.at[1] + TALL;
        (page.out, tall)
    }

    /// Everything in the window, by its place inside it.
    fn widgets(&self, settings: &Settings, mode: Mode, font: &Font) -> Vec<Widget> {
        let mut out = Vec::new();
        let part = |at, look, text: &str, does| Widget { at, look, text: text.to_owned(), does, page: false };
        let mut y = TITLE_HEIGHT + GAP;
        out.push(part([PAD, y, 60.0, TALL], Look::Text(DIM), "ชุดที่ใช้", None));
        for at in 0..3 {
            out.push(part([PAD + 64.0 + at as f32 * 58.0, y, 52.0, TALL], Look::Radio(settings.chosen == at), &format!("ชุด {}", at + 1), Some(Do::Preset(at))));
        }
        out.push(part([WIDTH - PAD - 200.0, y, 200.0, TALL], Look::Text(DIM), "บันทึกให้เองทุกครั้งที่แก้", None));
        y += TALL + GAP;
        if let Some(what) = self.picker {
            let title = match what {
                For::Map => "เลือกแผนที่ (ค้นชื่อแผนที่หรือมอน)",
                For::Who(_) => "ใส่ตัวไหน",
                For::List(List::Targets | List::FleeMobs) => "เลือกมอน",
                For::List(List::Rules | List::Buffs | List::FriendBuffs) => "เลือกสกิล",
                For::List(_) => "เลือกไอเท็ม",
            };
            out.push(part([PAD, y, 70.0, TALL], Look::Button(false), "< กลับ", Some(Do::Back)));
            out.push(part([PAD + 76.0, y, 230.0, TALL], Look::Text(HEADING), title, None));
            let caret = if self.typing { "|" } else { "" };
            let shown = if self.search.is_empty() && !self.typing {
                "แตะเพื่อพิมพ์ค้นหา".to_owned()
            } else {
                format!("{}{caret}", self.search)
            };
            out.push(part([PAD + 312.0, y, WIDTH - 2.0 * PAD - 312.0, TALL], Look::Box, &shown, Some(Do::Search)));
        } else {
            let wide = (WIDTH - 1.0) / TABS.len() as f32;
            for (at, tab) in TABS.iter().enumerate() {
                let left = (at as f32 * wide).round();
                let end = ((at + 1) as f32 * wide).round() + 1.0;
                out.push(part([left, y, end - left, TALL], Look::Tab(self.tab == at), tab, Some(Do::Tab(at))));
            }
        }
        let [x, y, wide, tall] = self.view_box();
        let (page, whole) = self.page(settings.preset(), font);
        let scroll = self.scroll.min((whole - tall).max(0.0));
        out.extend(page.into_iter().map(|mut widget| {
            widget.at = [widget.at[0] + x, widget.at[1] + y - scroll, widget.at[2], widget.at[3]];
            widget
        }));
        if whole > tall {
            let step = tall - 2.0 * TALL;
            out.push(part([x + wide + GAP, y, RAIL, TALL * 2.0], Look::Button(false), "▲", (scroll > 0.0).then_some(Do::Scroll(-step))));
            out.push(part(
                [x + wide + GAP, y + tall - TALL * 2.0, RAIL, TALL * 2.0],
                Look::Button(false),
                "▼",
                (scroll < whole - tall).then_some(Do::Scroll(step)),
            ));
        }
        let y = self.height() - TALL - 1.0;
        let wide = (WIDTH - 2.0 * PAD - 2.0 * GAP) / 3.0;
        for (at, (text, to)) in [("บอทเล่นเองทั้งหมด", Mode::Full), ("ผู้เล่นเดิน บอทตี", Mode::Assist), ("หยุด", Mode::Off)].into_iter().enumerate()
        {
            out.push(part([PAD + at as f32 * (wide + GAP), y, wide, TALL], Look::Button(mode == to && to != Mode::Off), text, Some(Do::Start(to))));
        }
        out
    }

    /// Whether the window is under the pointer.
    pub fn covers(&self, cursor: [f32; 2]) -> bool {
        self.frame.local(cursor, self.height()).is_some()
    }

    fn seen(&self, widget: &Widget) -> bool {
        let [_, y, _, tall] = self.view_box();
        !widget.page || widget.at[1] + widget.at[3] > y && widget.at[1] < y + tall
    }

    fn hit(&self, local: [f32; 2], settings: &Settings, mode: Mode, font: &Font) -> Option<Widget> {
        let [x, y, wide, tall] = self.view_box();
        let on_page = contains([x, y], [wide, tall], local);
        let on = |widget: &Widget| contains([widget.at[0], widget.at[1]], [widget.at[2], widget.at[3]], local) && (!widget.page || on_page);
        self.widgets(settings, mode, font).into_iter().find(|widget| widget.does.is_some() && on(widget))
    }

    pub fn wheel(&mut self, rows: i32, settings: &Settings, font: &Font) {
        self.scroll_by(rows as f32 * 24.0, settings, font);
    }

    fn scroll_by(&mut self, by: f32, settings: &Settings, font: &Font) {
        let whole = self.page(settings.preset(), font).1;
        self.scroll = (self.scroll + by).clamp(0.0, (whole - self.view_box()[3]).max(0.0));
    }

    /// A tap or click: changes the settings, and what the game has to do about it.
    pub fn click(&mut self, cursor: [f32; 2], settings: &mut Settings, mode: Mode, font: &Font) -> Asks {
        let Some(local) = self.frame.local(cursor, self.height()) else { return Asks::Nothing };
        if let Some(title) = self.frame.title_hit(local) {
            if title == TitleHit::Close {
                self.close();
            } else {
                self.frame.click_title(title);
            }
            return Asks::Nothing;
        }
        self.typing = false;
        let Some(does) = self.hit(local, settings, mode, font).and_then(|widget| widget.does) else { return Asks::Nothing };
        self.act(does, settings, font)
    }

    fn act(&mut self, does: Do, settings: &mut Settings, font: &Font) -> Asks {
        let learnt: HashMap<u16, u16> = self.sheet.skills.iter().map(|skill| (skill.id, skill.level)).collect();
        let preset = settings.preset_mut();
        match does {
            Do::Tab(at) => (self.tab, self.scroll) = (at, 0.0),
            Do::Preset(at) => {
                settings.chosen = at;
                (self.scroll, self.listed) = (0.0, None);
                return Asks::Save;
            }
            Do::Start(mode) => return Asks::Start(mode),
            Do::Scroll(by) => self.scroll_by(by, settings, font),
            Do::Pick(what) => {
                (self.picker, self.scroll, self.typing, self.listed) = (Some(what), 0.0, true, None);
                self.search.clear();
            }
            Do::Back => (self.picker, self.scroll) = (None, 0.0),
            Do::Search => self.typing = true,
            Do::Choose(choice) => {
                if let Some(what) = self.picker.take() {
                    choose(preset, what, choice);
                }
                self.scroll = 0.0;
                return Asks::Save;
            }
            Do::Put(put) => {
                put(preset);
                return Asks::Save;
            }
            Do::Flip(flag) => {
                let flag = flag(preset);
                *flag = !*flag;
                return Asks::Save;
            }
            Do::Step(number, by, [least, most]) => {
                let number = number(preset);
                *number = (i32::from(*number) + by).clamp(least, most) as u8;
                return Asks::Save;
            }
            Do::Remove(list, at) => {
                remove(preset, list, at);
                return Asks::Save;
            }
            Do::Up(at) => {
                if at > 0 && at < preset.rules.len() {
                    preset.rules.swap(at, at - 1);
                }
                return Asks::Save;
            }
            Do::Times(at, by) => {
                if let Some(rule) = preset.rules.get_mut(at) {
                    rule.times = (i32::from(rule.times) + by).clamp(0, 99) as u8;
                }
                return Asks::Save;
            }
            Do::Level(list, at, by) => {
                let level = match list {
                    List::Rules => preset.rules.get_mut(at).map(|rule| (rule.skill, &mut rule.level)),
                    List::Buffs => preset.buffs.get_mut(at).map(|buff| (buff.skill, &mut buff.level)),
                    _ => preset.friend_buffs.get_mut(at).map(|buff| (buff.skill, &mut buff.level)),
                };
                if let Some((skill, level)) = level {
                    let most = learnt.get(&skill).copied().unwrap_or(*level).max(1);
                    *level = (i32::from(*level) + by).clamp(1, most.into()) as u16;
                }
                return Asks::Save;
            }
            Do::Below(at, by) => {
                if let Some(buff) = preset.friend_buffs.get_mut(at) {
                    buff.below = (i32::from(buff.below) + by).clamp(0, 95) as u8;
                }
                return Asks::Save;
            }
            Do::Amount(at, by) => {
                if let Some((_, amount)) = preset.buy.get_mut(at) {
                    *amount = (i32::from(*amount) + by).clamp(10, 5000) as u16;
                }
                return Asks::Save;
            }
            Do::Friend(name) => {
                match preset.friends.iter().position(|friend| *friend == name) {
                    Some(at) => drop(preset.friends.remove(at)),
                    None => preset.friends.push(name),
                }
                return Asks::Save;
            }
        }
        Asks::Nothing
    }

    /// Before the frame borrows the window: its colours, the names it shows, and the picker's list.
    pub fn prepare(&mut self, (gpu, grf): (&Gpu, &Grf), settings: &Settings, skill_info: &HashMap<u16, SkillInfo>, items: &HashMap<u32, ItemInfo>) {
        self.looks.get_or_insert_with(|| Looks {
            outline: gpu.solid(OUTLINE),
            band: gpu.solid(BAND),
            radio: ["radiobtn_off", "radiobtn_on"].map(|name| gpu.load_texture(grf, &format!("{UI}{name}.bmp"), false)),
            check: ["checkbox_0", "checkbox_1"].map(|name| gpu.load_texture(grf, &format!("{UI}{name}.bmp"), false)),
            icons: icons().map(|icon| gpu.texture(&icon, false)),
        });
        if !self.frame.open {
            return;
        }
        let preset = settings.preset();
        let used = [&preset.foods, &preset.hp_items, &preset.sp_items, &preset.loot_items, &preset.back_items].into_iter().flatten().copied();
        let name = |id: u32| Some((id, items.get(&id)?.name(true).to_owned()));
        self.sheet.item_names = used.chain(preset.buy.iter().map(|(item, _)| *item)).filter_map(name).collect();
        let rules = preset.rules.iter().map(|rule| rule.skill).chain(preset.buffs.iter().chain(&preset.friend_buffs).map(|buff| buff.skill));
        let skills = self.sheet.skills.iter().map(|skill| skill.id).chain(rules);
        self.sheet.skill_names = skills.filter_map(|id| Some((id, skill_info.get(&id)?.name.clone()))).collect();
        self.list_choices(settings, items);
    }

    pub fn draw<'a>(&'a self, layer: &mut Layer<'a>, chrome: &'a Chrome, font: &Font, settings: &Settings, mode: Mode, cursor: [f32; 2]) {
        let shown = !self.frame.minimized;
        let tall = self.height();
        if shown {
            chrome.draw_body(layer, self.frame.at([0.0; 2]), [WIDTH, tall]);
            chrome.draw_footer(layer, self.frame.at([0.0, tall]), WIDTH, FOOT);
        }
        self.frame.draw_title(layer, chrome, TITLE, cursor);
        let (Some(looks), true) = (&self.looks, shown) else { return };
        let [x, y, wide, high] = self.view_box();
        // The line the open tab breaks, as the game's settings have it.
        layer.sprites.push((&looks.outline, self.frame.at([0.0, TITLE_HEIGHT + GAP + 2.0 * TALL + GAP - 1.0]), [WIDTH, 1.0]));
        let pointed = self.frame.local(cursor, tall);
        let widgets = self.widgets(settings, mode, font);
        let draw = |layer: &mut Layer<'a>, widget: &Widget| {
            let over = widget.does.is_some() && pointed.is_some_and(|local| contains([widget.at[0], widget.at[1]], [widget.at[2], widget.at[3]], local));
            let [x, y, wide, tall] = widget.at;
            let corner = self.frame.at([x, y]);
            let text = fit(font, &widget.text, wide - 4.0);
            let low = ((tall - font.line_height()) / 2.0).trunc();
            let middle = ((wide - font.width(&text)) / 2.0).trunc();
            let say = |layer: &mut Layer<'a>, left: f32, color: [u8; 3]| layer.texts.push((text.clone(), [corner[0] + left, corner[1] + low], color));
            let framed = |layer: &mut Layer<'a>, open: bool| {
                layer.sprites.push((&looks.outline, corner, [wide, tall]));
                layer.sprites.push((&chrome.white, [corner[0] + 1.0, corner[1] + 1.0], [wide - 2.0, tall - if open { 1.0 } else { 2.0 }]));
            };
            match widget.look {
                Look::Text(color) => say(layer, 0.0, color),
                Look::Heading => {
                    layer.sprites.push((&looks.band, corner, [wide, tall - 4.0]));
                    layer.texts.push((text, [corner[0] + 6.0, corner[1] + low - 2.0], HEADING));
                }
                Look::Button(held) => {
                    let look = if widget.does.is_none() {
                        3
                    } else if held {
                        2
                    } else {
                        usize::from(over)
                    };
                    chrome.draw_tall_button(layer, font, corner, [wide, tall], &text, look);
                }
                Look::Tab(open) => {
                    framed(layer, open);
                    say(layer, middle, if open || over { TEXT } else { DIM });
                }
                Look::Box => {
                    framed(layer, false);
                    say(layer, middle, TEXT);
                }
                Look::Row => {
                    if over {
                        layer.sprites.push((&looks.band, corner, [wide, tall]));
                    }
                    layer.sprites.push((&looks.outline, [corner[0], corner[1] + tall], [wide, 1.0]));
                    say(layer, 6.0, TEXT);
                }
                Look::Radio(on) | Look::Check(on) => {
                    if over {
                        layer.sprites.push((&looks.band, corner, [wide, tall]));
                    }
                    let marks = if matches!(widget.look, Look::Radio(_)) { &looks.radio } else { &looks.check };
                    let mark = &marks[usize::from(on)];
                    layer.sprites.push((mark, [corner[0] + 3.0, corner[1] + ((tall - mark.size[1]) / 2.0).trunc()], mark.size));
                    layer.texts.push((widget.text.clone(), [corner[0] + MARK + 2.0, corner[1] + low], TEXT));
                }
            }
        };
        for widget in widgets.iter().filter(|widget| !widget.page) {
            draw(layer, widget);
        }
        let [x, y] = self.frame.at([x, y]);
        let page = layer.clipped(Some([x, y, wide, high]));
        for widget in widgets.iter().filter(|widget| widget.page && self.seen(widget)) {
            draw(page, widget);
        }
    }

    /// The button by the cash shop's, lit by the mode, and the strip under it.
    pub fn draw_quick<'a>(&'a self, layer: &mut Layer<'a>, chrome: &'a Chrome, font: &Font, mode: Mode, (doing, tally): (&str, &str), cursor: [f32; 2]) {
        let Some(looks) = &self.looks else { return };
        let [x, y, wide, tall] = icon_box();
        layer.sprites.push((&looks.icons[mode as usize], [x, y], [wide, tall]));
        let Some((bar, again, stop)) = strip(mode) else { return };
        layer.sprites.push((&chrome.border, [bar[0], bar[1]], [bar[2], bar[3]]));
        layer.sprites.push((&chrome.white, [bar[0] + 1.0, bar[1] + 1.0], [bar[2] - 2.0, bar[3] - 2.0]));
        for (at, text) in [(Some(stop), "หยุด"), (again, "ให้บอทเดินต่อ")] {
            let Some([x, y, wide, tall]) = at else { continue };
            chrome.draw_tall_button(layer, font, [x, y], [wide, tall], text, usize::from(contains([x, y], [wide, tall], cursor)));
        }
        let room = again.unwrap_or(stop)[0] - bar[0] - 14.0;
        let head = if mode == Mode::Full { "บอทเล่นเอง" } else { "ผู้เล่นเดิน บอทตี" };
        layer.texts.push((fit(font, &format!("{head}  {tally}"), room), [bar[0] + 8.0, bar[1] + 5.0], HEADING));
        layer.texts.push((fit(font, doing, room), [bar[0] + 8.0, bar[1] + 22.0], TEXT));
    }

    /// The buttons on screen, for scripted clicks.
    pub fn button_boxes(&self, settings: &Settings, mode: Mode, font: &Font) -> Vec<(String, [f32; 4])> {
        let named = |name: &str, at: [f32; 4]| (format!("helper {name}"), at);
        let mut boxes = vec![named("icon", icon_box())];
        if let Some((_, again, stop)) = strip(mode) {
            boxes.push(named("strip stop", stop));
            boxes.extend(again.map(|again| named("walk again", again)));
        }
        if self.frame.open && !self.frame.minimized {
            let [_, y, _, tall] = self.view_box();
            let whole = |widget: &Widget| !widget.page || widget.at[1] >= y && widget.at[1] + widget.at[3] <= y + tall;
            for widget in self.widgets(settings, mode, font).iter().filter(|widget| widget.does.is_some() && whole(widget)) {
                let [x, y] = self.frame.at([widget.at[0], widget.at[1]]);
                boxes.push(named(&widget.text, [x, y, widget.at[2], widget.at[3]]));
            }
        }
        boxes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_land_where_they_belong_and_come_out_again() {
        let mut preset = Preset::default();
        choose(&mut preset, For::Map, Choice::Map("prt_fild08".into()));
        choose(&mut preset, For::List(List::Targets), Choice::Mob(1002));
        choose(&mut preset, For::List(List::Targets), Choice::Mob(1002));
        choose(&mut preset, For::List(List::Rules), Choice::Skill(19, 10));
        choose(&mut preset, For::Who(0), Choice::Who(Who::Crowd(3)));
        choose(&mut preset, For::List(List::FriendBuffs), Choice::Skill(28, 10));
        choose(&mut preset, For::List(List::Buy), Choice::Item(502));
        choose(&mut preset, For::List(List::HpItems), Choice::Item(502));
        assert_eq!((preset.map.as_str(), preset.targets.as_slice()), ("prt_fild08", &[1002][..]));
        assert_eq!(preset.rules, [Rule { skill: 19, level: 10, who: Who::Crowd(3), times: 0 }]);
        assert_eq!(preset.friend_buffs, [Buff { skill: 28, level: 10, below: 70 }], "Heal goes by the friend's HP");
        assert_eq!((preset.buy.as_slice(), preset.hp_items.as_slice()), (&[(502, 50)][..], &[502][..]));
        for list in [List::Targets, List::Rules, List::FriendBuffs, List::Buy, List::HpItems] {
            remove(&mut preset, list, 0);
            remove(&mut preset, list, 0);
        }
        assert_eq!(preset, Preset { map: "prt_fild08".into(), ..Preset::default() });
    }

    #[test]
    fn attack_skills_and_buffs_are_told_apart() {
        let skill = |id, kind| net::Skill { id, kind, level: 10, sp: 1, range: 1, upgradable: false };
        assert!(hits(&skill(19, net::Skill::ENEMY)) && hits(&skill(7, net::Skill::SELF)), "Fire Bolt, Magnum Break");
        assert!(!hits(&skill(34, net::Skill::FRIEND)) && !hits(&skill(45, net::Skill::SELF)), "Blessing, Improve Concentration");
    }

    #[test]
    fn the_button_has_a_picture_for_each_mode() {
        let [off, assist, full] = icons();
        assert!(off.width() == 86 && off != assist && assist != full);
        assert_eq!((full.get_pixel(0, 0)[3], full.get_pixel(43, 43)[3]), (0, 255));
    }

    #[test]
    fn the_button_sits_left_of_the_cash_shops() {
        let ([x, _, wide, _], shop) = (icon_box(), crate::cashshop::button_box(screen()));
        assert!(x + wide < shop[0] && strip(Mode::Off).is_none());
        let (bar, again, stop) = strip(Mode::Assist).unwrap();
        assert!(again.unwrap()[0] > bar[0] && stop[0] > again.unwrap()[0]);
        assert_eq!(quick(Mode::Assist, [stop[0] + 1.0, stop[1] + 1.0]), Some(Quick::Stop));
        assert_eq!(quick(Mode::Off, [stop[0] + 1.0, stop[1] + 1.0]), None);
    }
}
