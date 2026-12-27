// SPDX-License-Identifier: GPL-3.0-or-later
//! The car you're in, or left running, as far as My Music needs to know. The reads are from Nubston
//! Radio Manager's title code; no station is added and nothing is tuned.
use crate::{game::Services, mix::{self, State, Vec3}, row};
use pengvin_mod::Host;

const NAMES: [&str; 6] = [
    "PLAYER::PLAYER_PED_ID",
    "PED::IS_PED_SITTING_IN_ANY_VEHICLE",
    "PED::GET_VEHICLE_PED_IS_USING",
    "ENTITY::DOES_ENTITY_EXIST",
    "ENTITY::GET_ENTITY_COORDS",
    "AUDIO::_IS_ANY_SPEECH_OR_CONVERSATION_PLAYING",
];
const PED: usize = 0;
const SEATED: usize = 1;
const VEHICLE: usize = 2;
const EXISTS: usize = 3;
const COORDS: usize = 4;
const SPEECH: usize = 5;
/// `AUDIO::_GET_ENTITY_RADIO_LOUDNESS`, by hash as PengVIn's Radio volume mod calls it.
const LOUDNESS: u64 = 0x93d7_d93c_9651_8e53;
/// `AUDIO::_TURN_ENTITY_RADIO_OFF(Entity, BOOL)`, as VISE's verified natives list it for 1.0.2.1.
const RADIO_OFF: u64 = 0xe762_788d_9217_7600;

/// The gain of the wheel's volume (LOW 0.25, MEDIUM 0.75, LOUD 1), as PengVIn's Radio volume mod
/// changes the title's own stations: 10 dB per unit, counted from MEDIUM. 0 is a volume never set.
fn wheel_gain(volume: f32) -> f32 {
    if !volume.is_finite() || volume <= 0.0 {
        return 1.0;
    }
    10f32.powf(10.0 * (volume.clamp(0.25, 1.0) - 0.75) / 20.0)
}

pub struct Car {
    natives: [u64; 6],
    cinematic: u64,
    engine: u64,
    /// The radio wheel's volume of a car; 0 if absent, and the songs then keep one level.
    loudness: u64,
    /// The car My Music was playing in when you were last seated: followed while it goes on.
    left: Option<[u64; 2]>,
}
impl Car {
    /// The script functions this mod calls, or the one that is missing.
    pub fn new(host: Host) -> Result<Self, String> {
        let natives = host.natives();
        let find = |name: &str| {
            natives.resolve(name).filter(|h| natives.exists(*h)).ok_or(format!("the title has no {name}"))
        };
        if !natives.exists(RADIO_OFF) {
            return Err("the title's radio can't be switched off".into());
        }
        let mut found = [0; 6];
        for (slot, name) in found.iter_mut().zip(NAMES) {
            *slot = find(name)?;
        }
        Ok(Self {
            natives: found,
            cinematic: find("CAMERA::IS_CINEMATIC_CAM_RENDERING")?,
            engine: find("VEHICLE::GET_IS_VEHICLE_ENGINE_RUNNING")?,
            loudness: if natives.exists(LOUDNESS) { LOUDNESS } else { 0 },
            left: None,
        })
    }
    fn n(&self, s: &Services, i: usize, args: &[u64]) -> Option<[u64; 4]> {
        s.native(self.natives[i], args)
    }
    fn coords(&self, s: &Services, entity: [u64; 2]) -> Option<Vec3> {
        let v = self.n(s, COORDS, &[entity[0], entity[1], 1])?;
        // Packed f32 x, y, z, padding in the result.
        Some(Vec3 {
            x: f32::from_bits(v[0] as u32),
            y: f32::from_bits((v[0] >> 32) as u32),
            z: f32::from_bits(v[1] as u32),
        })
    }
    fn loudness(&self, s: &Services, car: [u64; 2]) -> Option<f32> {
        (self.loudness != 0).then(|| s.native(self.loudness, &car).map(|v| f32::from_bits(v[0] as u32)))?
    }
    /// Whether the car's own radio is on.
    fn radio_on(s: &Services, car: [u64; 2]) -> Option<bool> {
        let _lock = s.lock()?;
        let entity = s.call(0x350170, &[car.as_ptr() as u64])?;
        let receiver = if entity != 0 { s.call(0x1be5130, &[entity])? as usize } else { 0 };
        Some(receiver != 0 && s.u8(receiver + 0x3d7) == Some(1))
    }
    /// A car you left: whether it is there with its engine running and My Music on. `keep` is the
    /// player's setting.
    fn follow(&mut self, s: &Services, keep: bool) -> Option<[u64; 2]> {
        let car = self.left?;
        let on = keep
            && row::plays_in(car)
            && self.n(s, EXISTS, &car).is_some_and(|v| v[0] & 255 != 0)
            && s.native(self.engine, &car).is_some_and(|v| v[0] & 255 != 0);
        if !on {
            // Not followed again until you're back in one, whoever starts it.
            self.left = None;
        }
        self.left
    }
    /// One tick's look at the title. Only on the script thread. `None` if something can't be read.
    pub fn sample(&mut self, s: &Services, keep: bool) -> Option<State> {
        let mut out = State::new();
        out.volume = s.radio_volume()?;
        out.flags = mix::VALID | if s.paused()? { mix::PAUSED } else { 0 };
        let p = self.n(s, PED, &[])?;
        let ped = [p[0], p[1]];
        if ped == [0; 2] {
            return None;
        }
        let seated = self.n(s, SEATED, &ped)?[0] & 255 != 0;
        if self.n(s, SPEECH, &[])?[0] & 255 != 0 {
            out.flags |= mix::DIALOGUE;
        }
        if s.native(self.cinematic, &[])?[0] & 255 != 0 {
            out.flags |= mix::CINEMATIC;
        }
        out.listener = self.coords(s, ped)?;
        let mut car = None;
        if seated {
            let v = self.n(s, VEHICLE, &[ped[0], ped[1], 0])?;
            car = Some([v[0], v[1]]).filter(|v| *v != [0; 2]);
            if let Some(v) = car && self.n(s, EXISTS, &v)?[0] & 255 == 0 {
                car = None;
            }
        }
        // The row plays with the title's own radio off, whatever that is tuned to.
        let on = match car {
            Some(car) => Self::radio_on(s, car)?,
            None => false,
        };
        let row = row::car(car, on);
        let mut source = None;
        if seated {
            out.flags |= mix::INTERIOR;
            if let Some(car) = car.filter(|_| row.ours) {
                row::set_volume(self.loudness(s, car).unwrap_or(0.));
                if row.turn_off {
                    s.native(RADIO_OFF, &[car[0], car[1], 1]);
                }
                source = row.powered.then_some(car);
            }
            self.left = source;
        } else {
            // As the title's own stations, it goes on in a car left running, heard from outside.
            source = self.follow(s, keep);
        }
        if let Some(car) = source {
            out.flags |= mix::POWERED;
            out.source = self.coords(s, car)?;
            out.wheel = self.loudness(s, car).map_or(1., wheel_gain);
        }
        #[repr(C, align(16))]
        struct Camera([f32; 16]);
        let mut camera = Camera([0.; 16]);
        {
            let _lock = s.lock()?;
            s.call(0x520bd90, &[camera.0.as_mut_ptr() as u64])?;
        }
        let at = |i: usize| Vec3 { x: camera.0[i], y: camera.0[i + 1], z: camera.0[i + 2] };
        (out.camera_right, out.camera) = (at(0), at(12));
        if s.call(0x12ac20, &[])? & 255 != 0 {
            out.flags |= mix::WHEEL;
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::services;
    use std::sync::atomic::{AtomicU64, Ordering};

    #[test]
    fn the_wheels_volume_is_what_radio_volume_makes_of_it() {
        let db = |v| 20. * wheel_gain(v).log10();
        for (volume, level) in [(0.25, -5.), (0.75, 0.), (1., 2.5), (0., 0.), (f32::NAN, 0.)] {
            assert!((db(volume) - level).abs() < 0.01, "{volume}");
        }
    }
    #[test]
    fn a_car_left_running_is_followed_until_it_stops() {
        /// 1: it exists, 2: its engine runs.
        static CAR: AtomicU64 = AtomicU64::new(0);
        unsafe extern "C" fn invoke(hash: u64, _: *const u64, _: usize, out: *mut u64, _: usize) -> bool {
            unsafe { *out = u64::from(CAR.load(Ordering::Relaxed) & hash != 0) };
            true
        }
        let _guard = row::TEST.lock().unwrap_or_else(|e| e.into_inner());
        let s = Services { invoke, ..services() };
        let mut car = Car { natives: [1; 6], cinematic: 0, engine: 2, loudness: 0, left: None };
        CAR.store(3, Ordering::Relaxed);
        assert_eq!(car.follow(&s, true), None, "none was left");
        row::force_playing([7, 1]);
        car.left = Some([7, 1]);
        assert_eq!(car.follow(&s, true), Some([7, 1]));
        for (now, keep) in [(1, true), (2, true), (3, false)] {
            CAR.store(now, Ordering::Relaxed);
            car.left = Some([7, 1]);
            assert_eq!(car.follow(&s, keep), None);
            CAR.store(3, Ordering::Relaxed);
            assert_eq!(car.follow(&s, true), None, "not taken up again");
        }
        car.left = Some([8, 1]);
        assert_eq!(car.follow(&s, true), None, "another car");
    }
}
