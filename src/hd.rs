//! The HD-2D look of effects, laid over whatever the game's own effects draw: they glow (bloom), light the ground, the
//! models and the units round them, and throw sparks. Nothing here knows a skill: it all follows from the quads and
//! shapes a frame draws, so every effect has it.

use std::cell::Cell;

use crate::render::{Gpu, Texture};
use crate::world::{CELL, EffectMesh, EffectQuad, SPRITE_SCALE, Vector};

/// How many lights the shaders take.
pub const LIGHTS: usize = 16;
/// How far off (world units) shapes still make one light.
const MERGE: f32 = CELL * 2.5;
/// A light this weak is none.
const FAINT: f32 = 0.02;
/// The most sparks in the air.
const SPARKS: usize = 700;
/// The format of what glows.
pub const GLOW_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// How many times the glow is halved.
const STEPS: usize = 5;

/// A light: where, how far it reaches, its colour (already times its strength).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Light {
    pub at: Vector,
    pub reach: f32,
    pub color: [f32; 3],
}

impl Light {
    fn strength(&self) -> f32 {
        self.color.iter().copied().fold(0.0, f32::max)
    }
}

/// What one shape gives: its middle, its area in world units, and its mean colour times its opacity.
#[derive(Clone, Copy, Debug)]
pub struct Glowing {
    pub at: Vector,
    pub area: f32,
    pub color: [f32; 3],
}

fn distance(a: Vector, b: Vector) -> f32 {
    a.iter().zip(b).map(|(a, b)| (a - b) * (a - b)).sum::<f32>().sqrt()
}

/// How much a shape gives when it covers what's behind instead of adding to it: most of it is matter, not light.
const COVERING: f32 = 0.3;

pub fn of_quad(&(texture, feet, corners, tint, additive, on_top): &EffectQuad, right: Vector, up: Vector) -> Glowing {
    let middle = [0, 1].map(|axis| corners.iter().map(|corner| corner[axis]).sum::<f32>() / 4.0);
    let rise = if on_top { crate::effects::STR_RISE } else { 0.0 };
    let side = |a: usize, b: usize| f32::hypot(corners[a][0] - corners[b][0], corners[a][1] - corners[b][1]) * SPRITE_SCALE;
    let at = std::array::from_fn(|axis| feet[axis] + (right[axis] * middle[0] - up[axis] * (middle[1] - rise)) * SPRITE_SCALE);
    Glowing { at, area: side(0, 1) * side(1, 2), color: shining(texture, tint, additive) }
}

pub fn of_mesh((texture, vertices, additive): &EffectMesh) -> Option<Glowing> {
    if vertices.is_empty() {
        return None;
    }
    let count = vertices.len() as f32;
    let at = std::array::from_fn(|axis| vertices.iter().map(|vertex| vertex.position[axis]).sum::<f32>() / count);
    let tint: [f32; 4] = std::array::from_fn(|channel| vertices.iter().map(|vertex| vertex.tint[channel]).sum::<f32>() / count);
    let area = vertices
        .chunks_exact(3)
        .map(|corners| {
            let [a, b, c] = [corners[0].position, corners[1].position, corners[2].position];
            let [u, v]: [Vector; 2] = [std::array::from_fn(|i| b[i] - a[i]), std::array::from_fn(|i| c[i] - a[i])];
            let cross = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
            cross.iter().map(|side| side * side).sum::<f32>().sqrt() / 2.0
        })
        .sum();
    Some(Glowing { at, area, color: shining(texture, tint, *additive) })
}

fn shining(texture: &Texture, tint: [f32; 4], additive: bool) -> [f32; 3] {
    let weight = tint[3].clamp(0.0, 1.0) * if additive { 1.0 } else { COVERING };
    std::array::from_fn(|channel| texture.mean[channel] * tint[channel].clamp(0.0, 1.0) * weight)
}

/// How much light may heap up in one place before the shapes in it are drawn fainter.
const PLENTY: f32 = 90.0;

/// The lights of a frame's shapes (near ones are one, the strongest `LIGHTS` are kept), and how strong the shapes are
/// to be drawn: a storm of a hundred of them at full strength would be one white sheet.
pub fn lights(shapes: impl Iterator<Item = Glowing>) -> (Vec<Light>, f32) {
    struct Heap {
        at: Vector,
        power: f32,
        color: [f32; 3],
        spread: f32,
    }
    let mut heaps: Vec<Heap> = Vec::new();
    for shape in shapes {
        // One big shape isn't as bright as its size: a sheet over half the screen would drown the map.
        let power = shape.color.iter().copied().fold(0.0, f32::max) * shape.area.min(400.0);
        if power < 0.05 || !shape.at.iter().all(|value| value.is_finite()) {
            continue;
        }
        let color = shape.color.map(|channel| channel * shape.area.min(400.0));
        let spread = shape.area.sqrt().min(40.0);
        match heaps.iter_mut().find(|heap| distance(heap.at, shape.at) < MERGE) {
            Some(heap) => {
                let share = power / (heap.power + power);
                heap.at = std::array::from_fn(|axis| heap.at[axis] + (shape.at[axis] - heap.at[axis]) * share);
                heap.power += power;
                heap.color = std::array::from_fn(|channel| heap.color[channel] + color[channel]);
                heap.spread = heap.spread.max(spread);
            }
            None => heaps.push(Heap { at: shape.at, power, color, spread }),
        }
    }
    heaps.sort_by(|a, b| b.power.total_cmp(&a.power));
    heaps.truncate(LIGHTS);
    let exposure = heaps.first().map_or(1.0, |heap| (PLENTY / heap.power).sqrt().clamp(0.12, 1.0));
    let lights = heaps
        .into_iter()
        .map(|heap| {
            let bright = heap.color.iter().copied().fold(f32::EPSILON, f32::max);
            let strength = 1.0 - (-heap.power / 45.0).exp();
            // The hue, a little fuller than the picture's mean.
            let color = heap.color.map(|channel| (channel / bright).powf(1.4) * strength);
            Light { at: heap.at, reach: CELL * (3.0 + 5.0 * strength) + heap.spread * 0.4, color }
        })
        .collect();
    (lights, exposure)
}

/// One spark: a small square of light.
#[derive(Clone, Copy, Debug)]
pub struct Spark {
    pub at: Vector,
    speed: Vector,
    pub color: [f32; 3],
    /// Side in sprite pixels.
    pub side: f32,
    age: f32,
    life: f32,
}

impl Spark {
    /// How bright it still is: it flares up, then dies away in steps, as a drawn one would.
    pub fn alpha(&self) -> f32 {
        let left = 1.0 - self.age / self.life;
        (left.clamp(0.0, 1.0) * 4.0).ceil() / 4.0
    }
}

/// The lights and sparks from frame to frame: lights come and go smoothly, sparks fly on after their effect.
pub struct Glow {
    pub lights: Vec<Light>,
    pub sparks: Vec<Spark>,
    /// How strong shapes are drawn (1: as they are).
    pub exposure: f32,
    owed: f32,
    seed: u32,
    last: Option<f32>,
}

impl Default for Glow {
    fn default() -> Self {
        Self { lights: Vec::new(), sparks: Vec::new(), exposure: 1.0, owed: 0.0, seed: 0, last: None }
    }
}

impl Glow {
    fn roll(&mut self) -> f32 {
        self.seed = self.seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (self.seed >> 8) as f32 / (1u32 << 24) as f32
    }

    /// A frame at `time` seconds with these lights wanted.
    pub fn step(&mut self, time: f32, wanted: &[Light], exposure: f32) {
        let dt = self.last.map_or(0.016, |last| (time - last).clamp(0.0, 0.1));
        self.last = Some(time);
        // As an eye: quick to shut, slow to open.
        let rate = if exposure < self.exposure { 30.0 } else { 5.0 };
        self.exposure += (exposure - self.exposure) * (1.0 - (-rate * dt).exp());
        let mut left = wanted.to_vec();
        for light in &mut self.lights {
            let found = left.iter().enumerate().map(|(index, other)| (index, distance(light.at, other.at))).min_by(|a, b| a.1.total_cmp(&b.1));
            match found.filter(|&(_, away)| away < MERGE) {
                Some((index, _)) => {
                    let goal = left.swap_remove(index);
                    // Up at once nearly, down slowly: a flash is seen.
                    let rate = if goal.strength() > light.strength() { 28.0 } else { 7.0 };
                    let share = 1.0 - (-rate * dt).exp();
                    light.color = std::array::from_fn(|channel| light.color[channel] + (goal.color[channel] - light.color[channel]) * share);
                    light.reach += (goal.reach - light.reach) * share;
                    light.at = std::array::from_fn(|axis| light.at[axis] + (goal.at[axis] - light.at[axis]) * (1.0 - (-14.0 * dt).exp()));
                }
                None => light.color = light.color.map(|channel| channel * (-7.0 * dt).exp()),
            }
        }
        self.lights.retain(|light| light.strength() > FAINT);
        for goal in left {
            let share = 1.0 - (-28.0 * dt.max(0.016)).exp();
            self.lights.push(Light { color: goal.color.map(|channel| channel * share), ..goal });
        }
        self.lights.sort_by(|a, b| b.strength().total_cmp(&a.strength()));
        self.lights.truncate(LIGHTS);

        for spark in &mut self.sparks {
            spark.age += dt;
            spark.at = std::array::from_fn(|axis| spark.at[axis] + spark.speed[axis] * dt);
            // They rise, slow down, and sway.
            spark.speed = [spark.speed[0] * (1.0 - 1.8 * dt), spark.speed[1] * (1.0 - 0.9 * dt) + 3.0 * dt, spark.speed[2] * (1.0 - 1.8 * dt)];
        }
        self.sparks.retain(|spark| spark.age < spark.life);
        self.owed = (self.owed + self.lights.iter().map(|light| (light.strength() - 0.12).max(0.0) * 60.0).sum::<f32>() * dt).min(60.0);
        while self.owed >= 1.0 {
            self.owed -= 1.0;
            if self.sparks.len() >= SPARKS || self.lights.is_empty() {
                continue;
            }
            // A light by its share of the brightness.
            let total: f32 = self.lights.iter().map(Light::strength).sum();
            let mut pick = self.roll() * total;
            let light = *self
                .lights
                .iter()
                .find(|light| {
                    pick -= light.strength();
                    pick <= 0.0
                })
                .unwrap_or(&self.lights[0]);
            let [turn, out, high, push, size, life] = std::array::from_fn(|_| self.roll());
            let (sin, cos) = (turn * std::f32::consts::TAU).sin_cos();
            let away = out.sqrt() * light.reach * 0.35;
            self.sparks.push(Spark {
                at: [light.at[0] + cos * away, light.at[1] + (high - 0.4) * CELL, light.at[2] + sin * away],
                speed: [cos * push * 9.0, 4.0 + push * 12.0, sin * push * 9.0],
                color: light.color.map(|channel| (channel / light.strength()).max(0.12)),
                side: if size < 0.55 {
                    1.0
                } else if size < 0.9 {
                    2.0
                } else {
                    3.0
                },
                age: 0.0,
                life: 0.35 + life * 0.75,
            });
        }
    }
}

// ---- the glow round what is bright ----

const SHADER: &str = r"
@group(0) @binding(0) var image: texture_2d<f32>;
@group(0) @binding(1) var image_sampler: sampler;

struct Out { @builtin(position) position: vec4<f32>, @location(0) uv: vec2<f32> };

@vertex fn vs(@builtin(vertex_index) index: u32) -> Out {
    let corner = vec2(f32((index << 1u) & 2u), f32(index & 2u));
    return Out(vec4(corner * vec2(2.0, -2.0) + vec2(-1.0, 1.0), 0.0, 1.0), corner);
}

// Half the size: the middle and the four corners between texels.
@fragment fn down_fs(in: Out) -> @location(0) vec4<f32> {
    let half = 0.5 / vec2<f32>(textureDimensions(image));
    var sum = textureSample(image, image_sampler, in.uv) * 4.0;
    sum += textureSample(image, image_sampler, in.uv - half * 2.0);
    sum += textureSample(image, image_sampler, in.uv + half * 2.0);
    sum += textureSample(image, image_sampler, in.uv + vec2(half.x, -half.y) * 2.0);
    sum += textureSample(image, image_sampler, in.uv - vec2(half.x, -half.y) * 2.0);
    return sum / 8.0;
}

fn tent(uv: vec2<f32>) -> vec4<f32> {
    let half = 0.5 / vec2<f32>(textureDimensions(image));
    var sum = textureSample(image, image_sampler, uv + vec2(-half.x * 2.0, 0.0));
    sum += textureSample(image, image_sampler, uv + vec2(-half.x, half.y)) * 2.0;
    sum += textureSample(image, image_sampler, uv + vec2(0.0, half.y * 2.0));
    sum += textureSample(image, image_sampler, uv + vec2(half.x, half.y)) * 2.0;
    sum += textureSample(image, image_sampler, uv + vec2(half.x * 2.0, 0.0));
    sum += textureSample(image, image_sampler, uv + vec2(half.x, -half.y)) * 2.0;
    sum += textureSample(image, image_sampler, uv + vec2(0.0, -half.y * 2.0));
    sum += textureSample(image, image_sampler, uv + vec2(-half.x, -half.y)) * 2.0;
    return sum / 12.0;
}

@fragment fn up_fs(in: Out) -> @location(0) vec4<f32> { return tent(in.uv) * 0.85; }

@fragment fn over_fs(in: Out) -> @location(0) vec4<f32> {
    let glow = tent(in.uv).rgb * 0.4;
    // Never past white all at once: a heap of effects keeps its colour.
    return vec4(glow / (1.0 + max(glow.r, max(glow.g, glow.b))), 0.0);
}
";

/// The glow's textures for one frame size, and its passes.
pub struct Bloom {
    size: [u32; 2],
    /// What effects write, as large as the frame, then each half of it.
    views: Vec<wgpu::TextureView>,
    groups: Vec<wgpu::BindGroup>,
    down: wgpu::RenderPipeline,
    up: wgpu::RenderPipeline,
    over: wgpu::RenderPipeline,
}

impl Bloom {
    pub fn new(gpu: &Gpu, size: [u32; 2]) -> Self {
        let device = &gpu.device;
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("glow"), source: wgpu::ShaderSource::Wgsl(SHADER.into()) });
        let layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&gpu.texture_layout)], immediate_size: 0 });
        let part = |factor| wgpu::BlendComponent { src_factor: factor, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add };
        let added = Some(wgpu::BlendState { color: part(wgpu::BlendFactor::One), alpha: part(wgpu::BlendFactor::Zero) });
        // Over a white floor nothing is left to add: the glow takes its place instead.
        let screened = Some(wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::OneMinusSrc,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: part(wgpu::BlendFactor::Zero),
        });
        let pipeline = |fragment: &str, format, blend| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(fragment),
                layout: Some(&layout),
                vertex: wgpu::VertexState { module: &shader, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[] },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fragment),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState { format, blend, write_mask: wgpu::ColorWrites::ALL })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let views: Vec<wgpu::TextureView> = (0..=STEPS)
            .map(|step| {
                let [width, height] = size.map(|side| (side >> step).max(1));
                device
                    .create_texture(&wgpu::TextureDescriptor {
                        label: Some("glow"),
                        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: GLOW_FORMAT,
                        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                        view_formats: &[],
                    })
                    .create_view(&Default::default())
            })
            .collect();
        let groups = views
            .iter()
            .map(|view| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: None,
                    layout: &gpu.texture_layout,
                    entries: &[
                        wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(view) },
                        wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&sampler) },
                    ],
                })
            })
            .collect();
        Self {
            size,
            views,
            groups,
            down: pipeline("down_fs", GLOW_FORMAT, None),
            up: pipeline("up_fs", GLOW_FORMAT, added),
            over: pipeline("over_fs", gpu.config.format, screened),
        }
    }

    pub fn fits(&self, size: [u32; 2]) -> bool {
        self.size == size
    }

    /// Where the world pass writes what glows.
    pub fn source(&self) -> &wgpu::TextureView {
        &self.views[0]
    }

    /// Spreads what glows and lays it over `target`.
    pub fn draw(&self, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView) {
        let mut pass = |from: usize, to: &wgpu::TextureView, pipeline: &wgpu::RenderPipeline, load| {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("glow"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: to,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load, store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &self.groups[from], &[]);
            pass.draw(0..3, 0..1);
        };
        for step in 1..=STEPS {
            pass(step - 1, &self.views[step], &self.down, wgpu::LoadOp::Clear(wgpu::Color::BLACK));
        }
        for step in (1..STEPS).rev() {
            pass(step + 1, &self.views[step], &self.up, wgpu::LoadOp::Load);
        }
        pass(1, target, &self.over, wgpu::LoadOp::Load);
    }
}

thread_local! {
    /// Whether effects have this look (the Effect page's switch), and whether a frame may write a second picture.
    static ON: Cell<bool> = const { Cell::new(true) };
}

pub fn on() -> bool {
    ON.get()
}

pub fn set(on: bool) {
    ON.set(on);
}

/// Reads a shader as the graphics card's driver will be given it: a mistake shows in a test, not as a client that won't
/// enter a map.
#[cfg(test)]
pub fn check(shader: &str) {
    use wgpu::naga::{front::wgsl, valid};
    let module = wgsl::parse_str(shader).unwrap_or_else(|error| panic!("{}", error.emit_to_string(shader)));
    valid::Validator::new(valid::ValidationFlags::all(), valid::Capabilities::empty()).validate(&module).expect("a sound shader");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shader_is_sound() {
        check(SHADER);
    }

    fn red(at: Vector, area: f32) -> Glowing {
        Glowing { at, area, color: [0.8, 0.1, 0.05] }
    }

    #[test]
    fn near_shapes_make_one_light_and_far_ones_their_own() {
        let (found, _) = lights([red([0.0; 3], 50.0), red([3.0, 0.0, 0.0], 50.0), red([60.0, 0.0, 0.0], 50.0)].into_iter());
        assert_eq!(found.len(), 2);
        assert!(found[0].strength() > found[1].strength(), "two shapes shine more than one");
        assert!(found[0].color[0] > found[0].color[1] * 5.0, "red stays red");
        assert!((found[0].at[0] - 1.5).abs() < 0.01);
    }

    #[test]
    fn a_dark_or_broken_shape_gives_no_light() {
        let dark = Glowing { at: [0.0; 3], area: 100.0, color: [0.0; 3] };
        let broken = red([f32::NAN, 0.0, 0.0], 50.0);
        assert!(lights([dark, broken].into_iter()).0.is_empty());
    }

    #[test]
    fn never_more_lights_than_the_shaders_take() {
        assert_eq!(lights((0..50).map(|index| red([index as f32 * 100.0, 0.0, 0.0], 50.0))).0.len(), LIGHTS);
    }

    #[test]
    fn a_storm_of_shapes_is_drawn_fainter_and_one_is_not() {
        assert_eq!(lights([red([0.0; 3], 100.0)].into_iter()).1, 1.0);
        assert!(lights((0..100).map(|_| red([0.0; 3], 100.0))).1 < 0.3);
    }

    #[test]
    fn a_light_dies_away_and_its_sparks_outlive_it_a_little() {
        let mut glow = Glow::default();
        let (wanted, exposure) = lights([red([0.0; 3], 300.0)].into_iter());
        (0..30).for_each(|tick| glow.step(tick as f32 / 60.0, &wanted, exposure));
        assert!(glow.lights[0].strength() > 0.9 * wanted[0].strength());
        assert!(!glow.sparks.is_empty());
        glow.step(0.52, &[], 1.0);
        assert!(!glow.lights.is_empty(), "not gone at once");
        (0..180).for_each(|tick| glow.step(0.52 + tick as f32 / 60.0, &[], 1.0));
        assert!(glow.lights.is_empty() && glow.sparks.is_empty());
    }
}
