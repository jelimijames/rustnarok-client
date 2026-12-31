//! A cast's aura in the HD-2D look: a circle of its element's signs on the ground at the caster's feet, in place of the
//! cones of light round them. Its outer band and inner emblem turn apart and low tongues of light stand on its rim, taller
//! as the cast goes on; as the skill leaves the hand the circle bursts outward and is gone.

use crate::world::{MeshVertex, Vector};

/// The tongues of light on the rim.
pub const TONGUES: &str = crate::prims::walls::RING_WHITE;

/// A circle's picture (fire, water, wind, earth, holy, shadow, poison or arcane), white: the element's colour tints it.
pub fn picture_path(picture: &str) -> String {
    format!("hd2d\\effect\\circle_{picture}.png")
}

/// The circle's radius in world units, and how high it lies over the ground.
const RADIUS: f32 = 8.5;
const LIFT: f32 = 0.5;
/// Where the outer band ends and the emblem begins, as a share of the radius (`tools/circles.py` leaves a gap there).
const GAP: f32 = 0.64;
/// The rings of points the disc is made of.
const RINGS: [f32; 4] = [0.0, 0.32, GAP, 1.0];
const SIDES: usize = 32;
/// Ticks (16 ms) to appear and to fade, and how long a release lasts.
const APPEAR: f32 = 12.0;
const FADE: f32 = 14.0;
const RELEASE: f32 = 28.0;

/// A cast aura's circle: whether it's the skill leaving the hand, and the ground's height from the feet under its points.
#[derive(Clone)]
pub struct Circle {
    pub release: bool,
    /// The effect its look is of: a release takes its cast's.
    pub effect: u32,
    lay: [[f32; SIDES]; RINGS.len()],
}

/// What a circle looks like at an age.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    radius: f32,
    /// 0 to 1.
    pub alpha: f32,
    /// The outer band's and the emblem's turns, radians.
    turns: [f32; 2],
    tongues: f32,
    tongues_alpha: f32,
}

fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

/// The circle `age` ticks into an aura of `ticks`; none once a release is over.
pub fn shape(release: bool, ticks: u32, age: f32) -> Option<Shape> {
    if release {
        let t = age / RELEASE;
        return (t < 1.0).then(|| Shape {
            radius: RADIUS * (0.75 + 0.6 * ease_out(t)),
            alpha: 1.0 - t * t,
            turns: [0.9 * ease_out(t), -1.4 * ease_out(t)],
            tongues: 3.0 + 5.0 * ease_out(t),
            tongues_alpha: 0.55 * (1.0 - t).powi(2),
        });
    }
    let ticks = ticks as f32;
    let shown = ease_out(age / APPEAR) * ((ticks - age) / FADE).clamp(0.0, 1.0);
    let charged = (age / ticks.max(1.0)).clamp(0.0, 1.0);
    // The light breathes, faster as the skill nears.
    let breath = 0.88 + 0.12 * (age * (0.08 + 0.08 * charged)).sin();
    Some(Shape {
        radius: RADIUS * (0.55 + 0.45 * ease_out(age / APPEAR)),
        alpha: shown * breath,
        turns: [0.012 * age, -0.02 * age],
        tongues: 1.5 + 3.0 * charged,
        tongues_alpha: 0.4 * shown,
    })
}

impl Circle {
    pub fn new(effect: u32, release: bool) -> Self {
        Self { release, effect, lay: [[0.0; SIDES]; RINGS.len()] }
    }

    /// Lays its points on the ground round `feet`.
    pub fn settle(&mut self, shape: &Shape, feet: Vector, ground_at: impl Fn(f32, f32) -> f32) {
        for (ring, share) in RINGS.into_iter().enumerate() {
            for side in 0..SIDES {
                let [x, z] = around(side, share * shape.radius);
                // A wall or a cliff beside the caster doesn't pull it out of shape.
                self.lay[ring][side] = (ground_at(feet[0] + x, feet[2] + z) - feet[1]).clamp(-4.0, 4.0);
            }
        }
    }

    fn point(&self, shape: &Shape, feet: Vector, ring: usize, side: usize) -> Vector {
        let [x, z] = around(side, RINGS[ring] * shape.radius);
        [feet[0] + x, feet[1] + self.lay[ring][side % SIDES] + LIFT, feet[2] + z]
    }

    /// The disc's triangles: the emblem and the band round it, each turned its own way.
    pub fn disc(&self, shape: &Shape, feet: Vector, color: [f32; 3], alpha: f32) -> Vec<MeshVertex> {
        let tint = [color[0], color[1], color[2], (shape.alpha * alpha).clamp(0.0, 1.0)];
        let corner = |ring: usize, side: usize, turn: f32| {
            let (sin, cos) = (side as f32 / SIDES as f32 * std::f32::consts::TAU + turn).sin_cos();
            MeshVertex { position: self.point(shape, feet, ring, side), uv: [0.5 + sin * RINGS[ring] / 2.0, 0.5 - cos * RINGS[ring] / 2.0], tint }
        };
        (0..RINGS.len() - 1)
            .flat_map(|ring| {
                let turn = shape.turns[usize::from(ring + 2 < RINGS.len())];
                (0..SIDES).flat_map(move |side| {
                    let [a, b, c, d] = [(ring, side), (ring + 1, side), (ring, side + 1), (ring + 1, side + 1)].map(|(ring, side)| corner(ring, side, turn));
                    [a, b, c, b, c, d]
                })
            })
            .collect()
    }

    /// The tongues of light on the rim: the picture four times round.
    pub fn tongues(&self, shape: &Shape, feet: Vector, color: [f32; 3]) -> Vec<MeshVertex> {
        let tint = [color[0], color[1], color[2], shape.tongues_alpha.clamp(0.0, 1.0)];
        let corner = |side: usize, u: f32, top: bool| {
            let mut position = self.point(shape, feet, RINGS.len() - 1, side);
            position[1] += if top { shape.tongues } else { 0.0 };
            MeshVertex { position, uv: [u, if top { 0.0 } else { 1.0 }], tint }
        };
        const EACH: usize = SIDES / 4;
        (0..SIDES)
            .flat_map(|side| {
                let (from, to) = ((side % EACH) as f32 / EACH as f32, (side % EACH + 1) as f32 / EACH as f32);
                let [a, b, c, d] = [corner(side, from, false), corner(side, from, true), corner(side + 1, to, false), corner(side + 1, to, true)];
                [a, b, c, b, c, d]
            })
            .collect()
    }
}

fn around(side: usize, radius: f32) -> [f32; 2] {
    let (sin, cos) = (side as f32 / SIDES as f32 * std::f32::consts::TAU).sin_cos();
    [sin * radius, cos * radius]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_circle_appears_holds_and_goes() {
        let at = |age: f32| shape(false, 100, age).unwrap();
        assert_eq!(at(0.0).alpha, 0.0);
        assert!(at(50.0).alpha > 0.7 && at(50.0).radius == RADIUS);
        assert!(at(90.0).tongues > at(20.0).tongues);
        assert_eq!(at(100.0).alpha, 0.0);
        assert!(shape(true, 70, 0.0).unwrap().alpha == 1.0 && shape(true, 70, RELEASE).is_none());
    }

    #[test]
    fn it_lies_on_the_ground_and_its_picture_fits() {
        let shape = shape(false, 100, 50.0).unwrap();
        let mut circle = Circle::new(54, false);
        circle.settle(&shape, [10.0, 2.0, 10.0], |x, _| 2.0 + (x - 10.0) * 0.1);
        let disc = circle.disc(&shape, [10.0, 2.0, 10.0], [1.0; 3], 1.0);
        assert_eq!(disc.len(), 3 * SIDES * 6);
        for vertex in disc {
            assert!((vertex.position[1] - (2.0 + (vertex.position[0] - 10.0) * 0.1 + LIFT)).abs() < 1e-3);
            assert!(vertex.uv.iter().all(|uv| (-1e-3..=1.001).contains(uv)));
        }
        assert_eq!(circle.tongues(&shape, [0.0; 3], [1.0; 3]).len(), SIDES * 6);
    }
}
