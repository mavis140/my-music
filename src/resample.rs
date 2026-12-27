// SPDX-License-Identifier: GPL-3.0-or-later
//! Streaming stereo resampler to the game's 48 kHz: a 32-tap Blackman-windowed sinc, read from a
//! table of 512 phases with linear interpolation between them.
pub const RATE: u32 = 48_000;
const HALF: usize = 16;
const TAPS: usize = HALF * 2;
const PHASES: usize = 512;

pub struct Resampler {
    /// Input frames per output frame.
    step: f64,
    /// Position of the next output frame, in input frames from the start of `input`.
    position: f64,
    /// Interleaved stereo input not yet fully used; starts with HALF frames of silence.
    input: Vec<f32>,
    /// PHASES + 1 rows of TAPS coefficients.
    table: Vec<f32>,
}

impl Resampler {
    pub fn new(rate: u32) -> Self {
        let step = f64::from(rate) / f64::from(RATE);
        // Downsampling lowers the cutoff below the output's Nyquist frequency.
        let cutoff = (1. / step).min(1.) * 0.94;
        let mut table = Vec::with_capacity((PHASES + 1) * TAPS);
        for phase in 0..=PHASES {
            let frac = phase as f64 / PHASES as f64;
            let row: Vec<f64> = (0..TAPS)
                .map(|tap| {
                    // Distance from the output point to input frame (centre - HALF + 1 + tap).
                    let x = tap as f64 - (HALF as f64 - 1.) - frac;
                    let sinc = if x.abs() < 1e-9 {
                        1.
                    } else {
                        let a = std::f64::consts::PI * x * cutoff;
                        a.sin() / a
                    };
                    let w = (x + HALF as f64) / TAPS as f64; // 0..1 across the window
                    let window = 0.42 - 0.5 * (2. * std::f64::consts::PI * w).cos()
                        + 0.08 * (4. * std::f64::consts::PI * w).cos();
                    sinc * window.max(0.) * cutoff
                })
                .collect();
            // Unity gain at DC for every phase.
            let sum: f64 = row.iter().sum();
            table.extend(row.iter().map(|c| (c / sum) as f32));
        }
        Self { step, position: HALF as f64, input: vec![0.; HALF * 2], table }
    }

    /// Resamples `input` (interleaved stereo) and appends the output to `out`.
    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        if (self.step - 1.).abs() < 1e-12 {
            out.extend_from_slice(input);
            return;
        }
        self.input.extend_from_slice(input);
        let frames = self.input.len() / 2;
        loop {
            let centre = self.position.floor() as usize;
            if centre + HALF + 1 > frames {
                break;
            }
            let frac = self.position - centre as f64;
            let p = frac * PHASES as f64;
            let row = (p as usize).min(PHASES - 1);
            let t = (p - row as f64) as f32;
            let (a, b) = (&self.table[row * TAPS..][..TAPS], &self.table[(row + 1) * TAPS..][..TAPS]);
            let first = centre + 1 - HALF;
            let (mut l, mut r) = (0f32, 0f32);
            for tap in 0..TAPS {
                let c = a[tap] + (b[tap] - a[tap]) * t;
                l += self.input[(first + tap) * 2] * c;
                r += self.input[(first + tap) * 2 + 1] * c;
            }
            out.push(l);
            out.push(r);
            self.position += self.step;
        }
        // Keep the frames the next outputs still need.
        let keep_from = (self.position.floor() as usize + 1).saturating_sub(HALF).min(frames);
        if keep_from > 0 {
            self.input.drain(..keep_from * 2);
            self.position -= keep_from as f64;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tone(rate: u32, hz: f64, seconds: f64) -> Vec<f32> {
        (0..(f64::from(rate) * seconds) as usize)
            .flat_map(|i| {
                let v = (2. * std::f64::consts::PI * hz * i as f64 / f64::from(rate)).sin() as f32 * 0.5;
                [v, -v]
            })
            .collect()
    }
    #[test]
    fn a_tone_keeps_its_length_level_and_channels_at_48khz() {
        for rate in [44_100, 22_050, 96_000, 48_000] {
            let input = tone(rate, 1000., 1.);
            let mut out = Vec::new();
            let mut resampler = Resampler::new(rate);
            // Fed in uneven blocks, as decoded packets arrive.
            for block in input.chunks(2 * 1151) {
                resampler.process(block, &mut out);
            }
            let frames = out.len() / 2;
            assert!((frames as i64 - 48_000).abs() < 64, "{rate}: {frames} frames");
            let middle = &out[2 * 4800..2 * 43_000];
            let peak = middle.iter().step_by(2).fold(0f32, |m, v| m.max(v.abs()));
            assert!((peak - 0.5).abs() < 0.01, "{rate}: peak {peak}");
            assert!(middle.chunks(2).all(|f| (f[0] + f[1]).abs() < 1e-3), "{rate}: channels mixed");
            // The output is the same tone at 48 kHz: compare with an ideal one in phase.
            let reference = tone(RATE, 1000., 1.);
            let shift = (0..200)
                .min_by_key(|s| {
                    (0..2000).map(|i| ((out[2 * (10_000 + i)] - reference[2 * (10_000 + i - s)]).abs() * 1e6) as u64).sum::<u64>()
                })
                .unwrap();
            let error = (0..2000).map(|i| (out[2 * (10_000 + i)] - reference[2 * (10_000 + i - shift)]).abs()).fold(0f32, f32::max);
            assert!(error < 0.02, "{rate}: error {error}");
        }
    }
}
