// SPDX-License-Identifier: GPL-3.0-or-later
//! One music file, decoded to interleaved stereo f32 at its own sample rate (Symphonia).
use std::{fs::File, path::Path};
use symphonia::core::{
    codecs::{CodecParameters, audio::AudioDecoder, audio::AudioDecoderOptions},
    errors::Error,
    formats::{FormatOptions, FormatReader, TrackType, probe::Hint},
    io::MediaSourceStream,
    meta::MetadataOptions,
};

pub struct Decoder {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track: u32,
    pub rate: u32,
    scratch: Vec<f32>,
}

impl Decoder {
    pub fn open(path: &Path) -> Result<Self, String> {
        let file = File::open(path).map_err(|e| e.to_string())?;
        let stream = MediaSourceStream::new(Box::new(file), Default::default());
        let mut hint = Hint::new();
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            hint.with_extension(ext);
        }
        let format = symphonia::default::get_probe()
            .probe(&hint, stream, FormatOptions::default(), MetadataOptions::default())
            .map_err(|e| e.to_string())?;
        let track = format
            .first_track_known_codec(TrackType::Audio)
            .ok_or("no audio track")?;
        let Some(CodecParameters::Audio(params)) = track.codec_params.clone() else {
            return Err("no audio codec parameters".into());
        };
        let id = track.id;
        let rate = params.sample_rate.filter(|r| (8000..=384_000).contains(r)).ok_or("no sample rate")?;
        let decoder = symphonia::default::get_codecs()
            .make_audio_decoder(&params, &AudioDecoderOptions::default())
            .map_err(|e| e.to_string())?;
        Ok(Self { format, decoder, track: id, rate, scratch: Vec::new() })
    }

    /// Appends the next block of audio as interleaved stereo. False at the end of the file.
    pub fn read(&mut self, out: &mut Vec<f32>) -> bool {
        // A run of undecodable packets ends the file rather than spinning on it.
        for _ in 0..64 {
            let packet = match self.format.next_packet() {
                Ok(Some(packet)) => packet,
                Ok(None) => return false,
                Err(Error::ResetRequired) => {
                    self.decoder.reset();
                    continue;
                }
                Err(_) => return false,
            };
            if packet.track_id != self.track {
                continue;
            }
            let buffer = match self.decoder.decode(&packet) {
                Ok(buffer) => buffer,
                Err(Error::DecodeError(_)) => continue,
                Err(_) => return false,
            };
            let channels = buffer.spec().channels().count();
            if channels == 0 || buffer.frames() == 0 {
                continue;
            }
            self.scratch.clear();
            buffer.copy_to_vec_interleaved::<f32>(&mut self.scratch);
            stereo(&self.scratch, channels, out);
            return true;
        }
        false
    }

}

/// Folds any channel layout into stereo: mono is doubled, extra channels are dropped after the
/// front pair (the usual order puts front left and right first).
fn stereo(samples: &[f32], channels: usize, out: &mut Vec<f32>) {
    out.reserve(samples.len() / channels * 2);
    for frame in samples.chunks_exact(channels) {
        let (l, r) = if channels == 1 { (frame[0], frame[0]) } else { (frame[0], frame[1]) };
        out.push(if l.is_finite() { l } else { 0. });
        out.push(if r.is_finite() { r } else { 0. });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn any_layout_folds_to_stereo_and_bad_samples_are_silenced() {
        let mut out = Vec::new();
        stereo(&[0.5, -0.5], 1, &mut out);
        assert_eq!(out, [0.5, 0.5, -0.5, -0.5]);
        out.clear();
        stereo(&[0.1, 0.2, 0.9, 0.9, 0.9, 0.9, 0.3, f32::NAN, 0., 0., 0., 0.], 6, &mut out);
        assert_eq!(out, [0.1, 0.2, 0.3, 0.]);
    }
}
