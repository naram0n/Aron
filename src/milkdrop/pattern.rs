//! Blend patterns: a value 0..1 per mesh vertex; higher values are taken over first.
//! `side`, `cercle` and `plasma` follow MilkDrop 2. The rest are MilkDrop 3 additions with no
//! public source, so their shapes are inferred from their names.

use crate::milkdrop::render::grid;
use std::f32::consts::{PI, TAU};

pub struct Pattern {
    band: f32,
    t: Vec<f32>,
}

pub const NAMES: [&str; 30] = [
    "zoom", "side", "plasma", "plasma2", "plasma3", "cercle", "square", "snail", "snail2", "snail3",
    "triangle", "donuts", "corner", "patches", "checkerboard", "bubbles", "stars", "stars2", "clock",
    "nuclear", "arrow", "cisor", "wave", "curtain", "vertical", "horizontal", "linesvertical",
    "lineshorizontal", "cross", "cross2",
];

fn hash(x: i32, y: i32, seed: f32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA77) ^ seed.to_bits();
    h = (h ^ (h >> 15)).wrapping_mul(0x2C1B_3C6D);
    h = (h ^ (h >> 12)).wrapping_mul(0x297A_2D39);
    (h ^ (h >> 15)) as f32 / u32::MAX as f32
}

/// Smoothly interpolated random grid.
fn noise(x: f32, y: f32, seed: f32) -> f32 {
    let (ix, iy) = (x.floor(), y.floor());
    let ease = |t: f32| t * t * (3.0 - 2.0 * t);
    let (fx, fy) = (ease(x - ix), ease(y - iy));
    let h = |dx, dy| hash(ix as i32 + dx, iy as i32 + dy, seed);
    let top = h(0, 0) * (1.0 - fx) + h(1, 0) * fx;
    let bottom = h(0, 1) * (1.0 - fx) + h(1, 1) * fx;
    top * (1.0 - fy) + bottom * fy
}

impl Pattern {
    pub fn new(name: &str, r: [f32; 5], reverse: bool, aspect: (f32, f32)) -> Self {
        let mut t = Vec::with_capacity((grid() + 1) * (grid() + 1));
        for j in 0..=grid() {
            for i in 0..=grid() {
                let (x, y) = (i as f32 / grid() as f32, j as f32 / grid() as f32);
                let (dx, dy) = ((x - 0.5) * aspect.0, (y - 0.5) * aspect.1);
                let (dist, ang) = (dx.hypot(dy), dy.atan2(dx));
                let turn = ang / TAU + 0.5;
                let plasma = |n: f32| noise(x * n, y * n, r[1]) + 0.5 * noise(x * n * 2.0, y * n * 2.0, r[2]);
                let spiral = |arms: f32| (turn * arms + dist * (2.0 + 3.0 * r[1])).fract();
                t.push(match name {
                    "side" => {
                        let (s, c) = (r[0] * TAU).sin_cos();
                        (x - 0.5) * c + (y - 0.5) * s
                    }
                    "plasma" => plasma(3.0),
                    "plasma2" => plasma(6.0),
                    "plasma3" => plasma(12.0),
                    "square" => dx.abs().max(dy.abs()),
                    "snail" => spiral(1.0),
                    "snail2" => spiral(2.0),
                    "snail3" => spiral(3.0),
                    "triangle" => (dy).max(-dy * 0.5 + dx.abs() * 0.866),
                    "donuts" => (dist * (3.0 + 4.0 * r[1])).fract(),
                    "corner" => {
                        let x = if r[0] < 0.5 { x } else { 1.0 - x };
                        x.max(if r[1] < 0.5 { y } else { 1.0 - y })
                    }
                    "patches" => hash((x * 8.0) as i32, (y * 6.0) as i32, r[1]),
                    "checkerboard" => (((x * 8.0) as i32 + (y * 6.0) as i32) & 1) as f32 + 0.5 * x,
                    "bubbles" => (0..12)
                        .map(|k| (x - hash(k, 0, r[1])).hypot(y - hash(k, 1, r[1])))
                        .fold(f32::MAX, f32::min),
                    "stars" => dist * (1.0 + 0.4 * (5.0 * ang).cos()),
                    "stars2" => dist * (1.0 + 0.4 * (8.0 * ang).cos()),
                    "clock" => (turn + r[0]).fract(),
                    "nuclear" => (3.0 * ang).cos() + dist,
                    "arrow" => x + (y - 0.5).abs(),
                    "cisor" => (ang.abs() / PI - 0.5).abs(),
                    "wave" => x + 0.1 * (y * TAU * 2.0).sin(),
                    "curtain" => (x - 0.5).abs(),
                    "vertical" => x,
                    "horizontal" => y,
                    "linesvertical" => (x * 8.0).fract(),
                    "lineshorizontal" => (y * 8.0).fract(),
                    "cross" => dx.abs().min(dy.abs()),
                    "cross2" => (dx + dy).abs().min((dx - dy).abs()),
                    _ => dist, // cercle, zoom
                });
            }
        }
        let (lo, hi) = t.iter().fold((f32::MAX, f32::MIN), |(l, h), &v| (l.min(v), h.max(v)));
        for v in &mut t {
            *v = (*v - lo) / (hi - lo).max(1e-6);
            if reverse {
                *v = 1.0 - *v;
            }
        }
        Pattern { band: 0.1 + 0.2 * r[4], t }
    }

    /// Share of the incoming image at a vertex.
    pub fn at(&self, vertex: usize, progress: f32) -> f32 {
        ((progress * (1.0 + self.band) - 1.0 + self.t[vertex]) / self.band).clamp(0.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_pattern_starts_empty_and_ends_full() {
        for name in NAMES {
            for reverse in [false, true] {
                let p = Pattern::new(name, [0.3; 5], reverse, (1.0, 0.5625));
                for v in 0..p.t.len() {
                    assert!(p.at(v, 0.0) < 1e-4 && p.at(v, 1.0) > 0.999, "{name}");
                }
            }
        }
    }
}
