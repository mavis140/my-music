// SPDX-License-Identifier: GPL-3.0-or-later
//! My Music: your own songs as a row of their own on the car's radio wheel, and a phone app to find
//! them. No station is added to the title's radio and none is tuned: a song plays with the title's
//! own radio switched off.
mod car;
mod decode;
mod font;
mod game;
mod library;
mod marks;
mod mix;
mod phone;
mod player;
mod resample;
mod row;
mod run;
mod sound;
mod station;
mod tools;
mod wheel;

use game::Services;
use pengvin_mod::{Host, LogLevel, NativeMod, config::ConfigId, hooks::Regs, input::Pad, overlay::Overlay};
use station::Station;
use std::{
    cell::Cell,
    panic::catch_unwind,
    sync::{
        Mutex, OnceLock, RwLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

static HOST: OnceLock<Host> = OnceLock::new();
static SERVICES: OnceLock<Services> = OnceLock::new();
static RUNNING: Mutex<Option<Running>> = Mutex::new(None);
/// The hook does nothing while this is 0.
static GATE: AtomicU64 = AtomicU64::new(0);
/// Read by the hook and the drawing while they run; written to end the mod.
static LIFETIME: RwLock<()> = RwLock::new(());
/// A car left running keeps playing.
static KEEP_PLAYING: AtomicBool = AtomicBool::new(true);

#[cfg_attr(test, allow(dead_code))]
fn host() -> Option<Host> {
    HOST.get().copied()
}
/// A line for the mod's log.
fn log(line: &str) {
    if let Some(host) = HOST.get() {
        host.log(LogLevel::Info, line);
    }
}

struct Running {
    host: Host,
    car: car::Car,
    station: Option<Station>,
}
impl Running {
    fn tick(&mut self, s: &Services, ready: bool) -> Result<(), String> {
        // Loading or in a menu, there is nobody to ask about.
        let state = if ready { self.car.sample(s, KEEP_PLAYING.load(Ordering::Relaxed)) } else { None };
        let state = state.unwrap_or_else(mix::State::new);
        if self.station.is_none() {
            if state.flags & mix::VALID == 0 {
                return Ok(());
            }
            self.station = Some(Station::start(self.host, *s)?);
            GATE.store(1, Ordering::Release);
        }
        let Some(station) = &self.station else { return Ok(()) };
        for action in phone::tick(station.playing().songs, station.note()) {
            match action {
                phone::Action::List(songs) => station.set_list(songs),
                phone::Action::Search(number, words) => station.search(number, words),
            }
        }
        station.publish(state);
        row::publish(station.playing());
        let (song, lines) = row::tick(state.flags);
        if let Some(id) = song {
            station.select(id);
        }
        let names = font::take_names();
        if !names.is_empty() {
            log(&format!("the title's fonts: {}", names.join(", ")));
        }
        lines.iter().for_each(|line| log(line));
        Ok(())
    }
}

/// Before the title's layout pass, on the title's own thread.
unsafe extern "C" fn layout(_: usize, regs: *mut Regs) {
    thread_local! { static INSIDE: Cell<bool> = const { Cell::new(false) }; }
    struct Leave;
    impl Drop for Leave {
        fn drop(&mut self) {
            INSIDE.with(|v| v.set(false));
        }
    }
    let _ = catch_unwind(|| {
        let Ok(_life) = LIFETIME.try_read() else { return };
        if GATE.load(Ordering::Acquire) == 0 || INSIDE.with(|v| v.replace(true)) {
            return;
        }
        let _leave = Leave;
        if let Some(s) = SERVICES.get() {
            // SAFETY: the host lends the registers for the call; rcx is the pass's own argument.
            wheel::pass(s, unsafe { (*regs).rcx } as usize);
        }
    });
}

unsafe extern "C" fn volume_changed(_: usize, _: ConfigId, value: i64) {
    station::VOLUME.store(value.clamp(10, 400) as u32, Ordering::Relaxed);
}
unsafe extern "C" fn shuffle_changed(_: usize, _: ConfigId, on: bool) {
    station::SHUFFLE.store(on, Ordering::Relaxed);
}
unsafe extern "C" fn keep_changed(_: usize, _: ConfigId, on: bool) {
    KEEP_PLAYING.store(on, Ordering::Relaxed);
}
fn settings(host: Host) {
    let config = host.config();
    if let Some(id) = config.register_int(
        "volume",
        "Volume (%)",
        "The songs' own volume. 100% is about as loud as the title's stations; the car's volume on the radio wheel \
         and the title's radio volume count as well.",
        100, 10, 400, 10, Some(volume_changed), 0,
    ) {
        station::VOLUME.store(config.get_int(id).clamp(10, 400) as u32, Ordering::Relaxed);
    }
    if let Some(id) =
        config.register_bool("shuffle", "Shuffle", "Play the list in a random order.", false, Some(shuffle_changed), 0)
    {
        station::SHUFFLE.store(config.get_bool(id), Ordering::Relaxed);
    }
    if let Some(id) = config.register_bool(
        "keep_playing",
        "Keep playing in a car left running",
        "When you leave a car with its engine running, the song goes on in it, as the title's own stations do.",
        true, Some(keep_changed), 0,
    ) {
        KEEP_PLAYING.store(config.get_bool(id), Ordering::Relaxed);
    }
}

struct MyMusic;
impl NativeMod for MyMusic {
    const HAS_OVERLAY: bool = true;
    const HAS_KEY_LISTENER: bool = true;
    const HAS_MOUSE_LISTENER: bool = true;
    const HAS_GAMEPAD_LISTENER: bool = true;

    fn init(host: Host) -> Result<Self, String> {
        let s = Services::new(host).ok_or("this is not title build 1.0.2.1, the only one My Music knows; it stays off")?;
        if HOST.set(host).is_err() || SERVICES.set(s).is_err() {
            return Err("My Music is loaded already".into());
        }
        let car = car::Car::new(host)?;
        let (at, code) = game::LAYOUT;
        // SAFETY: the start of a function, checked above; the callback and gate are static.
        if !unsafe { host.hooks().stage_entry(s.base + at, code, Some(layout), None, 0, Some(&GATE)) } {
            return Err("the title's menu can't be followed; another mod may have changed it".into());
        }
        // The title's font, for the row's text.
        let staged = font::change(s.base, |at| s.u64(at)).is_some_and(|(at, before, after)| {
            // SAFETY: a pointer to a function that calls the one that was there.
            unsafe { host.hooks().stage_patch(at, &before, &after) }
        });
        if !staged {
            log("the title's font can't be read, perhaps because another mod does: the wheel's row uses another, and the phone app shows no text");
        }
        settings(host);
        if !phone::add(host) {
            log("the phone takes no apps, so songs can only be added in songs.txt");
        }
        *RUNNING.lock().unwrap_or_else(|e| e.into_inner()) = Some(Running { host, car, station: None });
        Ok(Self)
    }
    fn tick(&self, _: u32, _: f64, player: bool) {
        let done = catch_unwind(|| {
            let mut running = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
            match (running.as_mut(), SERVICES.get()) {
                (Some(r), Some(s)) => r.tick(s, player && r.host.natives().script_thread() != 0),
                _ => Ok(()),
            }
        });
        if let Err(why) = done.unwrap_or_else(|_panic| Err("something went wrong".into())) {
            log(&format!("{why}; My Music stops until the title is started again"));
            self.shutdown();
        }
    }
    fn overlay(&self, o: &Overlay) {
        let Ok(_life) = LIFETIME.try_read() else { return };
        if GATE.load(Ordering::Acquire) != 0 {
            row::draw(o);
        }
    }
    fn on_key(&self, vk: u8, down: bool, repeats: u16, _: u8) -> bool {
        // A controller's buttons come as keys too: they belong to `on_gamepad`.
        if (0xc3..=0xd2).contains(&vk) {
            return false;
        }
        if down {
            phone::PAD.store(false, Ordering::Relaxed);
        }
        phone::key(vk, down, repeats > 0) || down && row::key(vk, repeats > 0)
    }
    fn on_mouse(&self, _: u8, _: i32, _: i32, wheel: i32) -> bool {
        wheel != 0 && row::scroll(wheel)
    }
    fn on_gamepad(&self, slot: u32, connected: bool, pad: &mut Pad) -> u32 {
        if !connected || slot != 0 {
            return 0;
        }
        if pad.buttons != 0 {
            phone::PAD.store(true, Ordering::Relaxed);
        }
        let (kept, stick) = row::pad(pad.buttons, pad.right_x, pad.right_y);
        if stick {
            (pad.right_x, pad.right_y) = (0., 0.);
        }
        if let Some(y) = row::stick() {
            (pad.right_x, pad.right_y) = (0., y);
        }
        kept
    }
    fn shutdown(&self) {
        GATE.store(0, Ordering::Release);
        let _hooks = LIFETIME.write().unwrap_or_else(|e| e.into_inner());
        let running = RUNNING.lock().unwrap_or_else(|e| e.into_inner()).take();
        // A tick that was still running may have opened the gate again; none can now.
        GATE.store(0, Ordering::Release);
        drop(running);
    }
}
pengvin_mod::declare_mod!(MyMusic);

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, collections::BTreeMap};

    pub const BASE: usize = 0x1_4000_0000;
    thread_local! { static MEMORY: RefCell<BTreeMap<usize, u8>> = RefCell::default(); }
    /// Puts bytes in the title's memory, as this test's thread sees it.
    pub fn put(at: usize, bytes: &[u8]) {
        MEMORY.with(|m| m.borrow_mut().extend(bytes.iter().enumerate().map(|(i, b)| (at + i, *b))));
    }
    unsafe extern "C" fn read(at: usize, out: *mut u8, len: usize) -> bool {
        MEMORY.with(|m| {
            let m = m.borrow();
            (0..len).all(|i| m.get(&(at + i)).is_some_and(|b| {
                unsafe { *out.add(i) = *b };
                true
            }))
        })
    }
    unsafe extern "C" fn call(at: usize, _: *const u64, _: usize, _: *mut u64, _: *mut u32) -> bool {
        panic!("a call to {at:x}")
    }
    unsafe extern "C" fn invoke(hash: u64, _: *const u64, _: usize, _: *mut u64, _: usize) -> bool {
        panic!("a call of script function {hash:x}")
    }
    /// A title with nothing in it but what the test puts there.
    pub fn services() -> Services {
        Services { base: BASE, image_size: 0x0b06d000, read, call_win64: call, invoke }
    }

    #[test]
    fn only_the_known_code_is_accepted() {
        let s = services();
        assert!(!s.known());
        for (at, code) in game::SIGNATURES {
            put(BASE + at, code);
        }
        assert!(s.known());
        for (at, code) in game::SIGNATURES {
            put(BASE + at, &[!code[0]]);
            assert!(!s.known(), "{at:x}");
            put(BASE + at, &code[..1]);
        }
        let (at, code) = game::LAYOUT;
        assert!(s.matches(at, code), "the hook goes where the check looks");
    }
    #[test]
    fn the_volume_and_pause_are_read_from_the_title() {
        let s = services();
        assert_eq!((s.radio_volume(), s.paused()), (None, None));
        put(BASE + 0x9f15e98, &5u32.to_le_bytes());
        put(BASE + 0x9f15eac, &8u32.to_le_bytes());
        assert!((s.radio_volume().unwrap() - 0.4).abs() < 1e-6);
        put(BASE + 0x9f15eac, &11u32.to_le_bytes());
        assert_eq!(s.radio_volume(), None);
        let word = |at: usize, v: usize| put(at, &(v as u64).to_le_bytes());
        let (manager, table, app, vtable) = (0x5000, 0x6000, 0x7000, 0x8000);
        word(BASE + 0x999abd8, manager);
        word(manager + 0x20, table);
        put(manager + 0x28, &2u16.to_le_bytes());
        for (i, key) in [0x01c46ad2u32, 0x8646b488].into_iter().enumerate() {
            put(table + i * 16, &key.to_le_bytes());
            word(table + i * 16 + 8, app);
        }
        word(app, vtable);
        word(vtable + 0x28, BASE + 0x4df8430);
        for (state, paused) in [(1, false), (2, true)] {
            put(app + 0x3a, &[state]);
            assert_eq!(s.paused(), Some(paused));
        }
        word(vtable + 0x28, BASE);
        assert_eq!(s.paused(), None, "another kind of app");
    }
}
