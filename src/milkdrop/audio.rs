//! WASAPI loopback capture and MilkDrop's loudness analysis.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;
use windows::core::{PWSTR, Result};

pub const RAW: usize = 576;
/// Samples left after aligning each frame's waveform with the previous one.
pub const SAMPLES: usize = 480;
pub const FREQS: usize = 512;
const NFREQ: usize = FREQS * 2;
/// From mmreg.h
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;

struct Ring {
    pcm: VecDeque<[f32; 2]>,
    last: Instant,
}

pub struct Capture(Arc<Mutex<Ring>>);

impl Capture {
    pub fn start() -> Self {
        let ring = Arc::new(Mutex::new(Ring {
            pcm: VecDeque::from(vec![[0.0; 2]; RAW]),
            last: Instant::now(),
        }));
        let r = ring.clone();
        std::thread::spawn(move || {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            // Until nobody reads it any more.
            while Arc::strong_count(&r) > 1 {
                // Ends on device errors and when the default output changes; then reopen.
                if let Err(e) = unsafe { capture(&r) } {
                    log::warn!("audio: {e}");
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        });
        Capture(ring)
    }

    /// The latest samples scaled to -128..128, or silence if playback stopped.
    pub fn read(&self) -> [[f32; RAW]; 2] {
        let r = self.0.lock().unwrap();
        let mut out = [[0.0; RAW]; 2];
        // Loopback delivers no packets at all while nothing is playing.
        if r.last.elapsed() < Duration::from_millis(200) {
            for (i, s) in r.pcm.iter().enumerate() {
                out[0][i] = s[0] * 128.0;
                out[1][i] = s[1] * 128.0;
            }
        }
        out
    }
}

unsafe fn device_id(d: &IMMDevice) -> Result<String> {
    unsafe {
        let p: PWSTR = d.GetId()?;
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as _));
        Ok(s)
    }
}

unsafe fn capture(ring: &Arc<Mutex<Ring>>) -> Result<()> {
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = devices.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let id = device_id(&device)?;
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        // A fixed format, converted by Windows: the loudness bands assume about 48 kHz.
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_IEEE_FLOAT,
            nChannels: 2,
            nSamplesPerSec: 48_000,
            nAvgBytesPerSec: 48_000 * 8,
            nBlockAlign: 8,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        let flags = AUDCLNT_STREAMFLAGS_LOOPBACK
            | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
            | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 2_000_000, 0, &format, None)?; // 200 ms
        let cap: IAudioCaptureClient = client.GetService()?;
        client.Start()?;
        let mut checked = Instant::now();
        while Arc::strong_count(ring) > 1 {
            std::thread::sleep(Duration::from_millis(4));
            while cap.GetNextPacketSize()? > 0 {
                let (mut data, mut n, mut flags) = (std::ptr::null_mut(), 0, 0);
                cap.GetBuffer(&mut data, &mut n, &mut flags, None, None)?;
                let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
                let mut r = ring.lock().unwrap();
                for i in 0..n as usize {
                    r.pcm.pop_front();
                    r.pcm.push_back(if silent { [0.0; 2] } else { *(data as *const [f32; 2]).add(i) });
                }
                r.last = Instant::now();
                drop(r);
                cap.ReleaseBuffer(n)?;
            }
            if checked.elapsed() > Duration::from_secs(1) {
                checked = Instant::now();
                if device_id(&devices.GetDefaultAudioEndpoint(eRender, eConsole)?)? != id {
                    return Ok(());
                }
            }
        }
        Ok(())
    }
}

/// One frame of analysed audio.
#[derive(Clone)]
pub struct Sound {
    pub wave: [[f32; RAW]; 2],
    pub spec: [[f32; FREQS]; 2],
    /// Undamped left spectrum, used for the loudness bands and spectrum waveforms.
    pub spec_left: [f32; FREQS],
    pub imm_rel: [f32; 3],
    pub avg_rel: [f32; 3],
    avg: [f32; 3],
    long_avg: [f32; 3],
    old: [[f32; SAMPLES]; 2],
    frames: u32,
}

impl Default for Sound {
    fn default() -> Self {
        Sound {
            wave: [[0.0; RAW]; 2],
            spec: [[0.0; FREQS]; 2],
            spec_left: [0.0; FREQS],
            imm_rel: [1.0; 3],
            avg_rel: [1.0; 3],
            avg: [0.0; 3],
            long_avg: [0.0; 3],
            old: [[0.0; SAMPLES]; 2],
            frames: 0,
        }
    }
}

impl Sound {
    pub fn update(&mut self, raw: [[f32; RAW]; 2], fps: f32) {
        self.wave = raw;
        for ch in 0..2 {
            let w = &raw[ch];
            let damped = std::array::from_fn(|i| 0.5 * (w[i] + w[i.saturating_sub(1)]));
            self.spec[ch] = spectrum(&damped);
            // Slide the window to where it best matches the last frame, so waves look steady.
            let error = |o: usize| -> f32 {
                let mid = SAMPLES / 4..SAMPLES * 3 / 4;
                mid.map(|i| (w[i + o] - self.old[ch][i]).abs()).sum()
            };
            let best = (0..=RAW - SAMPLES).min_by(|&a, &b| error(a).total_cmp(&error(b))).unwrap();
            self.wave[ch].copy_within(best.., 0);
            self.old[ch].copy_from_slice(&self.wave[ch][..SAMPLES]);
        }
        self.spec_left = spectrum(&self.wave[0]);
        let rate = |r: f32| r.powf(30.0 / fps.max(1.0));
        for i in 0..3 {
            let imm: f32 = self.spec_left[FREQS * i / 6..FREQS * (i + 1) / 6].iter().sum();
            let r = rate(if imm > self.avg[i] { 0.2 } else { 0.5 });
            self.avg[i] = self.avg[i] * r + imm * (1.0 - r);
            let r = rate(if self.frames < 50 { 0.9 } else { 0.992 });
            self.long_avg[i] = self.long_avg[i] * r + imm * (1.0 - r);
            let loud = self.long_avg[i] >= 0.001;
            self.imm_rel[i] = if loud { imm / self.long_avg[i] } else { 1.0 };
            self.avg_rel[i] = if loud { self.avg[i] / self.long_avg[i] } else { 1.0 };
        }
        self.frames += 1;
    }
}

/// Windowed, zero-padded, equalised magnitude spectrum.
fn spectrum(wave: &[f32; RAW]) -> [f32; FREQS] {
    use std::f32::consts::{FRAC_PI_2, PI, TAU};
    let mut re = [0.0f32; NFREQ];
    let mut im = [0.0f32; NFREQ];
    for i in 0..RAW {
        let envelope = 0.5 + 0.5 * (i as f32 / RAW as f32 * TAU - FRAC_PI_2).sin();
        re[i.reverse_bits() >> (usize::BITS - NFREQ.trailing_zeros())] = wave[i] * envelope;
    }
    let mut size = 2;
    while size <= NFREQ {
        let half = size / 2;
        for m in 0..half {
            let (wi, wr) = (-PI * m as f32 / half as f32).sin_cos();
            for i in (m..NFREQ).step_by(size) {
                let j = i + half;
                let (tr, ti) = (wr * re[j] - wi * im[j], wr * im[j] + wi * re[j]);
                (re[j], im[j]) = (re[i] - tr, im[i] - ti);
                re[i] += tr;
                im[i] += ti;
            }
        }
        size *= 2;
    }
    std::array::from_fn(|i| {
        let equalize = -0.02 * ((FREQS - i) as f32 / FREQS as f32).ln();
        equalize * re[i].hypot(im[i])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spectrum_peaks_at_the_tone() {
        let bin = 100.0;
        let wave = std::array::from_fn(|i| (i as f32 * bin / NFREQ as f32 * std::f32::consts::TAU).sin());
        let s = spectrum(&wave);
        let peak = (0..FREQS).max_by(|&a, &b| s[a].total_cmp(&s[b])).unwrap();
        assert!(peak.abs_diff(100) <= 1, "{peak}");
    }

    #[test]
    fn steady_sound_is_relative_one_and_silence_is_safe() {
        let mut s = Sound::default();
        s.update([[0.0; RAW]; 2], 60.0);
        assert_eq!(s.imm_rel, [1.0; 3]);
        for _ in 0..600 {
            s.update(std::array::from_fn(|_| std::array::from_fn(|i| (i as f32 * 0.3).sin() * 50.0)), 60.0);
        }
        assert!((s.imm_rel[0] - 1.0).abs() < 0.1, "{:?}", s.imm_rel);
    }

    /// Run while something is playing: `cargo test -- --ignored`
    #[test]
    #[ignore]
    fn hears_what_windows_plays() {
        let c = Capture::start();
        let peak = (0..60)
            .map(|_| {
                std::thread::sleep(Duration::from_millis(50));
                c.read().iter().flatten().fold(0.0f32, |m, v| m.max(v.abs()))
            })
            .fold(0.0, f32::max);
        assert!(peak > 0.01, "heard only silence");
        println!("peak {peak}");
    }
}
