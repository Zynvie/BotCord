//! The microphone: captured with cpal, gated by voice activity or push to
//! talk, and read by the call as a live track.

use std::{
    collections::VecDeque,
    io::{self, Read, Seek, SeekFrom},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use cpal::{
    SampleFormat, SizedSample, Stream,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use symphonia::core::io::MediaSource;

/// How long the gate stays open after the voice drops below the threshold,
/// so it doesn't cut off the ends of words.
const HOLD: Duration = Duration::from_millis(400);
/// The most audio kept waiting, so a slow reader doesn't fall behind.
const MAX_BUFFERED: Duration = Duration::from_millis(200);
/// Audio from just before the gate opened, so the first sound isn't lost.
const PRE_ROLL: Duration = Duration::from_millis(60);
/// What the level reads with no sound at all.
pub const SILENCE_DB: f32 = -100.;

/// How the microphone is used.
#[derive(Debug, Clone, PartialEq)]
pub struct MicSettings {
    /// A device by name, or the system's default.
    pub device: Option<String>,
    /// From 0 to 2, where 1 leaves it as it is.
    pub volume: f32,
    /// Sends only while the push-to-talk key is held, instead of whenever
    /// it's loud enough.
    pub push_to_talk: bool,
    /// How loud, in dBFS, sound must be to send in voice activity mode.
    pub threshold_db: f32,
    /// Takes background noise out with RNNoise before anything else.
    pub noise_suppression: bool,
}

impl Default for MicSettings {
    fn default() -> Self {
        Self { device: None, volume: 1., push_to_talk: false, threshold_db: -50., noise_suppression: true }
    }
}

/// RNNoise's frame: 10 ms at 48 kHz.
const FRAME: usize = nnnoiseless::DenoiseState::FRAME_SIZE;

/// Takes background noise out of the microphone with RNNoise, one
/// denoiser per channel. RNNoise only works at 48 kHz, so other rates pass
/// through as they are. The audio comes out one frame late.
#[derive(Default)]
pub(crate) struct Denoiser {
    states: Vec<Box<nnnoiseless::DenoiseState<'static>>>,
    /// Samples waiting for a whole frame, per channel, scaled as RNNoise
    /// wants them: like 16-bit audio.
    waiting: Vec<Vec<f32>>,
    ready: VecDeque<f32>,
}

impl Denoiser {
    pub(crate) fn process(&mut self, samples: &mut [f32], channels: usize, rate: u32) {
        if rate != 48_000 || channels == 0 {
            return;
        }
        if self.states.len() != channels {
            self.states = (0..channels).map(|_| nnnoiseless::DenoiseState::new()).collect();
            self.waiting = vec![Vec::with_capacity(FRAME * 2); channels];
            self.ready = std::iter::repeat_n(0., FRAME * channels).collect();
        }
        for frame in samples.chunks(channels) {
            for (channel, sample) in frame.iter().enumerate() {
                self.waiting[channel].push(sample * 32768.);
            }
        }
        let mut cleaned = vec![[0f32; FRAME]; channels];
        while self.waiting[0].len() >= FRAME {
            for (channel, state) in self.states.iter_mut().enumerate() {
                state.process_frame(&mut cleaned[channel], &self.waiting[channel][..FRAME]);
                self.waiting[channel].drain(..FRAME);
            }
            for at in 0..FRAME {
                self.ready.extend(cleaned.iter().map(|channel| channel[at] / 32768.));
            }
        }
        for sample in samples {
            *sample = self.ready.pop_front().unwrap_or(0.);
        }
    }
}

/// The names of the microphones and other inputs.
pub fn input_devices() -> Vec<String> {
    let host = cpal::default_host();
    host.input_devices().map(|devices| devices.filter_map(|device| device.name().ok()).collect()).unwrap_or_default()
}

/// The names of the speakers and other outputs.
pub fn output_devices() -> Vec<String> {
    let host = cpal::default_host();
    host.output_devices().map(|devices| devices.filter_map(|device| device.name().ok()).collect()).unwrap_or_default()
}

fn store(atomic: &AtomicU32, value: f32) {
    atomic.store(value.to_bits(), Ordering::Relaxed);
}

fn load(atomic: &AtomicU32) -> f32 {
    f32::from_bits(atomic.load(Ordering::Relaxed))
}

struct Shared {
    buffer: Mutex<VecDeque<f32>>,
    ready: Condvar,
    sample_rate: AtomicU32,
    channels: AtomicU32,
    level: AtomicU32,
    volume: AtomicU32,
    threshold: AtomicU32,
    push_to_talk: AtomicBool,
    noise_suppression: AtomicBool,
    pressed: AtomicBool,
    open: AtomicBool,
    closed: AtomicBool,
}

impl Shared {
    fn frames(&self, duration: Duration) -> usize {
        let per_second = self.sample_rate.load(Ordering::Relaxed) as f32 * self.channels.load(Ordering::Relaxed) as f32;
        (per_second * duration.as_secs_f32()) as usize
    }
}

/// Decides when to send, from how loud each bit of audio is.
#[derive(Debug, Default)]
pub(crate) struct Gate {
    last_loud: Option<Instant>,
}

impl Gate {
    pub(crate) fn update(&mut self, level_db: f32, threshold_db: f32, now: Instant) -> bool {
        if level_db >= threshold_db {
            self.last_loud = Some(now);
        }
        self.last_loud.is_some_and(|loud| now - loud < HOLD)
    }
}

/// How loud samples are, in dBFS.
pub(crate) fn level_db(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return SILENCE_DB;
    }
    let mean = samples.iter().map(|sample| sample * sample).sum::<f32>() / samples.len() as f32;
    (10. * mean.max(1e-10).log10()).max(SILENCE_DB)
}

/// A microphone being captured. Dropping it stops capturing.
pub struct Microphone {
    shared: Arc<Shared>,
}

impl Microphone {
    /// Starts capturing, or says why it can't.
    pub fn open(settings: &MicSettings) -> Result<Self, String> {
        let shared = Arc::new(Shared {
            buffer: Mutex::new(VecDeque::new()),
            ready: Condvar::new(),
            sample_rate: AtomicU32::new(48_000),
            channels: AtomicU32::new(2),
            level: AtomicU32::new(SILENCE_DB.to_bits()),
            volume: AtomicU32::new(1f32.to_bits()),
            threshold: AtomicU32::new((-50f32).to_bits()),
            push_to_talk: AtomicBool::new(false),
            noise_suppression: AtomicBool::new(true),
            pressed: AtomicBool::new(false),
            open: AtomicBool::new(false),
            closed: AtomicBool::new(false),
        });
        let microphone = Self { shared: shared.clone() };
        microphone.apply(settings);
        let (started, result) = mpsc::channel();
        let device = settings.device.clone();
        // cpal's streams can't move between threads on every platform, so
        // one thread keeps it until the microphone is dropped.
        thread::Builder::new()
            .name("botcord-mic".into())
            .spawn(move || {
                let stream = match start(device.as_deref(), shared.clone()) {
                    Ok(stream) => stream,
                    Err(error) => {
                        let _ = started.send(Err(error));
                        return;
                    }
                };
                let _ = started.send(Ok(()));
                while !shared.closed.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(100));
                }
                drop(stream);
            })
            .map_err(|error| error.to_string())?;
        result.recv_timeout(Duration::from_secs(5)).map_err(|_| "The microphone didn't start.".to_owned())??;
        Ok(microphone)
    }

    /// Changes everything but the device, which needs opening again.
    pub fn apply(&self, settings: &MicSettings) {
        store(&self.shared.volume, settings.volume);
        store(&self.shared.threshold, settings.threshold_db);
        self.shared.push_to_talk.store(settings.push_to_talk, Ordering::Relaxed);
        self.shared.noise_suppression.store(settings.noise_suppression, Ordering::Relaxed);
    }

    /// The push-to-talk key went down or up.
    pub fn set_pressed(&self, pressed: bool) {
        self.shared.pressed.store(pressed, Ordering::Relaxed);
    }

    /// Sets the push-to-talk key's state from elsewhere, like a
    /// [`GlobalKey`](crate::GlobalKey) watching it.
    pub fn presser(&self) -> impl Fn(bool) + Send + 'static {
        let shared = self.shared.clone();
        move |pressed| shared.pressed.store(pressed, Ordering::Relaxed)
    }

    /// How loud it is now, in dBFS.
    pub fn level(&self) -> f32 {
        load(&self.shared.level)
    }

    /// Whether what it hears should go out now.
    pub fn transmitting(&self) -> bool {
        self.shared.open.load(Ordering::Relaxed)
    }

    /// The audio, for a call to read.
    pub fn feed(&self) -> MicFeed {
        MicFeed { shared: self.shared.clone() }
    }
}

impl Drop for Microphone {
    fn drop(&mut self) {
        self.shared.closed.store(true, Ordering::Relaxed);
        self.shared.ready.notify_all();
    }
}

fn start(device: Option<&str>, shared: Arc<Shared>) -> Result<Stream, String> {
    let host = cpal::default_host();
    let named = device.and_then(|name| host.input_devices().ok()?.find(|device| device.name().is_ok_and(|found| found == name)));
    let device = named.or_else(|| host.default_input_device()).ok_or("No microphone was found.")?;
    let config = device.default_input_config().map_err(|error| format!("The microphone can't be used: {error}"))?;
    shared.sample_rate.store(config.sample_rate().0, Ordering::Relaxed);
    shared.channels.store(u32::from(config.channels()), Ordering::Relaxed);
    let format = config.sample_format();
    let config = config.config();
    let stream = match format {
        SampleFormat::F32 => build::<f32>(&device, &config, shared),
        SampleFormat::I16 => build::<i16>(&device, &config, shared),
        SampleFormat::U16 => build::<u16>(&device, &config, shared),
        SampleFormat::I32 => build::<i32>(&device, &config, shared),
        other => return Err(format!("The microphone sends {other} audio, which BotCord can't read.")),
    }
    .map_err(|error| format!("The microphone can't be used: {error}"))?;
    stream.play().map_err(|error| format!("The microphone can't be used: {error}"))?;
    Ok(stream)
}

fn build<T: SizedSample + cpal::Sample>(device: &cpal::Device, config: &cpal::StreamConfig, shared: Arc<Shared>) -> Result<Stream, cpal::BuildStreamError>
where
    f32: cpal::FromSample<T>,
{
    let mut gate = Gate::default();
    let mut samples = Vec::new();
    let mut denoiser = Denoiser::default();
    let (channels, rate) = (usize::from(config.channels), config.sample_rate.0);
    device.build_input_stream(
        config,
        move |data: &[T], _| {
            let volume = load(&shared.volume);
            samples.clear();
            samples.extend(data.iter().map(|sample| cpal::Sample::to_sample::<f32>(*sample) * volume));
            // Cleaned first, so noise alone doesn't open the gate either.
            if shared.noise_suppression.load(Ordering::Relaxed) {
                denoiser.process(&mut samples, channels, rate);
            }
            let level = level_db(&samples);
            store(&shared.level, level);
            let was_open = shared.open.load(Ordering::Relaxed);
            let open = if shared.push_to_talk.load(Ordering::Relaxed) {
                shared.pressed.load(Ordering::Relaxed)
            } else {
                gate.update(level, load(&shared.threshold), Instant::now())
            };
            shared.open.store(open, Ordering::Relaxed);
            let mut buffer = shared.buffer.lock().unwrap();
            // Opening: only the moment just before is worth sending.
            if open && !was_open {
                let keep = shared.frames(PRE_ROLL);
                let drop = buffer.len().saturating_sub(keep);
                buffer.drain(..drop);
            }
            buffer.extend(samples.iter().copied());
            let max = shared.frames(MAX_BUFFERED);
            if buffer.len() > max {
                let drop = buffer.len() - max;
                buffer.drain(..drop);
            }
            drop(buffer);
            shared.ready.notify_all();
        },
        |error| tracing::warn!(%error, "microphone error"),
        None,
    )
}

/// The microphone's audio as 32-bit float samples, for songbird's raw
/// input. Reading waits for audio, and ends once the microphone is closed.
pub struct MicFeed {
    shared: Arc<Shared>,
}

impl MicFeed {
    pub fn sample_rate(&self) -> u32 {
        self.shared.sample_rate.load(Ordering::Relaxed)
    }

    pub fn channels(&self) -> u32 {
        self.shared.channels.load(Ordering::Relaxed)
    }

    /// Whether the call should send it now.
    pub fn transmitting(&self) -> bool {
        self.shared.open.load(Ordering::Relaxed)
    }

    pub fn is_closed(&self) -> bool {
        self.shared.closed.load(Ordering::Relaxed)
    }

    pub(crate) fn reader(&self) -> MicReader {
        MicReader { shared: self.shared.clone() }
    }
}

impl Clone for MicFeed {
    fn clone(&self) -> Self {
        Self { shared: self.shared.clone() }
    }
}

pub(crate) struct MicReader {
    shared: Arc<Shared>,
}

impl Read for MicReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let wanted = out.len() / 4;
        if wanted == 0 {
            return Ok(0);
        }
        let mut buffer = self.shared.buffer.lock().unwrap();
        while buffer.is_empty() {
            if self.shared.closed.load(Ordering::Relaxed) {
                return Ok(0);
            }
            buffer = self.shared.ready.wait_timeout(buffer, Duration::from_millis(50)).unwrap().0;
        }
        let count = wanted.min(buffer.len());
        for (chunk, sample) in out.as_chunks_mut::<4>().0.iter_mut().zip(buffer.drain(..count)) {
            chunk.copy_from_slice(&sample.to_le_bytes());
        }
        Ok(count * 4)
    }
}

impl Seek for MicReader {
    fn seek(&mut self, _: SeekFrom) -> io::Result<u64> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "the microphone can't seek"))
    }
}

impl MediaSource for MicReader {
    fn is_seekable(&self) -> bool {
        false
    }

    fn byte_len(&self) -> Option<u64> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn denoises() {
        let mut denoiser = Denoiser::default();
        // Other rates pass through.
        let mut samples = vec![0.25f32; 882];
        denoiser.process(&mut samples, 2, 44_100);
        assert!(samples.iter().all(|sample| *sample == 0.25));
        // Steady hiss at 48 kHz comes out much quieter, one frame late.
        let mut seed = 1u32;
        let mut noise = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1 << 24) as f32 * 0.1 - 0.05
        };
        let mut last = 0.;
        for _ in 0..100 {
            let mut samples: Vec<f32> = (0..960).map(|_| noise()).collect();
            let before = level_db(&samples);
            denoiser.process(&mut samples, 2, 48_000);
            assert_eq!(samples.len(), 960);
            last = before - level_db(&samples);
        }
        assert!(last > 6., "only {last} dB quieter");
    }

    #[test]
    fn levels() {
        assert_eq!(level_db(&[]), SILENCE_DB);
        assert_eq!(level_db(&[0.; 64]), SILENCE_DB);
        assert!((level_db(&[1., -1.]) - 0.).abs() < 0.01);
        assert!((level_db(&[0.1; 8]) + 20.).abs() < 0.01);
    }

    #[test]
    fn gate_holds_open_briefly() {
        let mut gate = Gate::default();
        let start = Instant::now();
        assert!(!gate.update(-70., -50., start));
        assert!(gate.update(-30., -50., start));
        assert!(gate.update(-70., -50., start + HOLD / 2));
        assert!(!gate.update(-70., -50., start + HOLD * 2));
    }
}
