// SPDX-License-Identifier: GPL-3.0-or-later
//! The wheel's own sounds, for My Music's row.
//!
//! The title's menus play their sounds through one function; PengVIn's own menu calls it for its
//! click (`pengvin_menu/page/accept.rs`, GPL-3.0-or-later), which is where its address and
//! arguments are from. Which sounds the wheel plays was found by listening to that function while
//! its rows were scrolled in 1.0.2.1; their names were found by matching the hashes.
use crate::game::Services;
use std::sync::Mutex;

const PLAY: usize = 0x1d2_8d60;
const PLAY_CODE: [u8; 6] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55];
const FRONTEND: usize = 0xab4_3450;
/// The wheel's sound set, and the level it plays its sounds at.
const SET: u64 = 0xb9ba_4c60;
const LEVEL: u64 = 0xc2c8_0000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u32)]
pub enum Sound {
    /// "nav_up" and "nav_down": to another row.
    Up = 0xdcc5_58bb,
    Down = 0xaba6_8430,
    /// "nav_left" and "nav_right": to another tile.
    Left = 0x4d99_bf9c,
    Right = 0x4c3f_e1e7,
    /// "select_down": the button that turns the radio on or off.
    Press = 0xc762_7989,
}
static WAITING: Mutex<Option<Sound>> = Mutex::new(None);
/// Plays a sound in the title's next layout pass.
pub fn play(sound: Sound) {
    *WAITING.lock().unwrap_or_else(|e| e.into_inner()) = Some(sound);
}
/// Runs in the title's layout pass.
pub fn pass(s: &Services) {
    let Some(sound) = WAITING.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
    if s.matches(PLAY, &PLAY_CODE) {
        let frontend = (s.base + FRONTEND) as u64;
        let _ = s.call(PLAY, &[frontend, sound as u64, SET, 0, 0, LEVEL]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sounds_are_the_ones_named() {
        let hash = |name: &str| {
            let h = name.bytes().fold(0u32, |h, b| {
                let h = h.wrapping_add(b.into());
                let h = h.wrapping_add(h << 10);
                h ^ h >> 6
            });
            let h = h.wrapping_add(h << 3);
            let h = h ^ h >> 11;
            h.wrapping_add(h << 15)
        };
        use Sound::*;
        for (sound, name) in
            [(Up, "nav_up"), (Down, "nav_down"), (Left, "nav_left"), (Right, "nav_right"), (Press, "select_down")]
        {
            assert_eq!(sound as u32, hash(name), "{name}");
        }
    }
}
