//! Background sounds. All but two are made up while they play: hardly anything to ship, and no loop
//! to hear.
//! They have their own output, so they play next to the music or without it.

use std::{
    f32::consts::{PI, TAU},
    path::PathBuf,
    sync::{
        Arc, LazyLock,
        atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
    },
    thread::Thread,
    time::Duration,
};

use anyhow::{Context as _, Result, bail};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

use crate::audio::Source;

pub const COUNT: usize = 16;

/// Name, a short explanation, and what to multiply by so that all sound about equally loud.
/// The names are also what the settings remember volumes by.
pub const SOUNDS: [(&str, &str, f32); COUNT] = [
    ("White noise", "", 0.2),
    ("Pink noise", "", 0.42),
    ("Brown noise", "", 1.4),
    ("Rain", "", 0.95),
    ("Thunder", "", 3.2),
    ("Waterfall", "", 0.6),
    ("Ocean waves", "", 0.88),
    ("Wind", "", 1.2),
    ("Forest", "", 2.6),
    ("Fireplace", "", 2.0),
    ("Café", "", 4.5),
    ("Pencil", "", 1.7),
    ("Crickets", "", 2.5),
    ("Deep sleep", "2 Hz binaural beat", 0.2),
    ("Focus", "14 Hz binaural beat", 0.16),
    ("528 Hz", "Pure tone", 0.1),
];

// ---------------------------------------------------------------- building blocks

struct Rng(u32);
impl Rng {
    /// 0 to 1.
    fn unit(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 >> 8) as f32 / (1 << 24) as f32
    }
    fn white(&mut self) -> f32 {
        self.unit() * 2.0 - 1.0
    }
    fn range(&mut self, low: f32, high: f32) -> f32 {
        low + (high - low) * self.unit()
    }
}

/// State variable filter (Simper's), stable while its frequency moves.
#[derive(Clone, Default)]
struct Filter {
    rate: f32,
    g: f32,
    k: f32,
    a: f32,
    state: [f32; 2],
}
impl Filter {
    fn new(rate: f32, hz: f32, q: f32) -> Self {
        let mut f = Self { rate, ..Default::default() };
        f.tune(hz, q);
        f
    }
    fn tune(&mut self, hz: f32, q: f32) {
        self.g = (PI * (hz / self.rate).min(0.45)).tan();
        self.k = 1.0 / q;
        self.a = 1.0 / (1.0 + self.g * (self.g + self.k));
    }
    /// Low, band and high.
    fn run(&mut self, x: f32) -> [f32; 3] {
        let [s1, s2] = self.state;
        let v3 = x - s2;
        let v1 = self.a * (s1 + self.g * v3);
        let v2 = s2 + self.g * v1;
        self.state = [2.0 * v1 - s1, 2.0 * v2 - s2];
        [v2, self.k * v1, x - self.k * v1 - v2]
    }
    fn low(&mut self, x: f32) -> f32 {
        self.run(x)[0]
    }
    fn band(&mut self, x: f32) -> f32 {
        self.run(x)[1]
    }
    fn high(&mut self, x: f32) -> f32 {
        self.run(x)[2]
    }
}

/// Wanders between two values, taking about `seconds` for each move.
struct Drift {
    low: f32,
    high: f32,
    seconds: f32,
    value: f32,
    target: f32,
    left: f32,
}
impl Drift {
    fn new(low: f32, high: f32, seconds: f32) -> Self {
        let middle = (low + high) / 2.0;
        Self { low, high, seconds, value: middle, target: middle, left: 0.0 }
    }
    fn next(&mut self, rng: &mut Rng, rate: f32) -> f32 {
        self.left -= 1.0 / rate;
        if self.left <= 0.0 {
            self.left = self.seconds * rng.range(0.5, 1.5);
            self.target = rng.range(self.low, self.high);
        }
        self.value += (self.target - self.value) * 2.0 / (self.seconds * rate);
        self.value
    }
}

/// Paul Kellet's filter for pink noise.
#[derive(Default)]
struct Pink([f32; 3]);
impl Pink {
    fn next(&mut self, rng: &mut Rng) -> f32 {
        let (w, b) = (rng.white(), &mut self.0);
        b[0] = 0.99765 * b[0] + w * 0.0990460;
        b[1] = 0.96300 * b[1] + w * 0.2965164;
        b[2] = 0.57000 * b[2] + w * 1.0526913;
        (b[0] + b[1] + b[2] + w * 0.1848) * 0.25
    }
}

/// Short fading tones: drops, chinks and the like.
struct Pings(Vec<Ping>);
struct Ping {
    phase: f32,
    step: f32,
    /// How the pitch moves per sample.
    bend: f32,
    level: f32,
    fade: f32,
    pan: f32,
}
impl Pings {
    fn add(&mut self, rate: f32, hz: f32, bend: f32, seconds: f32, level: f32, pan: f32) {
        // The room is made up front: this runs where nothing may wait for memory.
        if self.0.len() < self.0.capacity() {
            let (step, bend) = (hz / rate, 1.0 + bend / (seconds * rate));
            let fade = (-5.0 / (seconds * rate)).exp();
            self.0.push(Ping { phase: 0.0, step, bend, level, fade, pan });
        }
    }
    fn next(&mut self) -> [f32; 2] {
        let mut out = [0.0; 2];
        for p in &mut self.0 {
            let s = (p.phase * TAU).sin() * p.level;
            p.phase = (p.phase + p.step).fract();
            p.step *= p.bend;
            p.level *= p.fade;
            out[0] += s * (1.0 - p.pan);
            out[1] += s * p.pan;
        }
        self.0.retain(|p| p.level > 1e-5);
        out
    }
}

/// Tiny bursts at random moments, to shape hiss into something that crackles or splashes.
#[derive(Default)]
struct Grains([f32; 2]);
impl Grains {
    fn next(&mut self, rng: &mut Rng, rate: f32, per_second: f32, seconds: f32) -> [f32; 2] {
        for g in &mut self.0 {
            *g *= 1.0 - 1.0 / (seconds * rate);
            if rng.unit() < per_second / rate {
                *g += rng.unit().powi(4);
            }
        }
        self.0
    }
}

/// A large room: eight echoes that keep feeding each other, darker each time. Separate ones
/// would ring like a pipe.
struct Room([(Vec<f32>, usize, f32); 8]);
impl Room {
    fn new(rate: f32) -> Self {
        let line = |seconds: f32| (vec![0.0; (rate * seconds) as usize], 0, 0.0);
        Self([0.0171, 0.0237, 0.0313, 0.0397, 0.0471, 0.0563, 0.0641, 0.0737].map(line))
    }
    fn next(&mut self, x: [f32; 2]) -> [f32; 2] {
        let echoes: [f32; 8] = std::array::from_fn(|i| self.0[i].0[self.0[i].1]);
        let shared = echoes.iter().sum::<f32>() / 4.0;
        let mut out = [0.0; 2];
        for (i, (line, at, dark)) in self.0.iter_mut().enumerate() {
            *dark += (echoes[i] - shared - *dark) * 0.5;
            line[*at] = x[i % 2] + *dark * 0.7;
            *at = (*at + 1) % line.len();
            let sign = if i % 4 < 2 { 0.35 } else { -0.35 };
            out[i % 2] += echoes[i] * sign;
        }
        out
    }
}

// ---------------------------------------------------------------- the sounds

trait Sound: Send {
    fn next(&mut self, rng: &mut Rng) -> [f32; 2];
}
impl<F: FnMut(&mut Rng) -> [f32; 2] + Send> Sound for F {
    fn next(&mut self, rng: &mut Rng) -> [f32; 2] {
        self(rng)
    }
}

fn make(index: usize, r: f32) -> Box<dyn Sound> {
    match index {
        0 => Box::new(|rng: &mut Rng| [rng.white(), rng.white()]),
        1 => {
            let mut p = [Pink::default(), Pink::default()];
            Box::new(move |rng: &mut Rng| [p[0].next(rng), p[1].next(rng)])
        }
        2 => {
            let mut b = [0.0f32; 2];
            Box::new(move |rng: &mut Rng| {
                b = b.map(|b| b * (1.0 - TAU * 20.0 / r) + rng.white() * 0.02);
                b
            })
        }
        3 => Box::new(rain(r)),
        4 => Box::new(thunder(r)),
        5 => Box::new(waterfall(r)),
        6 => Box::new(ocean(r)),
        7 => Box::new(wind(r)),
        8 => Box::new(forest(r)),
        9 => Box::new(fireplace(r)),
        10 => Box::new(looped(r, &CAFE)),
        11 => Box::new(looped(r, &PENCIL)),
        12 => Box::new(crickets(r)),
        13 => Box::new(tones(r, 110.0, 112.0)),
        14 => Box::new(tones(r, 200.0, 214.0)),
        _ => Box::new(tones(r, 528.0, 528.0)),
    }
}

/// One tone per ear. If they differ, the brain hears the difference as a beat.
fn tones(r: f32, left: f32, right: f32) -> impl Sound {
    // 64 bits: the beat has to stay right all night.
    let mut phase = [0.0f64; 2];
    move |_: &mut Rng| {
        phase[0] = (phase[0] + f64::from(left / r)).fract();
        phase[1] = (phase[1] + f64::from(right / r)).fract();
        phase.map(|p| (p as f32 * TAU).sin())
    }
}

fn rain(r: f32) -> impl Sound {
    let mut pink = [Pink::default(), Pink::default()];
    let mut high = [Filter::new(r, 700.0, 0.6), Filter::new(r, 700.0, 0.6)];
    let mut force = Drift::new(0.75, 1.1, 6.0);
    let mut drops = Pings(Vec::with_capacity(48));
    move |rng: &mut Rng| {
        let force = force.next(rng, r);
        if rng.unit() < 90.0 * force / r {
            let level = 0.12 * rng.unit().powi(3);
            let (hz, long) = (rng.range(1400.0, 6500.0), rng.range(0.006, 0.03));
            drops.add(r, hz, rng.range(-0.1, 0.5), long, level, rng.unit());
        }
        let d = drops.next();
        std::array::from_fn(|i| high[i].high(pink[i].next(rng)) * 0.5 * force + d[i])
    }
}

/// Strikes with rolls that tumble on after them, and only a trace of rain.
fn thunder(r: f32) -> impl Sound {
    let mut rain = rain(r);
    let mut body = [Filter::new(r, 200.0, 0.6), Filter::new(r, 200.0, 0.6)];
    let mut deep = [Filter::new(r, 75.0, 0.8), Filter::new(r, 75.0, 0.8)];
    let mut room = Room::new(r);
    // Until the next one, its age, strength, length and how close it is.
    let (mut wait, mut age, mut power, mut long, mut near) = (0.6f32, 99.0f32, 0.0, 4.0, 0.9);
    // One strike is many claps, from ever further along the lightning.
    let (mut clap, mut roll) = ([0.0f32; 2], [0.0f32; 2]);
    let mut count = 0u32;
    move |rng: &mut Rng| {
        wait -= 1.0 / r;
        age += 1.0 / r;
        if wait <= 0.0 {
            (wait, age) = (rng.range(7.0, 17.0), 0.0);
            (power, long, near) = (rng.range(0.6, 1.0), rng.range(2.2, 4.5), rng.unit());
        }
        let fade = (-age / long).exp();
        let swell = (age / (0.7 - 0.68 * near)).min(1.0);
        if rng.unit() < (3.0 + 22.0 * (-age / 0.5).exp()) * fade / r {
            let side = rng.range(0.6, 1.4);
            let kick = power * fade * swell * rng.range(0.3, 1.0);
            clap[0] = clap[0].max(kick * side);
            clap[1] = clap[1].max(kick * (2.0 - side));
        }
        count = count.wrapping_add(1);
        if count.is_multiple_of(32) {
            // Air swallows the high part first, and all of it on a long way.
            let hz = 110.0 + 240.0 * (-age / 1.8).exp() + 2600.0 * near * near * (-age / 0.3).exp();
            body.iter_mut().for_each(|b| b.tune(hz, 0.6));
        }
        let bed = rain.next(rng);
        let bolts: [f32; 2] = std::array::from_fn(|i| {
            clap[i] *= 1.0 - 3.2 / r;
            // Only the first claps of a close one are sharp.
            let sharp = 9.0 + 300.0 * near * (-age / 0.25).exp();
            roll[i] += (clap[i] - roll[i]) * sharp / r;
            let w = rng.white();
            (body[i].low(w) * 2.6 + deep[i].low(w) * 3.0) * roll[i]
        });
        let echo = room.next(bolts);
        std::array::from_fn(|i| bed[i] * 0.025 + bolts[i] + echo[i] * 0.3)
    }
}

/// Falling water is mostly bubbles: each rings for a moment, small ones high, large ones low.
fn waterfall(r: f32) -> impl Sound {
    let mut pink = [Pink::default(), Pink::default()];
    let mut roar = [Filter::new(r, 260.0, 0.6), Filter::new(r, 240.0, 0.6)];
    let mut churn = [Drift::new(0.55, 1.45, 0.16), Drift::new(0.55, 1.45, 0.19)];
    let mut spray = [Filter::new(r, 3200.0, 0.5), Filter::new(r, 3600.0, 0.5)];
    let mut splash = Grains::default();
    let mut surge = Drift::new(0.8, 1.2, 1.4);
    let mut bubbles = Pings(Vec::with_capacity(160));
    move |rng: &mut Rng| {
        let surge = surge.next(rng, r);
        if rng.unit() < 1800.0 * surge / r {
            let hz = 280.0 * 16f32.powf(rng.unit().powf(1.2));
            let level = 0.28 * rng.unit().powi(4) * (500.0 / hz).powf(0.35);
            bubbles.add(r, hz, rng.range(0.0, 0.25), 14.0 / hz.sqrt() * 0.09, level, rng.unit());
        }
        let b = bubbles.next();
        let grains = splash.next(rng, r, 900.0 * surge, 0.005);
        std::array::from_fn(|i| {
            let p = pink[i].next(rng);
            roar[i].low(p) * churn[i].next(rng, r) * 0.45
                + spray[i].band(rng.white()) * (0.05 + grains[i] * 0.22) * surge
                + p * 0.24
                + b[i]
        })
    }
}

/// Waves that rise darkly, crash, and fizz away over the sand.
fn ocean(r: f32) -> impl Sound {
    struct Wave {
        age: f32,
        long: f32,
        power: f32,
        pan: f32,
        tone: [Filter; 2],
    }
    let pair = |hz: f32, q: f32| [Filter::new(r, hz, q), Filter::new(r, hz, q)];
    let mut waves = [(1.5, 10.0, 0.9), (4.0, 13.0, 0.6)].map(|(age, long, power)| Wave {
        age,
        long,
        power,
        pan: 0.5,
        tone: pair(400.0, 0.6),
    });
    let mut pink = [Pink::default(), Pink::default()];
    let mut deep = pair(140.0, 0.6);
    let mut thin = pair(130.0, 0.6);
    let mut hiss = pair(4800.0, 0.5);
    let mut foam = Grains::default();
    let mut bubbles = Pings(Vec::with_capacity(48));
    let mut tumble = [Drift::new(0.5, 1.5, 0.12), Drift::new(0.5, 1.5, 0.15)];
    let mut count = 0u32;
    move |rng: &mut Rng| {
        count = count.wrapping_add(1);
        let p = [pink[0].next(rng), pink[1].next(rng)];
        let rough = [tumble[0].next(rng, r), tumble[1].next(rng, r)];
        let mut out = [deep[0].low(p[0]) * 0.25, deep[1].low(p[1]) * 0.25];
        let surf = [thin[0].high(p[0]), thin[1].high(p[1])];
        let mut fizz = [0.0; 2];
        for w in &mut waves {
            w.age += 1.0 / r;
            if w.age >= w.long {
                w.age = 0.0;
                (w.long, w.power, w.pan) =
                    (rng.range(8.0, 15.0), rng.range(0.4, 1.0), rng.range(0.2, 0.8));
            }
            let x = w.age / w.long;
            let (roar, bright, sand, crash) = if x < 0.32 {
                let rise = x / 0.32;
                (0.4 * rise.powi(3), 0.12 * rise.powi(4), 0.0, 0.0)
            } else {
                let y = (x - 0.32) / 0.68;
                let hit = (y / 0.05).min(1.0);
                (
                    (0.4 + 0.6 * hit) * (1.0 - y).powi(4),
                    0.12 + 0.88 * hit * (1.0 - y).powi(3),
                    (y / 0.14).min(1.0) * (1.0 - y).powf(1.6),
                    hit * (-y * 14.0).exp(),
                )
            };
            if count.is_multiple_of(32) {
                w.tone.iter_mut().for_each(|t| t.tune(260.0 + 4200.0 * bright, 0.6));
            }
            // It breaks on one side first and runs along the beach.
            let along = (w.pan + (x - 0.4) * 0.8).clamp(0.0, 1.0);
            let sides = [1.4 - along * 0.8, 0.6 + along * 0.8];
            for i in 0..2 {
                let body = w.tone[i].low(surf[i]) * roar * 1.2 + deep[i].state[1] * crash * 0.3;
                out[i] += body * rough[i] * w.power * sides[i];
                fizz[i] += sand * w.power * sides[i];
            }
        }
        let wet = (fizz[0] + fizz[1]) * 0.5;
        let grains = foam.next(rng, r, 1400.0 * wet, 0.0025);
        if rng.unit() < 260.0 * wet / r {
            let level = 0.08 * wet * rng.unit().powi(3);
            bubbles.add(r, rng.range(1200.0, 5000.0), 0.2, 0.012, level, rng.unit());
        }
        let b = bubbles.next();
        std::array::from_fn(|i| {
            out[i]
                + p[i] * 0.025
                + hiss[i].band(rng.white()) * fizz[i] * (0.02 + grains[i] * 0.22)
                + b[i]
        })
    }
}

fn wind(r: f32) -> impl Sound {
    let mut pink = [Pink::default(), Pink::default()];
    let mut gust = Drift::new(0.0, 1.0, 3.2);
    let mut side = [Drift::new(0.75, 1.25, 1.7), Drift::new(0.75, 1.25, 2.1)];
    let mut howl = [Filter::new(r, 300.0, 1.6), Filter::new(r, 300.0, 1.6)];
    let mut whistle = [Filter::new(r, 900.0, 9.0), Filter::new(r, 900.0, 9.0)];
    let mut count = 0u32;
    move |rng: &mut Rng| {
        let g = gust.next(rng, r);
        count = count.wrapping_add(1);
        std::array::from_fn(|i| {
            let s = side[i].next(rng, r);
            if count.is_multiple_of(32) {
                howl[i].tune((170.0 + 480.0 * g) * s, 1.6);
                whistle[i].tune((620.0 + 620.0 * g) * s, 9.0);
            }
            let p = pink[i].next(rng);
            howl[i].band(p) * (0.25 + 1.5 * g) * s + whistle[i].band(p) * g * g * 0.9
        })
    }
}

/// Birds calling to each other, over leaves that only rustle when the wind passes.
fn forest(r: f32) -> impl Sound {
    #[derive(Clone, Copy)]
    enum Song {
        Whistle,
        Trill,
        Warble,
        Dove,
    }
    struct Bird {
        song: Song,
        /// The pitch it sings around.
        base: f32,
        pan: f32,
        loud: f32,
        /// Notes sung so far and in this song, and seconds to the next.
        sung: u32,
        notes: u32,
        wait: f32,
        from: f32,
        to: f32,
        long: f32,
        age: f32,
        phase: f32,
    }
    let mut birds = [
        (Song::Whistle, 3700.0, 0.25, 0.10, 1.0),
        (Song::Trill, 4600.0, 0.85, 0.07, 4.5),
        (Song::Warble, 3000.0, 0.65, 0.10, 2.8),
        (Song::Warble, 4100.0, 0.1, 0.05, 8.0),
        (Song::Dove, 470.0, 0.4, 0.07, 6.5),
    ]
    .map(|(song, base, pan, loud, wait)| Bird {
        song,
        base,
        pan,
        loud,
        sung: 0,
        notes: 0,
        wait,
        from: base,
        to: base,
        long: 0.1,
        age: 9.0,
        phase: 0.0,
    });
    let mut room = Room::new(r);
    let mut pink = [Pink::default(), Pink::default()];
    let mut thin = [Filter::new(r, 500.0, 0.6), Filter::new(r, 500.0, 0.6)];
    let mut leaf = [Filter::new(r, 3600.0, 0.5), Filter::new(r, 4100.0, 0.5)];
    let mut rustle = Grains::default();
    let mut gust = Drift::new(0.0, 1.0, 3.0);
    move |rng: &mut Rng| {
        let mut calls = [0.0; 2];
        for b in &mut birds {
            b.wait -= 1.0 / r;
            b.age += 1.0 / r;
            if b.wait <= 0.0 {
                if b.sung == b.notes {
                    b.sung = 0;
                    b.notes = match b.song {
                        Song::Whistle => 2,
                        Song::Trill => 9 + (rng.unit() * 9.0) as u32,
                        Song::Warble => 5 + (rng.unit() * 7.0) as u32,
                        Song::Dove => 3 + (rng.unit() * 2.0) as u32,
                    };
                }
                let (from, to, long, gap) = match b.song {
                    Song::Whistle => {
                        let step = if b.sung == 0 { 1.0 } else { 0.84 };
                        (step, step * 0.985, 0.36, 0.09)
                    }
                    Song::Trill => (1.18, 0.88, 0.045, 0.035),
                    Song::Warble => {
                        let from = rng.range(0.75, 1.4);
                        let to = from * rng.range(0.72, 1.35);
                        (from, to, rng.range(0.05, 0.15), rng.range(0.02, 0.08))
                    }
                    Song::Dove if b.sung == 1 => (1.0, 1.12, 0.55, 0.16),
                    Song::Dove => (0.98, 0.94, 0.32, 0.2),
                };
                (b.from, b.to, b.long, b.age) = (b.base * from, b.base * to, long, 0.0);
                b.sung += 1;
                b.wait = long + if b.sung == b.notes { rng.range(3.5, 13.0) } else { gap };
            }
            if b.age < b.long {
                let x = b.age / b.long;
                b.phase = (b.phase + (b.from + (b.to - b.from) * x) / r).fract();
                let shape = ((x * PI).sin() * 1.8).min(1.0);
                let turn = b.phase * TAU;
                let s = (turn.sin() + (turn * 2.0).sin() * 0.06) * shape * shape * b.loud;
                calls[0] += s * (1.0 - b.pan);
                calls[1] += s * b.pan;
            }
        }
        // Trees throw the sound back.
        let echo = room.next(calls);
        let g = gust.next(rng, r);
        let grains = rustle.next(rng, r, 25.0 + 700.0 * g * g, 0.004);
        std::array::from_fn(|i| {
            let air = thin[i].low(pink[i].next(rng)) * (0.03 + 0.1 * g);
            let leaves = leaf[i].band(rng.white()) * (grains[i] * 0.12 + g * g * 0.012);
            air + leaves + calls[i] + echo[i] * 0.45
        })
    }
}

/// A deep steady rumble, and snaps that are mostly tiny.
fn fireplace(r: f32) -> impl Sound {
    #[derive(Clone)]
    struct Snap {
        tone: Filter,
        level: f32,
        fade: f32,
        tail: f32,
        tail_fade: f32,
        pan: f32,
    }
    let quiet = Snap {
        tone: Filter::new(r, 4000.0, 0.5),
        level: 0.0,
        fade: 0.0,
        tail: 0.0,
        tail_fade: 0.0,
        pan: 0.5,
    };
    let mut snaps = vec![quiet; 6];
    let mut at = 0;
    let mut deep = [Filter::new(r, 90.0, 0.7), Filter::new(r, 90.0, 0.7)];
    let mut floor = [Filter::new(r, 42.0, 0.7), Filter::new(r, 42.0, 0.7)];
    let mut flame = Drift::new(0.88, 1.12, 0.8);
    let mut busy = Drift::new(4.0, 15.0, 3.0);
    move |rng: &mut Rng| {
        if rng.unit() < busy.next(rng, r) / r {
            // In decibels: each step up is as much rarer as the one before.
            let loud = (-38.0 - 9.3 * rng.unit().max(1e-4).ln()).min(-9.0);
            let level = 10f32.powf(loud / 20.0) * 3.4;
            at = (at + 1) % snaps.len();
            let s = &mut snaps[at];
            s.tone.tune(rng.range(1500.0, 7500.0), 0.5);
            s.level = level;
            s.fade = (-1.0 / (rng.range(0.0006, 0.0028) * r)).exp();
            // Loud ones ring on in the chimney.
            s.tail = level * if loud > -20.0 { 0.09 } else { 0.03 };
            s.tail_fade = (-1.0 / (rng.range(0.015, 0.05) * r)).exp();
            s.pan = rng.range(0.25, 0.75);
        }
        let f = flame.next(rng, r);
        let mut out: [f32; 2] =
            std::array::from_fn(|i| floor[i].high(deep[i].low(rng.white())) * f * 1.1);
        for s in snaps.iter_mut().filter(|s| s.tail > 1e-6 || s.level > 1e-6) {
            let x = s.tone.band(rng.white() * (s.level + s.tail));
            s.level *= s.fade;
            s.tail *= s.tail_fade;
            out[0] += x * (1.0 - s.pan);
            out[1] += x * s.pan;
        }
        out
    }
}

/// Voices and pencils can't be faked, so these two are short recordings. They aren't ours to share,
/// so they are read from a folder that stays out of git.
static CAFE: LazyLock<Clip> = LazyLock::new(|| clip("cafe.opus", 1.0));
static PENCIL: LazyLock<Clip> = LazyLock::new(|| clip("pencil.opus", 0.5));

/// The folder "Noise recordings", searched upwards from the program.
static RECORDINGS: LazyLock<Option<PathBuf>> = LazyLock::new(|| {
    let program = std::env::current_exe().ok()?;
    let mut folders = program.ancestors().map(|p| p.join("Noise recordings"));
    folders.find(|p| p.join("cafe.opus").is_file() && p.join("pencil.opus").is_file())
});

/// Whether this sound can play here: the recorded ones need their files.
pub fn available(index: usize) -> bool {
    !matches!(index, 10 | 11) || RECORDINGS.is_some()
}

/// Stereo at 48 kHz, which is what Opus always decodes to.
type Clip = Vec<[f32; 2]>;

/// Fades the last `overlap` seconds into the first, so that the end runs on into the start.
/// Empty if the file is missing or broken.
fn clip(name: &str, overlap: f32) -> Clip {
    let Some(folder) = &*RECORDINGS else { return Vec::new() };
    let mut samples = Vec::new();
    let read = Source::open(&folder.join(name)).and_then(|mut source| {
        while source.read(&mut samples)? {}
        Ok(())
    });
    if let Err(e) = read {
        log::warn!("{name}: {e:#}");
        return Vec::new();
    }
    let mut clip = samples.as_chunks::<2>().0.to_vec();
    let n = (overlap * 48_000.0) as usize;
    let tail = clip.split_off(clip.len().saturating_sub(n));
    for (i, (head, tail)) in clip.iter_mut().zip(tail).enumerate() {
        let (up, down) = (i as f32 / n as f32 * PI / 2.0).sin_cos();
        *head = [head[0] * up + tail[0] * down, head[1] * up + tail[1] * down];
    }
    clip
}

fn looped(r: f32, clip: &'static Clip) -> impl Sound {
    let mut at = 0.0f64;
    move |_: &mut Rng| {
        if clip.is_empty() {
            return [0.0; 2];
        }
        let (i, part) = (at as usize, at.fract() as f32);
        let (a, b) = (clip[i % clip.len()], clip[(i + 1) % clip.len()]);
        at = (at + 48_000.0 / f64::from(r)) % clip.len() as f64;
        [a[0] + (b[0] - a[0]) * part, a[1] + (b[1] - a[1]) * part]
    }
}

fn crickets(r: f32) -> impl Sound {
    struct Cricket {
        hz: f32,
        phase: f32,
        at: f32,
        pulses: f32,
        every: f32,
        level: f32,
        pan: f32,
    }
    let make = |hz, at, pulses, every, level, pan| Cricket {
        hz,
        phase: 0.0,
        at,
        pulses,
        every,
        level,
        pan,
    };
    let mut all = [
        make(4150.0, 0.0, 3.0, 0.62, 0.2, 0.25),
        make(4480.0, 0.3, 4.0, 0.81, 0.13, 0.8),
        make(3820.0, 0.1, 3.0, 0.71, 0.08, 0.55),
        // A tree cricket far away that hardly pauses.
        make(2950.0, 0.0, 40.0, 1.7, 0.035, 0.1),
    ];
    let mut pink = [Pink::default(), Pink::default()];
    let mut night = [Filter::new(r, 600.0, 0.5), Filter::new(r, 600.0, 0.5)];
    move |rng: &mut Rng| {
        let mut out = std::array::from_fn(|i| night[i].low(pink[i].next(rng)) * 0.09);
        for c in &mut all {
            c.at += 1.0 / r;
            if c.at > c.every {
                // Small waits, and sometimes a longer rest.
                c.at = if rng.unit() < 0.06 { -rng.range(1.0, 4.0) } else { -rng.range(0.0, 0.05) };
            }
            c.phase = (c.phase + c.hz / r).fract();
            const PULSE: f32 = 0.036;
            if c.at >= 0.0 && c.at < c.pulses * PULSE {
                let x = (c.at % PULSE) / (PULSE * 0.6);
                if x < 1.0 {
                    let s = (c.phase * TAU).sin() * (x * PI).sin().powi(2) * c.level;
                    out[0] += s * (1.0 - c.pan);
                    out[1] += s * c.pan;
                }
            }
        }
        out
    }
}

// ---------------------------------------------------------------- output

struct Mixer {
    sounds: Vec<(Box<dyn Sound>, f32)>,
    rng: Rng,
    step: f32,
}
impl Mixer {
    fn new(rate: f32) -> Self {
        Self {
            sounds: (0..COUNT).map(|i| (make(i, rate), 0.0)).collect(),
            rng: Rng(fastrand::u32(1..)),
            step: 1.0 / (rate * 0.4),
        }
    }
    /// `levels` are where each sound's loudness glides to.
    fn next(&mut self, levels: &[f32; COUNT]) -> [f32; 2] {
        let mut out = [0.0; 2];
        for (((sound, level), target), about) in self.sounds.iter_mut().zip(levels).zip(&SOUNDS) {
            *level += (target - *level).clamp(-self.step, self.step);
            if *level > 0.0 {
                let [l, r] = sound.next(&mut self.rng);
                out[0] += l * *level * about.2;
                out[1] += r * *level * about.2;
            }
        }
        // Many at once get rounded off instead of clipping.
        out.map(f32::tanh)
    }
    fn silent(&self) -> bool {
        self.sounds.iter().all(|s| s.1 <= 0.0)
    }
}

#[derive(Default)]
struct Shared {
    levels: [AtomicU32; COUNT],
    silent: AtomicBool,
    broken: AtomicBool,
}
impl Shared {
    fn levels(&self) -> [f32; COUNT] {
        std::array::from_fn(|i| f32::from_bits(self.levels[i].load(Relaxed)))
    }
    fn wanted(&self) -> bool {
        self.levels().iter().any(|l| *l > 0.0)
    }
}

pub struct Noise {
    shared: Arc<Shared>,
    thread: Thread,
}
impl Noise {
    pub fn start(problem: impl Fn(String) + Send + 'static) -> Self {
        let shared = Arc::<Shared>::default();
        let theirs = shared.clone();
        let thread = std::thread::spawn(move || run(&theirs, problem)).thread().clone();
        Self { shared, thread }
    }
    /// Sets one volume, 0 to 1; 0 turns the sound off.
    pub fn set(&self, index: usize, volume: f32) {
        // Squared like the music's volume.
        self.shared.levels[index].store((volume * volume).to_bits(), Relaxed);
        self.thread.unpark();
    }
}

/// Has the sound device open only while there is something to hear.
fn run(shared: &Arc<Shared>, problem: impl Fn(String)) {
    let mut told = false;
    loop {
        while !shared.wanted() {
            std::thread::park();
        }
        shared.silent.store(false, Relaxed);
        shared.broken.store(false, Relaxed);
        match open(shared) {
            Ok(_stream) => {
                told = false;
                while !shared.broken.load(Relaxed)
                    && (shared.wanted() || !shared.silent.load(Relaxed))
                {
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
            Err(e) => {
                if !std::mem::replace(&mut told, true) {
                    problem(format!("The noises can't play: {e:#}"));
                }
                std::thread::sleep(Duration::from_secs(3));
            }
        }
    }
}

fn open(shared: &Arc<Shared>) -> Result<cpal::Stream> {
    let device = cpal::default_host().default_output_device().context("No sound output device")?;
    let config = device.default_output_config().context("The sound device isn't usable")?;
    let format = config.sample_format();
    let config: cpal::StreamConfig = config.into();
    let stream = match format {
        cpal::SampleFormat::F32 => build::<f32>(&device, config, shared.clone()),
        cpal::SampleFormat::I16 => build::<i16>(&device, config, shared.clone()),
        cpal::SampleFormat::I32 => build::<i32>(&device, config, shared.clone()),
        other => bail!("The sound device uses an unsupported format ({other})"),
    }
    .context("The sound device isn't usable")?;
    stream.play()?;
    Ok(stream)
}

fn build<T: cpal::SizedSample + cpal::FromSample<f32>>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    shared: Arc<Shared>,
) -> Result<cpal::Stream, cpal::Error> {
    let channels = config.channels as usize;
    let mut mixer = Mixer::new(config.sample_rate as f32);
    let on_error = shared.clone();
    device.build_output_stream(
        config,
        move |data: &mut [T], _: &_| {
            let levels = shared.levels();
            for frame in data.chunks_mut(channels) {
                let [l, r] = mixer.next(&levels);
                for (i, sample) in frame.iter_mut().enumerate() {
                    *sample = T::from_sample(match (channels, i) {
                        (1, _) => (l + r) * 0.5,
                        (_, 0) => l,
                        (_, 1) => r,
                        _ => 0.0,
                    });
                }
            }
            shared.silent.store(mixer.silent(), Relaxed);
        },
        move |error| {
            use cpal::ErrorKind::*;
            log::warn!("Noise output: {error}");
            if matches!(error.kind(), DeviceNotAvailable | StreamInvalidated) {
                on_error.broken.store(true, Relaxed);
            }
        },
        None,
    )
}

#[cfg(test)]
mod tests {
    use rayon::prelude::*;

    use super::*;

    /// One sound alone at full volume, after its fade-in.
    fn record(index: usize, seconds: usize) -> Vec<[f32; 2]> {
        let mut mixer = Mixer::new(48_000.0);
        mixer.rng = Rng(7);
        let mut levels = [0.0; COUNT];
        levels[index] = 1.0;
        (0..48_000 * (seconds + 1)).map(|_| mixer.next(&levels)).skip(48_000).collect()
    }

    fn rms(s: &[[f32; 2]]) -> f32 {
        (s.iter().map(|s| s[0] * s[0] + s[1] * s[1]).sum::<f32>() / (2 * s.len()) as f32).sqrt()
    }

    #[test]
    fn every_sound_is_audible_and_never_clips() {
        let bad: Vec<String> = SOUNDS
            .par_iter()
            .enumerate()
            .filter(|(i, _)| available(*i))
            .filter_map(|(i, (name, ..))| {
                let s = record(i, 20);
                let peak = s.iter().flatten().fold(0.0f32, |m, v| m.max(v.abs()));
                // Ears hardly notice the lowest notes.
                let mut ear = Filter::new(48_000.0, 250.0, 0.5);
                let heard: Vec<_> = s.iter().map(|s| [ear.high(s[0]), 0.0]).collect();
                let (all, heard) = (rms(&s), rms(&heard));
                let line = format!("{name:12} rms {all:.3} heard {heard:.4} peak {peak:.2}");
                println!("{line}");
                let fine = s.iter().flatten().all(|v| v.is_finite())
                    && (0.01..0.3).contains(&all)
                    && peak < 0.95;
                (!fine).then_some(line)
            })
            .collect();
        assert!(bad.is_empty(), "{bad:#?}");
    }

    /// To listen to or compare them elsewhere: set NOISE_DIR and run with `--ignored`.
    #[test]
    #[ignore]
    fn write_recordings() {
        let dir = std::path::PathBuf::from(std::env::var_os("NOISE_DIR").unwrap());
        (0..COUNT).into_par_iter().for_each(|i| {
            let bytes: Vec<u8> =
                record(i, 40).iter().flatten().flat_map(|s| s.to_le_bytes()).collect();
            // Raw 32-bit floats, 48 kHz, stereo.
            std::fs::write(dir.join(format!("{i:02}.f32")), bytes).unwrap();
        });
    }

    #[test]
    fn binaural_ears_differ_by_the_beat() {
        let hz = |s: &[[f32; 2]], ear: usize| {
            s.windows(2).filter(|w| w[0][ear] < 0.0 && w[1][ear] >= 0.0).count() as f32 / 20.0
        };
        for (i, beat) in [(13, 2.0), (14, 14.0), (15, 0.0)] {
            let s = record(i, 20);
            assert!((hz(&s, 1) - hz(&s, 0) - beat).abs() < 0.11, "{}", SOUNDS[i].0);
        }
    }

    #[test]
    fn clips_loop_without_a_click() {
        if RECORDINGS.is_none() {
            return;
        }
        for (clip, seconds) in [(&CAFE, 19.5), (&PENCIL, 30.0)] {
            assert!((clip.len() as f32 / 48_000.0 - seconds).abs() < 0.05, "{}", clip.len());
            let jump = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs().max((a[1] - b[1]).abs());
            let usual = clip.windows(2).map(|w| jump(w[0], w[1])).fold(0.0, f32::max);
            assert!(jump(clip[clip.len() - 1], clip[0]) < usual * 0.5);
        }
    }

    #[test]
    fn turning_everything_off_fades_to_silence() {
        let mut mixer = Mixer::new(48_000.0);
        (0..48_000).for_each(|_| _ = mixer.next(&[1.0; COUNT]));
        assert!(!mixer.silent());
        (0..48_000).for_each(|_| _ = mixer.next(&[0.0; COUNT]));
        assert!(mixer.silent());
    }
}
