//! Fingers on the screen (`ui::touch`): the ones on the controls, and the others, which are the mouse.

use web_time::Instant;

use winit::event::{ElementState, TouchPhase};
use winit::event_loop::ActiveEventLoop;

use crate::touch::{self, Does, Finger, Key, MOUSE, Open, SheetHit};
use crate::*;

/// How far around a finger on the ground a monster, an item or an NPC still takes the tap.
const NEAR_FINGER: f32 = 24.0;
/// The first of `Game::frames`: the character's window, the hotkey bar and the quick slots.
const CORNERED: usize = 3;

impl App {
    /// A finger came down, moved or went up at `at` on the canvas.
    pub(crate) fn finger(&mut self, event_loop: &ActiveEventLoop, id: u64, phase: TouchPhase, at: [f32; 2]) {
        // The first finger ever brings the controls up; who turns them off again keeps them off.
        if !std::mem::replace(&mut self.fingers.seen, true) && !self.graphics.touch_ui {
            self.graphics.touch_ui = true;
            self.graphics.save();
        }
        self.fingers.last = true;
        match phase {
            TouchPhase::Started => self.finger_down(event_loop, id, at),
            TouchPhase::Moved => self.finger_moved(event_loop, id, at),
            TouchPhase::Ended | TouchPhase::Cancelled => self.finger_up(event_loop, id, phase == TouchPhase::Cancelled),
        }
    }

    fn top_here(&self) -> Option<Top> {
        let (Scene::Game(game), Some(assets)) = (&self.scene, &self.assets) else { return None };
        game.top_at(self.cursor, assets.message.size)
    }

    fn finger_down(&mut self, event_loop: &ActiveEventLoop, id: u64, at: [f32; 2]) {
        let before = std::mem::replace(&mut self.cursor, at);
        if matches!(self.top_here(), Some(Top::TouchPad | Top::TouchMenu)) {
            // Another finger's work goes on where that one is.
            self.cursor = before;
            self.pad_press(id, at);
            return;
        }
        let since = Instant::now();
        if !self.fingers.down.is_empty() {
            // A second finger takes the camera: what the first pressed is let go of.
            self.fingers.down.retain(|finger| finger.id != id);
            for at in 0..self.fingers.down.len() {
                self.let_press_go(event_loop, at);
            }
            self.fingers.down.push(Finger { id, from: at, at, since, does: Does::Done });
            return;
        }
        self.fingers.down.push(Finger { id, from: at, at, since, does: Does::Press });
        if let Scene::Game(game) = &self.scene
            && self.top_here().is_none()
            && let Some(point) = game.near_finger(at, NEAR_FINGER)
        {
            self.cursor = point;
        }
        self.pointer_moved();
        self.left_button(event_loop, ElementState::Pressed);
    }

    /// What a finger pressed is let go of with nothing done, as if it had never come down.
    fn let_press_go(&mut self, event_loop: &ActiveEventLoop, at: usize) {
        let does = std::mem::replace(&mut self.fingers.down[at].does, Does::Done);
        if !matches!(does, Does::Press | Does::Drag) {
            return;
        }
        self.button.due = false;
        if let Scene::Game(game) = &mut self.scene {
            game.dragging = None;
            game.drag_cancelled = true;
        }
        self.left_button(event_loop, ElementState::Released);
        if let Scene::Game(game) = &mut self.scene {
            game.drag_cancelled = false;
        }
    }

    fn finger_moved(&mut self, event_loop: &ActiveEventLoop, id: u64, at: [f32; 2]) {
        if let Scene::Game(game) = &mut self.scene
            && game.pad.moved(id, at)
        {
            return;
        }
        let Some(index) = self.fingers.down.iter().position(|finger| finger.id == id) else { return };
        let old = std::mem::replace(&mut self.fingers.down[index].at, at);
        if let [first, second] = self.fingers.down[..] {
            let still = if index == 0 { second.at } else { first.at };
            if let Scene::Game(game) = &mut self.scene
                && !game.clicks_held()
            {
                let [turn, tilt, apart] = touch::pinch(still, old, at);
                game.camera_goal.fingers(turn, tilt, apart);
            }
            return;
        }
        let finger = self.fingers.down[index];
        let strayed = (at[0] - finger.from[0]).hypot(at[1] - finger.from[1]) > touch::STRAY;
        match finger.does {
            Does::Press if strayed => {
                self.cursor = finger.from;
                let quick = finger.since.elapsed() < touch::HOLD;
                let along = (at[1] - finger.from[1]).abs() > (at[0] - finger.from[0]).abs();
                if quick && along && self.scrolls_here() {
                    self.let_press_go(event_loop, index);
                    self.fingers.down[index].does = Does::Scroll(at[1] - finger.from[1]);
                    return self.scroll_finger(index);
                }
                self.fingers.down[index].does = Does::Drag;
                self.cursor = at;
                self.pointer_moved();
            }
            Does::Press => {}
            Does::Drag => {
                self.cursor = at;
                self.pointer_moved();
            }
            Does::Scroll(far) => {
                self.fingers.down[index].does = Does::Scroll(far + at[1] - old[1]);
                self.scroll_finger(index);
            }
            Does::Done => {}
        }
    }

    /// Whether a finger drawn up or down from here scrolls: on a window whose title bar it didn't take.
    fn scrolls_here(&mut self) -> bool {
        let top = self.top_here();
        let Scene::Game(game) = &mut self.scene else { return false };
        top.is_some_and(|top| !matches!(top, Top::Esc(escape::WindowId::PassiveTree | escape::WindowId::WorldMap | escape::WindowId::Minimap)))
            && !game.frames().iter().any(|framed| framed.frame.dragging())
    }

    /// A row of the wheel for each stretch a finger drew: up brings what's below.
    fn scroll_finger(&mut self, index: usize) {
        while let Does::Scroll(far) = self.fingers.down[index].does
            && far.abs() >= touch::SCROLL_ROW
        {
            self.fingers.down[index].does = Does::Scroll(far - touch::SCROLL_ROW.copysign(far));
            self.wheel(if far < 0.0 { 1 } else { -1 });
        }
    }

    fn finger_up(&mut self, event_loop: &ActiveEventLoop, id: u64, cancelled: bool) {
        let Some(index) = self.fingers.down.iter().position(|finger| finger.id == id) else {
            self.pad_release(id, cancelled);
            return;
        };
        let finger = self.fingers.down[index];
        let held = !cancelled && finger.does == Does::Press && finger.since.elapsed() >= touch::HOLD && self.right_here();
        if cancelled || held {
            self.let_press_go(event_loop, index);
        }
        if held {
            self.right_button(ElementState::Pressed);
            self.right_button(ElementState::Released);
        }
        if matches!(self.fingers.down.remove(index).does, Does::Press | Does::Drag) {
            // A tap within one frame is still the world's.
            self.read_button();
            self.left_button(event_loop, ElementState::Released);
        }
    }

    /// Fingers held on the controls, once a frame: a hotkey's is then aimed by hand.
    pub(crate) fn hold_fingers(&mut self, now: Instant) {
        if let Scene::Game(game) = &mut self.scene {
            for key in game.pad.long_held(now) {
                if let Some(slot) = game.pad.slot(key, &game.hotkeys) {
                    game.press_hotkey(slot, &self.messages);
                }
            }
            // The attack goes on to the next one as long as its button is held.
            if game.pad.attacking() && game.attack.is_none() && game.pending.is_none() {
                game.touch_attack(&self.messages);
            }
        }
    }

    /// Whether a finger held here is the right button: on a window's thing, or on a player.
    fn right_here(&self) -> bool {
        let Scene::Game(game) = &self.scene else { return false };
        let on = hovered(&game.hit_boxes, self.cursor, true);
        self.top_here().is_some() || matches!(on, Some(Owner::Unit(id)) if game.units.get(&id).is_some_and(|unit| unit.kind == PLAYER))
    }

    /// The left button came down or up over the controls: the mouse is a finger there. Whether they took it.
    pub(crate) fn mouse_on_pad(&mut self, state: ElementState) -> bool {
        if !self.graphics.touch_ui {
            return false;
        }
        if state == ElementState::Released {
            return self.pad_release(MOUSE, false);
        }
        matches!(self.top_here(), Some(Top::TouchPad | Top::TouchMenu)) && {
            self.pad_press(MOUSE, self.cursor);
            true
        }
    }

    fn pad_press(&mut self, finger: u64, at: [f32; 2]) {
        let Scene::Game(game) = &mut self.scene else { return };
        let Some(key) = game.pad.hit(at) else { return };
        game.pad.press(finger, key, at, Instant::now());
        // The stick takes over from whatever leads the walk; the attack starts at once.
        match key {
            Key::Stick => {
                game.attack = None;
                game.pending = None;
                game.pending_walk = None;
                self.wasd_stop = false;
            }
            Key::Attack => game.touch_attack(&self.messages),
            _ => {}
        }
    }

    /// Whether the finger was on a key.
    fn pad_release(&mut self, finger: u64, cancelled: bool) -> bool {
        let Scene::Game(game) = &mut self.scene else { return false };
        let Some((key, there)) = game.pad.release(finger) else { return false };
        if key == Key::Stick {
            self.wasd_stop = true;
        } else if there && !cancelled {
            self.pad_tap(key);
        }
        true
    }

    fn pad_tap(&mut self, key: Key) {
        let Scene::Game(game) = &mut self.scene else { return };
        match key {
            Key::Stick | Key::Attack => {}
            Key::Next => game.cycle_target(-1, &self.messages),
            Key::PickUp => game.pick_up_nearest(),
            Key::Sit => game.toggle_sit(),
            Key::Page => game.pad.page = (game.pad.page + 1) % 4,
            // The line to type in comes and goes with the window: nobody has an Enter to open it.
            Key::Chat => {
                game.chat.toggle_hidden();
                if game.chat_mode.battle_line_open() == game.chat.hidden {
                    game.chat_mode.toggle_line();
                }
            }
            Key::Slot(_) | Key::Quick(_) => {
                if let Some(slot) = game.pad.slot(key, &game.hotkeys) {
                    game.tap_hotkey(slot, &self.messages);
                }
            }
            Key::Menu if game.targeting.is_some() => game.targeting = None,
            Key::Menu if game.closes_something() => self.game_escape(),
            Key::Menu => game.pad.sheet = true,
        }
    }

    /// A tap on the sheet: its window, with the others shut, in the middle of the screen.
    pub(crate) fn sheet_tap(&mut self, hit: SheetHit) {
        let Scene::Game(game) = &mut self.scene else { return };
        let SheetHit::Open(open) = hit else {
            game.pad.sheet = hit == SheetHit::Sheet;
            return;
        };
        game.pad.sheet = false;
        let info = game.basic_info.frame.open;
        game.close_windows();
        game.basic_info.frame.open = info;
        match open {
            Open::Do(action) => {
                self.perform_shortcut(action);
            }
            Open::Tree => game.toggle_passive_tree(),
            Open::Helper => game.helper_window.toggle(),
            Open::Settings => {
                let fullscreen = self.gpu.as_ref().is_some_and(|gpu| gpu.window.fullscreen().is_some());
                game.settings_window = Some(game_settings::GameSettings::new(screen(), fullscreen));
            }
            Open::System => game.toggle_menu_box(),
            Open::Camera => game.camera_goal.straighten(),
        }
        let Scene::Game(game) = &mut self.scene else { return };
        game.sync_esc();
    }

    /// The controls come up or go: the hotkey bar and the chat make room for them, and come back.
    pub(crate) fn follow_touch(&mut self) {
        let on = self.graphics.touch_ui;
        let Scene::Game(game) = &mut self.scene else { return };
        if game.pad.on == on {
            return;
        }
        game.pad.on = on;
        game.pad.sheet = false;
        game.pad.let_go();
        game.hotkeys.frame.open = !on;
        if game.chat.hidden != on {
            game.chat.toggle_hidden();
        }
    }
}

impl Game {
    /// The middle of what a tap near `at` means, when there's nothing right under it: the nearest monster, item or NPC.
    fn near_finger(&self, at: [f32; 2], reach: f32) -> Option<[f32; 2]> {
        if hovered(&self.hit_boxes, at, false).is_some() {
            return None;
        }
        let away = |[left, top, right, bottom]: picking::Rect| {
            let [x, y] = [at[0].clamp(left, right), at[1].clamp(top, bottom)];
            (x - at[0]).hypot(y - at[1])
        };
        let takes = |owner: Owner| match owner {
            Owner::Unit(id) => self.units.get(&id).is_some_and(|unit| unit.kind == MONSTER || unit.kind == NPC && unit.job != WARP_JOB),
            Owner::Item(_) => self.targeting.is_none(),
            _ => false,
        };
        self.hit_boxes
            .iter()
            .filter(|target| takes(target.owner) && away(target.area) <= reach)
            .min_by(|one, other| away(one.area).total_cmp(&away(other.area)))
            .map(|target| [(target.area[0] + target.area[2]) / 2.0, (target.area[1] + target.area[3]) / 2.0])
    }

    /// Whom the attack button and an attack skill go for: who's being attacked, who was last, or the nearest monster.
    fn foe(&self) -> Option<u32> {
        let near = self.monsters_near();
        let there = |id: &u32| near.iter().any(|(_, near)| near == id);
        let known = self.attack.as_ref().map(|attack| attack.target).filter(there).or(self.pad.target.filter(there));
        known.or_else(|| near.iter().min().map(|&(_, id)| id))
    }

    fn touch_attack(&mut self, messages: &[String]) {
        if self.player.sitting || self.player.option & 0x2 != 0 || self.world_locked() {
            return;
        }
        if let Some(id) = self.foe() {
            self.pad.target = Some(id);
            self.start_attack(id, true, messages, Instant::now());
        }
    }

    /// A hotkey tapped: an attack skill goes at the monster being fought (or the nearest), one for friends on oneself.
    /// With nobody to cast it on it waits for a tap on its target, as it does when its key is held.
    fn tap_hotkey(&mut self, slot: usize, messages: &[String]) {
        self.press_hotkey(slot, messages);
        let Some((id, _)) = self.targeting else { return };
        let known = self.skills.iter().chain(&self.item_skill).chain(&self.homunculus_skills).chain(&self.mercenary_skills);
        let Some(kind) = known.clone().find(|skill| skill.id == id).map(|skill| skill.kind) else { return };
        let foe = self.foe();
        let target = if kind & net::Skill::FRIEND != 0 {
            Some(SkillTarget::Unit(self.account_id))
        } else if kind & net::Skill::GROUND != 0 {
            foe.and_then(|id| self.units.get(&id)).map(|unit| SkillTarget::Cell(unit.cell))
        } else {
            foe.map(SkillTarget::Unit)
        };
        if let Some(target) = target {
            self.pad.target = foe.or(self.pad.target);
            // The attack goes on once the skill is out.
            let attacking = self.attack.as_ref().map(|attack| attack.target);
            self.aim_skill(target);
            self.pad.target = attacking.or(self.pad.target);
        }
    }

    fn pick_up_nearest(&mut self) {
        let me = self.player.cell;
        let away = |at: [f32; 2]| (at[0] - me[0] as f32).hypot(at[1] - me[1] as f32);
        let nearest = self.ground.iter().map(|(&id, item)| (away([item.at[0] as f32, item.at[1] as f32]), id)).filter(|(away, _)| *away <= 12.0);
        if let Some((_, id)) = nearest.min_by(|one, other| one.0.total_cmp(&other.0)) {
            self.attack = None;
            self.pick_up(id);
        }
    }

    /// Whether the menu's button shuts something: a window Esc would, or a question it would answer.
    pub(crate) fn closes_something(&self) -> bool {
        self.escape.is_some()
            || self.question_open()
            || self.special_popup.is_some()
            || self.esc_open().iter().any(|id| !matches!(id, escape::WindowId::MyShop | escape::WindowId::MyBuyingStore))
    }

    /// The option menu, in the middle of the screen.
    fn toggle_menu_box(&mut self) {
        let mut menu = escape::Menu::new(self.player.dead);
        let [width, height] = screen();
        menu.frame.position = [((width - menu.frame.width()) / 2.0).round(), (height * 0.35).round()];
        self.escape = Some(menu);
    }

    /// The sizes of the windows shown: all but the character's, which stays in its corner, and the hotkeys'.
    fn window_sizes(&mut self) -> Vec<[f32; 2]> {
        let shown = self.frames().into_iter().skip(CORNERED).filter(|framed| framed.shown && !framed.frame.minimized);
        shown.map(|framed| [framed.frame.width(), framed.height]).collect()
    }

    /// How many rows the canvas has with the touch controls: as few as the windows shown fit on, side by side if they can,
    /// so that they are drawn as large as can be.
    pub(crate) fn touch_rows(&mut self) -> f32 {
        const EDGE: f32 = 12.0;
        let sizes = self.window_sizes();
        if sizes.is_empty() || self.world_map.is_some() {
            return touch::ROWS;
        }
        let [width, height] = screen();
        let tallest = sizes.iter().map(|size| size[1]).fold(0.0, f32::max) + EDGE;
        let wide = sizes.iter().map(|size| size[0] + EDGE).sum::<f32>() * height / width;
        tallest.max(wide).clamp(touch::FEWEST_ROWS, touch::ROWS).ceil()
    }

    /// When a window opens or shuts, those shown are laid out in the middle, side by side, or over each other's edge where
    /// there's no room for that. An NPC's are left where they come up.
    pub(crate) fn lay_out(&mut self) {
        let now = (self.window_sizes(), screen());
        if self.pad.laid == now {
            return;
        }
        let ([width, height], sizes) = (now.1, now.0.clone());
        self.pad.laid = now;
        if self.dialog.as_ref().is_some_and(Dialog::say_window) {
            return;
        }
        let total: f32 = sizes.iter().map(|size| size[0]).sum();
        let gap = ((width - total) / (sizes.len() as f32 + 1.0)).min(6.0);
        let step = if gap < 0.0 { (width - total) / (sizes.len() as f32 - 1.0).max(1.0) } else { gap };
        let mut x = if gap < 0.0 { 0.0 } else { (width - total - gap * (sizes.len() as f32 - 1.0)) / 2.0 };
        for framed in self.frames().into_iter().skip(CORNERED).filter(|framed| framed.shown && !framed.frame.minimized) {
            framed.frame.position = [x.max(0.0).round(), ((height - framed.height) / 2.0).max(0.0).round()];
            x += framed.frame.width() + step;
        }
    }
}
