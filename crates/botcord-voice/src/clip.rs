//! Short sounds in memory, like soundboard sounds: decoded whole into
//! 48 kHz stereo, for hearing them before playing them into a call, and
//! for checking an upload's length.

use std::io::Cursor;

use symphonia::core::{
    audio::SampleBuffer,
    codecs::DecoderOptions,
    errors::Error,
    formats::FormatOptions,
    io::MediaSourceStream,
    meta::MetadataOptions,
    probe::Hint,
};

const RATE: u32 = 48_000;

/// A decoded sound.
#[derive(Debug, Clone, PartialEq)]
pub struct Clip {
    /// Stereo frames, interleaved, at 48 kHz.
    pub samples: Vec<f32>,
}

impl Clip {
    pub fn seconds(&self) -> f64 {
        self.samples.len() as f64 / 2. / f64::from(RATE)
    }
}

/// Decodes an MP3, Ogg, WAV or anything else symphonia knows.
pub fn decode(bytes: Vec<u8>) -> Result<Clip, String> {
    let unreadable = |error: Error| format!("That sound can't be read: {error}");
    let stream = MediaSourceStream::new(Box::new(Cursor::new(bytes)), Default::default());
    let probed = symphonia::default::get_probe().format(&Hint::new(), stream, &FormatOptions::default(), &MetadataOptions::default()).map_err(unreadable)?;
    let mut format = probed.format;
    let track = format.default_track().ok_or("That file has no sound in it.")?;
    let (id, mut rate) = (track.id, track.codec_params.sample_rate.unwrap_or(RATE));
    let mut decoder = symphonia::default::get_codecs().make(&track.codec_params, &DecoderOptions::default()).map_err(unreadable)?;
    let mut stereo = Vec::new();
    loop {
        let packet = match format.next_packet() {
            Ok(packet) => packet,
            Err(Error::IoError(_)) => break,
            Err(Error::ResetRequired) => break,
            Err(error) => return Err(unreadable(error)),
        };
        if packet.track_id() != id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(decoded) => decoded,
            // A damaged packet is skipped, as players do.
            Err(Error::DecodeError(_)) => continue,
            Err(error) => return Err(unreadable(error)),
        };
        let spec = *decoded.spec();
        rate = spec.rate;
        let channels = spec.channels.count().max(1);
        let mut buffer = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
        buffer.copy_interleaved_ref(decoded);
        for frame in buffer.samples().chunks(channels) {
            let left = frame[0];
            let right = *frame.get(1).unwrap_or(&left);
            stereo.extend([left, right]);
        }
    }
    Ok(Clip { samples: resample(&stereo, rate, RATE) })
}

/// Stereo from one rate to another, by straight lines between frames.
fn resample(stereo: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || stereo.len() < 4 {
        return stereo.to_vec();
    }
    let frames = stereo.len() / 2;
    let out_frames = (frames as u64 * u64::from(to) / u64::from(from)) as usize;
    let step = f64::from(from) / f64::from(to);
    let mut out = Vec::with_capacity(out_frames * 2);
    for n in 0..out_frames {
        let at = n as f64 * step;
        let ix = (at as usize).min(frames - 1);
        let next = (ix + 1).min(frames - 1);
        let t = (at - ix as f64) as f32;
        for channel in 0..2 {
            let (a, b) = (stereo[ix * 2 + channel], stereo[next * 2 + channel]);
            out.push(a + (b - a) * t);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mono 16-bit WAV of `seconds` of a tone.
    fn wav(rate: u32, seconds: f32) -> Vec<u8> {
        let samples: Vec<i16> = (0..(rate as f32 * seconds) as usize).map(|i| ((i as f32 / rate as f32 * 440. * std::f32::consts::TAU).sin() * 10_000.) as i16).collect();
        let data = samples.len() as u32 * 2;
        let mut out = Vec::new();
        out.extend(b"RIFF");
        out.extend((36 + data).to_le_bytes());
        out.extend(b"WAVEfmt ");
        out.extend(16u32.to_le_bytes());
        out.extend(1u16.to_le_bytes());
        out.extend(1u16.to_le_bytes());
        out.extend(rate.to_le_bytes());
        out.extend((rate * 2).to_le_bytes());
        out.extend(2u16.to_le_bytes());
        out.extend(16u16.to_le_bytes());
        out.extend(b"data");
        out.extend(data.to_le_bytes());
        for sample in samples {
            out.extend(sample.to_le_bytes());
        }
        out
    }

    #[test]
    fn decodes_to_48k_stereo() {
        let clip = decode(wav(24_000, 1.5)).unwrap();
        assert!((clip.seconds() - 1.5).abs() < 0.01, "{}", clip.seconds());
        // Both sides the same, at the tone's level.
        assert_eq!(clip.samples[200], clip.samples[201]);
        let peak = clip.samples.iter().fold(0f32, |peak, s| peak.max(s.abs()));
        assert!((peak - 10_000. / 32_768.).abs() < 0.01, "{peak}");
        assert!(decode(b"not a sound".to_vec()).is_err());
    }
}
