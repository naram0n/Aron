//! Direct3D 9 renderer. Each frame warps the previous canvas into the next one, draws waves and
//! shapes on it, then composites the previous canvas to the screen.

use crate::milkdrop::audio::{FREQS, SAMPLES, Sound};
use crate::milkdrop::eel::Globals;
use crate::milkdrop::frand;
use crate::milkdrop::pattern::Pattern;
use crate::milkdrop::preset::{Frame, Image, Preset, Scene, Shader, Sprite, Tex, Wave};
use crate::milkdrop::shader;
use eframe::egui::{Color32, ColorImage};
use std::collections::HashMap;
use std::ffi::c_void;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D9::*;
use windows::core::{Interface, Result};

static GRID: AtomicUsize = AtomicUsize::new(64);

/// Mesh squares per side. The same for the whole run.
pub fn grid() -> usize {
    GRID.load(Relaxed)
}
/// Call before creating a renderer. Larger meshes would not fit 16-bit indices.
pub fn set_grid(size: usize) {
    GRID.store(size.clamp(16, 192), Relaxed);
}

/// From d3d9.h
const S_PRESENT_OCCLUDED: i32 = 0x0876_0878;
fn verts() -> usize {
    (grid() + 1) * (grid() + 1)
}
/// (name, size, depth, zoom)
pub const NOISE: [(&str, u32, u32, u32); 6] = [
    ("noise_lq", 256, 1, 1),
    ("noise_lq_lite", 32, 1, 1),
    ("noise_mq", 256, 1, 4),
    ("noise_hq", 256, 1, 8),
    ("noisevol_lq", 32, 32, 1),
    ("noisevol_hq", 32, 32, 4),
];

const BASIC: &str = "
void VS(float3 p : POSITION, float4 c : COLOR, float4 uv : TEXCOORD0,
        out float4 op : POSITION, out float4 oc : COLOR, out float4 ouv : TEXCOORD0)
{ op = float4(p, 1); oc = c; ouv = uv; }
sampler2D tex;
float4 Color(float4 c : COLOR) : COLOR0 { return c; }
float4 Textured(float4 c : COLOR, float4 uv : TEXCOORD0) : COLOR0
{ return float4(tex2D(tex, uv.xy).rgb*c.rgb, c.a); }
float4 TexAlpha(float4 c : COLOR, float4 uv : TEXCOORD0) : COLOR0
{ return tex2D(tex, uv.xy)*c; }
";

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Vert {
    pos: [f32; 3],
    color: u32,
    uv: [f32; 4],
}

/// A vertex in MilkDrop's 2D space, where y = -1 is the top of the screen.
fn v2(x: f32, y: f32, color: u32) -> Vert {
    Vert { pos: [x, -y, 0.0], color, uv: [0.0; 4] }
}

/// Packs 0..1 channels; out-of-range values wrap, as they do in MilkDrop.
fn rgba(c: [f32; 4]) -> u32 {
    let [r, g, b, a] = c.map(|v| (v * 255.0) as i32 as u32 & 255);
    a << 24 | r << 16 | g << 8 | b
}

struct Target {
    tex: IDirect3DTexture9,
    surf: IDirect3DSurface9,
    w: u32,
    h: u32,
}

pub struct GpuScene {
    pub scene: Scene,
    ps: Vec<[IDirect3DPixelShader9; 2]>,
    mask: Option<(Pattern, f32)>,
}

pub struct Renderer {
    dev: IDirect3DDevice9Ex,
    _d3d: IDirect3D9Ex,
    pp: D3DPRESENT_PARAMETERS,
    pub w: u32,
    pub h: u32,
    vs: IDirect3DVertexShader9,
    decl: IDirect3DVertexDeclaration9,
    ps_color: IDirect3DPixelShader9,
    ps_tex: IDirect3DPixelShader9,
    ps_texalpha: IDirect3DPixelShader9,
    ps_blur: [IDirect3DPixelShader9; 2],
    blur_consts: [Vec<shader::Const>; 2],
    canvas: Vec<Target>,
    blur: Vec<Target>,
    // shortcut: disk textures are never evicted, add an LRU if the textures folder outgrows VRAM
    textures: HashMap<String, (IDirect3DBaseTexture9, u32, u32)>,
    indices: Vec<u16>,
    fresh: bool,
    /// Where `capture` copies to. As large as the screen.
    memory: Option<IDirect3DSurface9>,
}

/// Everything a preset shader constant can refer to.
struct Uniforms {
    aspect: (f32, f32),
    time: f64,
    since: f64,
    fps: f32,
    frame: f32,
    progress: f32,
    imm: [f32; 3],
    att: [f32; 3],
    blur: [(f32, f32); 3],
    w: f32,
    h: f32,
    rand_frame: [f32; 4],
    rand_preset: [f32; 4],
    rots: [[[f32; 3]; 3]; 20],
    q: [f32; 64],
    md: [[f32; 4]; 3],
}

struct Layer<'a> {
    p: &'a mut Preset,
    ps: &'a [IDirect3DPixelShader9; 2],
    alpha: Vec<f32>,
    /// Opacity of this preset's waves, shapes and borders.
    weight: f32,
    uv: Vec<[f32; 2]>,
    uni: Uniforms,
}

/// 4x3 matrix as the three registers HLSL expects.
fn rotation(angle: [f32; 3], offset: [f32; 3]) -> [f32; 12] {
    let [(sx, cx), (sy, cy), (sz, cz)] = angle.map(f32::sin_cos);
    let mut out = [0.0; 12];
    for row in 0..4 {
        let mut v = [0.0; 3];
        if row < 3 {
            v[row] = 1.0;
        }
        let [mut x, y, z] = v;
        let (mut y, mut z) = (y * cx - z * sx, y * sx + z * cx);
        if row == 3 {
            [x, y, z] = offset;
        }
        (x, y) = (x * cz - y * sz, x * sz + y * cz);
        (x, z) = (x * cy + z * sy, -x * sy + z * cy);
        for (c, v) in [x, y, z].into_iter().enumerate() {
            out[c * 4 + row] = v;
        }
    }
    out
}

impl Uniforms {
    fn get(&self, name: &str) -> Option<[f32; 12]> {
        if let Some(rot) = name.strip_prefix("rot_") {
            let (kind, n) = rot.split_at(rot.len().checked_sub(1)?);
            let n = n.parse::<usize>().ok()?.checked_sub(1)?;
            let base = match kind {
                "s" => 0,
                "d" => 4,
                "f" => 8,
                "vf" => 12,
                "uf" => 16,
                "rand" => {
                    let r = || std::array::from_fn(|_| frand());
                    return Some(rotation(r().map(|v| v * 6.28), r()));
                }
                _ => return None,
            };
            let [angle, speed, offset] = *self.rots.get(base + n)?;
            let t = self.since as f32;
            return Some(rotation(std::array::from_fn(|i| angle[i] + speed[i] * t), offset));
        }
        let wave = |freq: [f64; 4], phase: [f64; 4], f: fn(f64) -> f64| -> [f32; 4] {
            std::array::from_fn(|i| (0.5 + 0.5 * f(self.time * freq[i] + phase[i])) as f32)
        };
        let fast = |f| wave([0.329, 1.293, 5.070, 20.051], [1.2, 3.9, 2.5, 5.4], f);
        let slow = |f| wave([0.0050, 0.0085, 0.0133, 0.0217], [2.7, 5.3, 4.5, 3.8], f);
        let vol = |v: [f32; 3]| [v[0], v[1], v[2], (v[0] + v[1] + v[2]) / 3.0];
        let [(n1, x1), (n2, x2), (n3, x3)] = self.blur;
        let (ax, ay) = self.aspect;
        let v = match name {
            "_c0" => [ax, ay, 1.0 / ax, 1.0 / ay],
            "_c2" => [(self.since % 10000.0) as f32, self.fps, self.frame, self.progress],
            "_c3" => vol(self.imm),
            "_c4" => vol(self.att),
            "_c5" => [x1 - n1, n1, x2 - n2, n2],
            "_c6" => [x3 - n3, n3, n1, x1],
            "_c7" => [self.w, self.h, 1.0 / self.w, 1.0 / self.h],
            "_c8" => fast(f64::cos),
            "_c9" => fast(f64::sin),
            "_c10" => slow(f64::cos),
            "_c11" => slow(f64::sin),
            "_c12" => [self.w.log2(), self.h.log2(), 0.5 * (self.w.log2() + self.h.log2()), 0.0],
            "_c13" => [n2, x2, n3, x3],
            "rand_frame" => self.rand_frame,
            "rand_preset" => self.rand_preset,
            "_md1" => self.md[0],
            "_md2" => self.md[1],
            "_md3" => self.md[2],
            _ => match *name.as_bytes() {
                [b'_', b'q', c @ b'a'..=b'p'] => {
                    let i = (c - b'a') as usize * 4;
                    self.q[i..i + 4].try_into().unwrap()
                }
                _ => return None,
            },
        };
        let mut out = [0.0; 12];
        out[..4].copy_from_slice(&v);
        Some(out)
    }
}

impl GpuScene {
    fn weights(&self) -> Vec<f32> {
        // shortcut: a double preset's waves fade with its fixed blend amount, the exact 3.28 rule is unknown
        self.mask.as_ref().map_or(vec![1.0], |m| vec![1.0 - m.1, m.1])
    }
}

/// Opacity of each layer at a vertex, bottom to top, so that painting them in order gives the
/// old scene, the new scene, and any mix. `m_*` is the second preset's share within a scene.
fn layer_alphas(old: Option<Option<f32>>, new: Option<f32>, t: f32) -> Vec<f32> {
    let mut out = vec![];
    let mut push_scene = |mask: Option<f32>, t: f32| match mask {
        None => out.push(t),
        Some(m) => {
            let top = t * m;
            out.push(if top < 1.0 { t * (1.0 - m) / (1.0 - top) } else { 0.0 });
            out.push(top);
        }
    };
    if let Some(mask) = old {
        push_scene(mask, 1.0);
    }
    push_scene(new, if old.is_some() { t } else { 1.0 });
    // Always cover the canvas: the bottom layer of an untransitioned scene is opaque.
    out[0] = 1.0;
    out
}

fn blur_ranges(layers: &[Layer]) -> ([(f32, f32); 3], f32) {
    // All layers share the blur textures, so store the widest range any of them asks for.
    let mut r = ["1", "2", "3"].map(|n| {
        layers.iter().fold((f32::MAX, f32::MIN), |(lo, hi), l| {
            (lo.min(l.p.get(&format!("blur{n}_min"))), hi.max(l.p.get(&format!("blur{n}_max"))))
        })
    });
    for i in 0..3 {
        if i > 0 {
            r[i] = (r[i].0.max(r[i - 1].0), r[i].1.min(r[i - 1].1));
        }
        if r[i].1 - r[i].0 < 0.1 {
            let mid = (r[i].0 + r[i].1) * 0.5;
            r[i] = (mid - 0.05, mid + 0.05);
        }
    }
    (r, layers.last().unwrap().p.get("blur1_edge_darken"))
}

/// Where each mesh vertex samples the previous canvas.
fn warp_mesh(p: &mut Preset, f: &Frame) -> Vec<[f32; 2]> {
    let (ax, ay) = f.aspect();
    let base = p.pf.vm.read(&p.pf_motion);
    let t = f.time as f32 * p.warp_speed;
    let s = 1.0 / p.warp_scale;
    let f0 = 11.68 + 4.0 * (t * 1.413 + 10.0).cos();
    let f1 = 8.77 + 3.0 * (t * 1.113 + 7.0).cos();
    let f2 = 10.54 + 3.0 * (t * 1.233 + 3.0).cos();
    let f3 = 11.49 + 4.0 * (t * 0.933 + 5.0).cos();
    let mut out = Vec::with_capacity(verts());
    for j in 0..=grid() {
        for i in 0..=grid() {
            let x = i as f32 / grid() as f32 * 2.0 - 1.0;
            let y = j as f32 / grid() as f32 * 2.0 - 1.0;
            let rad = (x * ax).hypot(y * ay);
            let mut m = base;
            if p.pv.code.is_some() {
                let ang = (y * ay).atan2(x * ax);
                let pos = [x * 0.5 * ax + 0.5, y * -0.5 * ay + 0.5, rad, ang];
                for (&i, v) in p.pv_pos.iter().zip(pos) {
                    p.pv.vm.vars[i] = v as f64;
                }
                for (&i, v) in p.pv_motion.iter().zip(base) {
                    p.pv.vm.vars[i] = v;
                }
                p.pv.run(&mut p.globals);
                m = p.pv.vm.read(&p.pv_motion);
            }
            let [zoom, zoomexp, rot, warp, cx, cy, dx, dy, sx, sy] = m.map(|v| v as f32);
            let z = 0.5 / zoom.powf(zoomexp.powf(rad * 2.0 - 1.0));
            let mut u = x * ax * z + 0.5;
            let mut v = -y * ay * z + 0.5;
            u = (u - cx) / sx + cx;
            v = (v - cy) / sy + cy;
            if warp != 0.0 {
                let w = warp * 0.0035;
                u += w * (t * 0.333 + s * (x * f0 - y * f3)).sin();
                v += w * (t * 0.375 - s * (x * f2 + y * f1)).cos();
                u += w * (t * 0.753 - s * (x * f1 - y * f2)).cos();
                v += w * (t * 0.825 + s * (x * f0 + y * f3)).sin();
            }
            let (sin, cos) = rot.sin_cos();
            let (u2, v2) = (u - cx, v - cy);
            u = u2 * cos - v2 * sin + cx - dx;
            v = u2 * sin + v2 * cos + cy - dy;
            let uv = [(u - 0.5) / ax + 0.5, (v - 0.5) / ay + 0.5];
            // A division by zero in a preset must not reach the GPU as NaN.
            out.push(uv.map(|c| if c.is_finite() { c } else { 0.5 }));
        }
    }
    out
}

/// Doubles a polyline's resolution with a four-tap filter.
fn smooth(v: &[Vert]) -> Vec<Vert> {
    let mut out = Vec::with_capacity(v.len() * 2);
    for i in 0..v.len().saturating_sub(1) {
        let (a, b, c, d) = (v[i.saturating_sub(1)], v[i], v[i + 1], v[(i + 2).min(v.len() - 1)]);
        let mut mid = b;
        for k in 0..2 {
            mid.pos[k] = (-0.15 * (a.pos[k] + d.pos[k]) + 1.15 * (b.pos[k] + c.pos[k])) / 2.0;
        }
        out.extend([b, mid]);
    }
    out.extend(v.last());
    out
}

/// The built-in waveform as one or two polylines, plus its opacity.
fn builtin_wave(p: &Preset, f: &Frame, s: &Sound) -> (Vec<Vec<[f32; 2]>>, f32) {
    let g = |n: &str| p.get(n);
    let (ax, ay) = f.aspect();
    let (px, py) = (g("wave_x") * 2.0 - 1.0, g("wave_y") * 2.0 - 1.0);
    let mode = (g("wave_mode") as i32).rem_euclid(16);
    let mut param = g("wave_mystery");
    if matches!(mode, 0 | 1 | 4) && param.abs() > 1.0 {
        param = (param * 0.5 + 0.5).rem_euclid(1.0) * 2.0 - 1.0;
    }
    let t = f.time as f32;
    let mut mix = p.wave_smoothing;
    if !(0.0..1.0).contains(&mix) {
        mix = mix.clamp(0.0, 0.98);
    }
    let [l, r]: [Vec<f32>; 2] = std::array::from_fn(|ch| {
        let k = p.wave_scale / 128.0;
        let mut acc = s.wave[ch][0] * k;
        s.wave[ch]
            .iter()
            .map(|v| {
                acc = v * k * (1.0 - mix) + acc * mix;
                acc
            })
            .collect()
    });

    let mut alpha = g("wave_a");
    let size_alpha = |table: [f32; 4]| match f.w {
        256 => table[0],
        512 => table[1],
        1024 => table[2],
        2048 => table[3],
        _ => 1.0,
    };
    match mode {
        1 => alpha *= 1.25,
        2 | 5 => alpha *= size_alpha([0.07, 0.09, 0.11, 0.13]),
        3 => {
            if f.w.is_power_of_two() {
                alpha = size_alpha([0.075, 0.150, 0.220, 0.330]);
            }
            let treble: f32 = s.spec_left[FREQS / 3..FREQS / 2].iter().sum();
            alpha *= 1.3 * treble * treble;
        }
        _ => {}
    }
    if let Some((lo, hi)) = p.wave_vol {
        alpha *= (s.imm_rel.iter().sum::<f32>() * 0.333 - lo) / (hi - lo);
    }
    let alpha = if alpha.is_finite() { alpha.clamp(0.0, 1.0) } else { 0.0 };

    let polar = |rad: f32, ang: f32| [rad * ang.cos() * ay + px, rad * ang.sin() * ax + py];
    let lines = match mode {
        0 => {
            let n = SAMPLES / 2;
            let off = (SAMPLES - n) / 2;
            let mut v: Vec<_> = (0..n)
                .map(|i| {
                    let mut rad = 0.5 + 0.4 * r[i + off] + param;
                    if i < n / 10 {
                        let mix = 0.5 - 0.5 * (i as f32 / (n as f32 * 0.1) * 3.1416).cos();
                        rad = (0.5 + 0.4 * r[i + n + off] + param) * (1.0 - mix) + rad * mix;
                    }
                    polar(rad, i as f32 / (n - 1) as f32 * 6.28 + t * 0.2)
                })
                .collect();
            v.push(v[0]);
            vec![v]
        }
        1 => vec![
            (0..SAMPLES / 2).map(|i| polar(0.53 + 0.43 * r[i] + param, l[i + 32] * 1.57 + t * 2.3)).collect(),
        ],
        2 | 3 => vec![(0..SAMPLES).map(|i| [r[i] * ay + px, l[i + 32] * ax + py]).collect()],
        4 => {
            let n = SAMPLES.min(f.w as usize / 3);
            let off = (SAMPLES - n) / 2;
            let w1 = 0.45 + 0.5 * (param * 0.5 + 0.5);
            let mut v: Vec<[f32; 2]> = vec![];
            for i in 0..n {
                let mut x = -1.0 + 2.0 * i as f32 / n as f32 + px + r[i + 25 + off] * 0.44;
                let mut y = l[i + off] * 0.47 + py;
                if i > 1 {
                    x = x * (1.0 - w1) + w1 * (v[i - 1][0] * 2.0 - v[i - 2][0]);
                    y = y * (1.0 - w1) + w1 * (v[i - 1][1] * 2.0 - v[i - 2][1]);
                }
                v.push([x, y]);
            }
            vec![v]
        }
        5 => {
            let (sin, cos) = (t * 0.3).sin_cos();
            let point = |i: usize| {
                let x = r[i] * l[i + 32] + l[i] * r[i + 32];
                let y = r[i] * r[i] - l[i + 32] * l[i + 32];
                [(x * cos - y * sin) * ay + px, (x * sin + y * cos) * ax + py]
            };
            vec![(0..SAMPLES).map(point).collect()]
        }
        6..=8 => {
            let n = if mode == 8 { 256 } else { (SAMPLES / 2).min(f.w as usize / 3) };
            let off = (SAMPLES - n) / 2;
            let ang = 1.57 * param;
            let (dy, dx) = ang.sin_cos();
            let (ny, nx) = (ang + 1.57).sin_cos();
            let mut e = [-3.0, 3.0].map(|k| [px * nx + dx * k, px * ny + dy * k]);
            for i in 0..2 {
                for (axis, lim) in [(0, 1.1), (0, -1.1), (1, 1.1), (1, -1.1f32)] {
                    let (a, b) = (e[i], e[1 - i]);
                    if a[axis] * lim.signum() > 1.1 {
                        let k = (lim - b[axis]) / (a[axis] - b[axis]);
                        e[i] = [b[0] + (a[0] - b[0]) * k, b[1] + (a[1] - b[1]) * k];
                    }
                }
            }
            let line = |offset: &dyn Fn(usize) -> f32| -> Vec<[f32; 2]> {
                (0..n)
                    .map(|i| {
                        let (k, o) = (i as f32 / n as f32, offset(i));
                        [e[0][0] + (e[1][0] - e[0][0]) * k + nx * o, e[0][1] + (e[1][1] - e[0][1]) * k + ny * o]
                    })
                    .collect()
            };
            match mode {
                6 => vec![line(&|i| 0.25 * l[i + off])],
                7 => {
                    let sep = g("wave_y").powi(2);
                    vec![line(&|i| 0.25 * l[i + off] + sep), line(&|i| 0.25 * r[i + off] - sep)]
                }
                _ => vec![line(&|i| 0.1 * (s.spec_left[i * 2] + s.spec_left[i * 2 + 1]).max(1e-4).ln())],
            }
        }
        // shortcut: modes 9-15 are new in MilkDrop 3 and undocumented; these are stand-ins, not copies
        9 => vec![
            (0..SAMPLES).map(|i| [i as f32 / 239.5 - 1.0, 0.25 * l[i] + py]).collect(),
            (0..SAMPLES).map(|i| [0.25 * r[i] + px, i as f32 / 239.5 - 1.0]).collect(),
        ],
        _ => {
            let n = SAMPLES;
            let petals = (mode - 7) as f32;
            let mut v: Vec<_> = (0..n)
                .map(|i| {
                    let a = i as f32 / n as f32 * std::f32::consts::TAU;
                    // Fade the audio out at the seam so the loop closes.
                    let seam = (i.min(n - i) as f32 / 40.0).min(1.0);
                    let rad = 0.5 + 0.15 * (a * petals).cos() + 0.3 * param + 0.3 * r[i] * seam;
                    polar(rad, a + t * 0.2)
                })
                .collect();
            v.push(v[0]);
            vec![v]
        }
    };
    (lines, alpha)
}

fn custom_wave(w: &mut Wave, common: &[f64], q: &[f64], scale: f32, g: &mut Globals, f: &Frame, s: &Sound, weight: f32) -> Vec<Vert> {
    w.load(common, q);
    w.pf.run(g);
    let [r, gr, b, a, samples] = w.pf.vm.read(&w.base_idx);
    let max = if w.spectrum { FREQS } else { SAMPLES } as i32;
    let n = (samples as i32).min(512);
    if n < if w.dots { 1 } else { 2 } {
        return vec![];
    }
    let mult = if w.spectrum { 0.15 } else { 0.004 } * w.scaling * scale;
    let first = |side: i32| if w.spectrum { 0 } else { (max - n) / 2 + side * w.sep / 2 };
    let step = if w.spectrum { (max - w.sep) as f32 / n as f32 } else { 1.0 };
    let mix = (w.smoothing * 0.98).max(0.0).sqrt();
    let data: [Vec<f32>; 2] = std::array::from_fn(|ch| {
        let src: &[f32] = if w.spectrum { &s.spec[ch] } else { &s.wave[ch] };
        let start = first(if ch == 0 { -1 } else { 1 });
        let mut v: Vec<f32> = (0..n)
            .map(|j| src[((j as f32 * step) as i32 + start).clamp(0, src.len() as i32 - 1) as usize])
            .collect();
        for j in 1..v.len() {
            v[j] = v[j] * (1.0 - mix) + v[j - 1] * mix;
        }
        for j in (0..v.len() - 1).rev() {
            v[j] = v[j] * (1.0 - mix) + v[j + 1] * mix;
        }
        v
    });
    let (q, t) = (w.pf.vm.read(&w.pf.q), w.pf.vm.read(&w.pf.t));
    w.pp.set(common, &q, &t);
    let (ax, ay) = f.aspect();
    (0..n as usize)
        .map(|j| {
            let (v1, v2_) = ((data[0][j] * mult) as f64, (data[1][j] * mult) as f64);
            let sample = j as f64 / (n - 1).max(1) as f64;
            let input = [sample, v1, v2_, 0.5 + v1, 0.5 + v2_, r, gr, b, a];
            for (&i, v) in w.pt.iter().zip(input) {
                w.pp.vm.vars[i] = v;
            }
            w.pp.run(g);
            let [_, _, _, x, y, r, g, b, a] = w.pp.vm.read(&w.pt).map(|v| v as f32);
            v2((x * 2.0 - 1.0) / ax, (y * -2.0 + 1.0) / ay, rgba([r, g, b, a * weight]))
        })
        .collect()
}

fn make_noise(size: u32, depth: u32, zoom: u32) -> Vec<u32> {
    let (n, d) = (size as usize, depth as usize);
    let range = if zoom > 1 { 216 } else { 256 };
    let mut px: Vec<[f32; 4]> = (0..n * n * d)
        .map(|_| std::array::from_fn(|_| (frand() * range as f32).floor() + range as f32 / 2.0))
        .map(|c: [f32; 4]| c.map(|v| (v as u32 & 255) as f32))
        .collect();
    let z = zoom as usize;
    let mut stretch = |len: usize, stride: usize| {
        for i in 0..px.len() {
            let pos = i / stride % len;
            if pos % z == 0 {
                continue;
            }
            let line = i - pos * stride;
            let at = |k: isize| {
                let p = (pos / z) as isize + k;
                line + p.rem_euclid((len / z) as isize) as usize * z * stride
            };
            let idx = [at(-1), at(0), at(1), at(2)];
            let t = (pos % z) as f32 / z as f32;
            px[i] = std::array::from_fn(|c| {
                let [y0, y1, y2, y3] = idx.map(|i| px[i][c]);
                let a0 = y3 - y2 - y0 + y1;
                let a1 = y0 - y1 - a0;
                (((a0 * t + a1) * t + (y2 - y0)) * t + y1).clamp(0.0, 255.0)
            });
        }
    };
    if z > 1 {
        stretch(n, 1);
        stretch(n, n);
        if d > 1 {
            stretch(d, n * n);
        }
    }
    px.iter().map(|c| c.iter().fold(0, |a, &v| a << 8 | v as u32)).collect()
}

impl Renderer {
    pub fn new(hwnd: HWND, w: u32, h: u32, vsync: bool, data: &Path) -> std::result::Result<Self, String> {
        let basic = |entry: &str, target: &str| shader::compile(BASIC, entry, target).map(|c| c.code);
        let blur = |file: &str| {
            let path = data.join(file);
            let src = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            let head = "sampler2D sampler_main; float4 _c0, _c1, _c2, _c3, _c5, _c6;";
            shader::compile(&format!("{head}{src}"), "PS", "ps_3_0").map_err(|e| format!("{file}: {e}"))
        };
        let code = [
            basic("VS", "vs_3_0")?,
            basic("Color", "ps_3_0")?,
            basic("Textured", "ps_3_0")?,
            basic("TexAlpha", "ps_3_0")?,
        ];
        let blur = [blur("blur1_ps.fx")?, blur("blur2_ps.fx")?];
        unsafe { Self::create(hwnd, w, h, vsync, code, blur) }.map_err(|e| format!("Direct3D 9: {e}"))
    }

    unsafe fn create(hwnd: HWND, w: u32, h: u32, vsync: bool, code: [Vec<u32>; 4], blur: [shader::Compiled; 2]) -> Result<Self> {
        unsafe {
            let d3d = Direct3DCreate9Ex(D3D_SDK_VERSION)?;
            let mut pp = D3DPRESENT_PARAMETERS {
                BackBufferWidth: w,
                BackBufferHeight: h,
                BackBufferFormat: D3DFMT_X8R8G8B8,
                BackBufferCount: 1,
                SwapEffect: D3DSWAPEFFECT_DISCARD,
                hDeviceWindow: hwnd,
                Windowed: true.into(),
                PresentationInterval: if vsync { D3DPRESENT_INTERVAL_ONE as u32 } else { 0x8000_0000 },
                ..Default::default()
            };
            let mut dev = None;
            let flags = D3DCREATE_HARDWARE_VERTEXPROCESSING | D3DCREATE_FPU_PRESERVE;
            d3d.CreateDeviceEx(0, D3DDEVTYPE_HAL, hwnd, flags as u32, &mut pp, std::ptr::null_mut(), &mut dev)?;
            let dev = dev.unwrap();
            let el = |offset, ty: D3DDECLTYPE, usage: D3DDECLUSAGE| D3DVERTEXELEMENT9 {
                Offset: offset,
                Type: ty.0 as u8,
                Usage: usage.0 as u8,
                ..Default::default()
            };
            let decl = dev.CreateVertexDeclaration(
                [
                    el(0, D3DDECLTYPE_FLOAT3, D3DDECLUSAGE_POSITION),
                    el(12, D3DDECLTYPE_D3DCOLOR, D3DDECLUSAGE_COLOR),
                    el(16, D3DDECLTYPE_FLOAT4, D3DDECLUSAGE_TEXCOORD),
                    D3DVERTEXELEMENT9 { Stream: 0xFF, Type: D3DDECLTYPE_UNUSED.0 as u8, ..Default::default() },
                ]
                .as_ptr(),
            )?;
            let mut indices = vec![];
            for j in 0..grid() as u16 {
                for i in 0..grid() as u16 {
                    let (a, row) = (j * (grid() as u16 + 1) + i, grid() as u16 + 1);
                    indices.extend([a, a + 1, a + row, a + 1, a + row + 1, a + row]);
                }
            }
            let mut r = Renderer {
                vs: dev.CreateVertexShader(code[0].as_ptr())?,
                ps_color: dev.CreatePixelShader(code[1].as_ptr())?,
                ps_tex: dev.CreatePixelShader(code[2].as_ptr())?,
                ps_texalpha: dev.CreatePixelShader(code[3].as_ptr())?,
                ps_blur: [
                    dev.CreatePixelShader(blur[0].code.as_ptr())?,
                    dev.CreatePixelShader(blur[1].code.as_ptr())?,
                ],
                blur_consts: blur.map(|b| b.consts),
                decl,
                dev,
                _d3d: d3d,
                pp,
                w,
                h,
                canvas: vec![],
                blur: vec![],
                textures: HashMap::new(),
                indices,
                fresh: true,
                memory: None,
            };
            for (name, size, depth, zoom) in NOISE {
                let px = make_noise(size, depth, zoom);
                r.add_texture(name, size, size, depth, &px)?;
            }
            r.create_targets()?;
            Ok(r)
        }
    }

    fn target(&self, w: u32, h: u32) -> Result<Target> {
        let mut tex = None;
        unsafe {
            let usage = D3DUSAGE_RENDERTARGET as u32;
            self.dev.CreateTexture(w, h, 1, usage, D3DFMT_X8R8G8B8, D3DPOOL_DEFAULT, &mut tex, std::ptr::null_mut())?;
            let tex: IDirect3DTexture9 = tex.unwrap();
            let surf = tex.GetSurfaceLevel(0)?;
            Ok(Target { tex, surf, w, h })
        }
    }

    fn create_targets(&mut self) -> Result<()> {
        self.canvas = vec![self.target(self.w, self.h)?, self.target(self.w, self.h)?];
        self.blur.clear();
        let (mut w, mut h) = (self.w, self.h);
        for i in 0..6 {
            if i % 2 == 0 || i < 2 {
                (w, h) = ((w / 2).max(16), (h / 2).max(16));
            }
            self.blur.push(self.target((w + 3) / 16 * 16, (h + 3) / 4 * 4)?);
        }
        self.fresh = true;
        let d = &self.dev;
        unsafe {
            d.SetVertexShader(&self.vs)?;
            d.SetVertexDeclaration(&self.decl)?;
            d.SetRenderState(D3DRS_ZENABLE, 0)?;
            d.SetRenderState(D3DRS_CULLMODE, D3DCULL_NONE.0 as u32)
        }
    }

    pub fn resize(&mut self, w: u32, h: u32) -> Result<()> {
        // Some presets only transform the existing image, so carry it over.
        let old = self.canvas.swap_remove(0);
        self.canvas.clear();
        self.blur.clear();
        self.memory = None;
        (self.w, self.h) = (w, h);
        (self.pp.BackBufferWidth, self.pp.BackBufferHeight) = (w, h);
        unsafe {
            for i in 0..16 {
                self.dev.SetTexture(i, None)?;
            }
            self.dev.ResetEx(&mut self.pp, std::ptr::null_mut())?;
            self.create_targets()?;
            let null = std::ptr::null();
            self.dev.StretchRect(&old.surf, null, &self.canvas[0].surf, null, D3DTEXF_LINEAR)?;
        }
        self.fresh = false;
        Ok(())
    }

    fn add_texture(&mut self, name: &str, w: u32, h: u32, depth: u32, px: &[u32]) -> Result<()> {
        let null = std::ptr::null_mut();
        let fmt = D3DFMT_A8R8G8B8;
        let base: IDirect3DBaseTexture9 = unsafe {
            if depth > 1 {
                let make = |pool| {
                    let mut t = None;
                    self.dev.CreateVolumeTexture(w, h, depth, 1, 0, fmt, pool, &mut t, null)?;
                    Ok::<_, windows::core::Error>(t.unwrap())
                };
                let (tmp, tex) = (make(D3DPOOL_SYSTEMMEM)?, make(D3DPOOL_DEFAULT)?);
                let mut l = D3DLOCKED_BOX::default();
                tmp.LockBox(0, &mut l, std::ptr::null(), 0)?;
                for (y, row) in px.chunks_exact(w as usize).enumerate() {
                    let (y, z) = (y % h as usize, y / h as usize);
                    let dst = (l.pBits as *mut u8).add(z * l.SlicePitch as usize + y * l.RowPitch as usize);
                    std::ptr::copy_nonoverlapping(row.as_ptr() as *const u8, dst, row.len() * 4);
                }
                tmp.UnlockBox(0)?;
                self.dev.UpdateTexture(&tmp, &tex)?;
                tex.cast()?
            } else {
                let make = |pool, levels, usage| {
                    let mut t = None;
                    self.dev.CreateTexture(w, h, levels, usage, fmt, pool, &mut t, null)?;
                    Ok::<_, windows::core::Error>(t.unwrap())
                };
                let tmp = make(D3DPOOL_SYSTEMMEM, 1, 0)?;
                let tex = make(D3DPOOL_DEFAULT, 0, D3DUSAGE_AUTOGENMIPMAP as u32)?;
                let mut l = D3DLOCKED_RECT::default();
                tmp.LockRect(0, &mut l, std::ptr::null(), 0)?;
                for (y, row) in px.chunks_exact(w as usize).enumerate() {
                    let dst = (l.pBits as *mut u8).add(y * l.Pitch as usize);
                    std::ptr::copy_nonoverlapping(row.as_ptr() as *const u8, dst, row.len() * 4);
                }
                tmp.UnlockRect(0)?;
                self.dev.UpdateTexture(&tmp, &tex)?;
                tex.cast()?
            }
        };
        self.textures.insert(name.to_string(), (base, w, h));
        Ok(())
    }

    pub fn add_images(&mut self, images: Vec<(String, Image)>) -> Result<()> {
        images.iter().try_for_each(|(name, i)| self.add_texture(name, i.w, i.h, 1, &i.bgra))
    }

    pub fn upload(&self, scene: Scene) -> Result<GpuScene> {
        let make = |s: &Shader| unsafe { self.dev.CreatePixelShader(s.c.code.as_ptr()) };
        let ps = scene.presets.iter().map(|p| Ok([make(&p.warp)?, make(&p.comp)?])).collect::<Result<_>>()?;
        let aspect = Frame { time: 0.0, fps: 0.0, frame: 0.0, progress: 0.0, w: self.w, h: self.h }.aspect();
        let mask = scene
            .double
            .as_ref()
            .map(|d| (Pattern::new(&d.pattern, d.rand, d.reverse, aspect), d.progress));
        Ok(GpuScene { scene, ps, mask })
    }

    /// Replaces a playing scene's composite shaders with those of an edited version.
    pub fn swap_comp(&self, g: &mut GpuScene, new: Scene) -> Result<()> {
        for ((p, ps), new) in g.scene.presets.iter_mut().zip(&mut g.ps).zip(new.presets) {
            ps[1] = unsafe { self.dev.CreatePixelShader(new.comp.c.code.as_ptr()) }?;
            p.comp = new.comp;
        }
        Ok(())
    }

    // ---- drawing helpers ----

    fn blend(&self, modes: Option<(D3DBLEND, D3DBLEND)>) -> Result<()> {
        unsafe {
            self.dev.SetRenderState(D3DRS_ALPHABLENDENABLE, modes.is_some() as u32)?;
            if let Some((src, dst)) = modes {
                self.dev.SetRenderState(D3DRS_SRCBLEND, src.0 as u32)?;
                self.dev.SetRenderState(D3DRS_DESTBLEND, dst.0 as u32)?;
            }
        }
        Ok(())
    }

    fn blend_alpha(&self, additive: bool) -> Result<()> {
        self.blend(Some((D3DBLEND_SRCALPHA, if additive { D3DBLEND_ONE } else { D3DBLEND_INVSRCALPHA })))
    }

    fn sampler(&self, reg: u32, linear: bool, wrap: bool) -> Result<()> {
        let filter = if linear { D3DTEXF_LINEAR } else { D3DTEXF_POINT }.0 as u32;
        let address = if wrap { D3DTADDRESS_WRAP } else { D3DTADDRESS_CLAMP }.0 as u32;
        unsafe {
            for k in [D3DSAMP_MINFILTER, D3DSAMP_MAGFILTER, D3DSAMP_MIPFILTER] {
                self.dev.SetSamplerState(reg, k, filter)?;
            }
            for k in [D3DSAMP_ADDRESSU, D3DSAMP_ADDRESSV, D3DSAMP_ADDRESSW] {
                self.dev.SetSamplerState(reg, k, address)?;
            }
        }
        Ok(())
    }

    fn draw(&self, kind: D3DPRIMITIVETYPE, v: &[Vert]) -> Result<()> {
        let n = v.len() as u32;
        let prims = match kind {
            D3DPT_POINTLIST => n,
            D3DPT_LINELIST => n / 2,
            D3DPT_LINESTRIP => n.saturating_sub(1),
            D3DPT_TRIANGLELIST => n / 3,
            _ => n.saturating_sub(2),
        };
        if prims == 0 {
            return Ok(());
        }
        unsafe { self.dev.DrawPrimitiveUP(kind, prims, v.as_ptr() as *const c_void, size_of::<Vert>() as u32) }
    }

    /// Lines or points, optionally thickened by redrawing with one-pixel offsets.
    fn draw_path(&self, mut v: Vec<Vert>, dots: bool, thick: bool) -> Result<()> {
        let kind = if dots { D3DPT_POINTLIST } else { D3DPT_LINESTRIP };
        let (px, py) = (2.0 / self.w as f32, 2.0 / self.h as f32);
        self.draw(kind, &v)?;
        if thick {
            for (dx, dy) in [(px, 0.0), (0.0, -py), (-px, 0.0)] {
                for p in &mut v {
                    p.pos[0] += dx;
                    p.pos[1] += dy;
                }
                self.draw(kind, &v)?;
            }
        }
        Ok(())
    }

    fn mesh(&self, v: &[Vert]) -> Result<()> {
        unsafe {
            self.dev.DrawIndexedPrimitiveUP(
                D3DPT_TRIANGLELIST,
                0,
                v.len() as u32,
                self.indices.len() as u32 / 3,
                self.indices.as_ptr() as *const c_void,
                D3DFMT_INDEX16,
                v.as_ptr() as *const c_void,
                size_of::<Vert>() as u32,
            )
        }
    }

    /// Binds a preset shader with its textures and constants.
    fn use_shader(&self, s: &Shader, ps: &IDirect3DPixelShader9, uni: &Uniforms) -> Result<()> {
        let d = &self.dev;
        unsafe {
            d.SetPixelShader(ps)?;
            for k in &s.samplers {
                match &k.tex {
                    Tex::Main => d.SetTexture(k.reg, &self.canvas[0].tex)?,
                    Tex::Blur(n) => d.SetTexture(k.reg, &self.blur[n * 2 - 1].tex)?,
                    Tex::Named(n) => d.SetTexture(k.reg, self.textures.get(n).map(|t| &t.0))?,
                }
                self.sampler(k.reg, k.linear, k.wrap)?;
            }
            for c in &s.c.consts {
                if let Some(v) = s.sizes.get(&c.name) {
                    d.SetPixelShaderConstantF(c.reg, v.as_ptr(), 1)?;
                } else if let Some(v) = uni.get(&c.name) {
                    d.SetPixelShaderConstantF(c.reg, v.as_ptr(), c.count.min(3))?;
                } else if let Some(v) = &c.default {
                    d.SetPixelShaderConstantF(c.reg, v.as_ptr(), c.count)?;
                } else {
                    let zero = vec![0.0f32; c.count as usize * 4];
                    d.SetPixelShaderConstantF(c.reg, zero.as_ptr(), c.count)?;
                }
            }
        }
        Ok(())
    }

    // ---- frame ----

    /// Renders one frame to the back buffer. `scenes` holds the current scene, preceded by the
    /// outgoing one while `transition` (pattern, progress) runs.
    pub fn render(&mut self, scenes: &mut [GpuScene], transition: Option<(&Pattern, f32)>, f: &Frame, s: &Sound) -> Result<()> {
        let trans = |v: usize| transition.map_or(1.0, |(p, t)| p.at(v, t));
        let masks = |g: &GpuScene, v: usize| g.mask.as_ref().map(|(p, t)| p.at(v, *t));
        let per_vertex: Vec<Vec<f32>> = (0..verts())
            .map(|v| match &*scenes {
                [old, new] => layer_alphas(Some(masks(old, v)), masks(new, v), trans(v)),
                [new, ..] => layer_alphas(None, masks(new, v), 1.0),
                [] => vec![],
            })
            .collect();
        let fade = transition.map_or(1.0, |t| t.1);
        let scene_count = scenes.len();
        let rand_frame = std::array::from_fn(|_| frand());
        let mut layers: Vec<Layer> = vec![];
        let mut sprites: Vec<(&mut Sprite, f32)> = vec![];
        for (i, g) in scenes.iter_mut().enumerate() {
            let scene_weight = if scene_count == 2 && i == 0 { 1.0 - fade } else { fade };
            let weights = g.weights();
            sprites.extend(g.scene.sprites.iter_mut().map(|s| (s, scene_weight)));
            for ((p, ps), w) in g.scene.presets.iter_mut().zip(&g.ps).zip(weights) {
                p.run_frame(f, s);
                let uv = warp_mesh(p, f);
                let uni = self.uniforms(p, f, s, rand_frame);
                let alpha = per_vertex.iter().map(|a| a[layers.len()]).collect();
                layers.push(Layer { p, ps, alpha, weight: scene_weight * w, uv, uni });
            }
        }
        if layers.is_empty() {
            return Ok(());
        }
        let (ranges, edge) = blur_ranges(&layers);
        layers.iter_mut().for_each(|l| l.uni.blur = ranges);

        let d = &self.dev;
        unsafe {
            d.BeginScene()?;
            d.SetRenderTarget(0, &self.canvas[0].surf)?;
            if self.fresh {
                // White, not black: feedback-only presets need something bright to feed on.
                d.Clear(0, std::ptr::null(), D3DCLEAR_TARGET as u32, !0, 1.0, 0)?;
            }
            for l in &layers {
                self.motion_vectors(l)?;
            }

            d.SetRenderTarget(0, &self.canvas[1].surf)?;
            for (i, l) in layers.iter().enumerate() {
                self.use_shader(&l.p.warp, &l.ps[0], &l.uni)?;
                self.layer_mesh(l, i, |_, _| [1.0; 3], |v, x, y| [l.uv[v][0], l.uv[v][1], x, y])?;
            }
            self.blur_passes(&layers, ranges, edge)?;

            d.SetRenderTarget(0, &self.canvas[1].surf)?;
            let common = f.common(s);
            for l in &mut layers {
                self.shapes(l, &common, f)?;
                self.custom_waves(l, &common, f, s)?;
                self.main_wave(l, f, s)?;
                self.borders(l, f)?;
            }

            let back = d.GetBackBuffer(0, 0, D3DBACKBUFFER_TYPE_MONO)?;
            d.SetRenderTarget(0, &back)?;
            for (i, l) in layers.iter().enumerate() {
                let hue = hue_corners(f.time as f32, l.p.rand);
                self.use_shader(&l.p.comp, &l.ps[1], &l.uni)?;
                let shade = |x: f32, y: f32| {
                    let k = [x * y, (1.0 - x) * y, x * (1.0 - y), (1.0 - x) * (1.0 - y)];
                    std::array::from_fn(|c| (0..4).map(|i| hue[i][c] * k[i]).sum())
                };
                self.layer_mesh(l, i, shade, |_, x, y| [x, y, x, y])?;
            }
            for (sp, weight) in sprites {
                self.sprite(sp, weight, f, s, &back)?;
            }
            self.blend(None)?;
            d.EndScene()?;
        }
        self.canvas.swap(0, 1);
        self.fresh = false;
        Ok(())
    }

    fn uniforms(&self, p: &Preset, f: &Frame, s: &Sound, rand_frame: [f32; 4]) -> Uniforms {
        let g = |n: &str| p.get(n);
        let on = |n: &str| (g(n) != 0.0) as u8 as f32;
        let orient = (g("echo_orient") as i32).rem_euclid(4);
        Uniforms {
            aspect: f.aspect(),
            time: f.time,
            since: f.time - p.start,
            fps: f.fps as f32,
            frame: f.frame as f32,
            progress: f.progress as f32,
            imm: s.imm_rel,
            att: s.avg_rel,
            blur: [(0.0, 1.0); 3],
            w: self.w as f32,
            h: self.h as f32,
            rand_frame,
            rand_preset: p.rand,
            rots: p.rots,
            q: p.q().map(|v| v as f32),
            md: [
                [g("decay"), g("gamma").clamp(0.0, 8.0), g("echo_alpha"), g("echo_zoom").clamp(0.001, 1000.0)],
                [
                    if orient % 2 == 1 { -1.0 } else { 1.0 },
                    if orient >= 2 { -1.0 } else { 1.0 },
                    p.fshader,
                    0.0,
                ],
                [on("brighten"), on("darken"), on("solarize"), on("invert")],
            ],
        }
    }

    /// Full-screen mesh, faded per vertex by the layer's blend mask.
    fn layer_mesh(
        &self,
        l: &Layer,
        index: usize,
        color: impl Fn(f32, f32) -> [f32; 3],
        uv: impl Fn(usize, f32, f32) -> [f32; 4],
    ) -> Result<()> {
        if index == 0 { self.blend(None)? } else { self.blend_alpha(false)? }
        // Direct3D 9 samples at texel corners; shift to centres.
        let (hx, hy) = (0.5 / self.w as f32, 0.5 / self.h as f32);
        let mut v = Vec::with_capacity(verts());
        for j in 0..=grid() {
            for i in 0..=grid() {
                let (x, y) = (i as f32 / grid() as f32, j as f32 / grid() as f32);
                let n = v.len();
                let [r, g, b] = color(x, 1.0 - y);
                let t = uv(n, x, 1.0 - y);
                v.push(Vert {
                    pos: [x * 2.0 - 1.0, y * 2.0 - 1.0, 0.0],
                    color: rgba([r, g, b, l.alpha[self.mask_index(i, j)]]),
                    uv: [t[0] + hx, t[1] + hy, t[2] + hx, t[3] + hy],
                });
            }
        }
        self.mesh(&v)
    }

    /// Masks are stored top row first, meshes bottom row first.
    fn mask_index(&self, i: usize, j: usize) -> usize {
        (grid() - j) * (grid() + 1) + i
    }

    fn motion_vectors(&self, l: &Layer) -> Result<()> {
        let g = |n: &str| l.p.get(n);
        let a = g("mv_a");
        let (mx, my) = (g("mv_x"), g("mv_y"));
        let (nx, ny) = ((mx as i32).min(64), (my as i32).min(48));
        if a < 0.001 || nx <= 0 || ny <= 0 {
            return Ok(());
        }
        let (dx, dy) = ((mx - nx as f32).clamp(0.0, 1.0), (my - ny as f32).clamp(0.0, 1.0));
        let min_len = 1.0 / self.w as f32;
        let color = rgba([g("mv_r"), g("mv_g"), g("mv_b"), a * l.weight]);
        let mut v = vec![];
        for y in 0..ny {
            let fy = (y as f32 + 0.25) / (ny as f32 + dy - 0.75) - g("mv_dy");
            for x in 0..nx {
                let fx = (x as f32 + 0.25) / (nx as f32 + dx - 0.75) + g("mv_dx");
                if !(0.0001..0.9999).contains(&fx) || !(0.0001..0.9999).contains(&fy) {
                    continue;
                }
                let (gx, gy) = (fx * grid() as f32, fy * grid() as f32);
                let (i, j) = (gx as usize, gy as usize);
                let (tx, ty) = (gx.fract(), gy.fract());
                let at = |i: usize, j: usize, c: usize| l.uv[j * (grid() + 1) + i][c];
                let lerp = |c| {
                    (at(i, j, c) * (1.0 - tx) + at(i + 1, j, c) * tx) * (1.0 - ty)
                        + (at(i, j + 1, c) * (1.0 - tx) + at(i + 1, j + 1, c) * tx) * ty
                };
                let mut ex = (lerp(0) - fx) * g("mv_l");
                let mut ey = (1.0 - lerp(1) - fy) * g("mv_l");
                let len = ex.hypot(ey);
                if len <= 1e-8 {
                    (ex, ey) = (min_len, min_len);
                } else if len < min_len {
                    (ex, ey) = (ex * min_len / len, ey * min_len / len);
                }
                v.push(v2(fx * 2.0 - 1.0, fy * 2.0 - 1.0, color));
                v.push(v2((fx + ex) * 2.0 - 1.0, (fy + ey) * 2.0 - 1.0, color));
            }
        }
        self.blend_alpha(false)?;
        unsafe { self.dev.SetPixelShader(&self.ps_color)? };
        self.draw(D3DPT_LINELIST, &v)
    }

    fn blur_passes(&self, layers: &[Layer], ranges: [(f32, f32); 3], edge: f32) -> Result<()> {
        let highest = layers
            .iter()
            .flat_map(|l| [&l.p.warp, &l.p.comp])
            .flat_map(|s| &s.samplers)
            .filter_map(|s| if let Tex::Blur(n) = s.tex { Some(n) } else { None })
            .max()
            .unwrap_or(0);
        const W: [f32; 8] = [4.0, 3.8, 3.5, 2.9, 1.9, 1.2, 0.7, 0.3];
        self.blend(None)?;
        for i in 0..highest * 2 {
            let (src, dst) = (if i == 0 { &self.canvas[0] } else { &self.blur[i - 1] }, &self.blur[i]);
            let (w, h) = (src.w as f32, src.h as f32);
            let mut c: Vec<(&str, [f32; 4])> = vec![("_c0", [w, h, 1.0 / w, 1.0 / h])];
            if i % 2 == 0 {
                let pair: [f32; 4] = std::array::from_fn(|k| W[k * 2] + W[k * 2 + 1]);
                let level = i / 2;
                // Each level re-reads the previous one, which is already scaled to its own range.
                let (lo, hi) = if level == 0 {
                    ranges[0]
                } else {
                    let (plo, phi) = ranges[level - 1];
                    ((ranges[level].0 - plo) / (phi - plo), (ranges[level].1 - plo) / (phi - plo))
                };
                let scale = 1.0 / (hi - lo);
                c.push(("_c1", pair));
                c.push(("_c2", std::array::from_fn(|k| k as f32 * 2.0 + 2.0 * W[k * 2 + 1] / pair[k])));
                c.push(("_c3", [scale, -lo * scale, 0.5 / pair.iter().sum::<f32>(), 0.0]));
            } else {
                let (w1, w2): (f32, f32) = (W[..4].iter().sum(), W[4..].iter().sum());
                let (d1, d2) = (2.0 * (W[2] + W[3]) / w1, 2.0 + 2.0 * (W[6] + W[7]) / w2);
                let e = if i == 1 { edge } else { 0.0 };
                c.push(("_c5", [w1, w2, d1, d2]));
                c.push(("_c6", [0.5 / (w1 + w2), 1.0 - e, e, 5.0]));
            }
            unsafe {
                self.dev.SetRenderTarget(0, &dst.surf)?;
                self.dev.SetPixelShader(&self.ps_blur[i % 2])?;
                self.dev.SetTexture(0, &src.tex)?;
                for (name, v) in &c {
                    if let Some(k) = self.blur_consts[i % 2].iter().find(|k| k.name == *name) {
                        self.dev.SetPixelShaderConstantF(k.reg, v.as_ptr(), 1)?;
                    }
                }
            }
            self.sampler(0, true, false)?;
            let quad = [(-1.0, 1.0), (1.0, 1.0), (-1.0, -1.0), (1.0, -1.0f32)].map(|(x, y)| Vert {
                pos: [x, y, 0.0],
                color: !0,
                uv: [x * 0.5 + 0.5, 0.5 - y * 0.5, 0.0, 0.0],
            });
            self.draw(D3DPT_TRIANGLESTRIP, &quad)?;
        }
        Ok(())
    }

    fn shapes(&self, l: &mut Layer, common: &[f64], f: &Frame) -> Result<()> {
        use std::f32::consts::{FRAC_PI_4, TAU};
        let (_, aspect) = f.aspect();
        let q = l.p.q();
        for sh in &mut l.p.shapes {
            for inst in 0..sh.instances() {
                sh.load(common, &q, inst);
                sh.pf.run(&mut l.p.globals);
                let [x, y, rad, ang, tex_ang, tex_zoom, sides, additive, textured, thick, r, g, b, a, r2, g2, b2, a2, br, bg, bb, ba, _] =
                    sh.read().map(|v| v as f32);
                let sides = (sides as i32).clamp(3, 100);
                let (cx, cy) = (x * 2.0 - 1.0, y * -2.0 + 1.0);
                let mut centre = v2(cx, cy, rgba([r, g, b, a * l.weight]));
                centre.uv = [0.5, 0.5, 0.0, 0.0];
                let edge = rgba([r2, g2, b2, a2 * l.weight]);
                let mut fan = vec![centre];
                for j in 0..=sides {
                    let t = j as f32 / sides as f32 * TAU + FRAC_PI_4;
                    let (s, c) = (t + ang).sin_cos();
                    let mut v = v2(cx + rad * c * aspect, cy + rad * s, edge);
                    let (s, c) = (t + tex_ang).sin_cos();
                    v.uv = [0.5 + 0.5 * c / tex_zoom * aspect, 0.5 + 0.5 * s / tex_zoom, 0.0, 0.0];
                    fan.push(v);
                }
                self.blend_alpha(additive != 0.0)?;
                unsafe {
                    if textured != 0.0 {
                        self.dev.SetPixelShader(&self.ps_tex)?;
                        self.dev.SetTexture(0, &self.canvas[0].tex)?;
                        self.sampler(0, true, true)?;
                    } else {
                        self.dev.SetPixelShader(&self.ps_color)?;
                    }
                }
                self.draw(D3DPT_TRIANGLEFAN, &fan)?;
                if ba > 0.0 {
                    unsafe { self.dev.SetPixelShader(&self.ps_color)? };
                    let color = rgba([br, bg, bb, ba * l.weight]);
                    let line = fan[1..].iter().map(|v| Vert { color, ..*v }).collect();
                    self.draw_path(line, false, thick != 0.0)?;
                }
            }
        }
        Ok(())
    }

    fn point_size(&self, thick: bool) -> Result<()> {
        let size = if self.w >= 1024 { 2.0 } else { 1.0 } + thick as u8 as f32;
        unsafe { self.dev.SetRenderState(D3DRS_POINTSIZE, f32::to_bits(size)) }
    }

    fn custom_waves(&self, l: &mut Layer, common: &[f64], f: &Frame, s: &Sound) -> Result<()> {
        let q = l.p.q();
        for w in &mut l.p.waves {
            let v = custom_wave(w, common, &q, l.p.wave_scale, &mut l.p.globals, f, s, l.weight);
            unsafe { self.dev.SetPixelShader(&self.ps_color)? };
            self.blend_alpha(w.additive)?;
            self.point_size(w.thick)?;
            if w.dots {
                self.draw(D3DPT_POINTLIST, &v)?;
            } else {
                self.draw_path(smooth(&v), false, w.thick)?;
            }
        }
        Ok(())
    }

    fn main_wave(&self, l: &Layer, f: &Frame, s: &Sound) -> Result<()> {
        let g = |n: &str| l.p.get(n);
        let (lines, alpha) = builtin_wave(l.p, f, s);
        if alpha * l.weight < 0.004 {
            return Ok(());
        }
        let mut c = ["wave_r", "wave_g", "wave_b"].map(|n| g(n).clamp(0.0, 1.0));
        let max = c.into_iter().fold(0.0, f32::max);
        if g("wave_brighten") != 0.0 && max > 0.01 {
            c = c.map(|v| v / max);
        }
        let color = rgba([c[0], c[1], c[2], alpha * l.weight]);
        unsafe { self.dev.SetPixelShader(&self.ps_color)? };
        self.blend_alpha(g("wave_additive") != 0.0)?;
        self.point_size(false)?;
        let dots = g("wave_usedots") != 0.0;
        let thick = (dots || g("wave_thick") != 0.0) && self.w >= 512;
        for line in lines {
            let v: Vec<_> = line.iter().map(|p| v2(p[0], -p[1], color)).collect();
            self.draw_path(smooth(&v), dots, thick)?;
        }
        Ok(())
    }

    fn borders(&self, l: &Layer, f: &Frame) -> Result<()> {
        let g = |n: &str| l.p.get(n);
        unsafe { self.dev.SetPixelShader(&self.ps_color)? };
        self.blend_alpha(false)?;
        if g("darken_center") != 0.0 {
            let k = 0.05;
            let mut fan = vec![v2(0.0, 0.0, rgba([0.0, 0.0, 0.0, 3.0 / 32.0 * l.weight]))];
            for (x, y) in [(-1.0, 0.0), (0.0, -1.0), (1.0, 0.0), (0.0, 1.0), (-1.0, 0.0f32)] {
                fan.push(v2(x * k * f.aspect().1, y * k, 0));
            }
            self.draw(D3DPT_TRIANGLEFAN, &fan)?;
        }
        let (ob, ib) = (g("ob_size"), g("ib_size"));
        for (name, outer, inner) in [("ob", 1.0, 1.0 - ob), ("ib", 1.0 - ob, 1.0 - ob - ib)] {
            let [r, gr, b, a] = ["r", "g", "b", "a"].map(|c| g(&format!("{name}_{c}")));
            if a <= 0.001 {
                continue;
            }
            let color = rgba([r, gr, b, a * l.weight]);
            let mut v = vec![];
            for (s, c) in [(0.0, 1.0), (1.0, 0.0), (0.0, -1.0), (-1.0, 0.0f32)] {
                let p = |x: f32, y: f32| v2(x * c - y * s, x * s + y * c, color);
                let (a, b) = (p(outer, -outer), p(outer, outer));
                let (c, d) = (p(inner, inner), p(inner, -inner));
                v.extend([a, b, c, a, c, d]);
            }
            self.draw(D3DPT_TRIANGLELIST, &v)?;
        }
        Ok(())
    }

    fn sprite(&self, sp: &mut Sprite, weight: f32, f: &Frame, s: &Sound, back: &IDirect3DSurface9) -> Result<()> {
        let Some((tex, w, h)) = self.textures.get(&sp.image) else { return Ok(()) };
        let start = *sp.start.get_or_insert((f.time, f.frame));
        let mut common = f.common(s);
        common[0] -= start.0;
        common[2] -= start.1;
        for (name, v) in crate::milkdrop::preset::COMMON.into_iter().zip(common) {
            let i = sp.vm.idx(name);
            sp.vm.vars[i] = v;
        }
        sp.globals.budget = crate::milkdrop::eel::BUDGET;
        if let Some(c) = &sp.code {
            sp.vm.run(c, &mut sp.globals);
        }
        let g = |n: &str| sp.vm.get(n) as f32;
        let (mut sx, mut sy) = (g("sx"), g("sy"));
        let ratio = *h as f32 / *w as f32;
        if ratio < 1.0 { sy *= ratio } else { sx /= ratio }
        let screen = self.w as f32 / self.h as f32;
        let (sin, cos) = (g("rot") + (sp.spin * common[0]) as f32).sin_cos();
        let color = rgba(["r", "g", "b", "a"].map(|c| g(c).clamp(0.0, 1.0) * if c == "a" { weight } else { 1.0 }));
        let quad = [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0f32)].map(|(ux, uy)| {
            let (x, y) = (ux * sx, uy * sy);
            let mut px = x * cos - y * sin + g("x") * 2.0 - 1.0;
            let mut py = x * sin + y * cos + g("y") * 2.0 - 1.0;
            if screen > 1.0 { py *= screen } else { px /= screen }
            let mut v = v2(px, py, color);
            let flip = |n: &str| if g(n) != 0.0 { -1.0 } else { 1.0 };
            v.uv[0] = ux * 0.5 * g("repeatx") * flip("flipx") + 0.5;
            v.uv[1] = uy * 0.5 * g("repeaty") * flip("flipy") + 0.5;
            v
        });
        let (ps, modes) = match g("blendmode") as i32 {
            0 => (&self.ps_tex, Some((D3DBLEND_SRCALPHA, D3DBLEND_INVSRCALPHA))),
            1 => (&self.ps_tex, None),
            2 => (&self.ps_tex, Some((D3DBLEND_SRCALPHA, D3DBLEND_ONE))),
            3 => (&self.ps_tex, Some((D3DBLEND_SRCCOLOR, D3DBLEND_INVSRCCOLOR))),
            _ => (&self.ps_texalpha, Some((D3DBLEND_SRCALPHA, D3DBLEND_INVSRCALPHA))),
        };
        self.blend(modes)?;
        self.sampler(0, true, true)?;
        unsafe {
            self.dev.SetPixelShader(ps)?;
            self.dev.SetTexture(0, tex)?;
            if sp.burn {
                self.dev.SetRenderTarget(0, &self.canvas[1].surf)?;
                self.draw(D3DPT_TRIANGLESTRIP, &quad)?;
                self.dev.SetRenderTarget(0, back)?;
            }
        }
        self.draw(D3DPT_TRIANGLESTRIP, &quad)
    }

    /// Returns whether the picture could be seen; false when, for example, the screen is locked.
    pub fn present(&self) -> Result<bool> {
        let null = std::ptr::null();
        // Called through the vtable because the wrapper drops success codes such as "occluded".
        let present = self.dev.vtable().PresentEx;
        let status = unsafe { present(self.dev.as_raw(), null as _, null as _, HWND::default(), null as _, 0) };
        status.ok()?;
        Ok(status.0 != S_PRESENT_OCCLUDED)
    }

    pub fn is_lost(&self) -> bool {
        unsafe { self.dev.CheckDeviceState(self.pp.hDeviceWindow) }.is_err()
    }

    /// Copies the back buffer to memory.
    pub fn capture(&mut self) -> Result<ColorImage> {
        unsafe {
            let back = self.dev.GetBackBuffer(0, 0, D3DBACKBUFFER_TYPE_MONO)?;
            if self.memory.is_none() {
                let (pool, null) = (D3DPOOL_SYSTEMMEM, std::ptr::null_mut());
                self.dev.CreateOffscreenPlainSurface(self.w, self.h, D3DFMT_X8R8G8B8, pool, &mut self.memory, null)?;
            }
            let mem = self.memory.as_ref().unwrap();
            self.dev.GetRenderTargetData(&back, mem)?;
            let mut l = D3DLOCKED_RECT::default();
            mem.LockRect(&mut l, std::ptr::null(), D3DLOCK_READONLY as u32)?;
            let size = [self.w as usize, self.h as usize];
            let mut pixels = Vec::with_capacity(size[0] * size[1]);
            for y in 0..size[1] {
                let row = (l.pBits as *const u8).add(y * l.Pitch as usize) as *const [u8; 4];
                let row = std::slice::from_raw_parts(row, size[0]);
                pixels.extend(row.iter().map(|[b, g, r, _]| Color32::from_rgb(*r, *g, *b)));
            }
            mem.UnlockRect()?;
            Ok(ColorImage::new(size, pixels))
        }
    }
}

/// Slowly drifting pastel for each screen corner.
fn hue_corners(time: f32, r: [f32; 4]) -> [[f32; 3]; 4] {
    std::array::from_fn(|i| {
        let (t, i) = (time * 30.0, i as f32);
        let c = [
            0.6 + 0.3 * (t * 0.0143 + 3.0 + i * 21.0 + r[3]).sin(),
            0.6 + 0.3 * (t * 0.0107 + 1.0 + i * 13.0 + r[1]).sin(),
            0.6 + 0.3 * (t * 0.0129 + 6.0 + i * 9.0 + r[2]).sin(),
        ];
        let max = c[0].max(c[1]).max(c[2]);
        c.map(|v| 0.5 + 0.5 * v / max)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Paints layers bottom to top and returns each one's final share.
    fn shares(a: &[f32]) -> Vec<f32> {
        (0..a.len()).map(|i| a[i] * a[i + 1..].iter().map(|x| 1.0 - x).product::<f32>()).collect()
    }

    #[test]
    fn layers_mix_two_double_scenes() {
        let got = shares(&layer_alphas(Some(Some(0.25)), Some(0.6), 0.5));
        for (g, w) in got.iter().zip([0.375, 0.125, 0.2, 0.3]) {
            assert!((g - w).abs() < 1e-6, "{got:?}");
        }
        assert_eq!(shares(&layer_alphas(None, Some(1.0), 1.0)), [0.0, 1.0]);
        assert_eq!(shares(&layer_alphas(Some(None), None, 0.0)), [1.0, 0.0]);
    }

    #[test]
    fn rotation_is_orthonormal_with_offset() {
        let m = rotation([0.4, 1.1, 2.0], [0.0; 3]);
        for a in 0..3 {
            for b in 0..3 {
                let dot: f32 = (0..3).map(|k| m[a * 4 + k] * m[b * 4 + k]).sum();
                assert!((dot - (a == b) as u8 as f32).abs() < 1e-5);
            }
        }
        assert_eq!(rotation([0.0; 3], [1.0, 2.0, 3.0])[3], 1.0);
    }
}
