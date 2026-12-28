//! `.milk` / `.milk2` loading. Runs on the loader thread: everything here is plain data.

use crate::milkdrop::audio::Sound;
use crate::milkdrop::eel::{Code, Globals, Vm};
use crate::milkdrop::frand;
use crate::milkdrop::shader::{Compiled, Kind, compile_preset};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub const NUM_Q: usize = 64;
pub const MAX_CUSTOM: usize = 16;

/// (equation variable, file key, default)
const PARAMS: [(&str, &str, f64); 56] = [
    ("zoom", "zoom", 1.0),
    ("zoomexp", "fzoomexponent", 1.0),
    ("rot", "rot", 0.0),
    ("warp", "warp", 1.0),
    ("cx", "cx", 0.5),
    ("cy", "cy", 0.5),
    ("dx", "dx", 0.0),
    ("dy", "dy", 0.0),
    ("sx", "sx", 1.0),
    ("sy", "sy", 1.0),
    ("decay", "fdecay", 0.98),
    ("wave_a", "fwavealpha", 0.8),
    ("wave_r", "wave_r", 1.0),
    ("wave_g", "wave_g", 1.0),
    ("wave_b", "wave_b", 1.0),
    ("wave_x", "wave_x", 0.5),
    ("wave_y", "wave_y", 0.5),
    ("wave_mystery", "fwaveparam", 0.0),
    ("wave_mode", "nwavemode", 0.0),
    ("wave_usedots", "bwavedots", 0.0),
    ("wave_thick", "bwavethick", 0.0),
    ("wave_additive", "badditivewaves", 0.0),
    ("wave_brighten", "bmaximizewavecolor", 1.0),
    ("ob_size", "ob_size", 0.01),
    ("ob_r", "ob_r", 0.0),
    ("ob_g", "ob_g", 0.0),
    ("ob_b", "ob_b", 0.0),
    ("ob_a", "ob_a", 0.0),
    ("ib_size", "ib_size", 0.01),
    ("ib_r", "ib_r", 0.25),
    ("ib_g", "ib_g", 0.25),
    ("ib_b", "ib_b", 0.25),
    ("ib_a", "ib_a", 0.0),
    ("mv_x", "nmotionvectorsx", 12.0),
    ("mv_y", "nmotionvectorsy", 9.0),
    ("mv_dx", "mv_dx", 0.0),
    ("mv_dy", "mv_dy", 0.0),
    ("mv_l", "mv_l", 0.9),
    ("mv_r", "mv_r", 1.0),
    ("mv_g", "mv_g", 1.0),
    ("mv_b", "mv_b", 1.0),
    ("echo_zoom", "fvideoechozoom", 2.0),
    ("echo_alpha", "fvideoechoalpha", 0.0),
    ("echo_orient", "nvideoechoorientation", 0.0),
    ("darken_center", "bdarkencenter", 0.0),
    ("gamma", "fgammaadj", 2.0),
    ("wrap", "btexwrap", 1.0),
    ("invert", "binvert", 0.0),
    ("brighten", "bbrighten", 0.0),
    ("darken", "bdarken", 0.0),
    ("solarize", "bsolarize", 0.0),
    ("blur1_min", "b1n", 0.0),
    ("blur2_min", "b2n", 0.0),
    ("blur3_min", "b3n", 0.0),
    ("blur1_max", "b1x", 1.0),
    ("blur2_max", "b2x", 1.0),
];

pub const COMMON: [&str; 10] =
    ["time", "fps", "frame", "progress", "bass", "mid", "treb", "bass_att", "mid_att", "treb_att"];
const SCREEN: [&str; 6] = ["meshx", "meshy", "pixelsx", "pixelsy", "aspectx", "aspecty"];
pub const MOTION: [&str; 10] = ["zoom", "zoomexp", "rot", "warp", "cx", "cy", "dx", "dy", "sx", "sy"];
/// Shape variables, in the order `Shape::read` returns them.
const SHAPE: [(&str, &str, f64); 23] = [
    ("x", "x", 0.5),
    ("y", "y", 0.5),
    ("rad", "rad", 0.1),
    ("ang", "ang", 0.0),
    ("tex_ang", "tex_ang", 0.0),
    ("tex_zoom", "tex_zoom", 1.0),
    ("sides", "sides", 4.0),
    ("additive", "additive", 0.0),
    ("textured", "textured", 0.0),
    ("thick", "thickoutline", 0.0),
    ("r", "r", 1.0),
    ("g", "g", 0.0),
    ("b", "b", 0.0),
    ("a", "a", 1.0),
    ("r2", "r2", 0.0),
    ("g2", "g2", 1.0),
    ("b2", "b2", 0.0),
    ("a2", "a2", 0.0),
    ("border_r", "border_r", 1.0),
    ("border_g", "border_g", 1.0),
    ("border_b", "border_b", 1.0),
    ("border_a", "border_a", 0.1),
    ("num_inst", "num_inst", 1.0),
];

/// Per-frame values every equation block can see.
#[derive(Clone, Copy)]
pub struct Frame {
    pub time: f64,
    pub fps: f64,
    pub frame: f64,
    pub progress: f64,
    pub w: u32,
    pub h: u32,
}

impl Frame {
    /// Aspect multipliers: the shorter screen axis is below 1.
    pub fn aspect(&self) -> (f32, f32) {
        let (w, h) = (self.w as f32, self.h as f32);
        ((w / h).min(1.0), (h / w).min(1.0))
    }
    pub fn common(&self, s: &Sound) -> [f64; 10] {
        let [b, m, t] = s.imm_rel.map(f64::from);
        let [ba, ma, ta] = s.avg_rel.map(f64::from);
        [self.time, self.fps, self.frame, self.progress, b, m, t, ba, ma, ta]
    }
    fn screen(&self) -> [f64; 6] {
        let (ax, ay) = self.aspect();
        let g = crate::milkdrop::render::grid() as f64;
        [g, g, self.w as f64, self.h as f64, 1.0 / ax as f64, 1.0 / ay as f64]
    }
}

fn put(vm: &mut Vm, idx: &[usize], vals: &[f64]) {
    for (&i, &v) in idx.iter().zip(vals) {
        vm.vars[i] = v;
    }
}

/// A variable scope plus the slots the host reads and writes.
pub struct Scope {
    pub vm: Vm,
    pub common: [usize; 10],
    pub q: [usize; NUM_Q],
    pub t: [usize; 8],
    pub code: Option<Code>,
}

impl Scope {
    fn new() -> Self {
        let mut vm = Vm::default();
        let common = vm.indices(COMMON);
        let q = std::array::from_fn(|i| vm.idx(&format!("q{}", i + 1)));
        let t = std::array::from_fn(|i| vm.idx(&format!("t{}", i + 1)));
        Scope { vm, common, q, t, code: None }
    }
    pub fn set(&mut self, common: &[f64], q: &[f64], t: &[f64]) {
        put(&mut self.vm, &self.common, common);
        put(&mut self.vm, &self.q, q);
        put(&mut self.vm, &self.t, t);
    }
    pub fn run(&mut self, g: &mut Globals) {
        if let Some(c) = &self.code {
            self.vm.run(c, g);
        }
    }
    fn compile(&mut self, src: &str, what: &str, log: &mut Vec<String>) -> Option<Code> {
        if src.trim().is_empty() {
            return None;
        }
        self.vm.compile(src).map_err(|e| log.push(format!("{what}: {e}"))).ok()
    }
}

pub struct Wave {
    pub pf: Scope,
    pub pp: Scope,
    pub t_init: [f64; 8],
    /// r g b a samples: per-frame slots and their file values
    pub base_idx: [usize; 5],
    pub base: [f64; 5],
    /// sample value1 value2 x y r g b a
    pub pt: [usize; 9],
    pub sep: i32,
    pub scaling: f32,
    pub smoothing: f32,
    pub spectrum: bool,
    pub dots: bool,
    pub thick: bool,
    pub additive: bool,
}

pub struct Shape {
    pub pf: Scope,
    pub t_init: [f64; 8],
    idx: [usize; 23],
    base: [f64; 23],
    instance: usize,
}

impl Shape {
    pub fn instances(&self) -> usize {
        self.base[22].clamp(0.0, 1024.0) as usize
    }
    pub fn load(&mut self, common: &[f64], q: &[f64], instance: usize) {
        self.pf.set(common, q, &self.t_init);
        put(&mut self.pf.vm, &self.idx, &self.base);
        self.pf.vm.vars[self.instance] = instance as f64;
    }
    pub fn read(&self) -> [f64; 23] {
        self.pf.vm.read(&self.idx)
    }
}

#[derive(Clone, PartialEq)]
pub enum Tex {
    Main,
    Blur(usize),
    Named(String),
}

#[derive(Clone)]
pub struct Sampler {
    pub reg: u32,
    pub tex: Tex,
    pub wrap: bool,
    pub linear: bool,
}

pub struct Shader {
    pub c: Compiled,
    pub samplers: Vec<Sampler>,
    /// Fixed values for `texsize_*` constants, by constant name.
    pub sizes: HashMap<String, [f32; 4]>,
}

pub struct Sprite {
    pub vm: Vm,
    pub code: Option<Code>,
    pub globals: Globals,
    pub image: String,
    pub burn: bool,
    pub spin: f64,
    pub start: Option<(f64, f64)>,
}

pub struct Preset {
    pub pf: Scope,
    pub pv: Scope,
    base: Vec<(usize, f64)>,
    screen: [[usize; 6]; 2],
    monitor: usize,
    monitor_val: f64,
    q_init: [f64; NUM_Q],
    /// x y rad ang
    pub pv_pos: [usize; 4],
    pub pf_motion: [usize; 10],
    pub pv_motion: [usize; 10],
    pub globals: Globals,
    pub waves: Vec<Wave>,
    pub shapes: Vec<Shape>,
    pub warp: Shader,
    pub comp: Shader,
    pub warp_speed: f32,
    pub warp_scale: f32,
    pub wave_scale: f32,
    pub wave_smoothing: f32,
    /// (start, end) when wave alpha follows the volume
    pub wave_vol: Option<(f32, f32)>,
    pub fshader: f32,
    pub rand: [f32; 4],
    /// base angles, speeds and translation of the `rot_*` matrices
    pub rots: [[[f32; 3]; 3]; 20],
    pub start: f64,
}

/// What a file turns into: one preset, or two sharing the canvas.
pub struct Scene {
    pub name: String,
    pub presets: Vec<Preset>,
    pub double: Option<Double>,
    pub sprites: Vec<Sprite>,
    pub log: Vec<String>,
}

pub struct Double {
    pub pattern: String,
    pub progress: f32,
    pub reverse: bool,
    pub rand: [f32; 5],
}

pub struct Image {
    pub w: u32,
    pub h: u32,
    pub bgra: Vec<u32>,
}

/// Loads presets and the textures they refer to. Owned by the loader thread.
pub struct Loader {
    dir: PathBuf,
    include: String,
    sizes: HashMap<String, (u32, u32, u32)>,
    files: Vec<String>,
    /// Images decoded since the last `take_images`.
    images: Vec<(String, Image)>,
    /// Random textures chosen for the last file, by shader number and slot, so that an edited
    /// version of it keeps them.
    picks: HashMap<(usize, String), String>,
    shaders: usize,
}

pub type Kv = HashMap<String, String>;

/// What a value is when the file does not mention it.
pub fn default(key: &str) -> f64 {
    let key = key.to_ascii_lowercase();
    match key.as_str() {
        "fwavescale" => 1.0,
        "fwavesmoothing" | "fmodwavealphastart" => 0.75,
        "fmodwavealphaend" => 0.95,
        _ => PARAMS.iter().find(|p| p.1 == key).map_or(0.0, |p| p.2),
    }
}

pub fn read(path: &Path) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))
}

pub fn parse_kv(text: &str) -> Kv {
    let mut kv = Kv::new();
    for line in text.lines() {
        if let Some((k, v)) = line.split_once('=') {
            kv.entry(k.trim().to_ascii_lowercase()).or_insert_with(|| v.to_string());
        }
    }
    kv
}

/// Leading number of the value, like atof.
pub fn num(kv: &Kv, key: &str, default: f64) -> f64 {
    let Some(s) = kv.get(key) else { return default };
    let s = s.trim();
    (1..=s.len())
        .rev()
        .filter(|&n| s.is_char_boundary(n))
        .find_map(|n| s[..n].parse::<f64>().ok().filter(|v| v.is_finite()))
        .unwrap_or(0.0)
}

pub fn lines<'a>(kv: &'a Kv, prefix: &'a str) -> impl Iterator<Item = &'a str> {
    (1..).map_while(move |n| kv.get(&format!("{prefix}{n}"))).map(|l| l.strip_prefix('`').unwrap_or(l))
}

/// Which shader versions a preset uses: (warp, comp). 0 means none of its own.
pub fn versions(kv: &Kv) -> (f64, f64) {
    match num(kv, "milkdrop_preset_version", 100.0) as i32 {
        ..200 => (0.0, 0.0),
        200 => (num(kv, "psversion", 2.0), num(kv, "psversion", 2.0)),
        _ => (num(kv, "psversion_warp", 2.0), num(kv, "psversion_comp", 2.0)),
    }
}

/// Equation lines are joined with nothing between them, so a statement may span lines.
fn equations(kv: &Kv, prefix: &str) -> String {
    lines(kv, prefix)
        .map(|l| {
            let end = [l.find("//"), l.find("\\\\")].into_iter().flatten().min();
            &l[..end.unwrap_or(l.len())]
        })
        .collect()
}

pub fn section<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let (_, rest) = text.split_once(&format!("[{name}_BEGIN]"))?;
    Some(rest.split_once(&format!("[{name}_END]")).map_or(rest, |x| x.0))
}

impl Loader {
    pub fn new(dir: PathBuf) -> Result<Self, String> {
        let path = dir.join("data/include.fx");
        let include =
            std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let files = std::fs::read_dir(dir.join("textures"))
            .map(|d| d.flatten().map(|f| f.file_name().to_string_lossy().into_owned()).collect())
            .unwrap_or_default();
        let mut sizes = HashMap::new();
        for (name, size, depth, _) in crate::milkdrop::render::NOISE {
            sizes.insert(name.to_string(), (size, size, depth));
        }
        Ok(Loader { dir, include, sizes, files, images: vec![], picks: HashMap::new(), shaders: 0 })
    }

    pub fn take_images(&mut self) -> Vec<(String, Image)> {
        std::mem::take(&mut self.images)
    }


    pub fn new_picks(&mut self) {
        self.picks.clear();
    }

    pub fn parse(&mut self, path: &Path, bytes: &[u8], f: &Frame, s: &Sound) -> Scene {
        self.shaders = 0;
        let mut text = String::from_utf8_lossy(bytes).into_owned();
        let mut log = vec![];
        let mut sprites = vec![];
        for n in 1..=16 {
            let tag = format!("SPRITE{n}");
            let Some(sec) = section(&text, &tag).map(str::to_string) else { continue };
            text = text.replacen(&sec, "", 1);
            sprites.extend(self.sprite(&parse_kv(&sec), &mut log));
        }
        let (presets, double) = match (section(&text, "PRESET1"), section(&text, "PRESET2")) {
            (Some(a), Some(b)) => {
                let kv = parse_kv(text.split("[PRESET1_BEGIN]").next().unwrap_or(""));
                let double = Double {
                    pattern: kv.get("blending_pattern").map_or("zoom", |s| s.trim()).to_string(),
                    progress: num(&kv, "blending_progress", 0.5).clamp(0.0, 1.0) as f32,
                    reverse: num(&kv, "blending_direction", 1.0) < 0.0,
                    rand: std::array::from_fn(|i| num(&kv, &format!("random_{}", i + 1), 0.5) as f32),
                };
                let a = self.preset(&parse_kv(a), "preset 1", f, s, &mut log);
                (vec![a, self.preset(&parse_kv(b), "preset 2", f, s, &mut log)], Some(double))
            }
            _ => (vec![self.preset(&parse_kv(&text), "preset", f, s, &mut log)], None),
        };
        let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        Scene { name, presets, double, sprites, log }
    }

    /// The all-defaults preset MilkDrop shows before the first one is ready. Its wave seeds the
    /// canvas, which presets that only transform the existing image depend on.
    pub fn idle(&mut self, f: &Frame, s: &Sound) -> Scene {
        let mut log = vec![];
        let preset = self.preset(&Kv::new(), "idle", f, s, &mut log);
        Scene { name: "Loading".into(), presets: vec![preset], double: None, sprites: vec![], log }
    }

    fn preset(&mut self, kv: &Kv, what: &str, f: &Frame, s: &Sound, log: &mut Vec<String>) -> Preset {
        let first_log = log.len();
        let mut globals = Globals::default();
        let common = f.common(s);

        let mut pf = Scope::new();
        let mut pv = Scope::new();
        let mut p = Preset {
            screen: [pf.vm.indices(SCREEN), pv.vm.indices(SCREEN)],
            monitor: pf.vm.idx("monitor"),
            monitor_val: 0.0,
            q_init: [0.0; NUM_Q],
            pv_pos: pv.vm.indices(["x", "y", "rad", "ang"]),
            pf_motion: pf.vm.indices(MOTION),
            pv_motion: pv.vm.indices(MOTION),
            base: vec![],
            waves: vec![],
            shapes: vec![],
            warp: self.shader(kv, Kind::Warp, log),
            comp: self.shader(kv, Kind::Comp, log),
            warp_speed: num(kv, "fwarpanimspeed", 1.0) as f32,
            warp_scale: num(kv, "fwarpscale", 1.0) as f32,
            wave_scale: 1.0,
            wave_smoothing: 0.0,
            wave_vol: None,
            fshader: num(kv, "fshader", 0.0) as f32,
            rand: std::array::from_fn(|_| frand()),
            rots: std::array::from_fn(|k| {
                let speed = 0.9 * (k as f32 / 8.0).powf(3.2);
                [
                    std::array::from_fn(|_| frand() * 6.28),
                    std::array::from_fn(|_| (frand() * 2.0 - 1.0) * speed),
                    std::array::from_fn(|_| frand() * 2.0 - 1.0),
                ]
            }),
            start: f.time,
            globals: Globals::default(),
            pf,
            pv,
        };

        p.tune(kv);

        let init = p.pf.compile(&equations(kv, "per_frame_init_"), "per_frame_init", log);
        if let Some(init) = init {
            p.load_frame(f, &common);
            p.pf.vm.run(&init, &mut globals);
            p.q_init = p.pf.vm.read(&p.pf.q);
            p.monitor_val = p.pf.vm.vars[p.monitor];
        }
        p.pf.code = p.pf.compile(&equations(kv, "per_frame_"), "per_frame", log);
        p.pv.code = p.pv.compile(&equations(kv, "per_pixel_"), "per_pixel", log);

        for i in 0..MAX_CUSTOM {
            let k = |name: &str, d: f64| num(kv, &format!("wavecode_{i}_{name}"), d);
            if k("enabled", 0.0) != 0.0 {
                let mut pf = Scope::new();
                let mut pp = Scope::new();
                let mut w = Wave {
                    base_idx: pf.vm.indices(["r", "g", "b", "a", "samples"]),
                    base: [k("r", 1.0), k("g", 1.0), k("b", 1.0), k("a", 1.0), k("samples", 512.0)],
                    pt: pp.vm.indices(["sample", "value1", "value2", "x", "y", "r", "g", "b", "a"]),
                    t_init: [0.0; 8],
                    sep: k("sep", 0.0) as i32,
                    scaling: k("scaling", 1.0) as f32,
                    smoothing: k("smoothing", 0.5) as f32,
                    spectrum: k("bspectrum", 0.0) != 0.0,
                    dots: k("busedots", 0.0) != 0.0,
                    thick: k("bdrawthick", 0.0) != 0.0,
                    additive: k("badditive", 0.0) != 0.0,
                    pf,
                    pp,
                };
                let init = equations(kv, &format!("wave_{i}_init"));
                if let Some(init) = w.pf.compile(&init, &format!("wave {i} init"), log) {
                    w.load(&common, &p.q_init);
                    w.pf.vm.run(&init, &mut globals);
                    w.t_init = w.pf.vm.read(&w.pf.t);
                }
                let src = equations(kv, &format!("wave_{i}_per_frame"));
                w.pf.code = w.pf.compile(&src, &format!("wave {i} per_frame"), log);
                let src = equations(kv, &format!("wave_{i}_per_point"));
                w.pp.code = w.pp.compile(&src, &format!("wave {i} per_point"), log);
                p.waves.push(w);
            }
            let k = |name: &str, d: f64| num(kv, &format!("shapecode_{i}_{name}"), d);
            if k("enabled", 0.0) != 0.0 {
                let mut pf = Scope::new();
                let mut sh = Shape {
                    idx: pf.vm.indices(SHAPE.map(|x| x.0)),
                    base: SHAPE.map(|(_, key, d)| k(key, d)),
                    instance: pf.vm.idx("instance"),
                    t_init: [0.0; 8],
                    pf,
                };
                let init = equations(kv, &format!("shape_{i}_init"));
                if let Some(init) = sh.pf.compile(&init, &format!("shape {i} init"), log) {
                    sh.load(&common, &p.q_init, 0);
                    sh.pf.vm.run(&init, &mut globals);
                    sh.t_init = sh.pf.vm.read(&sh.pf.t);
                }
                let src = equations(kv, &format!("shape_{i}_per_frame"));
                sh.pf.code = sh.pf.compile(&src, &format!("shape {i} per_frame"), log);
                p.shapes.push(sh);
            }
        }
        p.globals = globals;
        for l in &mut log[first_log..] {
            *l = format!("{what}: {l}");
        }
        p
    }

    fn shader(&mut self, kv: &Kv, kind: Kind, log: &mut Vec<String>) -> Shader {
        let (warp, comp) = versions(kv);
        let (what, ps) = match kind {
            Kind::Warp => ("warp", warp),
            Kind::Comp => ("comp", comp),
        };
        let prefix = format!("{what}_");
        let text: String = lines(kv, &prefix).flat_map(|l| [l, "\n"]).collect();
        // Presets without their own shader get MilkDrop 1's fixed pipeline, as a shader.
        // _md1 = decay, gamma, echo alpha, echo zoom; _md2 = echo flip xy, hue amount;
        // _md3 = brighten, darken, solarize, invert.
        let default = match kind {
            Kind::Warp if num(kv, "btexwrap", 1.0) != 0.0 => {
                "float4 _md1; shader_body { ret = tex2D(sampler_main, uv).xyz * _md1.x; }"
            }
            Kind::Warp => "float4 _md1; shader_body { ret = tex2D(sampler_fc_main, uv).xyz * _md1.x; }",
            Kind::Comp => {
                "float4 _md1; float4 _md2; float4 _md3;
                shader_body {
                    float2 uv_echo = (uv - 0.5)*_md2.xy/_md1.w + 0.5;
                    ret = lerp(tex2D(sampler_main, uv).xyz, tex2D(sampler_main, uv_echo).xyz, _md1.z);
                    ret = saturate(ret*_md1.y);
                    ret *= lerp(1, hue_shader, _md2.z);
                    ret = lerp(ret, sqrt(ret), _md3.x);
                    ret = lerp(ret, ret*ret, _md3.y);
                    ret = lerp(ret, ret*(1-ret)*4, _md3.z);
                    ret = lerp(ret, 1-ret, _md3.w);
                }"
            }
        };
        let own = ps > 0.0 && !text.trim().is_empty();
        let c = compile_preset(&self.include, if own { &text } else { default }, kind)
            .or_else(|e| {
                log.push(format!("{what} shader: {e}"));
                compile_preset(&self.include, default, kind)
            })
            .expect("built-in shader compiles");
        self.bind(c, log)
    }

    /// Decides what each sampler reads, decoding disk textures on first use.
    fn bind(&mut self, c: Compiled, log: &mut Vec<String>) -> Shader {
        let shader = self.shaders;
        self.shaders += 1;
        let mut samplers = vec![];
        for (name, reg) in &c.samplers {
            let mut root = name.strip_prefix("sampler_").unwrap_or(name).to_ascii_lowercase();
            let mode = match root.get(..3) {
                Some("fw_" | "wf_") => Some((true, true)),
                Some("fc_" | "cf_") => Some((true, false)),
                Some("pw_" | "wp_") => Some((false, true)),
                Some("pc_" | "cp_") => Some((false, false)),
                _ => None,
            };
            if mode.is_some() {
                root.drain(..3);
            }
            let blur = root.strip_prefix("blur").and_then(|n| n.parse().ok()).filter(|n| (1..=3).contains(n));
            let tex = if root == "main" {
                Tex::Main
            } else if let Some(n) = blur {
                Tex::Blur(n)
            } else if let Some((slot, prefix)) = rand_slot(&root) {
                let pick = self.random_texture(prefix);
                let name = self.picks.entry((shader, slot.to_string())).or_insert(pick);
                Tex::Named(name.clone())
            } else {
                Tex::Named(root)
            };
            if let Tex::Named(n) = &tex {
                let n = n.clone();
                if let Err(e) = self.texture(&n) {
                    log.push(e);
                }
            }
            let (linear, wrap) = mode.unwrap_or((true, blur.is_none()));
            samplers.push(Sampler { reg: *reg, tex, wrap, linear });
        }
        let mut sizes = HashMap::new();
        for k in &c.consts {
            let Some(root) = k.name.strip_prefix("texsize_") else { continue };
            let mut root = root.to_ascii_lowercase();
            if let Some(name) = rand_slot(&root).and_then(|(slot, _)| self.picks.get(&(shader, slot.to_string()))) {
                root = name.clone();
            }
            if let Some(&(w, h, _)) = self.sizes.get(&root) {
                let (w, h) = (w as f32, h as f32);
                sizes.insert(k.name.clone(), [w, h, 1.0 / w, 1.0 / h]);
            }
        }
        Shader { c, samplers, sizes }
    }

    fn random_texture(&self, prefix: &str) -> String {
        let hits: Vec<_> =
            self.files.iter().map(|f| f.to_ascii_lowercase()).filter(|f| f.starts_with(prefix)).collect();
        let pick = hits.get((frand() * hits.len() as f32) as usize).cloned().unwrap_or_default();
        pick.rsplit_once('.').map_or(String::new(), |x| x.0.to_string())
    }

    fn texture(&mut self, name: &str) -> Result<(), String> {
        if self.sizes.contains_key(name) {
            return Ok(());
        }
        // Names come from preset files: never let one reach outside the texture folder.
        let safe = !name.contains(['/', '\\', ':']) && !name.contains("..");
        let path = ["jpg", "dds", "png", "tga", "bmp", "dib", "jfif", "jpeg", "gif"]
            .iter()
            .flat_map(|ext| ["textures", "presets"].map(|d| self.dir.join(d).join(format!("{name}.{ext}"))))
            .find(|p| safe && p.is_file())
            .ok_or_else(|| format!("texture not found: {name}"))?;
        self.add_image(name, &path)
    }

    fn add_image(&mut self, key: &str, path: &Path) -> Result<(), String> {
        let img = crate::milkdrop::image::decode(path).map_err(|e| format!("{}: {e}", path.display()))?;
        self.sizes.insert(key.to_string(), (img.w, img.h, 1));
        self.images.push((key.to_string(), img));
        Ok(())
    }

    /// Sprites embedded in presets are a MilkDrop 3 feature with no public source. Field meanings
    /// are inferred from the shipped presets: position and size are offsets from "centred, full
    /// size", and SpriteRot picks off / clockwise / counter-clockwise spin at SpriteSpeed.
    fn sprite(&mut self, kv: &Kv, log: &mut Vec<String>) -> Option<Sprite> {
        let file = kv.get("spritename")?.trim().replace('\\', "/");
        if file.contains("..") || file.contains(':') || file.starts_with('/') {
            log.push(format!("sprite outside the sprite folder: {file}"));
            return None;
        }
        let image = format!("sprite:{}", file.to_ascii_lowercase());
        if !self.sizes.contains_key(&image) {
            if let Err(e) = self.add_image(&image, &self.dir.join(&file)) {
                log.push(e);
                return None;
            }
            // Colour key: every shipped sprite uses 0x000000, black becomes transparent.
            let key = kv.get("spritecolorkey").map_or("", |s| s.trim());
            let key = u32::from_str_radix(key.trim_start_matches("0x"), 16).unwrap_or(0);
            for px in &mut self.images.last_mut()?.1.bgra {
                if *px == 0xFF00_0000 | key {
                    *px = 0;
                }
            }
        }
        let mut vm = Vm::default();
        for (var, v) in [
            ("x", 0.5 + num(kv, "spritex", 0.0)),
            ("y", 0.5 + num(kv, "spritey", 0.0)),
            ("sx", 1.0 + num(kv, "spritesx", 0.0)),
            ("sy", 1.0 + num(kv, "spritesy", 0.0)),
            ("repeatx", num(kv, "spriterepeatx", 1.0)),
            ("repeaty", num(kv, "spriterepeaty", 1.0)),
            ("r", 1.0),
            ("g", 1.0),
            ("b", 1.0),
            ("a", num(kv, "spritealpha", 1.0)),
            ("blendmode", num(kv, "spriteblend", 4.0)),
        ] {
            let i = vm.idx(var);
            vm.vars[i] = v;
        }
        vm.indices(COMMON);
        let src = equations(kv, "code_");
        let code = match vm.compile(&src) {
            Ok(c) => Some(c),
            Err(e) => {
                log.push(format!("sprite code: {e}"));
                None
            }
        };
        let dir = match num(kv, "spriterot", 0.0) as i32 {
            1 => 1.0,
            2 => -1.0,
            _ => 0.0,
        };
        Some(Sprite {
            vm,
            code,
            globals: Globals::default(),
            image,
            burn: num(kv, "spriteburn", 1.0) != 0.0,
            spin: dir * num(kv, "spritespeed", 0.0),
            start: None,
        })
    }
}

/// Splits `rand07_prefix` into its slot and file prefix.
fn rand_slot(root: &str) -> Option<(&str, &str)> {
    let slot = root.get(..6)?;
    let digits = slot.strip_prefix("rand")?;
    let rest = &root[6..];
    (digits.bytes().all(|c| c.is_ascii_digit()) && (rest.is_empty() || rest.starts_with('_')))
        .then(|| (slot, rest.trim_start_matches('_')))
}

impl Wave {
    pub fn load(&mut self, common: &[f64], q: &[f64]) {
        self.pf.set(common, q, &self.t_init);
        put(&mut self.pf.vm, &self.base_idx, &self.base);
    }
}

impl Preset {
    /// Takes the plain values from the file text; also used to change them while playing.
    pub fn tune(&mut self, kv: &Kv) {
        let vm = &mut self.pf.vm;
        self.base = PARAMS.iter().map(|&(var, key, d)| (vm.idx(var), num(kv, key, d))).collect();
        self.base.push((vm.idx("blur3_max"), num(kv, "b3x", 1.0)));
        self.base.push((vm.idx("blur1_edge_darken"), num(kv, "b1ed", 0.25)));
        let mv_on = num(kv, "bmotionvectorson", 0.0);
        self.base.push((vm.idx("mv_a"), num(kv, "mv_a", mv_on.min(1.0))));
        self.wave_scale = num(kv, "fwavescale", 1.0) as f32;
        self.wave_smoothing = num(kv, "fwavesmoothing", 0.75) as f32;
        self.wave_vol = (num(kv, "bmodwavealphabyvolume", 0.0) != 0.0).then(|| {
            (num(kv, "fmodwavealphastart", 0.75) as f32, num(kv, "fmodwavealphaend", 0.95) as f32)
        });
    }

    fn load_frame(&mut self, f: &Frame, common: &[f64]) {
        for &(i, v) in &self.base {
            self.pf.vm.vars[i] = v;
        }
        self.pf.set(common, &self.q_init, &[]);
        put(&mut self.pf.vm, &self.screen[0], &f.screen());
        self.pf.vm.vars[self.monitor] = self.monitor_val;
    }

    /// Runs the per-frame equations; results are read back through `get`.
    pub fn run_frame(&mut self, f: &Frame, s: &Sound) {
        self.globals.budget = crate::milkdrop::eel::BUDGET;
        let common = f.common(s);
        self.load_frame(f, &common);
        self.pf.run(&mut self.globals);
        self.monitor_val = self.pf.vm.vars[self.monitor];
        let q = self.q();
        self.pv.set(&common, &q, &[]);
        put(&mut self.pv.vm, &self.screen[1], &f.screen());
    }

    pub fn q(&self) -> [f64; NUM_Q] {
        self.pf.vm.read(&self.pf.q)
    }

    pub fn get(&self, var: &str) -> f32 {
        self.pf.vm.get(var) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parsing() {
        let kv = parse_kv("fDecay=0.95abc\nper_frame_1=a=1;//x\nper_frame_2=b=\nper_frame_3=2\nzoom=-1.5e1\n");
        assert_eq!(num(&kv, "fdecay", 0.0), 0.95);
        assert_eq!(num(&kv, "zoom", 0.0), -15.0);
        assert_eq!(num(&kv, "missing", 7.0), 7.0);
        assert_eq!(equations(&kv, "per_frame_"), "a=1;b=2");
        assert_eq!(section("x[P_BEGIN]mid[P_END]y", "P"), Some("mid"));
        assert_eq!(rand_slot("rand03_smalltiled"), Some(("rand03", "smalltiled")));
        assert_eq!(rand_slot("random"), None);
    }
}
