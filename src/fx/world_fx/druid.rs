//! The Druid line's two ground units, Ice Pillar (313) and Glacier Monolith (314): each rises, stands for as long as its
//! unit does and breaks when the unit goes. The line's other effects are plain rows of `effects.txt` and `world_str.txt`.

use super::{Assets, Class, Event, FLAGS_EFFECT, FLAGS_FLOOR, Face, Fx, Seen, StrPart, WorldFx};
use crate::world_str::Scene;

pub const ICE_PILLAR: u32 = 10098;
pub const MONOLITH: u32 = 10099;

/// AT_TERRA_WAVE: each step of its wave comes as a ground packet with no caster, after the cast's own packet.
pub const TERRA_WAVE_SKILL: u16 = 6602;

/// How far over the unit's cell the files play, along the camera's up.
const RISE: f32 = 10.0;

/// Registers the ground units.
pub fn register(fx: &mut WorldFx) {
    for id in [ICE_PILLAR, MONOLITH] {
        fx.register(id, || Box::new(Stand::default()));
    }
}

#[derive(Default, Clone, Copy, PartialEq, Debug)]
enum Stage {
    #[default]
    Start,
    Loop,
    End,
}

impl Stage {
    fn name(self) -> &'static str {
        match self {
            Stage::Start => "start",
            Stage::Loop => "loop",
            Stage::End => "end",
        }
    }
}

/// A stage's file, and the one under it.
fn file(id: u32, stage: Stage, bottom: bool) -> String {
    let (folder, name) = if id == ICE_PILLAR { ("KR_ICE_PILLAR", "ice_pillar") } else { ("AT_GLACIER_MONOLITH", "glacier_monolith") };
    let part = format!("{name}_{}{}", stage.name(), if bottom { "_bottom" } else { "" });
    format!("DRUID\\{folder}\\{part}\\{part}")
}

/// A stage's sound; the monolith stands silent.
fn sound(id: u32, stage: Stage) -> Option<String> {
    let skill = if id == ICE_PILLAR { "KR_ICE_PILLAR" } else { "AT_GLACIER_MONOLITH" };
    (id == ICE_PILLAR || stage != Stage::Loop).then(|| format!("effect\\DRUID\\{skill}_{}.wav", stage.name().to_uppercase()))
}

#[derive(Default)]
struct Stand {
    stage: Stage,
    parts: Vec<StrPart>,
}

impl Stand {
    fn enter(&mut self, stage: Stage, fx: &mut Fx, at_age: u32, assets: &mut dyn Assets) {
        self.stage = stage;
        self.parts = [true, false]
            .map(|bottom| {
                let mut part = StrPart::new(&file(fx.id, stage, bottom), fx.min, assets);
                part.offset = [0.0; 2];
                part.timeline.looped = stage == Stage::Loop;
                part.flags = if bottom { FLAGS_FLOOR } else { FLAGS_EFFECT };
                part
            })
            .into();
        fx.events.extend(sound(fx.id, stage).map(|file| (at_age, Event::Sound { file, listener: false })));
    }
}

impl Class for Stand {
    fn begin(&mut self, fx: &mut Fx, assets: &mut dyn Assets) {
        self.enter(Stage::Start, fx, 0, assets);
    }

    fn update(&mut self, fx: &mut Fx, scene: &Scene, assets: &mut dyn Assets) {
        if fx.released && self.stage != Stage::End {
            self.enter(Stage::End, fx, fx.age + 1, assets);
        }
        let point = super::add(fx.position, super::scaled(scene.up, RISE));
        let step = |parts: &mut Vec<StrPart>| {
            parts.retain_mut(|part| {
                part.point = point;
                part.step()
            });
        };
        step(&mut self.parts);
        if self.parts.is_empty() && self.stage == Stage::Start {
            self.enter(Stage::Loop, fx, fx.age + 1, assets);
            step(&mut self.parts);
        }
    }

    fn draw<'a>(&'a self, _: &Fx, seen: &Seen, out: &mut Vec<Face<'a>>) {
        for part in &self.parts {
            part.faces(&seen.eye, out);
        }
    }

    fn alive(&self, fx: &Fx, _: &Scene) -> bool {
        fx.age == 0 || !self.parts.is_empty() || !fx.released
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stage_has_its_files_and_sound() {
        assert_eq!(file(ICE_PILLAR, Stage::Start, true), "DRUID\\KR_ICE_PILLAR\\ice_pillar_start_bottom\\ice_pillar_start_bottom");
        assert_eq!(file(MONOLITH, Stage::End, false), "DRUID\\AT_GLACIER_MONOLITH\\glacier_monolith_end\\glacier_monolith_end");
        assert_eq!(sound(ICE_PILLAR, Stage::Loop).as_deref(), Some("effect\\DRUID\\KR_ICE_PILLAR_LOOP.wav"));
        assert_eq!(sound(MONOLITH, Stage::Loop), None);
    }
}
