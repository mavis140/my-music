// SPDX-License-Identifier: GPL-3.0-or-later
//! What a song sounds like from where you are: in the car, or outside it with distance, direction
//! and a muffled cabin; quieter under speech. A port of LARP-SpotifyRadio's `SpatialProcessor.h` and
//! `SpatialMix.h` with the levels Nubston Radio Manager plays at (see NOTICE).

pub const VALID: u32 = 1;
pub const POWERED: u32 = 4;
pub const PAUSED: u32 = 8;
pub const INTERIOR: u32 = 16;
pub const DIALOGUE: u32 = 128;
pub const CINEMATIC: u32 = 256;
pub const WHEEL: u32 = 1024;

#[derive(Clone, Copy, Default, Debug)]
pub struct Vec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}
/// The title at one tick.
#[derive(Clone, Copy, Default, Debug)]
pub struct State {
    pub flags: u32,
    /// When it was seen, in milliseconds.
    pub at: u64,
    pub source: Vec3,
    pub listener: Vec3,
    pub camera: Vec3,
    pub camera_right: Vec3,
    /// The gain of the car's volume on the radio wheel.
    pub wheel: f32,
    /// The title's radio volume from its settings, 0 to 1.
    pub volume: f32,
}
impl State {
    pub fn new() -> Self {
        Self { at: now(), wheel: 1., volume: 1., ..Self::default() }
    }
    /// Whether the station is to be heard. Ticks stop while the title loads: an old state is silent,
    /// sooner outside, where the car may be gone.
    pub fn heard(&self, now: u64) -> bool {
        let lasts = if self.flags & INTERIOR != 0 { 2500 } else { 400 };
        self.flags & (VALID | POWERED | PAUSED) == VALID | POWERED && now.saturating_sub(self.at) <= lasts
    }
}
/// Milliseconds since the mod first asked.
pub fn now() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    // Never 0, which the row takes for "not yet".
    START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64 + 10_000
}

/// How far a car is heard, in metres.
const RANGE: f32 = 35.;
const EXTERIOR: f32 = 0.55 / 0.65;
const DIALOGUE_GAIN: f32 = 0.48;
const CINEMATIC_GAIN: f32 = 0.35;
/// What a muffled cabin lets through, in Hz.
const CUTOFF: f32 = 2300.;
/// The programme level of the title's own stations.
const TARGET_RMS: f32 = 0.05;
const FADE_MS: f32 = 170.;
const RATE: f32 = crate::resample::RATE as f32;

/// Left and right gain of the car, from its distance and direction.
fn placed(s: &State) -> [f32; 2] {
    if s.flags & INTERIOR != 0 {
        return [1.; 2];
    }
    let (dx, dy, dz) = (s.source.x - s.listener.x, s.source.y - s.listener.y, s.source.z - s.listener.z);
    let metres = (dx * dx + dy * dy + dz * dz).sqrt();
    if !metres.is_finite() || metres >= RANGE {
        return [0.; 2];
    }
    let (cx, cy) = (s.source.x - s.camera.x, s.source.y - s.camera.y);
    let (away, right) = (cx.hypot(cy), s.camera_right.x.hypot(s.camera_right.y));
    let pan = if away.is_finite() && away >= 0.01 && right.is_finite() && right >= 0.01 {
        ((cx * s.camera_right.x + cy * s.camera_right.y) / (away * right)).clamp(-1., 1.)
    } else {
        0.
    };
    let gain = (1. - metres / RANGE).powi(2);
    [gain * ((1. - pan) * 0.5).sqrt(), gain * ((1. + pan) * 0.5).sqrt()]
}
/// Linear up to 0.8; louder peaks are bent towards full scale rather than clipped.
fn boosted(x: f32, gain: f32) -> f32 {
    let x = x * gain;
    if gain == 1. || x.abs() <= 0.8 {
        return x;
    }
    (0.8 + 0.2 * ((x.abs() - 0.8) / 0.2).tanh()).copysign(x)
}

#[derive(Default)]
pub struct Mixer {
    gain: [f32; 2],
    cabin: f32,
    muffled: f32,
    /// The song's level so far.
    power: f32,
}
impl Mixer {
    /// Turns a block of 48 kHz stereo into what is heard.
    pub fn render(&mut self, s: &State, boost: f32, block: &mut [f32]) {
        let frames = block.len() / 2;
        if frames == 0 {
            return;
        }
        let inside = s.flags & INTERIOR != 0;
        let duck = if s.flags & CINEMATIC != 0 {
            CINEMATIC_GAIN
        } else if s.flags & DIALOGUE != 0 {
            DIALOGUE_GAIN
        } else {
            1.
        };
        let level = if inside { 1. } else { EXTERIOR } * s.volume.clamp(0., 2.) * s.wheel * duck;
        let to = placed(s).map(|g| g * level);
        let (mut peak, mut energy) = (0f32, 0f64);
        for x in block.iter_mut() {
            *x = if x.is_finite() { x.clamp(-1., 1.) } else { 0. };
            peak = peak.max(x.abs());
            energy += f64::from(*x * *x);
        }
        let seconds = frames as f32 / RATE;
        let now = (energy / (2 * frames) as f64) as f32;
        if now > 0.0001 {
            if self.power <= 0. {
                self.power = now;
            }
            self.power += (1. - (-seconds / 4.).exp()) * (now - self.power);
        }
        let norm = if self.power > 0. { (TARGET_RMS / self.power.sqrt()).clamp(0.1, 1.45) } else { 1. };
        let part = 1. - (-seconds * 1000. / FADE_MS).exp();
        let next = [0, 1].map(|i| self.gain[i] + (to[i] - self.gain[i]) * part);
        let cabin = self.cabin + (f32::from(u8::from(inside)) - self.cabin) * part;
        // The channels mixed with the muffled sound stay below this.
        let loudest = self.gain.into_iter().chain(next).fold(0., f32::max) * peak.max(self.muffled.abs());
        let scale = if loudest * norm > 0.94 { 0.94 / loudest } else { norm };
        let low = 1. - (-std::f32::consts::TAU * CUTOFF / RATE).exp();
        for (i, frame) in block.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let t = (i + 1) as f32 / frames as f32;
            self.muffled += ((frame[0] + frame[1]) * 0.5 - self.muffled) * low;
            let dry = self.cabin + (cabin - self.cabin) * t;
            for (c, x) in frame.iter_mut().enumerate() {
                let gain = self.gain[c] + (next[c] - self.gain[c]) * t;
                let heard = (self.muffled + (*x - self.muffled) * dry) * gain * scale;
                *x = boosted(heard.clamp(-0.98, 0.98), boost);
            }
        }
        (self.gain, self.cabin) = (next, cabin);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The level of a loud tone after two seconds.
    fn level(s: &State, boost: f32) -> [f32; 2] {
        let mut mixer = Mixer::default();
        let mut block = Vec::new();
        for b in 0..200 {
            block = (0..960).map(|i| ((b * 480 + i / 2) as f32 * 0.05).sin() * 0.7).collect();
            mixer.render(s, boost, &mut block);
        }
        [0, 1].map(|c| (block.iter().skip(c).step_by(2).map(|x| x * x).sum::<f32>() / 480.).sqrt())
    }
    fn state(flags: u32) -> State {
        State { flags: VALID | POWERED | flags, camera_right: Vec3 { x: 1., y: 0., z: 0. }, ..State::new() }
    }

    #[test]
    fn songs_play_at_the_level_of_the_titles_stations() {
        let near = |a: f32, b: f32| (a / b - 1.).abs() < 0.03;
        let inside = state(INTERIOR);
        let [l, r] = level(&inside, 1.);
        assert!(near(l, TARGET_RMS) && near(r, TARGET_RMS), "{l} {r}");
        assert!(near(level(&State { volume: 0.5, ..inside }, 1.)[0], l / 2.));
        assert!(near(level(&State { wheel: 0.56, ..inside }, 1.)[0], l * 0.56));
        assert!(near(level(&inside, 2.)[0], l * 2.));
        assert!(near(level(&state(INTERIOR | DIALOGUE), 1.)[0], l * DIALOGUE_GAIN));
        assert!(near(level(&state(INTERIOR | DIALOGUE | CINEMATIC), 1.)[0], l * CINEMATIC_GAIN));
        assert_eq!(level(&State { volume: 0., ..inside }, 1.), [0.; 2]);
    }
    #[test]
    fn outside_it_comes_from_the_car_and_fades() {
        let at = |x: f32| State { source: Vec3 { x, y: 0., z: 0. }, ..state(0) };
        let [l, r] = level(&at(5.), 1.);
        assert!(r > 0.01 && l < r / 100., "to the right: {l} {r}");
        assert!(level(&at(20.), 1.)[1] < r / 2.);
        assert_eq!(level(&at(RANGE), 1.), [0.; 2]);
        assert_eq!(level(&at(f32::NAN), 1.), [0.; 2]);
    }
    #[test]
    fn loud_or_broken_sound_never_leaves_full_scale() {
        assert_eq!(boosted(0.5, 1.), 0.5);
        assert!(boosted(0.9, 4.) < 1.0001 && boosted(-0.9, 4.) > -1.0001 && boosted(0.3, 4.) > 0.8);
        let mut mixer = Mixer::default();
        let s = State { wheel: 5., volume: 2., ..state(INTERIOR) };
        for bad in [f32::NAN, f32::INFINITY, 9., -9.] {
            let mut block = vec![bad; 960];
            mixer.render(&s, 4., &mut block);
            assert!(block.iter().all(|x| x.is_finite() && x.abs() <= 1.));
        }
    }
    #[test]
    fn an_old_state_is_silent() {
        let (inside, outside) = (state(INTERIOR), state(0));
        assert!(inside.heard(inside.at + 2000) && !inside.heard(inside.at + 3000));
        assert!(outside.heard(outside.at + 300) && !outside.heard(outside.at + 500));
        assert!(!state(PAUSED).heard(0) && !State::new().heard(0));
    }
}
