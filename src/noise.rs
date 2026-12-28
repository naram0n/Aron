//! Background sounds, made up while they play: nothing to ship, and no loop to hear.
//! They have their own output, so they play next to the music or without it.

use std::{
    f32::consts::{PI, TAU},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
    },
    thread::Thread,
    time::Duration,
};

use anyhow::{Context as _, Result, bail};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

pub const COUNT: usize = 16;

/// Name, a short explanation, and what to multiply by so that all sound about equally loud.
/// The names are also what the settings remember volumes by.
pub const SOUNDS: [(&str, &str, f32); COUNT] = [
    ("White noise", "", 0.2),
    ("Pink noise", "", 0.42),
    ("Brown noise", "", 1.4),
    ("Rain", "", 0.95),
    ("Thunder", "", 1.6),
    ("Waterfall", "", 0.42),
    ("Ocean waves", "", 1.1),
    ("Wind", "", 1.2),
    ("Leaves", "", 1.6),
    ("Fireplace", "", 2.0),
    ("Café", "", 1.0),
    ("Pencil", "", 1.5),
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

/// A plain room: four echoes per side that feed back, darker each time.
struct Room([[(Vec<f32>, usize, f32); 4]; 2]);
impl Room {
    fn new(rate: f32) -> Self {
        let line = |seconds: f32| (vec![0.0; (rate * seconds) as usize], 0, 0.0);
        Self([
            [0.0297, 0.0371, 0.0411, 0.0437].map(line),
            [0.0313, 0.0359, 0.0423, 0.0451].map(line),
        ])
    }
    fn next(&mut self, x: [f32; 2]) -> [f32; 2] {
        let mut out = [0.0; 2];
        for ((lines, x), out) in self.0.iter_mut().zip(x).zip(&mut out) {
            for (line, at, dark) in lines {
                let echo = line[*at];
                *dark += (echo - *dark) * 0.35;
                line[*at] = x + *dark * 0.8;
                *at = (*at + 1) % line.len();
                *out += echo * 0.25;
            }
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
        8 => Box::new(leaves(r)),
        9 => Box::new(fireplace(r)),
        10 => Box::new(cafe(r)),
        11 => Box::new(pencil(r)),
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

fn thunder(r: f32) -> impl Sound {
    let mut rain = rain(r);
    let mut deep = [Filter::new(r, 90.0, 0.7), Filter::new(r, 90.0, 0.7)];
    let mut crack = [Filter::new(r, 700.0, 0.6), Filter::new(r, 700.0, 0.6)];
    let mut roll = Drift::new(0.1, 1.0, 0.22);
    // Until the next one, its age, strength, length and how close it is.
    let (mut wait, mut age, mut power, mut long, mut near) = (2.0f32, 99.0f32, 0.0, 4.0, 0.0);
    move |rng: &mut Rng| {
        wait -= 1.0 / r;
        age += 1.0 / r;
        if wait <= 0.0 {
            (wait, age) = (rng.range(14.0, 34.0), 0.0);
            (power, long, near) = (rng.range(0.5, 1.0), rng.range(2.5, 5.0), rng.unit());
        }
        let bed = rain.next(rng);
        let roll = roll.next(rng, r);
        let rise = (age / (0.9 - 0.8 * near)).min(1.0);
        let boom = power * rise * rise * (-age / long).exp() * (0.3 + roll);
        let snap = power * near * near * (age / 0.01).min(1.0) * (-age / 0.35).exp() * roll;
        std::array::from_fn(|i| {
            let w = rng.white();
            bed[i] * 0.45 + deep[i].low(w) * boom * 5.0 + crack[i].low(w) * snap * 1.2
        })
    }
}

fn waterfall(r: f32) -> impl Sound {
    let mut pink = [Pink::default(), Pink::default()];
    let mut body = [Filter::new(r, 420.0, 0.5), Filter::new(r, 380.0, 0.5)];
    let mut spray = [Filter::new(r, 2600.0, 0.5), Filter::new(r, 2900.0, 0.5)];
    let mut churn = [Drift::new(0.6, 1.4, 0.09), Drift::new(0.6, 1.4, 0.11)];
    move |rng: &mut Rng| {
        std::array::from_fn(|i| {
            let p = pink[i].next(rng);
            body[i].band(p) * churn[i].next(rng, r) * 1.6
                + spray[i].band(rng.white()) * 0.16
                + p * 0.35
        })
    }
}

fn ocean(r: f32) -> impl Sound {
    struct Wave {
        age: f32,
        long: f32,
        power: f32,
        pan: f32,
        tone: [Filter; 2],
    }
    let tone = || [Filter::new(r, 400.0, 0.6), Filter::new(r, 400.0, 0.6)];
    let mut waves =
        [0.0, 5.5].map(|age| Wave { age, long: 11.0, power: 0.8, pan: 0.5, tone: tone() });
    let mut pink = [Pink::default(), Pink::default()];
    let mut deep = [Filter::new(r, 160.0, 0.6), Filter::new(r, 160.0, 0.6)];
    let mut count = 0u32;
    move |rng: &mut Rng| {
        count = count.wrapping_add(1);
        let p = [pink[0].next(rng), pink[1].next(rng)];
        let mut out = [deep[0].low(p[0]) * 0.4, deep[1].low(p[1]) * 0.4];
        for w in &mut waves {
            w.age += 1.0 / r;
            if w.age >= w.long {
                w.age = 0.0;
                (w.long, w.power, w.pan) =
                    (rng.range(9.0, 14.0), rng.range(0.55, 1.0), rng.range(0.3, 0.7));
            }
            // Swells for a third of its time, breaks, then runs back down the sand.
            let x = w.age / w.long;
            let swell = if x < 0.35 {
                (x / 0.35).powi(3)
            } else {
                let y = (x - 0.35) / 0.65;
                (1.0 - y).powi(2) * (1.0 - y * 0.3)
            };
            if count.is_multiple_of(32) {
                let foam = if x < 0.35 { swell } else { 0.55 + swell * 0.45 };
                w.tone.iter_mut().for_each(|t| t.tune(300.0 + 5200.0 * foam, 0.6));
            }
            let sides = [1.4 - w.pan * 0.8, 0.6 + w.pan * 0.8];
            for i in 0..2 {
                out[i] += w.tone[i].low(p[i]) * swell * w.power * sides[i] * 1.1;
            }
        }
        out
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

fn leaves(r: f32) -> impl Sound {
    let mut gust = Drift::new(0.0, 1.0, 1.8);
    let mut high = [Filter::new(r, 2300.0, 0.6), Filter::new(r, 2700.0, 0.6)];
    let mut soft = [Filter::new(r, 8500.0, 0.6), Filter::new(r, 8500.0, 0.6)];
    let mut breeze = [Filter::new(r, 350.0, 0.7), Filter::new(r, 350.0, 0.7)];
    let mut rustle = [0.0f32; 2];
    move |rng: &mut Rng| {
        let g = gust.next(rng, r).max(0.0);
        std::array::from_fn(|i| {
            // Every leaf that touches another is a tiny burst.
            if rng.unit() < (12.0 + 260.0 * g) / r {
                rustle[i] += rng.unit().powi(2) * (0.35 + g);
            }
            rustle[i] *= 1.0 - 70.0 / r;
            let w = rng.white();
            let hiss = high[i].high(w);
            soft[i].low(hiss * (rustle[i].min(2.0) * 0.32 + g * g * 0.08))
                + breeze[i].low(w) * 0.12 * (0.3 + g)
        })
    }
}

fn fireplace(r: f32) -> impl Sound {
    let mut deep = [Filter::new(r, 130.0, 0.6), Filter::new(r, 130.0, 0.6)];
    let mut air = [Filter::new(r, 900.0, 0.5), Filter::new(r, 900.0, 0.5)];
    let mut flame = Drift::new(0.4, 1.2, 0.35);
    let mut busy = Drift::new(1.0, 14.0, 2.5);
    let mut snap = Filter::new(r, 2500.0, 1.2);
    let (mut level, mut fade, mut pan) = (0.0f32, 0.99f32, 0.5f32);
    move |rng: &mut Rng| {
        let f = flame.next(rng, r);
        if rng.unit() < busy.next(rng, r) / r {
            // Mostly ticks, now and then a real pop.
            level = 0.08 + 0.7 * rng.unit().powi(6);
            fade = (-1.0 / (rng.range(0.0008, 0.005) * r)).exp();
            pan = rng.range(0.2, 0.8);
            snap.tune(rng.range(900.0, 5500.0), 1.2);
        }
        level *= fade;
        let s = snap.band(rng.white() * level) * 1.6;
        let sides = [1.0 - pan, pan];
        std::array::from_fn(|i| {
            let w = rng.white();
            deep[i].low(w) * f * 1.3 + air[i].band(w) * f * 0.05 + s * sides[i] * 1.6
        })
    }
}

fn cafe(r: f32) -> impl Sound {
    /// Says nothing: random vowels in the rhythm of speech.
    struct Voice {
        pitch: f32,
        tune: Drift,
        phase: f32,
        formants: [(Filter, f32, f32); 3],
        /// Loudness now and where it is going; seconds left of the syllable and of the sentence.
        level: f32,
        target: f32,
        syllable: f32,
        sentence: f32,
        hiss: f32,
        pan: f32,
        distance: f32,
    }
    const VOWELS: [[f32; 3]; 7] = [
        [730.0, 1090.0, 2440.0],
        [530.0, 1840.0, 2480.0],
        [390.0, 1990.0, 2550.0],
        [570.0, 840.0, 2410.0],
        [300.0, 870.0, 2240.0],
        [490.0, 1350.0, 1690.0],
        [640.0, 1190.0, 2390.0],
    ];
    let pitches = [98.0, 112.0, 124.0, 138.0, 178.0, 196.0, 215.0, 232.0, 105.0];
    let mut voices: Vec<Voice> = (0..9)
        .map(|i| Voice {
            pitch: pitches[i],
            tune: Drift::new(0.86, 1.18, 0.35),
            phase: 0.0,
            formants: [5.0, 8.0, 9.0].map(|q| (Filter::new(r, 600.0, q), 600.0, 600.0)),
            level: 0.0,
            target: 0.0,
            syllable: 0.0,
            sentence: i as f32 * 0.7 - 3.0,
            hiss: 0.0,
            pan: i as f32 / 8.0,
            distance: [1.0, 0.45, 0.7, 0.4, 0.8, 0.5, 0.35, 0.6, 0.4][i],
        })
        .collect();
    let mut room = Room::new(r);
    let mut dull = [Filter::new(r, 2600.0, 0.6), Filter::new(r, 2600.0, 0.6)];
    let mut hum = [Pink::default(), Pink::default()];
    let mut quiet = [Filter::new(r, 500.0, 0.5), Filter::new(r, 500.0, 0.5)];
    let mut cups = Pings(Vec::with_capacity(24));
    let mut next_cup = 3.0f32;
    let mut count = 0u32;
    move |rng: &mut Rng| {
        count = count.wrapping_add(1);
        let mut dry = [0.0; 2];
        for v in &mut voices {
            v.syllable -= 1.0 / r;
            v.sentence -= 1.0 / r;
            if v.syllable <= 0.0 {
                // Sentences count down to 0, the silence after them to -pause.
                if v.sentence < -rng.range(0.6, 4.0) {
                    v.sentence = rng.range(1.2, 4.5);
                }
                let talking = v.sentence > 0.0;
                v.syllable = rng.range(0.09, 0.24);
                v.target = if talking { rng.range(0.25, 1.0) } else { 0.0 };
                v.hiss = if talking && rng.unit() < 0.35 { 0.5 } else { 0.0 };
                let vowel = VOWELS[(rng.unit() * 7.0) as usize % 7];
                let size = if v.pitch > 160.0 { 1.15 } else { 1.0 };
                for (f, hz) in v.formants.iter_mut().zip(vowel) {
                    f.2 = hz * size * rng.range(0.92, 1.08);
                }
            }
            // A dip at the end of each syllable keeps them apart.
            let target = if v.syllable < 0.03 { v.target * 0.25 } else { v.target };
            v.level += (target - v.level) * 45.0 / r;
            v.hiss *= 1.0 - 28.0 / r;
            v.phase = (v.phase + v.pitch * v.tune.next(rng, r) / r).fract();
            if v.level < 1e-4 {
                continue;
            }
            // Roughly what vocal cords make.
            let cords = (1.0 - v.phase).powi(3) - 0.25 + rng.white() * 0.05;
            let mut s = 0.0;
            for (i, (filter, now, goal)) in v.formants.iter_mut().enumerate() {
                if count.is_multiple_of(32) {
                    *now += (*goal - *now) * (32.0 * 30.0 / r);
                    filter.tune(*now, [5.0, 8.0, 9.0][i]);
                }
                s += filter.band(cords) * [1.0, 0.6, 0.3][i];
            }
            s = (s * v.level + rng.white() * v.hiss * v.level * 0.06) * v.distance;
            dry[0] += s * (1.0 - v.pan * 0.8);
            dry[1] += s * (0.2 + v.pan * 0.8);
        }
        next_cup -= 1.0 / r;
        if next_cup <= 0.0 {
            next_cup = if rng.unit() < 0.35 { rng.range(0.1, 0.3) } else { rng.range(3.0, 11.0) };
            let (hz, pan, level) = (rng.range(1900.0, 3400.0), rng.unit(), rng.range(0.02, 0.07));
            for (part, long) in [(1.0, 0.16), (2.32, 0.1), (3.85, 0.05)] {
                cups.add(r, hz * part, 0.0, long * 2.0, level / part, pan);
            }
        }
        let c = cups.next();
        let echo = room.next([dry[0] + c[0], dry[1] + c[1]]);
        std::array::from_fn(|i| {
            dull[i].low(dry[i] * 0.6 + echo[i]) * 2.4
                + c[i] * 0.6
                + quiet[i].low(hum[i].next(rng)) * 0.07
        })
    }
}

fn pencil(r: f32) -> impl Sound {
    let mut grit = Filter::new(r, 3200.0, 0.8);
    let mut paper = Filter::new(r, 900.0, 0.7);
    let mut grain = Filter::new(r, 140.0, 0.7);
    // Seconds into the stroke, its length and the gap after it; strokes left in the word.
    let (mut age, mut long, mut gap) = (0.0f32, 0.0f32, 0.3f32);
    let (mut strokes, mut words) = (0u32, 0u32);
    let mut force = 0.0;
    let mut count = 0u32;
    move |rng: &mut Rng| {
        age += 1.0 / r;
        count = count.wrapping_add(1);
        if age > long + gap {
            if strokes == 0 {
                (strokes, words) = (3 + (rng.unit() * 9.0) as u32, words + 1);
            }
            strokes -= 1;
            (age, long, force) = (0.0, rng.range(0.05, 0.19), rng.range(0.5, 1.0));
            gap = match (strokes, words) {
                (0, 9..) => {
                    words = 0;
                    rng.range(0.9, 2.2)
                }
                (0, _) => rng.range(0.16, 0.42),
                _ => rng.range(0.01, 0.06),
            };
        }
        // The hand speeds up and slows down again.
        let speed = if age < long { (age / long * PI).sin() } else { 0.0 };
        if count.is_multiple_of(32) {
            grit.tune(1900.0 + 2600.0 * speed * force, 0.8);
        }
        let tooth = 0.45 + grain.low(rng.white()).abs() * 9.0;
        let w = rng.white();
        let tap = force * (-age / 0.003).exp() * 0.35;
        let s = grit.band(w) * speed.powf(0.7) * force * tooth * 0.45
            + paper.band(w * (speed * force * 0.22 + tap));
        [s * 0.9, s]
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
    fn turning_everything_off_fades_to_silence() {
        let mut mixer = Mixer::new(48_000.0);
        (0..48_000).for_each(|_| _ = mixer.next(&[1.0; COUNT]));
        assert!(!mixer.silent());
        (0..48_000).for_each(|_| _ = mixer.next(&[0.0; COUNT]));
        assert!(mixer.silent());
    }
}
