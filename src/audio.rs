//! Decoding, resampling, speed change and output. Runs on its own thread; the rest of the app
//! only sends commands and reads the position.

use std::{
    collections::VecDeque,
    fs::File,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed},
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    time::Duration,
};

use anyhow::{Context as _, Result, anyhow, bail};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use opus_pure::{MAX_PACKET_SAMPLES, OpusDecoder};
use rubato::{Fft, FixedSync, Resampler, audioadapter_buffers::direct::InterleavedSlice};
use symphonia::core::{
    codecs::audio::{AudioDecoder, AudioDecoderOptions, well_known::CODEC_ID_OPUS},
    errors::Error as SymError,
    formats::{FormatReader, SeekMode, SeekTo, TrackType, probe::Hint},
    io::MediaSourceStream,
    units::{Time, TimeBase},
};

/// Decoders need a little audio before a seek target to settle (Opus: RFC 7845, 4.6).
const PREROLL: f64 = 0.1;
const RESAMPLE_CHUNK: usize = 1024;

// ---------------------------------------------------------------- decoding

enum Codec {
    Opus { decoder: Box<OpusDecoder>, channels: usize, gain: f32, block: Vec<f32> },
    Other(Box<dyn AudioDecoder>),
}

/// Reads one file as stereo f32 at the file's own sample rate.
pub struct Source {
    format: Box<dyn FormatReader>,
    codec: Codec,
    track_id: u32,
    time_base: TimeBase,
    pub rate: u32,
    pub duration: Option<f64>,
    /// Everything before this time is decoded but thrown away.
    skip_until: f64,
    song_start: f64,
    scratch: Vec<f32>,
}

impl Source {
    pub fn open(path: &Path) -> Result<Self> {
        let file = File::open(path).with_context(|| format!("Couldn't open {}", path.display()))?;
        let mut hint = Hint::new();
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            hint.with_extension(if ext.eq_ignore_ascii_case("m4r") { "m4a" } else { ext });
        }
        let stream = MediaSourceStream::new(Box::new(file), Default::default());
        let format = symphonia::default::get_probe()
            .probe(&hint, stream, Default::default(), Default::default())
            .context("This file isn't in a format Bassed can play")?;
        let track = format.default_track(TrackType::Audio).context("No audio in this file")?;
        let params =
            track.codec_params.as_ref().and_then(|p| p.audio()).context("No audio in this file")?;
        let rate = params.sample_rate.context("Unknown sample rate")?;
        let time_base = track
            .time_base
            .or_else(|| TimeBase::try_from_recip(rate))
            .context("Unknown time base")?;
        let duration = track
            .duration
            .and_then(|d| time_base.calc_duration(d))
            .map(|t| t.as_secs_f64())
            .or_else(|| track.num_frames.map(|n| n as f64 / f64::from(rate)));
        let track_id = track.id;
        // Opus files begin with samples that aren't part of the song. Other formats leave them out.
        let song_start = if params.codec == CODEC_ID_OPUS {
            let first = time_base.calc_time(track.start_ts).map_or(0.0, |t| t.as_secs_f64());
            first + f64::from(track.delay.unwrap_or(0)) / f64::from(rate)
        } else {
            f64::MIN
        };
        let codec = if params.codec == CODEC_ID_OPUS {
            let channels = params.channels.as_ref().map_or(2, |c| c.count());
            if channels > 2 {
                bail!("Surround Opus files aren't supported");
            }
            // OpusHead stores its output gain as a Q7.8 decibel value at byte 16.
            let gain = params
                .extra_data
                .as_deref()
                .and_then(|head| head.get(16..18))
                .map_or(0, |b| i16::from_le_bytes([b[0], b[1]]));
            Codec::Opus {
                decoder: Box::new(
                    OpusDecoder::new(48_000, channels).map_err(|e| anyhow!("{e:?}"))?,
                ),
                channels,
                gain: 10f32.powf(f32::from(gain) / 256.0 / 20.0),
                block: vec![0.0; MAX_PACKET_SAMPLES * channels],
            }
        } else {
            Codec::Other(
                symphonia::default::get_codecs()
                    .make_audio_decoder(params, &AudioDecoderOptions::default())
                    .context("This file isn't in a format Bassed can play")?,
            )
        };
        Ok(Self {
            format,
            codec,
            track_id,
            time_base,
            rate,
            duration,
            skip_until: song_start,
            song_start,
            scratch: Vec::new(),
        })
    }

    pub fn seek(&mut self, seconds: f64) -> Result<()> {
        let from = if seconds > 0.0 { seconds + self.song_start.max(0.0) } else { self.song_start };
        let time = Time::try_from_secs_f64((seconds - PREROLL).max(0.0)).context("Bad position")?;
        self.format
            .seek(SeekMode::Accurate, SeekTo::Time { time, track_id: Some(self.track_id) })
            .context("Couldn't seek")?;
        match &mut self.codec {
            Codec::Opus { decoder, .. } => decoder.reset_state().map_err(|e| anyhow!("{e:?}"))?,
            Codec::Other(decoder) => decoder.reset(),
        }
        self.skip_until = from;
        Ok(())
    }

    /// Appends the next stereo samples to `out`. Returns false at the end of the file.
    pub fn read(&mut self, out: &mut Vec<f32>) -> Result<bool> {
        loop {
            let packet = match self.format.next_packet() {
                Ok(Some(p)) => p,
                Ok(None) | Err(SymError::ResetRequired) => return Ok(false),
                // A cut-off file ends early instead of failing.
                Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                    return Ok(false);
                }
                Err(e) => return Err(e.into()),
            };
            if packet.track_id != self.track_id {
                continue;
            }
            self.scratch.clear();
            let channels = match &mut self.codec {
                Codec::Opus { decoder, channels, gain, block } => {
                    // One damaged packet shouldn't stop the song.
                    let Ok(n) = decoder.decode(&packet.data, MAX_PACKET_SAMPLES, block) else {
                        continue;
                    };
                    let start = (packet.trim_start.get() as usize).min(n);
                    let end = n.saturating_sub(packet.trim_end.get() as usize).max(start);
                    self.scratch.extend(
                        block[start * *channels..end * *channels].iter().map(|s| s * *gain),
                    );
                    *channels
                }
                Codec::Other(decoder) => match decoder.decode(&packet) {
                    Ok(audio) => {
                        audio.copy_to_vec_interleaved(&mut self.scratch);
                        audio.spec().channels().count()
                    }
                    Err(SymError::DecodeError(_) | SymError::IoError(_)) => continue,
                    Err(e) => return Err(e.into()),
                },
            };
            if channels == 0 || self.scratch.is_empty() {
                continue;
            }
            let mut skip = 0;
            if self.skip_until > f64::MIN {
                let start = self.time_base.calc_time(packet.pts).map_or(0.0, |t| t.as_secs_f64());
                let frames = self.scratch.len() / channels;
                skip = ((self.skip_until - start) * f64::from(self.rate)).round().max(0.0) as usize;
                if skip >= frames {
                    continue;
                }
                self.skip_until = f64::MIN;
            }
            for frame in self.scratch.chunks_exact(channels).skip(skip) {
                out.extend(to_stereo(frame));
            }
            return Ok(true);
        }
    }
}

fn to_stereo(frame: &[f32]) -> [f32; 2] {
    match *frame {
        [m] => [m, m],
        [l, r] => [l, r],
        // Fold centre and surround in at -3 dB, then scale so nothing clips.
        [l, r, c, ref rest @ ..] => {
            let (mut left, mut right) = (l + c * 0.707, r + c * 0.707);
            for (i, s) in rest.iter().skip(1).enumerate() {
                if i % 2 == 0 { left += s * 0.707 } else { right += s * 0.707 }
            }
            [left * 0.414, right * 0.414]
        }
        [] => [0.0, 0.0],
    }
}

// ---------------------------------------------------------------- speed change

/// Changes speed without changing pitch (WSOLA): overlaps short windows, picking the start of each
/// one so that it lines up with where the previous one was heading.
struct Stretch {
    speed: f64,
    input: VecDeque<[f32; 2]>,
    /// Where the next window should ideally start, in input frames.
    next: f64,
    /// What would have followed the previous window; the next one is matched and blended with it.
    tail: Vec<[f32; 2]>,
    hop: usize,
    search: usize,
}

impl Stretch {
    fn new(rate: u32, speed: f64) -> Self {
        let hop = rate as usize / 50;
        Self { speed, input: VecDeque::new(), next: 0.0, tail: Vec::new(), hop, search: hop / 2 }
    }

    fn process(&mut self, samples: &[f32], out: &mut Vec<f32>, flush: bool) {
        self.input.extend(samples.as_chunks::<2>().0);
        loop {
            let ideal = self.next as usize;
            if self.input.len() < ideal + self.search + 2 * self.hop {
                break;
            }
            let input = self.input.make_contiguous();
            let start = if self.tail.is_empty() {
                ideal
            } else {
                best_match(
                    input,
                    &self.tail,
                    ideal.saturating_sub(self.search),
                    ideal + self.search,
                )
            };
            for i in 0..self.hop {
                let new = input[start + i];
                let frame = match self.tail.get(i) {
                    Some(old) => {
                        let t = i as f32 / self.hop as f32;
                        [old[0] + (new[0] - old[0]) * t, old[1] + (new[1] - old[1]) * t]
                    }
                    None => new,
                };
                out.extend(frame);
            }
            self.tail = input[start + self.hop..start + 2 * self.hop].to_vec();
            self.next += self.hop as f64 * self.speed;
            let used = (self.next as usize).saturating_sub(self.search).min(self.input.len());
            self.input.drain(..used);
            self.next -= used as f64;
        }
        if flush {
            out.extend(self.tail.drain(..).flatten());
        }
    }
}

fn best_match(input: &[[f32; 2]], tail: &[[f32; 2]], from: usize, to: usize) -> usize {
    let score = |at: usize, step: usize| {
        let (mut dot, mut energy) = (0.0f32, 1e-9f32);
        for (a, b) in input[at..at + tail.len()].iter().zip(tail).step_by(step) {
            let (x, y) = (a[0] + a[1], b[0] + b[1]);
            dot += x * y;
            energy += x * x;
        }
        dot / energy.sqrt()
    };
    let best = |range: &mut dyn Iterator<Item = usize>, step| {
        range.map(|i| (score(i, step), i)).max_by(|a, b| a.0.total_cmp(&b.0)).map_or(from, |b| b.1)
    };
    let coarse = best(&mut (from..to).step_by(8), 8);
    best(&mut (coarse.saturating_sub(8).max(from)..(coarse + 8).min(to)), 2)
}

// ---------------------------------------------------------------- file -> device-rate samples

struct Pipeline {
    source: Source,
    resampler: Option<Fft<f32>>,
    stretch: Option<Stretch>,
    pending: Vec<f32>,
    resampled: Vec<f32>,
    /// Frames the resampler emits before the first real one.
    delay: usize,
    finished: bool,
}

impl Pipeline {
    fn new(mut source: Source, position: f64, device_rate: u32, speed: f64) -> Result<Self> {
        if position > 0.0 {
            source.seek(position)?;
        }
        let resampler = if source.rate == device_rate {
            None
        } else {
            Some(Fft::new(
                source.rate as usize,
                device_rate as usize,
                RESAMPLE_CHUNK,
                2,
                FixedSync::Input,
            )?)
        };
        Ok(Self {
            delay: resampler.as_ref().map_or(0, |r| r.output_delay()),
            stretch: ((speed - 1.0).abs() > 0.001).then(|| Stretch::new(device_rate, speed)),
            source,
            resampler,
            pending: Vec::new(),
            resampled: Vec::new(),
            finished: false,
        })
    }

    fn fill(&mut self, out: &mut Vec<f32>) -> Result<()> {
        self.finished = !self.source.read(&mut self.pending)?;
        self.resampled.clear();
        if let Some(resampler) = &mut self.resampler {
            if self.finished {
                // Push the last real samples through the resampler.
                let extra = resampler.input_frames_next() * 2 * 2;
                self.pending.resize(self.pending.len() + extra, 0.0);
            }
            let mut used = 0;
            loop {
                let need = resampler.input_frames_next();
                if self.pending.len() - used < need * 2 {
                    break;
                }
                let start = self.resampled.len();
                let room = resampler.output_frames_next();
                self.resampled.resize(start + room * 2, 0.0);
                let input = InterleavedSlice::new(&self.pending[used..used + need * 2], 2, need)?;
                let mut output = InterleavedSlice::new_mut(&mut self.resampled[start..], 2, room)?;
                let (read, wrote) = resampler.process_into_buffer(&input, &mut output, None)?;
                self.resampled.truncate(start + wrote * 2);
                used += read * 2;
            }
            self.pending.drain(..used);
            let drop = self.delay.min(self.resampled.len() / 2);
            self.resampled.drain(..drop * 2);
            self.delay -= drop;
        } else {
            self.resampled.append(&mut self.pending);
        }
        match &mut self.stretch {
            Some(s) => s.process(&self.resampled, out, self.finished),
            None => out.extend_from_slice(&self.resampled),
        }
        Ok(())
    }
}

// ---------------------------------------------------------------- output thread

enum Cmd {
    Load { path: PathBuf, position: f64, play: bool },
    Play,
    Pause,
    Seek(f64),
    Speed(f64),
    Stop,
}

pub enum Event {
    /// The song played to its end.
    Ended,
    /// The song couldn't be played.
    Failed { path: PathBuf, error: String },
}

/// Shared with the real-time audio callback, so only atomics.
#[derive(Default)]
struct Shared {
    /// f64 bits: position of the song when `played` was last reset.
    base: AtomicU64,
    /// Output frames played since then.
    played: AtomicU64,
    speed: AtomicU64,
    rate: AtomicU32,
    volume: AtomicU32,
    playing: AtomicBool,
    /// Gain reached zero after a pause.
    silent: AtomicBool,
    broken: AtomicBool,
}

#[derive(Clone)]
pub struct Engine {
    tx: Sender<Cmd>,
    shared: Arc<Shared>,
}

impl Engine {
    pub fn start(on_event: impl Fn(Event) + Send + 'static) -> Self {
        let (tx, rx) = channel();
        let shared = Arc::new(Shared::default());
        shared.speed.store(1f64.to_bits(), Relaxed);
        shared.volume.store(0.5f32.to_bits(), Relaxed);
        shared.silent.store(true, Relaxed);
        let for_thread = shared.clone();
        std::thread::Builder::new()
            .name("audio".into())
            .spawn(move || Worker::new(for_thread, on_event).run(rx))
            .expect("can't start the audio thread");
        Self { tx, shared }
    }

    fn send(&self, cmd: Cmd) {
        let _ = self.tx.send(cmd);
    }
    pub fn load(&self, path: PathBuf, position: f64, play: bool) {
        // Shown until the audio thread catches up, so the seek bar doesn't jump back.
        self.shared.base.store(position.to_bits(), Relaxed);
        self.shared.played.store(0, Relaxed);
        self.send(Cmd::Load { path, position, play });
    }
    pub fn play(&self) {
        self.send(Cmd::Play);
    }
    pub fn pause(&self) {
        self.send(Cmd::Pause);
    }
    pub fn stop(&self) {
        self.send(Cmd::Stop);
    }
    pub fn seek(&self, seconds: f64) {
        self.shared.base.store(seconds.to_bits(), Relaxed);
        self.shared.played.store(0, Relaxed);
        self.send(Cmd::Seek(seconds));
    }
    pub fn set_speed(&self, speed: f64) {
        self.send(Cmd::Speed(speed));
    }
    pub fn set_volume(&self, volume: f32) {
        // Squared, because loudness is perceived roughly logarithmically.
        self.shared.volume.store((volume * volume).to_bits(), Relaxed);
    }
    pub fn position(&self) -> f64 {
        self.shared.position()
    }
}

impl Shared {
    fn position(&self) -> f64 {
        let rate = self.rate.load(Relaxed).max(1);
        f64::from_bits(self.base.load(Relaxed))
            + self.played.load(Relaxed) as f64 / f64::from(rate)
                * f64::from_bits(self.speed.load(Relaxed))
    }
}

struct Output {
    stream: cpal::Stream,
    ring: rtrb::Producer<f32>,
    rate: u32,
    capacity: usize,
}

struct Worker<F> {
    shared: Arc<Shared>,
    on_event: F,
    output: Option<Output>,
    running: bool,
    song: Option<(PathBuf, Pipeline)>,
    speed: f64,
    /// Decoded, waiting for room in the ring.
    ready: Vec<f32>,
}

impl<F: Fn(Event)> Worker<F> {
    fn new(shared: Arc<Shared>, on_event: F) -> Self {
        Self {
            shared,
            on_event,
            output: None,
            running: false,
            song: None,
            speed: 1.0,
            ready: Vec::new(),
        }
    }

    fn run(mut self, rx: Receiver<Cmd>) {
        loop {
            let busy = self.shared.playing.load(Relaxed) && self.song.is_some();
            let fading = self.running && !self.shared.silent.load(Relaxed);
            let cmd = if busy || fading {
                match rx.recv_timeout(Duration::from_millis(15)) {
                    Ok(cmd) => Some(cmd),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            } else {
                // Nothing to do: let the sound device sleep and wait without using any CPU.
                if let Some(output) = self.output.as_ref().filter(|_| self.running) {
                    let _ = output.stream.pause();
                    self.running = false;
                }
                match rx.recv() {
                    Ok(cmd) => Some(cmd),
                    Err(_) => return,
                }
            };
            if let Some(mut cmd) = cmd {
                // Skipping quickly queues several loads; only the last one matters.
                while matches!(cmd, Cmd::Load { .. } | Cmd::Seek(_)) {
                    match rx.try_recv() {
                        Ok(next)
                            if matches!(next, Cmd::Load { .. })
                                || matches!((&cmd, &next), (Cmd::Seek(_), Cmd::Seek(_))) =>
                        {
                            cmd = next
                        }
                        Ok(next) => {
                            self.handle(cmd);
                            cmd = next;
                        }
                        Err(_) => break,
                    }
                }
                self.handle(cmd);
            }
            if self.shared.broken.swap(false, Relaxed) {
                // The sound device went away or changed. Continue on the new default one.
                let position = self.shared.position();
                self.output = None;
                self.running = false;
                self.restart_at(position);
            }
            if self.shared.playing.load(Relaxed) {
                self.pump();
            }
        }
    }

    fn handle(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Load { path, position, play } => {
                self.song = None;
                self.shared.playing.store(play, Relaxed);
                self.open(path, position);
            }
            Cmd::Play => {
                if self.song.is_some() {
                    self.shared.playing.store(true, Relaxed);
                }
            }
            Cmd::Pause => self.shared.playing.store(false, Relaxed),
            Cmd::Seek(seconds) => self.restart_at(seconds),
            Cmd::Speed(speed) => {
                let position = self.shared.position();
                self.speed = speed;
                self.restart_at(position);
            }
            Cmd::Stop => {
                self.fade_out();
                self.shared.playing.store(false, Relaxed);
                self.song = None;
                self.output = None;
                self.running = false;
                self.shared.base.store(0f64.to_bits(), Relaxed);
                self.shared.played.store(0, Relaxed);
            }
        }
    }

    fn restart_at(&mut self, seconds: f64) {
        if let Some((path, _)) = self.song.take() {
            self.open(path, seconds);
        }
    }

    fn open(&mut self, path: PathBuf, position: f64) {
        if let Err(e) = self.try_open(&path, position) {
            self.fail(path, e);
        }
    }

    /// Lets the old sound fade out, since cutting it off would click.
    fn fade_out(&mut self) {
        if self.running {
            let playing = self.shared.playing.swap(false, Relaxed);
            for _ in 0..20 {
                if self.shared.silent.load(Relaxed) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            self.shared.playing.store(playing, Relaxed);
        }
    }

    fn try_open(&mut self, path: &Path, position: f64) -> Result<()> {
        self.fade_out();
        // A fresh output drops whatever the old one still had queued.
        let output = open_output(&self.shared)?;
        let source = Source::open(path)?;
        let position = match source.duration {
            Some(d) => position.clamp(0.0, (d - 0.1).max(0.0)),
            None => position.max(0.0),
        };
        let pipeline = Pipeline::new(source, position, output.rate, self.speed)?;
        self.shared.rate.store(output.rate, Relaxed);
        self.shared.speed.store(self.speed.to_bits(), Relaxed);
        self.shared.base.store(position.to_bits(), Relaxed);
        self.shared.played.store(0, Relaxed);
        self.output = Some(output);
        self.running = false;
        self.ready.clear();
        self.song = Some((path.to_path_buf(), pipeline));
        Ok(())
    }

    fn fail(&mut self, path: PathBuf, error: anyhow::Error) {
        self.shared.playing.store(false, Relaxed);
        self.song = None;
        (self.on_event)(Event::Failed { path, error: format!("{error:#}") });
    }

    /// Keeps the ring full, starts the device once there is something to play, spots the end.
    fn pump(&mut self) {
        let (Some((path, pipeline)), Some(output)) = (&mut self.song, &mut self.output) else {
            return;
        };
        loop {
            let n = output.ring.slots().min(self.ready.len()) & !1;
            for sample in self.ready.drain(..n) {
                let _ = output.ring.push(sample);
            }
            if !self.ready.is_empty() || pipeline.finished {
                break;
            }
            if let Err(e) = pipeline.fill(&mut self.ready) {
                let path = path.clone();
                return self.fail(path, e);
            }
        }
        if !self.running {
            if let Err(e) = output.stream.play() {
                let path = path.clone();
                return self.fail(path, e.into());
            }
            self.running = true;
        }
        if pipeline.finished && self.ready.is_empty() && output.ring.slots() == output.capacity {
            self.shared.playing.store(false, Relaxed);
            self.song = None;
            (self.on_event)(Event::Ended);
        }
    }
}

fn open_output(shared: &Arc<Shared>) -> Result<Output> {
    let device = cpal::default_host().default_output_device().context("No sound output device")?;
    let config = device.default_output_config().context("The sound device isn't usable")?;
    let format = config.sample_format();
    let config: cpal::StreamConfig = config.into();
    let rate = config.sample_rate;
    // 0.4 s: long enough to ride out a busy system.
    let capacity = rate as usize * 2 * 2 / 5;
    let (ring, consumer) = rtrb::RingBuffer::new(capacity);
    let stream = match format {
        cpal::SampleFormat::F32 => build::<f32>(&device, config, consumer, shared.clone()),
        cpal::SampleFormat::I16 => build::<i16>(&device, config, consumer, shared.clone()),
        cpal::SampleFormat::I32 => build::<i32>(&device, config, consumer, shared.clone()),
        other => bail!("The sound device uses an unsupported format ({other})"),
    }
    .context("The sound device isn't usable")?;
    Ok(Output { stream, ring, rate, capacity })
}

fn build<T: cpal::SizedSample + cpal::FromSample<f32>>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    mut ring: rtrb::Consumer<f32>,
    shared: Arc<Shared>,
) -> Result<cpal::Stream, cpal::Error> {
    let channels = config.channels as usize;
    // Volume changes, pausing and resuming glide instead of clicking.
    let step = 1.0 / (config.sample_rate as f32 * 0.08);
    let mut gain = 0.0f32;
    let on_error = shared.clone();
    device.build_output_stream(
        config,
        move |data: &mut [T], _: &_| {
            let playing = shared.playing.load(Relaxed);
            let target = if playing { f32::from_bits(shared.volume.load(Relaxed)) } else { 0.0 };
            let mut frames = 0;
            for frame in data.chunks_mut(channels) {
                gain += (target - gain).clamp(-step, step);
                let (mut l, mut r) = (0.0, 0.0);
                if (playing || gain > 0.0) && ring.slots() >= 2 {
                    l = ring.pop().unwrap_or(0.0) * gain;
                    r = ring.pop().unwrap_or(0.0) * gain;
                    frames += 1;
                }
                for (i, sample) in frame.iter_mut().enumerate() {
                    *sample = T::from_sample(match (channels, i) {
                        (1, _) => (l + r) * 0.5,
                        (_, 0) => l,
                        (_, 1) => r,
                        _ => 0.0,
                    });
                }
            }
            shared.played.fetch_add(frames, Relaxed);
            shared.silent.store(!playing && gain <= 0.0, Relaxed);
        },
        move |error| {
            use cpal::ErrorKind::*;
            log::warn!("Sound output: {error}");
            if matches!(error.kind(), DeviceNotAvailable | StreamInvalidated) {
                on_error.broken.store(true, Relaxed);
            }
        },
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(rate: u32, hz: f32, seconds: f32) -> Vec<f32> {
        (0..(rate as f32 * seconds) as usize)
            .flat_map(|i| {
                let s = (i as f32 * hz * std::f32::consts::TAU / rate as f32).sin() * 0.5;
                [s, s]
            })
            .collect()
    }

    fn pitch(samples: &[f32], rate: u32) -> f32 {
        let left: Vec<f32> = samples.iter().step_by(2).copied().collect();
        let crossings = left.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
        crossings as f32 * rate as f32 / left.len() as f32
    }

    #[test]
    fn stretch_changes_length_but_not_pitch() {
        let input = sine(48_000, 440.0, 4.0);
        for speed in [0.5, 1.5, 2.0, 4.0] {
            let mut out = Vec::new();
            let mut stretch = Stretch::new(48_000, speed);
            for chunk in input.chunks(2048) {
                stretch.process(chunk, &mut out, false);
            }
            stretch.process(&[], &mut out, true);
            let ratio = input.len() as f64 / out.len() as f64;
            assert!((ratio / speed - 1.0).abs() < 0.05, "speed {speed}: got {ratio}");
            let hz = pitch(&out, 48_000);
            assert!((hz - 440.0).abs() < 8.0, "speed {speed}: pitch became {hz}");
        }
    }

    #[test]
    fn surround_folds_down_without_clipping() {
        assert_eq!(to_stereo(&[0.5]), [0.5, 0.5]);
        let [l, r] = to_stereo(&[1.0; 6]);
        assert!(l <= 1.0 && r <= 1.0);
    }
}
