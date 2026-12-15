//! Hearing the call: everyone's decoded audio, each at their own volume,
//! mixed and played on the speakers with cpal.

use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

use cpal::{
    SampleFormat, SizedSample, Stream,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};

/// Discord's audio: 48 kHz stereo.
const RATE: u32 = 48_000;
/// The most audio kept waiting before the speakers, so the call doesn't
/// drift behind.
const MAX_BUFFERED: usize = RATE as usize * 2 / 5;

struct Shared {
    /// Mixed stereo frames, interleaved, at 48 kHz.
    buffer: Mutex<VecDeque<f32>>,
    /// A sound being heard on its own, like a soundboard sound's preview,
    /// the same way but not cut short.
    clip: Mutex<VecDeque<f32>>,
    /// Each person's volume, from 0 to 2; 1 if not set.
    volumes: Mutex<HashMap<u64, f32>>,
    volume: AtomicU32,
    deafened: AtomicBool,
    closed: AtomicBool,
}

/// Where a call's audio goes. Cheap to clone.
#[derive(Clone)]
pub struct Playback {
    shared: Arc<Shared>,
}

impl Playback {
    /// One 20ms tick: each person's 16-bit stereo samples at 48 kHz.
    pub fn push<'a>(&self, voices: impl IntoIterator<Item = (u64, &'a [i16])>) {
        if self.shared.deafened.load(Ordering::Relaxed) {
            return;
        }
        let master = f32::from_bits(self.shared.volume.load(Ordering::Relaxed));
        let volumes = self.shared.volumes.lock().unwrap().clone();
        let mixed = mix(voices, &volumes, master);
        if mixed.is_empty() {
            return;
        }
        let mut buffer = self.shared.buffer.lock().unwrap();
        buffer.extend(mixed);
        let max = MAX_BUFFERED * 2;
        if buffer.len() > max {
            let drop = buffer.len() - max;
            buffer.drain(..drop);
        }
    }
}

/// Adds everyone's audio together at their volumes, clipped to full scale.
pub(crate) fn mix<'a>(voices: impl IntoIterator<Item = (u64, &'a [i16])>, volumes: &HashMap<u64, f32>, master: f32) -> Vec<f32> {
    let mut mixed: Vec<f32> = Vec::new();
    for (user, samples) in voices {
        let gain = volumes.get(&user).copied().unwrap_or(1.) * master / f32::from(i16::MAX);
        if gain == 0. {
            continue;
        }
        if mixed.len() < samples.len() {
            mixed.resize(samples.len(), 0.);
        }
        for (out, sample) in mixed.iter_mut().zip(samples) {
            *out += f32::from(*sample) * gain;
        }
    }
    for sample in &mut mixed {
        *sample = sample.clamp(-1., 1.);
    }
    mixed
}

/// The speakers, playing a call. Dropping it stops playing.
pub struct Speaker {
    shared: Arc<Shared>,
}

impl Speaker {
    /// Starts playing on a device by name, or the system's default.
    pub fn open(device: Option<&str>) -> Result<Self, String> {
        let shared = Arc::new(Shared {
            buffer: Mutex::new(VecDeque::new()),
            clip: Mutex::new(VecDeque::new()),
            volumes: Mutex::new(HashMap::new()),
            volume: AtomicU32::new(1f32.to_bits()),
            deafened: AtomicBool::new(false),
            closed: AtomicBool::new(false),
        });
        let (started, result) = mpsc::channel();
        let device = device.map(str::to_owned);
        let thread_shared = shared.clone();
        // As with the microphone, one thread keeps the stream.
        thread::Builder::new()
            .name("botcord-speaker".into())
            .spawn(move || {
                let stream = match start(device.as_deref(), thread_shared.clone()) {
                    Ok(stream) => stream,
                    Err(error) => {
                        let _ = started.send(Err(error));
                        return;
                    }
                };
                let _ = started.send(Ok(()));
                while !thread_shared.closed.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(100));
                }
                drop(stream);
            })
            .map_err(|error| error.to_string())?;
        result.recv_timeout(Duration::from_secs(5)).map_err(|_| "The speakers didn't start.".to_owned())??;
        Ok(Self { shared })
    }

    pub fn playback(&self) -> Playback {
        Playback { shared: self.shared.clone() }
    }

    /// From 0 to 2, for everyone.
    pub fn set_volume(&self, volume: f32) {
        self.shared.volume.store(volume.to_bits(), Ordering::Relaxed);
    }

    /// From 0 to 2, for one person.
    pub fn set_user_volumes(&self, volumes: HashMap<u64, f32>) {
        *self.shared.volumes.lock().unwrap() = volumes;
    }

    /// Plays `clip` at `volume`, in place of any clip still playing.
    pub fn play_clip(&self, clip: &crate::Clip, volume: f32) {
        let master = f32::from_bits(self.shared.volume.load(Ordering::Relaxed));
        let mut queued = self.shared.clip.lock().unwrap();
        queued.clear();
        queued.extend(clip.samples.iter().map(|sample| (sample * volume * master).clamp(-1., 1.)));
    }

    /// How long until the clip has played, in 48 kHz frames.
    pub fn clip_left(&self) -> usize {
        self.shared.clip.lock().unwrap().len() / 2
    }

    /// Plays nothing while deafened.
    pub fn set_deafened(&self, deafened: bool) {
        self.shared.deafened.store(deafened, Ordering::Relaxed);
        if deafened {
            self.shared.buffer.lock().unwrap().clear();
        }
    }
}

impl Drop for Speaker {
    fn drop(&mut self) {
        self.shared.closed.store(true, Ordering::Relaxed);
    }
}

fn start(device: Option<&str>, shared: Arc<Shared>) -> Result<Stream, String> {
    let host = cpal::default_host();
    let named = device.and_then(|name| host.output_devices().ok()?.find(|device| device.name().is_ok_and(|found| found == name)));
    let device = named.or_else(|| host.default_output_device()).ok_or("No speakers were found.")?;
    let config = device.default_output_config().map_err(|error| format!("The speakers can't be used: {error}"))?;
    let format = config.sample_format();
    let config = config.config();
    let stream = match format {
        SampleFormat::F32 => build::<f32>(&device, &config, shared),
        SampleFormat::I16 => build::<i16>(&device, &config, shared),
        SampleFormat::U16 => build::<u16>(&device, &config, shared),
        SampleFormat::I32 => build::<i32>(&device, &config, shared),
        other => return Err(format!("The speakers take {other} audio, which BotCord can't make.")),
    }
    .map_err(|error| format!("The speakers can't be used: {error}"))?;
    stream.play().map_err(|error| format!("The speakers can't be used: {error}"))?;
    Ok(stream)
}

fn build<T: SizedSample + cpal::FromSample<f32>>(device: &cpal::Device, config: &cpal::StreamConfig, shared: Arc<Shared>) -> Result<Stream, cpal::BuildStreamError> {
    let channels = usize::from(config.channels);
    let mut resampler = Resampler::new(RATE, config.sample_rate.0);
    let mut clip_resampler = Resampler::new(RATE, config.sample_rate.0);
    device.build_output_stream(
        config,
        move |out: &mut [T], _| {
            let mut buffer = shared.buffer.lock().unwrap();
            let mut clip = shared.clip.lock().unwrap();
            for frame in out.chunks_mut(channels) {
                let (left, right) = resampler.next(&mut buffer);
                let (clip_left, clip_right) = clip_resampler.next(&mut clip);
                let (left, right) = ((left + clip_left).clamp(-1., 1.), (right + clip_right).clamp(-1., 1.));
                match frame {
                    [only] => *only = T::from_sample((left + right) / 2.),
                    [first, second, rest @ ..] => {
                        *first = T::from_sample(left);
                        *second = T::from_sample(right);
                        for extra in rest {
                            *extra = T::from_sample(0.);
                        }
                    }
                    [] => {}
                }
            }
        },
        |error| tracing::warn!(%error, "speaker error"),
        None,
    )
}

/// Turns 48 kHz stereo into the speakers' rate, by straight lines between
/// samples: plenty for voices.
pub(crate) struct Resampler {
    /// Source frames per output frame.
    step: f64,
    /// How far between the first two waiting frames the next one falls.
    position: f64,
}

impl Resampler {
    pub(crate) fn new(from: u32, to: u32) -> Self {
        Self { step: f64::from(from) / f64::from(to.max(1)), position: 0. }
    }

    /// The next output frame, or silence when nothing's waiting.
    pub(crate) fn next(&mut self, buffer: &mut VecDeque<f32>) -> (f32, f32) {
        if buffer.len() < 4 {
            return (0., 0.);
        }
        let t = self.position as f32;
        let left = buffer[0] + (buffer[2] - buffer[0]) * t;
        let right = buffer[1] + (buffer[3] - buffer[1]) * t;
        self.position += self.step;
        while self.position >= 1. && buffer.len() >= 4 {
            buffer.drain(..2);
            self.position -= 1.;
        }
        (left, right)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixes_at_each_volume() {
        let volumes = HashMap::from([(2, 0.5), (3, 0.)]);
        let half = i16::MAX / 2;
        let a = [half, half];
        let b = [half, -half];
        let c = [i16::MAX, i16::MAX];
        let mixed = mix([(1, &a[..]), (2, &b[..]), (3, &c[..])], &volumes, 1.);
        assert!((mixed[0] - 0.75).abs() < 0.01);
        assert!((mixed[1] - 0.25).abs() < 0.01);
        // Clipped, not wrapped.
        let loud = mix([(1, &c[..]), (4, &c[..])], &volumes, 1.);
        assert_eq!(loud, vec![1., 1.]);
        assert!(mix([(3, &c[..])], &volumes, 1.).is_empty());
    }

    #[test]
    fn resamples_down_and_up() {
        // 48 kHz to 24 kHz takes every other frame.
        let mut buffer: VecDeque<f32> = (0..20).map(|i| (i / 2) as f32).collect();
        let mut down = Resampler::new(48_000, 24_000);
        let frames: Vec<f32> = (0..4).map(|_| down.next(&mut buffer).0).collect();
        assert_eq!(frames, vec![0., 2., 4., 6.]);
        // 48 kHz to 96 kHz puts a frame halfway between each.
        let mut buffer: VecDeque<f32> = (0..20).map(|i| (i / 2) as f32).collect();
        let mut up = Resampler::new(48_000, 96_000);
        let frames: Vec<f32> = (0..4).map(|_| up.next(&mut buffer).0).collect();
        assert_eq!(frames, vec![0., 0.5, 1., 1.5]);
    }
}
