//! How a monster of a memory rift is drawn: the server gives it a clothes colour from `BASE` up (a monster has none of
//! its own), which holds the line of the memory (its colour), whether it's the rift's boss, and how much bigger it is.

use image::{Rgba, RgbaImage};
use rustnarok_client::map::Gat;

use crate::render::{Gpu, Texture};
use crate::world;

/// The lowest clothes colour that is a memory's look: `BASE` + line · 1000 (+ 500 for the boss) + its size in percent
/// (100 to 499).
const BASE: u16 = 50_000;
/// How many pixels of the sprite the glow reaches beyond it.
pub const REACH: u32 = 10;
/// Each line's colour: war, magic, bulwark, blood, echo of blows, echo of skills, growth, fortune.
const COLOURS: [[u8; 3]; 8] = [[255, 130, 30], [165, 80, 255], [130, 180, 230], [225, 30, 50], [30, 220, 200], [60, 120, 255], [90, 215, 70], [255, 210, 50]];
/// The status number its boss's after-images go by (none of the game's).
pub const BLUR: u16 = u16::MAX;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MemoryLook {
    line: u8,
    pub boss: bool,
    pub scale: f32,
}

impl MemoryLook {
    pub fn from_code(code: u16) -> Option<Self> {
        let rest = code.checked_sub(BASE)?;
        let (line, rest) = (rest / 1000, rest % 1000);
        let percent = rest % 500;
        (usize::from(line) < COLOURS.len() && percent >= 100).then_some(Self { line: line as u8, boss: rest >= 500, scale: f32::from(percent) / 100.0 })
    }

    pub fn colour(self) -> [u8; 3] {
        COLOURS[usize::from(self.line)]
    }

    /// Tells the pictures of one look from another's (0 is no look at all).
    pub fn picture(self) -> u16 {
        1 + u16::from(self.line) * 2 + u16::from(self.boss)
    }

    /// The sprite's own picture in this look: tinted for a rememberer; for the boss in the line's colour from dark to
    /// light, with shining cracks and its lowest part falling apart.
    pub fn recolour(self, image: &mut RgbaImage) {
        let colour = self.colour().map(|channel| f32::from(channel) / 255.0);
        let height = image.height();
        for (x, y, pixel) in image.enumerate_pixels_mut() {
            let Rgba([red, green, blue, alpha]) = *pixel;
            if alpha == 0 {
                continue;
            }
            let own = [red, green, blue].map(|channel| f32::from(channel) / 255.0);
            if !self.boss {
                let tinted: [f32; 3] = std::array::from_fn(|k| own[k] * (0.62 + 0.38 * colour[k]));
                *pixel = Rgba([byte(tinted[0]), byte(tinted[1]), byte(tinted[2]), alpha]);
                continue;
            }
            let light = (1.25 * (0.3 * own[0] + 0.59 * own[1] + 0.11 * own[2])).min(1.0);
            let from_vein = (cloud(x, y, 34.0, 1) - 0.5) / 0.014;
            let vein = 0.95 * (-from_vein * from_vein).exp();
            let shown: [f32; 3] = std::array::from_fn(|k| {
                let body = 0.16 * colour[k] * (1.0 - light) + (0.55 * colour[k] + 0.45) * light.powf(1.5);
                0.78 * body + 0.22 * own[k] + vein * (0.7 * colour[k] + 0.3)
            });
            // Small pictures (a layer that is only a hand or a spark) stay whole.
            let up = (height - 1 - y) as f32 / (0.3 * height as f32);
            let kept = if height < 40 || up >= 1.0 { 1.0 } else { (6.0 * (1.35 * up - 0.9 * cloud(x, y, 9.0, 2))).clamp(0.0, 1.0) };
            *pixel = Rgba([byte(shown[0]), byte(shown[1]), byte(shown[2]), byte(f32::from(alpha) / 255.0 * kept)]);
        }
    }

    /// The light around a picture that is already recoloured, `REACH` pixels wider on every side and clear where the
    /// picture is: a bright edge, then a glow that fades.
    pub fn glow(self, image: &RgbaImage) -> RgbaImage {
        let [width, height] = [image.width() + 2 * REACH, image.height() + 2 * REACH];
        let solid = |x: i32, y: i32| {
            let reach = REACH as i32;
            x >= reach
                && y >= reach
                && x < width as i32 - reach
                && y < height as i32 - reach
                && image.get_pixel((x - reach) as u32, (y - reach) as u32).0[3] > 100
        };
        // How far each pixel is from the picture, by two sweeps (straight steps 1, slanting ones 1.4).
        let (columns, rows) = (width as usize, height as usize);
        let mut far: Vec<f32> = (0..columns * rows).map(|at| if solid((at % columns) as i32, (at / columns) as i32) { 0.0 } else { f32::MAX }).collect();
        for back in [false, true] {
            for step in 0..columns * rows {
                let at = if back { columns * rows - 1 - step } else { step };
                let (x, y) = ((at % columns) as i32, (at / columns) as i32);
                let sign = if back { 1 } else { -1 };
                for (dx, dy, cost) in [(sign, 0, 1.0), (0, sign, 1.0), (sign, sign, 1.4), (-sign, sign, 1.4)] {
                    let (from_x, from_y) = (x + dx, y + dy);
                    if from_x >= 0 && from_y >= 0 && from_x < columns as i32 && from_y < rows as i32 {
                        far[at] = far[at].min(far[from_y as usize * columns + from_x as usize] + cost);
                    }
                }
            }
        }
        let [red, green, blue] = self.colour();
        RgbaImage::from_fn(width, height, |x, y| {
            let away = far[y as usize * columns + x as usize];
            let strength = match away {
                0.0 => 0.0,
                _ if away < 1.5 => 1.0,
                _ => 0.55 * (1.0 - away / REACH as f32).max(0.0).powf(1.6),
            };
            Rgba([red, green, blue, byte(strength)])
        })
    }

    /// The motes that rise round it at `seconds`, for a unit between `low` and `high` (sprite pixels, up is less): where
    /// each one's corner is, its side and how strong it shows.
    pub fn motes(self, seconds: f32, low: [f32; 2], high: [f32; 2]) -> impl Iterator<Item = ([f32; 2], f32, f32)> {
        (0..if self.boss { 16 } else { 5 }).map(move |n| {
            let turn = seconds / 1.8 + n as f32 * 0.618;
            let (age, round) = (turn.fract(), turn.floor() as u32);
            let across = chance(n, round, 7);
            let tall = high[1] - low[1];
            let from = [low[0] - 4.0 + across * (high[0] - low[0] + 8.0), high[1] - 0.25 * tall * chance(n, round, 8)];
            ([from[0], from[1] - 0.6 * tall * age], 2.0 + (n % 3) as f32, (std::f32::consts::PI * age).sin())
        })
    }
}

fn byte(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// A number from 0 to 1 that is always the same for the same place.
fn chance(x: u32, y: u32, seed: u32) -> f32 {
    let mut mixed = x.wrapping_mul(374_761_393).wrapping_add(y.wrapping_mul(668_265_263)).wrapping_add(seed.wrapping_mul(2_246_822_519));
    mixed = (mixed ^ (mixed >> 13)).wrapping_mul(1_274_126_177);
    (mixed ^ (mixed >> 16)) as f32 / u32::MAX as f32
}

/// Smooth noise from 0 to 1, its largest lumps `size` pixels wide.
/// The compass marks that aren't one: the server sets mark `FOG_MARK` + line on a map while a rift floods it.
const FOG_MARK: u8 = 200;

/// The line whose memories hide the minimap, from the ids of the map's compass marks.
pub fn fog_line(mut marks: impl Iterator<Item = u8>) -> Option<u8> {
    marks.find_map(|id| id.checked_sub(FOG_MARK).filter(|line| usize::from(*line) < COLOURS.len()))
}

/// The marks that tell where a rift's boss is: `TRAIL_MARK` + line.
const TRAIL_MARK: u8 = 210;
/// How many cells of the way there the trail shows, and how many motes flow along it.
const TRAIL_CELLS: usize = 11;
const TRAIL_MOTES: u32 = 48;

/// The light that flows from the player along the way to a rift's boss.
pub struct Trail {
    line: u8,
    goal: [i32; 2],
    /// How many cells a walk counts from a cell to the boss.
    away: Box<dyn Fn([i32; 2]) -> Option<u32>>,
    pub mote: Texture,
}

/// The line of a mark that tells the boss's place.
pub fn trail_line(mark: u8) -> Option<u8> {
    mark.checked_sub(TRAIL_MARK).filter(|line| usize::from(*line) < COLOURS.len())
}

impl Trail {
    pub fn new(gpu: &Gpu, gat: &Gat, line: u8, goal: [i32; 2]) -> Self {
        Self { line, goal, away: Box::new(world::walk_counts(gat, goal)), mote: gpu.sprite_texture(&soft_mote(COLOURS[usize::from(line)])) }
    }

    pub fn leads_to(&self, line: u8, goal: [i32; 2]) -> bool {
        self.line == line && self.goal == goal
    }

    /// Where the motes are at `seconds` for a player at `from`: their cell, how high (sprite pixels), side and strength.
    pub fn motes(&self, from: [f32; 2], seconds: f32) -> Vec<([f32; 2], f32, f32, f32)> {
        let way = way(&self.away, from);
        // Beside the boss there is nothing left to show.
        if way.len() < 4 {
            return Vec::new();
        }
        (0..TRAIL_MOTES)
            .map(|n| {
                let turn = seconds / 2.6 + n as f32 / TRAIL_MOTES as f32;
                let (age, round) = (turn.fract(), turn.floor() as u32);
                let along = age * (way.len() - 1) as f32;
                let (at, part) = (along as usize, along.fract());
                let (one, other) = (way[at], way[(at + 1).min(way.len() - 1)]);
                let aside = (chance(n, round, 21) - 0.5) * 0.9 + 0.25 * (seconds * 2.0 + n as f32).sin();
                let ahead = [other[0] - one[0], other[1] - one[1]];
                let cell = [one[0] + ahead[0] * part - ahead[1] * aside, one[1] + ahead[1] * part + ahead[0] * aside];
                (cell, 12.0 + 26.0 * chance(n, round, 22), 15.0 + 17.0 * chance(n, round, 23), (std::f32::consts::PI * age).sin())
            })
            .collect()
    }
}

/// The first cells of the way from `from`, itself first: always on to a neighbour one count nearer.
fn way(away: &dyn Fn([i32; 2]) -> Option<u32>, from: [f32; 2]) -> Vec<[f32; 2]> {
    let mut cell = from.map(|value| value.round() as i32);
    let mut way = vec![from];
    while way.len() <= TRAIL_CELLS
        && let Some(count) = away(cell).filter(|&count| count > 1)
    {
        let near = [(1, 0), (-1, 0), (0, 1), (0, -1), (1, 1), (1, -1), (-1, 1), (-1, -1)].map(|(dx, dy)| [cell[0] + dx, cell[1] + dy]);
        let Some(next) = near.into_iter().find(|&next| away(next).is_some_and(|other| other < count)) else { break };
        cell = next;
        way.push(cell.map(|value| value as f32));
    }
    way
}

/// A round light, white at its heart.
fn soft_mote([red, green, blue]: [u8; 3]) -> RgbaImage {
    RgbaImage::from_fn(32, 32, |x, y| {
        let far = ((x as f32 - 15.5).hypot(y as f32 - 15.5) / 15.5).min(1.0);
        let heart = (1.0 - far * 2.6).max(0.0);
        let [red, green, blue] = [red, green, blue].map(|channel| byte(f32::from(channel) / 255.0 * (1.0 - heart) + heart));
        Rgba([red, green, blue, byte((1.0 - far).powi(2))])
    })
}

/// What the minimap shows instead of the map: drifts of the line's colour.
pub fn fog(line: u8, side: u32, alpha: u8) -> RgbaImage {
    let colour = COLOURS[usize::from(line)].map(|channel| f32::from(channel) / 255.0);
    RgbaImage::from_fn(side, side, |x, y| {
        let thick = ((cloud(x, y, 40.0, 5) - 0.25) * 1.6).clamp(0.0, 1.0);
        let thread = 0.5 * (-((cloud(x, y, 26.0, 9) - 0.5) / 0.02).powi(2)).exp();
        let shown: [f32; 3] = std::array::from_fn(|k| 0.05 + (0.1 + 0.4 * thick + thread) * colour[k]);
        Rgba([byte(shown[0]), byte(shown[1]), byte(shown[2]), alpha])
    })
}

fn cloud(x: u32, y: u32, size: f32, seed: u32) -> f32 {
    let smooth = |size: f32, seed: u32| {
        let [across, down] = [x as f32 / size, y as f32 / size];
        let ease = |t: f32| t * t * (3.0 - 2.0 * t);
        let (dx, dy) = (ease(across.fract()), ease(down.fract()));
        let at = |i: u32, j: u32| chance(across as u32 + i, down as u32 + j, seed);
        (at(0, 0) * (1.0 - dx) + at(1, 0) * dx) * (1.0 - dy) + (at(0, 1) * (1.0 - dx) + at(1, 1) * dx) * dy
    };
    (smooth(size, seed) + 0.5 * smooth(size / 2.0, seed + 10) + 0.25 * smooth(size / 4.0, seed + 20)) / 1.75
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rifts_mark_hides_the_map() {
        assert_eq!(fog_line([92, 203].into_iter()), Some(3));
        assert_eq!(fog_line([0, 92, 199, 208, 255].into_iter()), None);
        assert_eq!(fog(3, 128, 153).dimensions(), (128, 128));
    }

    #[test]
    fn the_trail_goes_round_a_wall() {
        // Three rows of nine cells, the middle one shut but at its east end.
        let kinds = |x: usize, y: usize| u8::from(y == 1 && x < 8);
        let cells = (0..3).flat_map(|y| (0..9).map(move |x| ([0.0; 4], kinds(x, y)))).collect();
        let gat = Gat { width: 9, height: 3, cells };
        let away = world::walk_counts(&gat, [0, 2]);
        let way = way(&away, [4.0, 0.0]);
        assert_eq!(way.len(), TRAIL_CELLS + 1);
        assert!(way.contains(&[8.0, 1.0]), "{way:?}");
        assert_eq!((trail_line(213), trail_line(203), trail_line(218)), (Some(3), None, None));
    }

    #[test]
    fn a_clothes_colour_tells_the_line_the_boss_and_the_size() {
        assert_eq!(MemoryLook::from_code(53_150), Some(MemoryLook { line: 3, boss: false, scale: 1.5 }));
        assert_eq!(MemoryLook::from_code(53_640), Some(MemoryLook { line: 3, boss: true, scale: 1.4 }));
        assert_eq!(MemoryLook::from_code(53_640).unwrap().colour(), [225, 30, 50]);
        for none in [0, 3, 49_999, 50_000, 50_099, 53_599, 58_150, u16::MAX] {
            assert_eq!(MemoryLook::from_code(none), None, "{none}");
        }
    }

    #[test]
    fn the_glow_surrounds_the_picture_and_leaves_it_clear() {
        let look = MemoryLook::from_code(53_150).unwrap();
        let mut image = RgbaImage::from_pixel(8, 60, Rgba([200, 200, 200, 255]));
        let glow = look.glow(&image);
        assert_eq!((glow.width(), glow.height()), (28, 80));
        assert_eq!(glow.get_pixel(14, 40).0[3], 0, "inside");
        assert_eq!(glow.get_pixel(REACH - 1, 40).0, [225, 30, 50, 255], "the edge");
        assert!(glow.get_pixel(REACH - 3, 40).0[3] > glow.get_pixel(REACH - 6, 40).0[3] && glow.get_pixel(0, 40).0[3] == 0, "fades");
        look.recolour(&mut image);
        assert!(image.pixels().all(|pixel| pixel.0[3] == 255 && pixel.0[0] > pixel.0[1]), "a rememberer stays whole");
        let mut boss = RgbaImage::from_pixel(30, 90, Rgba([200, 200, 200, 255]));
        MemoryLook::from_code(53_640).unwrap().recolour(&mut boss);
        assert!(boss.get_pixel(10, 20).0[3] == 255 && (0..30).any(|x| boss.get_pixel(x, 89).0[3] == 0), "a boss's feet fall apart");
    }
}
