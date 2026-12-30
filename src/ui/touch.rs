//! The touch controls, for playing with the fingers: a stick to walk with under the left thumb, an attack button with
//! the hotkeys of one row around it under the right one, and a sheet of big buttons for the game's windows. A finger
//! anywhere else is the mouse: a tap clicks, a finger held on a thing presses the right button, one drawn over a
//! window scrolls it, and two turn, tilt and zoom the camera (`App::finger`).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use image::RgbaImage;
use rustnarok_client::lua::{ItemInfo, SkillInfo};
use rustnarok_client::net::{Hotkey, InventoryItem};
use rustnarok_client::text::Font;

use crate::hotkeys::{Hotkeys, PER_ROW};
use crate::render::{Gpu, Texture};
use crate::shortcuts::Action;
use crate::window::{Chrome, TITLE_HEIGHT};
use crate::{Layer, contains, inventory, offset, screen};

/// The rows the game's canvas has with the touch controls: fewer than the classic 768, so what's on it is big enough
/// for a finger on a phone.
pub const ROWS: f32 = 600.0;
/// The fewest it goes down to while a window is open, so that small windows are drawn large.
pub const FEWEST_ROWS: f32 = 420.0;
/// The finger that is the mouse's left button (`App::left_button`).
pub const MOUSE: u64 = u64::MAX;
/// How long a skill's button is held for its skill to be aimed by hand, and a thing for the right button.
pub const HOLD: Duration = Duration::from_millis(380);
/// How long the chat's last lines show while the chat is hidden.
const HEARD: Duration = Duration::from_secs(9);
const HEARD_LINES: usize = 3;

const STICK: f32 = 74.0;
const KNOB: f32 = 34.0;
/// The stick takes a finger this far from its middle, and doesn't move within the inner share of it.
const STICK_TAKES: f32 = 112.0;
const STICK_STILL: f32 = 0.22;
const SLOT: f32 = 29.0;
const SMALL: f32 = 25.0;

const ICONS: u32 = 32;
static PICTURES: &[u8] = include_bytes!("../../assets/touch.png");

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Key {
    Stick,
    Attack,
    /// The next monster near.
    Next,
    PickUp,
    Sit,
    /// The next row of hotkeys.
    Page,
    /// The sheet of windows; while a window is open, what closes it.
    Menu,
    Chat,
    /// A hotkey of the row shown.
    Slot(usize),
    /// One of the two quick slots.
    Quick(usize),
}

/// What a tap on the sheet opens.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Open {
    Do(Action),
    Tree,
    Helper,
    Settings,
    System,
    Camera,
}

const SHEET: [(u32, &str, Open); 21] = [
    (4, "กระเป๋า", Open::Do(Action::Inventory)),
    (5, "สวมใส่", Open::Do(Action::Equipment)),
    (6, "สกิล", Open::Do(Action::Skills)),
    (7, "ค่าสถานะ", Open::Do(Action::Status)),
    (14, "ผังพาสซีฟ", Open::Tree),
    (0, "ผู้ช่วยล่า", Open::Helper),
    (8, "เควส", Open::Do(Action::Quests)),
    (9, "ปาร์ตี้", Open::Do(Action::Party)),
    (15, "กิลด์", Open::Do(Action::Guild)),
    (10, "แผนที่นี้", Open::Do(Action::MinimapWindow)),
    (16, "แผนที่โลก", Open::Do(Action::WorldMap)),
    (11, "จดหมาย", Open::Do(Action::Mail)),
    (17, "ความสำเร็จ", Open::Do(Action::Achievements)),
    (18, "อีโมท", Open::Do(Action::Emotions)),
    (25, "สลับชุด", Open::Do(Action::SwapEquipment)),
    (20, "รถเข็น", Open::Do(Action::Cart)),
    (21, "สัตว์เลี้ยง", Open::Do(Action::Pet)),
    (19, "ธนาคาร", Open::Do(Action::Bank)),
    (27, "คืนมุมกล้อง", Open::Camera),
    (12, "ตั้งค่า", Open::Settings),
    (28, "ออก", Open::System),
];
const COLUMNS: usize = 7;
const CELL: [f32; 2] = [92.0, 92.0];
const SHEET_EDGE: f32 = 10.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SheetHit {
    Open(Open),
    Close,
    Sheet,
}

/// The circle a key is: its middle and radius.
type Circle = ([f32; 2], f32);

/// How large the controls are drawn: as large on the glass whatever rows the canvas has.
fn scale() -> f32 {
    screen()[1] / ROWS
}

/// Where the keys are on a screen this size.
fn keys(screen: [f32; 2]) -> Vec<(Key, Circle)> {
    let by = screen[1] / ROWS;
    let [width, height] = [screen[0] / by, ROWS];
    let hub = [width - 78.0, height - 78.0];
    let round = |radius: f32, share: f32| {
        let angle = share * std::f32::consts::FRAC_PI_2;
        [hub[0] - radius * angle.cos(), hub[1] - radius * angle.sin()]
    };
    let mut keys = vec![
        (Key::Stick, ([112.0, height - 112.0], STICK)),
        (Key::Attack, (hub, 47.0)),
        (Key::Next, ([width - 34.0, height - 296.0], SMALL)),
        (Key::Page, ([width - 34.0, height - 352.0], SMALL)),
        (Key::PickUp, ([width - 304.0, height - 34.0], SMALL)),
        (Key::Sit, ([width - 360.0, height - 34.0], SMALL)),
        (Key::Chat, ([106.0, height - 302.0], SMALL)),
        (Key::Menu, ([40.0, height - 302.0], SMALL)),
        (Key::Quick(0), ([40.0, height - 232.0], SLOT)),
        (Key::Quick(1), ([106.0, height - 232.0], SLOT)),
    ];
    // The row's nine: four around the attack, five around those, so that a thumb on the attack reaches the first ones.
    keys.extend((0..4).map(|at| (Key::Slot(at), (round(114.0, at as f32 / 3.0), SLOT))));
    keys.extend((0..5).map(|at| (Key::Slot(4 + at), (round(184.0, at as f32 / 4.0), SLOT))));
    keys.into_iter().map(|(key, (middle, radius))| (key, (middle.map(|at| at * by), radius * by))).collect()
}

fn within((middle, radius): Circle, at: [f32; 2]) -> bool {
    (at[0] - middle[0]).hypot(at[1] - middle[1]) <= radius
}

/// Which way a finger `at` pushes the stick, one long; nothing while it's about its middle.
fn pushed(middle: [f32; 2], at: [f32; 2]) -> Option<[f32; 2]> {
    let [x, y] = [at[0] - middle[0], at[1] - middle[1]];
    let length = x.hypot(y);
    (length > STICK * STICK_STILL * scale()).then(|| [x / length, y / length])
}

fn sheet_box() -> [f32; 4] {
    let rows = SHEET.len().div_ceil(COLUMNS) as f32;
    let size = [CELL[0] * COLUMNS as f32 + 2.0 * SHEET_EDGE, CELL[1] * rows + 2.0 * SHEET_EDGE + TITLE_HEIGHT];
    [((screen()[0] - size[0]) / 2.0).round(), ((screen()[1] - size[1]) / 2.0).round(), size[0], size[1]]
}

fn sheet_cell(at: usize) -> [f32; 2] {
    let [x, y, ..] = sheet_box();
    [x + SHEET_EDGE + CELL[0] * (at % COLUMNS) as f32, y + TITLE_HEIGHT + SHEET_EDGE + CELL[1] * (at / COLUMNS) as f32]
}

fn sheet_close() -> [f32; 4] {
    let [x, y, width, _] = sheet_box();
    [x + width - 40.0, y - 14.0, 44.0, 44.0]
}

/// A key held: the finger on it, since when, where, and whether holding it has done its work.
struct Held {
    finger: u64,
    key: Key,
    since: Instant,
    at: [f32; 2],
    done: bool,
}

#[derive(Default)]
pub struct Pad {
    /// The touch controls are shown.
    pub on: bool,
    held: Vec<Held>,
    /// The row of hotkeys shown, of the four.
    pub page: usize,
    pub sheet: bool,
    /// Whom the attack button and the skills aim at when nobody is being attacked.
    pub target: Option<u32>,
    looks: Option<Looks>,
    /// The chat's last line, and when it came.
    heard: Option<(String, Instant)>,
    /// The windows shown and the canvas they were last laid out on (`Game::lay_out`).
    pub laid: (Vec<[f32; 2]>, [f32; 2]),
}

struct Looks {
    icons: Vec<Texture>,
    /// A key's disc: at rest and pressed; the attack's; the stick's ground.
    key: [Texture; 2],
    attack: [Texture; 2],
    ground: Texture,
}

/// A round button `side` pixels wide: dark glass in a gold rim, lit from the top left.
fn disc(side: u32, glass: [f32; 4], rim: [f32; 3], rim_wide: f32) -> RgbaImage {
    let radius = side as f32 / 2.0;
    RgbaImage::from_fn(side, side, |x, y| {
        let [x, y] = [x as f32 + 0.5 - radius, y as f32 + 0.5 - radius];
        let away = x.hypot(y);
        let light = 0.5 - (x + y) / (4.0 * radius) * 1.3;
        let cover = (radius - away).clamp(0.0, 1.0);
        let edge = (away - (radius - rim_wide)).clamp(0.0, 1.0);
        // The rim is round itself: bright along its middle, dark at both sides.
        let bump = 1.0 - ((away - (radius - rim_wide / 2.0)) / (rim_wide / 2.0)).abs().min(1.0) * 0.55;
        let paint = |at: usize| (glass[at] * (0.75 + 0.5 * light) * (1.0 - edge) + rim[at] * bump * (0.55 + 0.75 * light) * edge).clamp(0.0, 255.0) as u8;
        let alpha = cover * (glass[3] * (1.0 - edge) + 0.95 * edge);
        image::Rgba([paint(0), paint(1), paint(2), (alpha * 255.0) as u8])
    })
}

impl Pad {
    /// The key under a finger. The stick takes one a little off it too.
    pub fn hit(&self, at: [f32; 2]) -> Option<Key> {
        if !self.on {
            return None;
        }
        let keys = keys(screen());
        let on = keys.iter().skip(1).find(|(_, circle)| within(*circle, at));
        on.or_else(|| keys.first().filter(|(_, (middle, _))| within((*middle, STICK_TAKES * scale()), at))).map(|&(key, _)| key)
    }

    /// What of the sheet is under a finger; anywhere off it shuts it.
    pub fn sheet_hit(&self, at: [f32; 2]) -> Option<SheetHit> {
        if !self.on || !self.sheet {
            return None;
        }
        let on = |[x, y, width, height]: [f32; 4]| contains([x, y], [width, height], at);
        if on(sheet_close()) || !on(sheet_box()) {
            return Some(SheetHit::Close);
        }
        Some(SHEET.iter().enumerate().find(|(at_, _)| contains(sheet_cell(*at_), CELL, at)).map_or(SheetHit::Sheet, |(_, &(.., open))| SheetHit::Open(open)))
    }

    /// The hotkey a key uses.
    pub fn slot(&self, key: Key, hotkeys: &Hotkeys) -> Option<usize> {
        match key {
            Key::Slot(at) => Some(self.page * PER_ROW + at),
            Key::Quick(at) => Some(hotkeys.quick(at)),
            _ => None,
        }
    }

    /// The hotkey under a finger, for something let go over it.
    pub fn slot_at(&self, at: [f32; 2], hotkeys: &Hotkeys) -> Option<usize> {
        self.slot(self.hit(at)?, hotkeys)
    }

    pub fn press(&mut self, finger: u64, key: Key, at: [f32; 2], now: Instant) {
        self.release(finger);
        self.held.push(Held { finger, key, since: now, at, done: false });
    }

    /// A finger on a key moved; whether it's on one.
    pub fn moved(&mut self, finger: u64, at: [f32; 2]) -> bool {
        let held = self.held.iter_mut().find(|held| held.finger == finger);
        held.map(|held| held.at = at).is_some()
    }

    /// A finger went up: the key it was on, where it still was there and holding it did nothing yet.
    pub fn release(&mut self, finger: u64) -> Option<(Key, bool)> {
        let at = self.held.iter().position(|held| held.finger == finger)?;
        let held = self.held.swap_remove(at);
        let there = keys(screen()).iter().any(|&(key, (middle, radius))| key == held.key && within((middle, radius + 14.0 * scale()), held.at));
        Some((held.key, there && !held.done))
    }

    pub fn let_go(&mut self) {
        self.held.clear();
    }

    /// The hotkeys held long enough to be aimed by hand now, each once.
    pub fn long_held(&mut self, now: Instant) -> Vec<Key> {
        let due = |held: &&mut Held| !held.done && matches!(held.key, Key::Slot(_) | Key::Quick(_)) && now.saturating_duration_since(held.since) >= HOLD;
        self.held
            .iter_mut()
            .filter(due)
            .map(|held| {
                held.done = true;
                held.key
            })
            .collect()
    }

    /// Whether the attack button is held down.
    pub fn attacking(&self) -> bool {
        self.held.iter().any(|held| held.key == Key::Attack)
    }

    /// Which way the stick is pushed.
    pub fn toward(&self) -> Option<[f32; 2]> {
        let held = self.held.iter().find(|held| self.on && held.key == Key::Stick)?;
        let (_, (middle, _)) = keys(screen())[0];
        pushed(middle, held.at)
    }

    /// The buttons on screen, for scripted presses.
    pub fn button_boxes(&self) -> Vec<(String, [f32; 4])> {
        if !self.on {
            return Vec::new();
        }
        let boxed = |([x, y], radius): Circle| [x - radius, y - radius, 2.0 * radius, 2.0 * radius];
        let mut boxes: Vec<_> = keys(screen()).into_iter().map(|(key, circle)| (format!("touch {key:?}"), boxed(circle))).collect();
        if self.sheet {
            boxes.push(("touch sheet close".into(), sheet_close()));
            boxes.extend(SHEET.iter().enumerate().map(|(at, (_, label, _))| {
                let [x, y] = sheet_cell(at);
                (format!("touch sheet {label}"), [x, y, CELL[0], CELL[1]])
            }));
        }
        boxes
    }

    /// Before the frame is drawn: the pictures, and the chat's newest line.
    pub fn prepare(&mut self, gpu: &Gpu, last: Option<&str>, now: Instant) {
        if !self.on {
            return;
        }
        self.looks.get_or_insert_with(|| {
            let strip = image::load_from_memory(PICTURES).map(|strip| strip.to_rgba8()).unwrap_or_default();
            let side = (strip.width() / (ICONS / 2)).max(1);
            let icon = |at: u32| image::imageops::crop_imm(&strip, at % (ICONS / 2) * side, at / (ICONS / 2) * side, side, side).to_image();
            let gold = [232.0, 190.0, 104.0];
            Looks {
                icons: (0..ICONS).map(|at| gpu.texture(&icon(at), true)).collect(),
                key: [
                    gpu.texture(&disc(116, [34.0, 40.0, 62.0, 0.62], gold, 7.0), true),
                    gpu.texture(&disc(116, [120.0, 128.0, 170.0, 0.8], [255.0, 232.0, 160.0], 9.0), true),
                ],
                attack: [
                    gpu.texture(&disc(188, [96.0, 26.0, 30.0, 0.66], gold, 10.0), true),
                    gpu.texture(&disc(188, [196.0, 74.0, 56.0, 0.85], [255.0, 232.0, 160.0], 12.0), true),
                ],
                ground: gpu.texture(&disc(296, [26.0, 32.0, 52.0, 0.36], gold, 6.0), true),
            }
        });
        if let Some(last) = last
            && self.heard.as_ref().is_none_or(|(line, _)| line != last)
        {
            self.heard = Some((last.to_owned(), now));
        }
    }

    /// The menu's button alone (it goes over the windows) or all the others. `lines`: the chat's, newest last; `closes`: a window is open, so the menu's button shuts it.
    #[allow(clippy::too_many_arguments)]
    pub fn draw<'a>(
        &'a self,
        layer: &mut Layer<'a>,
        icons: &'a HashMap<String, Option<Texture>>,
        items: &HashMap<u32, ItemInfo>,
        skills: &HashMap<u16, SkillInfo>,
        inventory: &[InventoryItem],
        hotkeys: &Hotkeys,
        font: &Font,
        cooling: &crate::skills::Cooling<'a>,
        lines: Option<&[(String, [u8; 3], crate::chat::Kind)]>,
        closes: bool,
        aiming: bool,
        menu: bool,
        now: Instant,
    ) {
        let Some(looks) = self.looks.as_ref().filter(|_| self.on) else { return };
        let by = scale();
        let square = |([x, y], radius): Circle| ([(x - radius).round(), (y - radius).round()], [2.0 * radius, 2.0 * radius]);
        for (key, circle) in keys(screen()).into_iter().filter(|(key, _)| (*key == Key::Menu) == menu) {
            let held = self.held.iter().any(|held| held.key == key);
            let (corner, size) = square(circle);
            let icon = match key {
                Key::Stick => {
                    layer.sprites.push((&looks.ground, corner, size));
                    let push = self.held.iter().find(|held| held.key == key).map_or([0.0; 2], |held| {
                        let [x, y] = [held.at[0] - circle.0[0], held.at[1] - circle.0[1]];
                        let far = (STICK - KNOB / 2.0) * by;
                        let reach = far / x.hypot(y).max(far);
                        [x * reach, y * reach]
                    });
                    let (corner, size) = square((offset(circle.0, push), KNOB * by));
                    layer.sprites.push((&looks.key[usize::from(held)], corner, size));
                    continue;
                }
                Key::Attack => {
                    layer.sprites.push((&looks.attack[usize::from(held)], corner, size));
                    let (corner, size) = square((circle.0, 32.0 * by));
                    layer.sprites.push((&looks.icons[0], corner, size));
                    continue;
                }
                Key::Next => 1,
                Key::PickUp => 2,
                Key::Sit => 3,
                Key::Page => 23,
                Key::Chat => 13,
                Key::Menu if closes || aiming => 22,
                Key::Menu => 24,
                Key::Slot(_) | Key::Quick(_) => {
                    layer.sprites.push((&looks.key[usize::from(held)], corner, size));
                    let hotkey = self.slot(key, hotkeys).and_then(|slot| hotkeys.keys.get(slot).copied().flatten());
                    self.draw_hotkey(layer, hotkey, circle.0, icons, items, skills, inventory, font, cooling);
                    if hotkey.is_none()
                        && let Key::Quick(at) = key
                    {
                        let (corner, size) = square((circle.0, 14.0 * by));
                        layer.sprites.push((&looks.icons[29 + at], corner, size));
                    }
                    continue;
                }
            };
            layer.sprites.push((&looks.key[usize::from(held)], corner, size));
            let (corner, size) = square((circle.0, circle.1 * 0.68));
            layer.sprites.push((&looks.icons[icon], corner, size));
            if key == Key::Page {
                layer.outlined(&(self.page + 1).to_string(), [circle.0[0] - 3.0, circle.0[1] - font.line_height() / 2.0]);
            }
        }
        // The chat is hidden and no window is up: what came last, for a while.
        if let (Some(lines), Some((_, came))) = (lines, &self.heard)
            && self.laid.0.is_empty()
            && now.saturating_duration_since(*came) < HEARD
        {
            for (row, (text, color, _)) in lines.iter().rev().take(HEARD_LINES).rev().enumerate() {
                layer.outlined_in(&crate::links::split(text).0, [10.0, 168.0 + row as f32 * (font.line_height() + 3.0)], *color);
            }
        }
    }

    /// A hotkey's skill or item in the middle of its key: the icon twice its size, the level or how many are carried, the
    /// cooldown.
    #[allow(clippy::too_many_arguments)]
    fn draw_hotkey<'a>(
        &self,
        layer: &mut Layer<'a>,
        hotkey: Option<Hotkey>,
        middle: [f32; 2],
        icons: &'a HashMap<String, Option<Texture>>,
        items: &HashMap<u32, ItemInfo>,
        skills: &HashMap<u16, SkillInfo>,
        inventory: &[InventoryItem],
        font: &Font,
        cooling: &crate::skills::Cooling<'a>,
    ) {
        let side = (36.0 * scale()).round();
        let corner = [(middle[0] - side / 2.0).round(), (middle[1] - side / 2.0).round()];
        let Some(Hotkey { skill, id, count }) = hotkey else { return };
        let (path, number) = if skill {
            let Some(info) = u16::try_from(id).ok().and_then(|id| skills.get(&id)) else { return };
            (crate::skills::icon_path(info), i64::from(count))
        } else {
            let amount: i64 = inventory.iter().filter(|item| item.id == id && item.worn == 0).map(|item| i64::from(item.amount)).sum();
            let Some(info) = items.get(&id).filter(|_| amount > 0) else { return };
            (inventory::icon_path(info, true), amount)
        };
        if let Some(Some(icon)) = icons.get(&path) {
            layer.sprites.push((icon, corner, [side; 2]));
        }
        if skill {
            cooling.draw(layer, id as u16, corner, [side; 2]);
        }
        let number = number.to_string();
        layer.outlined(&number, [(middle[0] + side / 2.0 - font.width(&number)).round(), (middle[1] + side / 2.0 - 7.0).round()]);
    }

    pub fn draw_sheet<'a>(&'a self, layer: &mut Layer<'a>, chrome: &'a Chrome, font: &Font, cursor: [f32; 2]) {
        let Some(looks) = self.looks.as_ref().filter(|_| self.on && self.sheet) else { return };
        let [x, y, width, height] = sheet_box();
        chrome.draw_body(layer, [x, y], [width, height]);
        chrome.draw_title_bar(layer, [x, y], width);
        layer.texts.push(("เมนู".to_owned(), [x + 18.0, y + 2.0], [0; 3]));
        for (at, (icon, label, _)) in SHEET.iter().enumerate() {
            let corner = sheet_cell(at);
            if contains(corner, CELL, cursor) {
                layer.sprites.push((&chrome.selection, offset(corner, [3.0, 3.0]), [CELL[0] - 6.0, CELL[1] - 6.0]));
            }
            layer.sprites.push((&looks.icons[*icon as usize], offset(corner, [(CELL[0] - 52.0) / 2.0, 8.0]), [52.0, 52.0]));
            layer.texts.push(((*label).to_owned(), offset(corner, [((CELL[0] - font.width(label)) / 2.0).round(), 66.0]), [0x21, 0x28, 0x42]));
        }
        let [x, y, width, height] = sheet_close();
        layer.sprites.push((&looks.key[1], [x, y], [width, height]));
        layer.sprites.push((&looks.icons[22], [x + 10.0, y + 10.0], [width - 20.0, height - 20.0]));
    }
}

/// A finger that is the mouse: where it came down, where it is, since when.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Finger {
    pub id: u64,
    pub from: [f32; 2],
    pub at: [f32; 2],
    pub since: Instant,
    pub does: Does,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Does {
    /// Pressed as the left button is, and may still become something else.
    Press,
    /// It moved, and what it pressed goes along.
    Drag,
    /// It scrolls the window it's on: how far it has since the last row.
    Scroll(f32),
    /// Its work is done, or another took over: letting go does nothing.
    Done,
}

/// The fingers off the controls.
#[derive(Default)]
pub struct Fingers {
    pub down: Vec<Finger>,
    /// A finger has touched this screen: the controls came up by themselves once.
    pub seen: bool,
    /// The pointer was a finger last, not the mouse.
    pub last: bool,
}

/// How far a finger strays and is still held, and how far it draws a window for a row.
pub const STRAY: f32 = 11.0;
pub const SCROLL_ROW: f32 = 26.0;

/// What two fingers do to the camera when one of them moves from `old` to `new`, the other staying at `still`: how far
/// they turn it, how far they tilt it, and how far apart they went.
pub fn pinch(still: [f32; 2], old: [f32; 2], new: [f32; 2]) -> [f32; 3] {
    let apart = |at: [f32; 2]| (at[0] - still[0]).hypot(at[1] - still[1]);
    // Each finger moves the middle half as far as itself.
    [(new[0] - old[0]) / 2.0, (new[1] - old[1]) / 2.0, apart(new) - apart(old)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_keep_apart_and_on_the_screen() {
        // Phones 16:9 to 21:9, and a tablet, all at the touch controls' rows.
        for size in [[1066.0, ROWS], [1300.0, ROWS], [1400.0, ROWS], [800.0, ROWS]] {
            let keys = keys(size);
            for (at, &(key, (middle, radius))) in keys.iter().enumerate() {
                assert!(middle[0] >= radius && middle[1] >= radius && middle[0] + radius <= size[0] && middle[1] + radius <= size[1], "{key:?} on {size:?}");
                for &(other, (there, wide)) in &keys[at + 1..] {
                    assert!((middle[0] - there[0]).hypot(middle[1] - there[1]) >= radius + wide - 1.0, "{key:?} and {other:?} on {size:?}");
                }
            }
        }
    }

    #[test]
    fn the_stick_points_where_its_pushed() {
        assert_eq!(pushed([100.0, 100.0], [104.0, 98.0]), None, "about the middle: still");
        assert_eq!(pushed([100.0, 100.0], [100.0, 20.0]), Some([0.0, -1.0]));
        assert_eq!(pushed([100.0, 100.0], [400.0, 100.0]), Some([1.0, 0.0]), "as far as it likes");
    }

    #[test]
    fn a_key_let_go_off_it_does_nothing_and_a_held_one_acts_once() {
        let mut pad = Pad { on: true, ..Pad::default() };
        let now = Instant::now();
        let at = |key| keys(screen()).iter().find(|(own, _)| *own == key).unwrap().1.0;
        assert_eq!(pad.hit(at(Key::Attack)), Some(Key::Attack));
        pad.press(1, Key::Attack, at(Key::Attack), now);
        pad.press(2, Key::Slot(3), at(Key::Slot(3)), now);
        assert!(pad.long_held(now).is_empty());
        assert_eq!((pad.long_held(now + HOLD), pad.long_held(now + HOLD)), (vec![Key::Slot(3)], vec![]));
        assert_eq!(pad.release(2), Some((Key::Slot(3), false)), "holding it did it");
        assert!(pad.moved(1, [0.0; 2]));
        assert_eq!(pad.release(1), Some((Key::Attack, false)), "slid off");
        assert_eq!(pad.release(1), None);
    }

    #[test]
    fn two_fingers_turn_or_zoom() {
        assert_eq!(pinch([0.0, 0.0], [100.0, 0.0], [120.0, 0.0]), [10.0, 0.0, 20.0]);
        let [_, tilt, apart] = pinch([0.0, 0.0], [100.0, 0.0], [100.0, 4.0]);
        assert!(tilt == 2.0 && apart < 0.1);
    }
}
