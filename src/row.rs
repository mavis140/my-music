// SPDX-License-Identifier: GPL-3.0-or-later
//! My Music's own row on the car's radio wheel, after the game's Vehicle, Radio and On Demand:
//! one tile per song.
//!
//! The game's script builds its rows and has no way to add one, so this row is drawn in their
//! place while the game's wheel is hidden. The game's rows go round; this one sits between the
//! last and the first. While it is up, the keys that move the wheel are kept from the game.
//!
//! A song picked here plays with the game's own radio switched off. Nothing is tuned: on 1.0.2.1
//! `_CHANGE_ENTITY_RADIO_STATION` to a station a mod added can crash the game (Custom Radio's
//! notes). The game's radio coming back on ends the row's turn.
use crate::{
    font::{self, Face, Style},
    marks::Mark,
    sound::{self, Sound},
    mix::{PAUSED, WHEEL, now},
    library::Song,
};
use pengvin_mod::{Utf8, overlay::Overlay};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard},
};

/// How long the game gets to change rows after a scroll before it counts as being on its last.
const SETTLE_MS: u64 = 400;
/// A tile has to stay centred this long before its song starts, so passing one by loads nothing.
const DWELL_MS: u64 = 450;
/// The wheel counts as closed when it has not been seen for this long.
const LEAVING_MS: u64 = 250;
const GONE_MS: u64 = 250;
/// How long the game gets to come round to the row you leave for when it has to be sent there.
const SENT_MS: u64 = 700;
/// How long the stick is held to send it one row on, as PengVIn does for a notch of the wheel.
const PUSH_MS: u64 = 90;
/// Keys PengVIn makes the right stick's up and down of: numbers 8 and 5 of the number pad.
const STICK_UP: u8 = 0x68;
const STICK_DOWN: u8 = 0x65;
/// The game's script may switch its radio back on as its wheel closes, or as you get in.
const CLOSING_MS: u64 = 1500;
const SEATED_MS: u64 = 4000;

/// What tells the game's rows apart, as far as it can be read.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Look {
    pub cells: u32,
    pub list: bool,
    /// The game's rows from top to bottom, by the names of their widgets.
    pub rows: Vec<u32>,
    /// Which of them is up, once the wheel shows it.
    pub selected: Option<usize>,
}

/// What the station plays, for the tiles.
#[derive(Clone, Default)]
pub struct Playing {
    pub songs: Arc<Vec<Song>>,
    pub id: String,
    /// A line to show instead of the artist: loading, or why it can't play.
    pub note: String,
}

#[derive(Default)]
pub struct Row {
    /// The row is showing instead of the game's.
    active: bool,
    cursor: usize,
    moved_at: Option<u64>,
    /// The scroll waiting to see whether the game's row changes.
    pending: Option<(u64, Look)>,
    look: Look,
    seen_at: u64,
    open: bool,
    /// The wheel was up at the last tick.
    up: bool,
    last_row: Option<Look>,
    /// The row the game goes to for a scroll it has just been given, and when that was.
    ahead: Option<(u64, usize)>,
    /// Left for this row of the game's, which it is still on its way to. Ours stays in sight
    /// until it is there, or you would see the game's names change places.
    leaving: Option<(u64, usize)>,
    /// The game's rows are being moved one up (true) or down, since when, once begun.
    push: Option<(bool, Option<u64>)>,
    /// That push goes by the controller's stick, not by keys.
    push_pad: bool,
    /// The game was sent to the row being left for, which takes longer.
    sent: bool,
    keys: Vec<(u8, bool)>,
    /// The game's last row is selected, its mouse right above our name.
    under_mouse: bool,
    /// The stick was used here: the game sees it again once it has been let go.
    swallow: bool,
    /// The car the row plays in, and whether it is switched on.
    car: Option<[u64; 2]>,
    power: bool,
    /// The car `power` was last set for: it stays as you left it there.
    power_of: Option<[u64; 2]>,
    /// The car's own radio is on.
    game_on: bool,
    /// The song picked that the station has not come to yet; it doesn't while switched off.
    chosen: Option<String>,
    seated: Option<[u64; 2]>,
    /// Until then the game's radio is switched off again when it comes on.
    hold_until: u64,
    off_at: u64,
    flags: u32,
    playing: Playing,
    select: Option<String>,
    pad: bool,
    buttons: u32,
    stick: (i8, i8),
    /// The wheel's volume of the car, 0 if not known.
    volume: f32,
    log: Vec<String>,
    looks: Vec<Look>,
}

pub struct Decision {
    /// My Music plays in this car.
    pub ours: bool,
    pub powered: bool,
    /// Switch the game's radio off now.
    pub turn_off: bool,
}

impl Row {
    fn say(&mut self, line: String) {
        if self.log.len() < 32 {
            self.log.push(line);
        }
    }
    fn showing(&self, now: u64) -> bool {
        self.open && now.saturating_sub(self.seen_at) < GONE_MS && self.flags & (WHEEL | PAUSED) == WHEEL
    }
    fn usable(&self, now: u64) -> bool {
        self.showing(now) && self.seated.is_some()
    }
    fn enter(&mut self, now: u64, how: &str) {
        self.active = true;
        self.leaving = None;
        self.pending = None;
        self.cursor = self.playing.songs.iter().position(|s| s.id == *self.current()).unwrap_or(0);
        self.moved_at = None;
        self.say(format!("row opened ({how})"));
        if self.car != self.seated {
            // Entering plays, as landing on a station does.
            self.moved_at = Some(now);
        }
    }
    /// The song that plays, or will once switched on.
    fn current(&self) -> &String {
        self.chosen.as_ref().unwrap_or(&self.playing.id)
    }
    fn leave(&mut self, now: u64) {
        self.active = false;
        self.pending = None;
        // From here on, the game's radio coming on is the player's choice.
        self.hold_until = now;
    }

    /// The game's wheel, as its layout pass finds it.
    pub fn observe(&mut self, now: u64, open: bool, look: Look) {
        self.open = open;
        if !open {
            return;
        }
        self.seen_at = now;
        if !self.looks.contains(&look) && self.looks.len() < 24 {
            self.looks.push(look.clone());
            self.say(format!("the game's wheel: {look:?}"));
        }
        if look.selected.is_some() {
            self.under_mouse = look.selected == look.rows.len().checked_sub(1);
        }
        self.look = look;
    }
    /// Ours is in sight, not the game's.
    fn in_sight(&self, now: u64) -> bool {
        let leaving = |&(at, row): &(u64, usize)| {
            now.saturating_sub(at) < (if self.sent { SENT_MS } else { LEAVING_MS }) && self.look.selected != Some(row)
        };
        self.usable(now) && (self.active || self.leaving.as_ref().is_some_and(leaving))
    }

    /// One tick: the time-driven parts. Returns a song to play.
    pub fn tick(&mut self, now: u64, flags: u32) -> Option<String> {
        self.flags = flags;
        self.pushing(now);
        if !self.usable(now) {
            if self.active {
                self.active = false;
                // A song landed on as the wheel closes still counts.
                self.pick();
                if self.car.is_some() {
                    self.hold_until = now + CLOSING_MS;
                }
            }
            self.pending = None;
            self.ahead = None;
            self.up = false;
            return self.select.take();
        }
        if !std::mem::replace(&mut self.up, true) && self.car == self.seated && !self.active {
            self.enter(now, "it was playing");
        }
        if let Some((at, look)) = &self.pending {
            if *look != self.look {
                self.pending = None;
            } else if now.saturating_sub(*at) >= SETTLE_MS {
                self.last_row = Some(self.look.clone());
                self.enter(now, "past the last row");
            }
        }
        if self.moved_at.is_some_and(|at| now.saturating_sub(at) >= DWELL_MS) {
            self.pick();
        }
        self.select.take()
    }
    fn takes_over_on(&self) -> bool {
        self.power || self.game_on || self.power_of != self.seated
    }
    /// The song in the middle plays, or will as soon as you stay on it.
    fn sounding(&self) -> bool {
        if self.car == self.seated { self.power } else { self.moved_at.is_some() && self.takes_over_on() }
    }
    /// Holds the stick for the game as long as a step takes, and always lets it go again.
    fn pushing(&mut self, now: u64) {
        let Some((up, since)) = self.push else { return };
        let key = if up { STICK_UP } else { STICK_DOWN };
        match since {
            None => self.push = Some((up, Some(now))),
            Some(at) if now.saturating_sub(at) >= PUSH_MS => self.push = None,
            Some(_) => return,
        }
        if !self.push_pad {
            self.keys.push((key, self.push.is_some()));
        }
    }
    fn pick(&mut self) {
        if self.moved_at.take().is_none() || self.seated.is_none() {
            return;
        }
        if self.car != self.seated {
            // Taking over from the game's radio: on if that is, or if this car is new to the row.
            self.power = self.takes_over_on();
            (self.car, self.power_of) = (self.seated, self.seated);
        }
        if let Some(song) = self.playing.songs.get(self.cursor)
            && song.id != *self.current()
        {
            self.select = Some(song.id.clone());
            self.chosen = (song.id != self.playing.id).then(|| song.id.clone());
        }
    }

    /// What plays in the car you're in. `game_on` is whether its own radio is on.
    pub fn car(&mut self, now: u64, vehicle: Option<[u64; 2]>, game_on: bool) -> Decision {
        self.game_on = game_on;
        if vehicle != self.seated {
            self.seated = vehicle;
            self.hold_until = now + SEATED_MS;
        }
        if vehicle.is_none() || self.car != vehicle {
            return Decision { ours: false, powered: false, turn_off: false };
        }
        if self.active {
            self.hold_until = now + CLOSING_MS;
        }
        let mut turn_off = false;
        if game_on {
            if now < self.hold_until {
                turn_off = now.saturating_sub(self.off_at) >= 250;
                if turn_off {
                    self.off_at = now;
                }
            } else {
                self.car = None;
                self.say("the game's radio is on again: the row stops".into());
                return Decision { ours: false, powered: false, turn_off: false };
            }
        }
        Decision { ours: true, powered: self.power, turn_off }
    }
    /// Whether the row plays in `vehicle`, also after you left it.
    pub fn plays_in(&self, vehicle: [u64; 2]) -> bool {
        self.car == Some(vehicle) && self.power
    }

    /// Round and round, as the game's rows go.
    fn step(&mut self, now: u64, by: isize) {
        let count = self.playing.songs.len().max(1);
        let to = (self.cursor as isize + by).rem_euclid(count as isize) as usize;
        if to != self.cursor {
            self.cursor = to;
            self.moved_at = Some(now);
            sound::play(if by < 0 { Sound::Left } else { Sound::Right });
        }
    }
    /// The game's row, counting scrolls it has not caught up with.
    fn game_row(&self, now: u64) -> Option<usize> {
        match self.ahead {
            Some((at, row)) if now.saturating_sub(at) < SETTLE_MS => Some(row),
            _ => self.look.selected,
        }
    }
    /// A scroll or stick step: up (true) or down. True keeps it from the game.
    fn vertical(&mut self, now: u64, up: bool) -> bool {
        if !self.usable(now) {
            return false;
        }
        if self.push.is_some() {
            return true;
        }
        let last = self.look.rows.len().saturating_sub(1);
        let row = self.game_row(now);
        if self.active {
            self.leave(now);
            self.sent = false;
            // Up goes to the game's last row and down to its first. When the game is at the
            // other end, the same step takes it round to the right one.
            let far = last > 0 && row == Some(if up { 0 } else { last });
            if far {
                self.ahead = Some((now, if up { last } else { 0 }));
                self.leaving = self.ahead;
                return false;
            }
            // The menu opened on this row: the game's may be on neither end. It is sent to the
            // right one, out of sight, and makes the sound of that step itself.
            let to = if up { last } else { 0 };
            if let Some(row) = row.filter(|r| r.abs_diff(to) == 1) {
                self.push = Some((to < row, None));
                (self.push_pad, self.sent) = (self.pad, true);
                self.ahead = Some((now, to));
                self.leaving = self.ahead;
            } else {
                sound::play(if up { Sound::Up } else { Sound::Down });
            }
            return true;
        }
        self.pending = None;
        self.leaving = None;
        self.sent = false;
        if let Some(row) = row {
            if row == if up { 0 } else { last } {
                self.enter(now, "past the game's rows");
                sound::play(if up { Sound::Up } else { Sound::Down });
                return true;
            }
            self.ahead = Some((now, if up { row - 1 } else { row + 1 }));
            return false;
        }
        if !up {
            if self.last_row.as_ref() == Some(&self.look) {
                self.enter(now, "past the last row");
                sound::play(Sound::Down);
                return true;
            }
            self.pending = Some((now, self.look.clone()));
        }
        false
    }
    fn toggle(&mut self, now: u64) {
        if self.car == self.seated {
            self.power = !self.power;
        } else {
            (self.power, self.power_of) = (true, self.seated);
            self.moved_at = Some(now);
        }
        sound::play(Sound::Press);
    }
    pub fn scroll(&mut self, now: u64, notches: i32) -> bool {
        if notches == 0 {
            return false;
        }
        self.pad = false;
        self.vertical(now, notches > 0)
    }
    /// A key going down (or repeating). True keeps it from the game.
    pub fn key(&mut self, now: u64, vk: u8, repeat: bool) -> bool {
        if !self.usable(now) {
            return false;
        }
        self.pad = false;
        if vk == b'M' && !repeat {
            if self.active { self.leave(now) } else { self.enter(now, "M") }
            return true;
        }
        if !self.active {
            return false;
        }
        match vk {
            b'Q' | 0x25 => self.step(now, -1),
            b'E' | 0x27 => self.step(now, 1),
            b'R' if !repeat => self.toggle(now),
            b'R' => {}
            _ => return false,
        }
        true
    }
    /// The controller: rows on the right stick, songs on the bumpers or the stick, A for power.
    /// Returns the buttons to keep from the game, and whether to keep the right stick from it.
    pub fn pad(&mut self, now: u64, buttons: u32, x: f32, y: f32) -> (u32, bool) {
        use pengvin_mod::input::{PAD_A, PAD_LEFT_SHOULDER, PAD_RIGHT_SHOULDER};
        let pressed = buttons & !self.buttons;
        self.buttons = buttons;
        let side = |v: f32, was: i8| {
            // Past 0.6 is a step; back inside 0.35 allows the next.
            if v.abs() > 0.6 { v.signum() as i8 } else if v.abs() < 0.35 { 0 } else { was }
        };
        let stick = (side(x, self.stick.0), side(y, self.stick.1));
        let was = std::mem::replace(&mut self.stick, stick);
        self.swallow &= stick != (0, 0);
        if !self.usable(now) {
            return (0, self.swallow);
        }
        if pressed != 0 || stick != was {
            self.pad = true;
        }
        if stick.1 != 0 && stick.1 != was.1 {
            self.swallow = self.vertical(now, stick.1 > 0);
        }
        if !self.active {
            return (0, self.swallow);
        }
        if stick.0 != 0 && stick.0 != was.0 {
            self.step(now, stick.0.into());
        }
        if pressed & PAD_LEFT_SHOULDER != 0 {
            self.step(now, -1);
        }
        if pressed & PAD_RIGHT_SHOULDER != 0 {
            self.step(now, 1);
        }
        if pressed & PAD_A != 0 {
            self.toggle(now);
        }
        self.swallow = stick != (0, 0);
        (PAD_LEFT_SHOULDER | PAD_RIGHT_SHOULDER | PAD_A, true)
    }
    /// What the station plays now. The centred tile follows it unless you are moving.
    pub fn publish(&mut self, playing: Playing) {
        if playing.id != self.playing.id {
            self.chosen = None;
        }
        if self.moved_at.is_none()
            && self.select.is_none()
            && (playing.id != self.playing.id || !Arc::ptr_eq(&playing.songs, &self.playing.songs))
            && let Some(at) = playing.songs.iter().position(|s| s.id == playing.id)
        {
            self.cursor = at;
        }
        self.playing = playing;
        self.cursor = self.cursor.min(self.playing.songs.len().saturating_sub(1));
    }
}

static ROW: Mutex<Option<Row>> = Mutex::new(None);
fn with<T>(f: impl FnOnce(&mut Row) -> T) -> T {
    let mut row: MutexGuard<'_, _> = ROW.lock().unwrap_or_else(|e| e.into_inner());
    f(row.get_or_insert_with(Row::default))
}
pub fn ms() -> u64 {
    now()
}
pub fn observe(open: bool, look: Look) {
    with(|r| r.observe(ms(), open, look));
}
/// Returns a song to play, and lines for the log.
pub fn tick(flags: u32) -> (Option<String>, Vec<String>) {
    let (out, keys) = with(|r| ((r.tick(ms(), flags), std::mem::take(&mut r.log)), std::mem::take(&mut r.keys)));
    for (key, down) in keys {
        crate::phone::inject(key, down);
    }
    out
}
/// Where the controller's right stick is to be for the game, while its rows are moved.
pub fn stick() -> Option<f32> {
    with(|r| match r.push {
        Some((up, Some(_))) if r.push_pad => Some(if up { 1. } else { -1. }),
        _ => None,
    })
}
pub fn car(vehicle: Option<[u64; 2]>, game_on: bool) -> Decision {
    with(|r| r.car(ms(), vehicle, game_on))
}
pub fn set_volume(volume: f32) {
    with(|r| r.volume = volume);
}
pub fn plays_in(vehicle: [u64; 2]) -> bool {
    with(|r| r.plays_in(vehicle))
}
pub fn publish(playing: Playing) {
    with(|r| r.publish(playing));
}
/// The controller is in use, not the keyboard and mouse.
pub fn on_pad() -> bool {
    with(|r| r.pad)
}
/// A line for the log.
pub fn note(line: String) {
    with(|r| r.say(line));
}
/// The row is up in place of the game's.
pub fn active() -> bool {
    with(|r| r.in_sight(ms()))
}
/// Held by tests that share the one row.
#[cfg(test)]
pub static TEST: Mutex<()> = Mutex::new(());
/// My Music plays in `car`.
#[cfg(test)]
pub fn force_playing(car: [u64; 2]) {
    with(|r| *r = Row { car: Some(car), power: true, ..Row::default() });
}
/// The title's rows as last seen, and the one that is up.
#[cfg(test)]
pub fn seen() -> (Vec<u32>, Option<usize>) {
    with(|r| (r.look.rows.clone(), r.look.selected))
}
/// Puts the row up, or away, for the wheel's tests.
#[cfg(test)]
pub fn force(active: bool) {
    let t = ms();
    with(|r| {
        *r = Row { active, seated: Some([7, 1]), open: true, seen_at: t, flags: WHEEL, ..Row::default() };
    });
}
pub fn scroll(notches: i32) -> bool {
    with(|r| r.scroll(ms(), notches))
}
pub fn key(vk: u8, repeat: bool) -> bool {
    with(|r| r.key(ms(), vk, repeat))
}
pub fn pad(buttons: u32, x: f32, y: f32) -> (u32, bool) {
    with(|r| r.pad(ms(), buttons, x, y))
}

// --- Covers ---

static COVERS: Mutex<Option<HashMap<String, Arc<Vec<u8>>>>> = Mutex::new(None);
pub fn set_cover(id: &str, bytes: Vec<u8>) {
    COVERS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().insert(id.into(), Arc::new(bytes));
}
pub fn has_cover(id: &str) -> bool {
    COVERS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|c| c.contains_key(id))
}
pub fn cover(id: &str) -> Option<Arc<Vec<u8>>> {
    COVERS.lock().unwrap_or_else(|e| e.into_inner()).as_ref()?.get(id).cloned()
}
/// The overlay's name for a song's cover (FNV-1a, kept apart from this mod's other pictures).
fn cover_key(id: &str) -> u64 {
    id.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)) | 1 << 63
}

// --- Drawing ---

type Rgba = [f32; 4];
const WHITE: Rgba = [0.95, 0.95, 0.95, 1.];
const INK: u8 = 247;
/// The game's kinds of text, measured in screenshots of 1440 lines with the same words in the
/// game's rows and in this one. The row names have a dark grey edge, all else a black one. The
/// picture behind an open wheel is dimmed, and dark greys less so: 18 comes out as the game's 24.
const fn set(cap: f32, gap: f32, edge: f32, edge_ink: u8) -> Style {
    Style { face: Face::Condensed, cap, gap, edge, edge_ink, ink: INK }
}
const NAME: Style = set(20.83, 0.25, 1.5, 18);
const NAME_UP: Style = set(24.4, 0.45, 2., 18);
const PROMPT: Style = set(24.7, 0.22, 2., 0);
const TITLE: Style = set(30., 0.2, 2.3, 0);
const UNDER: Style = Style { face: Face::Under, ink: 207, ..set(24.5, 0.2, 2., 0) };
const TILE: Style = set(16., 0., 2., 0);
const ARROW: Style = Style { face: Face::Marks, ..set(19.2, 0., 1.5, 0) };
const CAP: Style = Style { face: Face::Bold, cap: 15., gap: 0., edge: 0., edge_ink: 0, ink: 12 };
const LINE: Rgba = [0.773, 0.773, 0.773, 1.];
const GREY: Rgba = [0.5, 0.5, 0.5, 1.];
const EDGE: Rgba = [0.02, 0.02, 0.02, 1.];
/// Behind the row if the game's own wheel can't be hidden.
const SHADE: Rgba = [0.035, 0.035, 0.035, 1.];

/// The wheel's own measures, on a screen 1440 high, from the middle of the screen.
struct Canvas<'a> {
    o: &'a Overlay,
    unit: f32,
    middle: f32,
}
impl Canvas<'_> {
    fn x(&self, x: f32) -> f32 {
        self.middle + x * self.unit
    }
    fn rect(&self, x: f32, y: f32, w: f32, h: f32, c: Rgba, radius: f32) {
        let u = self.unit;
        unsafe { (self.o.rect)(self.o.ctx, self.x(x), y * u, w * u, h * u, c[0], c[1], c[2], c[3], radius * u) };
    }
    /// A shape with the black edge the game gives its own.
    fn edged(&self, x: f32, y: f32, w: f32, h: f32, c: Rgba, radius: f32) {
        self.rect(x - 1.5, y - 1.5, w + 3., h + 3., EDGE, if radius > 0. { radius + 1.5 } else { 0. });
        self.rect(x, y, w, h, c, radius);
    }
    fn circle(&self, y: f32, radius: f32, c: Rgba) {
        let u = self.unit;
        unsafe { (self.o.circle)(self.o.ctx, self.x(-477.), y * u, radius * u, c[0], c[1], c[2], c[3], 0.) };
    }
    fn dot(&self, y: f32) {
        if !font::mark(self.o, Mark::Dot, self.x(-477.1), (y - 0.15) * self.unit, self.unit) {
            self.circle(y, 10.5, EDGE);
            self.circle(y, 9., WHITE);
        }
    }
    fn mouse(&self, y: f32) {
        if !font::mark(self.o, Mark::Mouse, self.x(-477.4), (y - 0.75) * self.unit, self.unit) {
            self.edged(-489., y - 19., 23., 38., GREY, 11.);
        }
    }
    /// The line between the dots: 5.65 wide, its left edge part of a pixel, as the game's.
    fn line(&self, y: f32, h: f32, c: Rgba) {
        self.rect(-480., y, 1., h, [c[0], c[1], c[2], c[3] * 0.62], 0.);
        self.rect(-479., y, 5., h, c, 0.);
    }
    fn width(&self, text: &str, style: Style) -> f32 {
        let gaps = style.gap * text.chars().count().saturating_sub(1) as f32;
        font::width(style.face, text).map_or_else(|| self.plain(text, style.cap).0 / self.unit, |w| w * style.cap + gaps)
    }
    /// Size in pixels in the overlay's font, for text the game's can't write.
    fn plain(&self, text: &str, cap: f32) -> (f32, f32) {
        let (mut w, mut h) = (0., 0.);
        let text = Utf8 { data: text.as_ptr(), len: text.len() };
        unsafe { (self.o.measure)(self.o.ctx, text, cap * 1.3 * self.unit / 16., &mut w, &mut h) };
        (w, h)
    }
    /// Text with its capitals centred on height `y`; `align` 0 left, 1 middle, 2 right of `x`.
    fn text(&self, text: &str, x: f32, y: f32, style: Style, align: i32) {
        let u = self.unit;
        let left = self.x(x - self.width(text, style) * align as f32 / 2.);
        let scaled = Style { cap: style.cap * u, gap: style.gap * u, edge: style.edge * u, ..style };
        if font::draw(self.o, text, left, y * u, scaled) {
            return;
        }
        let (_, h) = self.plain(text, style.cap);
        let (o, scale, c) = (self.o, style.cap * 1.3 * u / 16., f32::from(style.ink) / 255.);
        let text = Utf8 { data: text.as_ptr(), len: text.len() };
        unsafe { (o.text)(o.ctx, self.x(x), y * u - h / 2., text, scale, c, c, c, 1., align) };
    }
    /// `text`, shortened to fit `room`.
    fn fitted(&self, text: &str, style: Style, room: f32) -> String {
        if self.width(text, style) <= room {
            return text.into();
        }
        let mut chars: Vec<char> = text.chars().take(120).collect();
        while chars.pop().is_some() {
            let short = format!("{}...", chars.iter().collect::<String>().trim_end());
            if self.width(&short, style) <= room {
                return short;
            }
        }
        String::new()
    }
    fn cap(&self, label: &str, x: f32, y: f32) {
        let w = if label.len() > 1 { 50. } else { 36. };
        self.edged(x - w / 2., y - 18., w, 36., WHITE, 6.);
        self.text(label, x, y, CAP, 1);
    }
}

/// Pictures handed to the overlay so far, and whether each could be read.
static UPLOADED: Mutex<Vec<(String, bool)>> = Mutex::new(Vec::new());

fn picture(o: &Overlay, uploaded: &mut Vec<(String, bool)>, id: &str) -> bool {
    if let Some((_, good)) = uploaded.iter().find(|(i, _)| i == id) {
        return *good;
    }
    let Some(bytes) = cover(id) else { return false };
    if uploaded.len() >= 48 {
        for (id, _) in uploaded.drain(..) {
            unsafe { (o.image_release_memory)(o.ctx, cover_key(&id)) };
        }
    }
    let (mut w, mut h) = (0, 0);
    let good =
        unsafe { (o.image_load_memory)(o.ctx, cover_key(id), bytes.as_ptr(), bytes.len(), &mut w, &mut h) } != 0;
    uploaded.push((id.into(), good));
    good
}

/// Where the tiles and the bar are on their way to the song chosen.
struct Glide {
    at: u64,
    count: usize,
    tiles: f32,
    bar: f32,
}
static GLIDE: Mutex<Glide> = Mutex::new(Glide { at: 0, count: 0, tiles: 0., bar: 0. });
impl Glide {
    /// The tile in the middle, counted on past the list's ends, and the bar's place from 0 to 1.
    fn step(&mut self, now: u64, cursor: usize, count: usize) -> (f32, f32) {
        let n = count as f32;
        let mut to = cursor as f32;
        let bar = if count > 1 { to / (n - 1.) } else { 0. };
        let passed = now.saturating_sub(self.at);
        if passed > 250 || self.count != count {
            (self.tiles, self.bar) = (to, bar);
        } else {
            if count >= 3 {
                // The short way round.
                to += ((self.tiles - to) / n).round() * n;
            }
            let part = 1. - (-(passed as f32) / 55.).exp();
            self.tiles += (to - self.tiles) * part;
            self.bar += (bar - self.bar) * part;
            if (to - self.tiles).abs() < 0.003 {
                self.tiles = cursor as f32;
            }
            if (bar - self.bar).abs() < 0.001 {
                self.bar = bar;
            }
        }
        (self.at, self.count) = (now, count);
        (self.tiles, self.bar)
    }
}
/// The game's rows, by the names of their widgets on 1.0.2.1.
fn name(row: u32) -> &'static str {
    match row {
        0xa43da9d0 => "VEHICLE",
        0x72074564 => "RADIO",
        0x7f74e03f => "ON DEMAND",
        _ => "",
    }
}
/// Called by the wheel's drawing, inside its guards.
pub fn draw(o: &Overlay) {
    if !(o.height > 0. && o.width > 0.) {
        return;
    }
    let time = ms();
    let Some((active, under_mouse, cursor, playing, power, sounding, moving, pad, rows, volume)) = with(|r| {
        r.usable(time).then(|| {
            let on = r.car == r.seated && r.power;
            let moving = r.moved_at.is_some() || r.select.is_some();
            (r.in_sight(time), r.under_mouse, r.cursor, r.playing.clone(), on, r.sounding(), moving, r.pad, r.look.rows.clone(), r.volume)
        })
    }) else {
        return;
    };
    let c = Canvas { o, unit: o.height / 1440., middle: o.width / 2. };
    let rows: Vec<&str> = if rows.is_empty() { vec!["VEHICLE", "RADIO", "ON DEMAND"] } else { rows.iter().map(|r| name(*r)).collect() };
    let height = |i: usize| 64.5 + 55.3 * i as f32;
    let mine = height(rows.len());
    // Until the game's wheel is back, which takes its next layout pass, ours stays.
    if !active && crate::wheel::curtain() != 1 {
        // The way in, under the game's own row names.
        // Clear of the arrow under the game's mouse when that is on the row above.
        if under_mouse && !pad {
            c.line(mine - 27., 19., LINE);
            // Beside the arrow's tip.
            c.rect(-480., mine - 29., 2., 2., LINE, 0.);
            c.rect(-476., mine - 29., 2., 2., LINE, 0.);
        } else {
            c.line(mine - 44.4, 36., LINE);
        }
        c.dot(mine);
        c.text("MY MUSIC", -521.7, mine, NAME, 2);
        return;
    }
    match crate::wheel::curtain() {
        // The game's wheel goes in its next layout pass; until then this would be drawn over it.
        0 => return,
        1 => {}
        _ => {
            let (w, u) = (o.width, c.unit);
            unsafe { (o.rect)(o.ctx, 0., 0., w, 372. * u, SHADE[0], SHADE[1], SHADE[2], 1., 0.) };
            let clear = [SHADE[0], SHADE[1], SHADE[2], 0.];
            unsafe { (o.rect_gradient)(o.ctx, 0., 372. * u, w, 130. * u, [SHADE, SHADE, clear, clear].as_ptr()) };
        }
    }
    // The row names as the game has them, with this one selected and the mouse beside it.
    for (i, row) in rows.iter().enumerate() {
        // Under the dots, and to the arrow over the mouse.
        let last = i + 1 == rows.len();
        c.line(height(i) + 9., if last && !pad { 23. } else { 38. }, LINE);
        // The game sets this one a little further left than the others.
        let right = if *row == "RADIO" { -522.4 } else { -521.7 };
        c.text(row, right, height(i), NAME, 2);
        c.dot(height(i));
    }
    c.text("MY MUSIC", -522.6, mine, NAME_UP, 2);
    if pad {
        c.dot(mine);
    } else {
        // Between the arrow and the mouse the line is seen through something darker.
        c.line(mine - 22., 2.2, [0.46, 0.46, 0.46, 1.]);
        c.mouse(mine);
    }

    let songs = &playing.songs;
    if songs.is_empty() {
        c.text("NO SONGS YET", 0., 120., TITLE, 1);
        return;
    }
    let count = songs.len() as isize;
    let (place, bar) = GLIDE.lock().unwrap_or_else(|e| e.into_inner()).step(time, cursor, songs.len());
    let mut uploaded = UPLOADED.lock().unwrap_or_else(|e| e.into_inner());
    // The tiles slide under a frame that stays, as the game's do.
    let u = c.unit;
    unsafe { (o.push_clip)(o.ctx, c.x(-408.), 40. * u, 816. * u, 160. * u) };
    let middle = place.round() as isize;
    for at in middle - 3..=middle + 3 {
        // Round and round, as the game's; one or two songs are not repeated.
        if count < 3 && !(0..count).contains(&at) {
            continue;
        }
        let song = &songs[at.rem_euclid(count) as usize];
        let x = (at as f32 - place) * 165.33 - 72.;
        if x.abs() > 560. {
            continue;
        }
        c.rect(x, 48., 144., 144., [0.16, 0.16, 0.18, 1.], 0.);
        if picture(o, &mut uploaded, &song.id) {
            // YouTube's pictures are 16:9: the middle square is shown.
            let side = 144. * u;
            unsafe {
                (o.push_clip)(o.ctx, c.x(x), 48. * u, side, side);
                let w = side * 16. / 9.;
                let left = c.x(x) - (w - side) / 2.;
                (o.image_draw_memory)(o.ctx, cover_key(&song.id), left, 48. * u, w, side, 1., 1., 1., 1., 0);
                (o.pop_clip)(o.ctx);
            }
        } else {
            // Whole pixels, or a sliding tile would have its text painted anew every frame.
            let text = c.fitted(&song.title.to_uppercase(), TILE, 128.);
            let left = (x + 72. - c.width(&text, TILE) / 2.) * u;
            c.text(&text, left.round() / u, 120., TILE, 0);
        }
    }
    unsafe { (o.pop_clip)(o.ctx) };
    drop(uploaded);
    for (thick, colour) in [(6., EDGE), (4.5, WHITE)] {
        let (from, size) = (-78., 156.);
        c.rect(from, 42., size, thick, colour, 0.);
        c.rect(from, 198. - thick, size, thick, colour, 0.);
        c.rect(from, 42., thick, size, colour, 0.);
        c.rect(-from - thick, 42., thick, size, colour, 0.);
    }
    c.text("<", -424.5, 120., ARROW, 1);
    c.text(">", 424.5, 120., ARROW, 1);
    c.cap(if pad { "LB" } else { "Q" }, -177.5, 240.);
    c.cap(if pad { "RB" } else { "E" }, 177.5, 240.);
    // The bar shows this song's share of the list.
    c.rect(-134.5, 234.7, 269., 10.6, GREY, 0.);
    let wide = (269. / count as f32).max(20.);
    c.edged(-133. + bar * (269. - wide), 236.2, wide - 3., 7.6, WHITE, 0.);

    let song = &songs[cursor];
    c.text(&c.fitted(&song.title.to_uppercase(), TITLE, 1100.), 0., 291.5, TITLE, 1);
    let line = if !sounding {
        "OFF".to_string()
    } else if !moving && song.id == playing.id && !playing.note.is_empty() {
        playing.note.to_uppercase().replace('…', "...")
    } else {
        song.artist.to_uppercase()
    };
    c.text(&c.fitted(&line, UNDER, 1100.), 0., 338.5, UNDER, 1);
    c.cap(if pad { "A" } else { "R" }, 469.5, 90.5);
    c.text(if power { "TURN OFF" } else { "TURN ON" }, 502.3, 91., PROMPT, 0);
    let level = match volume {
        v if !(v > 0.) => "VOLUME",
        v if v < 0.5 => "VOLUME (LOW)",
        v if v < 0.9 => "VOLUME (MEDIUM)",
        _ => "VOLUME (LOUD)",
    };
    if !pad {
        c.cap("G", 469.5, 149.5);
    }
    c.text(level, 502.3, 150., PROMPT, 0);
}

#[cfg(test)]
mod tests {
    use super::*;
    const CAR: Option<[u64; 2]> = Some([7, 1]);

    fn look(n: u32) -> Look {
        Look { cells: n, ..Look::default() }
    }
    /// The game's three rows with one selected.
    fn rows(selected: usize) -> Look {
        Look { rows: vec![0xa43da9d0, 0x72074564, 0x7f74e03f], selected: Some(selected), ..look(9) }
    }
    fn on_row(selected: usize) -> Row {
        let mut r = open(9);
        r.observe(1000, true, rows(selected));
        r
    }
    fn songs() -> Playing {
        let song = |id: &str| Song { id: id.into(), title: id.into(), artist: String::new() };
        Playing { songs: Arc::new(vec![song("a"), song("b"), song("c")]), id: "a".into(), note: String::new() }
    }
    /// In a car with the wheel open on row `n` at time 1000.
    fn open(n: u32) -> Row {
        let mut r = Row::default();
        r.publish(songs());
        r.car(0, CAR, true);
        r.observe(1000, true, look(n));
        r.tick(1000, WHEEL);
        r
    }
    /// Keeps the wheel seen while time passes.
    fn run(r: &mut Row, from: u64, to: u64, n: u32) -> Option<String> {
        let mut song = None;
        for t in (from..=to).step_by(20) {
            r.observe(t, true, look(n));
            song = r.tick(t, WHEEL).or(song);
        }
        song
    }

    #[test]
    fn scrolling_past_the_last_row_opens_ours_and_up_goes_back() {
        let mut r = open(1);
        assert!(!r.scroll(1000, -1), "the game gets the scroll");
        run(&mut r, 1020, 1100, 1);
        run(&mut r, 1120, 2000, 2);
        assert!(!r.active, "the game changed rows");
        assert!(!r.scroll(2000, -1));
        run(&mut r, 2020, 2500, 2);
        assert!(r.active, "nothing changed: past the last row");
        assert!(r.scroll(2500, 1));
        assert!(!r.active);
        assert!(!r.scroll(2520, 1), "up on the game's rows is the game's");
        // The last row is known now: no waiting.
        assert!(r.scroll(2540, -1));
        assert!(r.active);
    }

    #[test]
    fn it_sits_between_the_games_last_row_and_its_first() {
        // Down from On Demand opens it at once; up goes back there without the game moving.
        let mut r = on_row(2);
        assert!(r.scroll(1000, -1) && r.active);
        assert!(r.scroll(1010, 1) && !r.active);
        // Down again, and on to Vehicle: the game goes round from On Demand itself.
        assert!(r.scroll(1020, -1) && r.active);
        assert!(!r.scroll(1030, -1) && !r.active);
        // Before the game has got there, up is known to come from Vehicle.
        assert!(r.scroll(1040, 1) && r.active);
        // From the top the other way.
        let mut r = on_row(0);
        assert!(r.scroll(1000, 1) && r.active);
        assert!(!r.scroll(1010, 1) && !r.active, "the game goes round to On Demand");
        let mut r = on_row(0);
        assert!(r.scroll(1000, 1) && r.scroll(1010, -1) && !r.active, "the game is on Vehicle already");
    }

    #[test]
    fn fast_scrolling_does_not_skip_it() {
        let mut r = on_row(0);
        // Three notches before the game has moved at all: Radio, On Demand, My Music.
        assert!(!r.scroll(1000, -1) && !r.scroll(1010, -1));
        assert!(r.scroll(1020, -1) && r.active);
        // A scroll the game ignored is forgotten.
        let mut r = on_row(0);
        assert!(!r.scroll(1000, -1));
        r.observe(1390, true, rows(0));
        r.observe(1500, true, rows(0));
        assert!(!r.scroll(1500, -1) && !r.active);
    }

    #[test]
    fn landing_on_a_song_plays_it_and_passing_by_does_not() {
        let mut r = open(1);
        assert!(!r.key(1000, b'E', false), "the game's own row");
        assert!(r.key(1000, b'M', false));
        assert!(r.key(1020, b'E', false) && r.key(1060, b'E', false) && r.key(1070, b'E', true));
        assert_eq!(r.cursor, 0, "goes round");
        assert!(r.key(1080, b'Q', false));
        assert_eq!(r.cursor, 2, "both ways");
        assert_eq!(run(&mut r, 1100, 1400, 1), None);
        assert_eq!(run(&mut r, 1420, 1700, 1), Some("c".into()));
        assert_eq!((r.car, r.power), (CAR, true));
        // The station follows, then moves on by itself.
        r.publish(Playing { id: "c".into(), ..songs() });
        r.publish(Playing { id: "a".into(), ..songs() });
        assert_eq!(r.cursor, 0);
        assert!(r.key(1720, b'R', false));
        assert!(!r.plays_in([7, 1]));
        assert!(!r.key(1720, b'G', false), "the volume stays the game's");
    }

    #[test]
    fn ours_stays_in_sight_until_the_game_is_at_the_row_left_for() {
        let mut r = open(1);
        let rows = |selected| Look { rows: vec![1, 2, 3], selected, ..look(1) };
        r.observe(1000, true, rows(Some(2)));
        assert!(r.under_mouse);
        assert!(r.scroll(1000, -1) && r.active);
        assert!(!r.scroll(1010, -1), "the game goes round to its first row itself");
        assert!(!r.active && r.in_sight(1010));
        r.observe(1040, true, rows(None));
        assert!(r.in_sight(1040) && r.under_mouse);
        r.observe(1060, true, rows(Some(0)));
        assert!(!r.in_sight(1060) && !r.under_mouse);
        // It never waits for long.
        r.observe(1100, true, rows(Some(2)));
        r.ahead = None;
        assert!(r.scroll(1100, -1) && !r.scroll(1110, -1));
        r.observe(1400, true, rows(Some(2)));
        assert!(!r.in_sight(1400));
        // Already there: at once.
        r.observe(1500, true, rows(Some(0)));
        r.ahead = None;
        assert!(r.scroll(1500, 1) && r.scroll(1510, -1));
        assert!(!r.in_sight(1510));
    }

    #[test]
    fn switched_off_it_stays_off_from_song_to_song() {
        let mut r = open(1);
        r.publish(Playing { id: "a".into(), ..songs() });
        r.key(1000, b'M', false);
        run(&mut r, 1000, 1500, 1);
        assert_eq!((r.car, r.power, r.cursor), (CAR, true, 0));
        r.key(1510, b'R', false);
        r.key(1520, b'E', false);
        assert_eq!(run(&mut r, 1530, 2100, 1), Some("b".into()), "ready for when it is switched on");
        assert!(!r.power && !r.car(2100, CAR, false).powered);
        // Back to the first: the station, still off, has not come to the second yet.
        r.key(2110, b'Q', false);
        assert_eq!(run(&mut r, 2120, 2700, 1), Some("a".into()));
        assert!(!r.power);
        // Off, to the game's rows and back.
        r.key(2710, b'E', false);
        run(&mut r, 2720, 3300, 1);
        r.key(3310, b'M', false);
        r.key(3320, b'M', false);
        assert_eq!(r.cursor, 1, "the song picked, not the one last heard");
        run(&mut r, 3330, 3900, 1);
        assert!(!r.power);
        // Switched on, it stays on.
        r.key(3910, b'R', false);
        r.key(3920, b'E', false);
        assert_eq!(run(&mut r, 3930, 4500, 1), Some("c".into()));
        assert!(r.power);
    }

    #[test]
    fn leaving_the_row_the_menu_opened_on_goes_to_the_next_one() {
        // The game's own rows are on the middle one, Radio, out of sight.
        for (notch, key, to) in [(1, STICK_DOWN, 2), (-1, STICK_UP, 0)] {
            let look = |i| Look { rows: vec![1, 2, 3], selected: Some(i), ..Look::default() };
            let mut r = open(1);
            r.observe(1000, true, look(1));
            r.enter(1000, "test");
            assert!(r.scroll(1100, notch), "the game would go the other way");
            assert!(!r.active && r.in_sight(1100));
            r.tick(1110, WHEEL);
            assert_eq!(std::mem::take(&mut r.keys), [(key, true)]);
            assert!(r.scroll(1150, notch), "one thing at a time");
            r.observe(1190, true, look(1));
            r.tick(1190, WHEEL);
            assert_eq!(r.keys, []);
            r.tick(1205, WHEEL);
            assert_eq!(std::mem::take(&mut r.keys), [(key, false)]);
            r.observe(1400, true, look(1));
            assert!(r.in_sight(1400), "Radio is not shown on the way");
            r.observe(1420, true, look(to));
            assert!(!r.in_sight(1420));
            // Back again, as from any end.
            assert!(r.scroll(1600, -notch) && r.active);
        }
        // The menu closing halfway still lets the key go.
        let mut r = open(1);
        r.observe(1000, true, Look { rows: vec![1, 2, 3], selected: Some(1), ..Look::default() });
        r.enter(1000, "test");
        r.scroll(1100, 1);
        r.tick(1110, WHEEL);
        r.tick(5000, 0);
        assert_eq!(r.keys, [(STICK_DOWN, true), (STICK_DOWN, false)]);
    }

    #[test]
    fn switched_off_it_says_off_from_song_to_song() {
        let mut r = open(1);
        assert!(r.key(1000, b'M', false));
        assert!(r.sounding(), "landing here plays");
        run(&mut r, 1000, 1500, 1);
        assert!(r.sounding());
        r.key(1600, b'R', false);
        assert!(!r.sounding());
        r.key(1700, b'E', false);
        assert_eq!(r.cursor, 1);
        for t in (1700..=2300).step_by(20) {
            run(&mut r, t, t, 1);
            assert!(!r.sounding(), "at {t}");
        }
        r.key(2300, b'R', false);
        assert!(r.sounding());
        r.key(2400, b'E', false);
        assert!(r.sounding(), "on, it names the artist at once");
    }

    #[test]
    fn the_power_is_kept_with_the_car() {
        let mut r = open(1);
        r.key(1000, b'M', false);
        run(&mut r, 1000, 1500, 1);
        r.key(1510, b'R', false);
        // The game's radio was switched on meanwhile, so this is on too when it takes over.
        (r.car, r.game_on) = (None, true);
        r.moved_at = Some(1520);
        r.pick();
        assert!(r.power);
        // With that off it stays as it was left, but R always switches it on.
        (r.car, r.game_on, r.power) = (None, false, false);
        r.moved_at = Some(1530);
        r.pick();
        assert!(!r.power);
        r.car = None;
        r.toggle(1540);
        r.pick();
        assert!(r.power);
        // Another car starts on.
        (r.power, r.seated) = (false, Some([8, 1]));
        r.moved_at = Some(1550);
        r.pick();
        assert!(r.power);
    }

    #[test]
    fn the_games_radio_is_held_off_until_you_turn_it_on() {
        let mut r = open(1);
        r.key(1000, b'M', false);
        run(&mut r, 1000, 1500, 1);
        let d = r.car(1500, CAR, true);
        assert!(d.ours && d.powered && d.turn_off);
        assert!(!r.car(1520, CAR, true).turn_off, "not every frame");
        // The wheel closes, and the game's script switches its radio on as it does.
        r.tick(2000, 0);
        assert!(!r.active);
        assert!(r.car(2100, CAR, true).turn_off);
        assert!(r.car(9000, CAR, false).ours);
        // Opened again: straight to our row. Then back to the game's rows, and a station picked.
        r.observe(9100, true, look(1));
        r.tick(9100, WHEEL);
        assert!(r.active);
        r.scroll(9140, 1);
        let d = r.car(9200, CAR, true);
        assert!(!d.ours && !d.turn_off);
        assert!(!r.car(9300, CAR, false).ours, "it stays with the game");
    }

    #[test]
    fn it_belongs_to_one_car_and_waits_for_you() {
        let mut r = open(1);
        r.key(1000, b'M', false);
        run(&mut r, 1000, 1500, 1);
        assert!(!r.car(1600, None, false).ours);
        r.tick(1600, 0);
        assert!(r.plays_in([7, 1]));
        assert!(!r.car(2000, Some([8, 1]), true).ours, "another car has its own radio");
        r.car(3000, None, false);
        let d = r.car(20_000, CAR, true);
        assert!(d.ours && d.turn_off, "the game turns the radio on as you get in");
    }

    #[test]
    fn on_foot_or_with_the_wheel_closed_nothing_is_taken() {
        let mut r = open(1);
        r.car(1000, None, false);
        assert!(!r.key(1000, b'M', false) && !r.scroll(1000, -1));
        assert_eq!(r.pad(1000, u32::MAX, 1., -1.), (0, false));
        let mut r = open(1);
        assert!(!r.key(1500, b'M', false), "the wheel was last seen half a second ago");
        let mut r = open(1);
        r.tick(1000, 0);
        assert!(!r.key(1000, b'M', false), "a weapon wheel or none");
    }

    #[test]
    fn the_controller_works_the_same() {
        use pengvin_mod::input::{PAD_A, PAD_DPAD_LEFT, PAD_RIGHT_SHOULDER};
        let mut r = open(3);
        assert_eq!(r.pad(1000, PAD_DPAD_LEFT, 0., -1.), (0, false));
        run(&mut r, 1000, 1420, 3);
        assert!(r.active);
        r.pad(1420, PAD_DPAD_LEFT, 0., -1.);
        let (kept, stick) = r.pad(1430, PAD_DPAD_LEFT | PAD_RIGHT_SHOULDER, 0., 0.);
        assert!(stick && kept & PAD_DPAD_LEFT == 0 && kept & PAD_A != 0);
        r.pad(1440, PAD_DPAD_LEFT | PAD_RIGHT_SHOULDER, 1., 0.);
        r.pad(1450, PAD_DPAD_LEFT, 0.9, 0.);
        assert_eq!(r.cursor, 2, "one step for the bumper, one for the stick");
        assert_eq!(r.pad(1460, PAD_DPAD_LEFT, 0., 1.), (0, true));
        assert!(!r.active);
        assert_eq!(r.pad(1470, PAD_DPAD_LEFT, 0., 1.), (0, true), "the same push does not move the game");
        assert_eq!(r.pad(1480, PAD_DPAD_LEFT, 0., 0.), (0, false));
    }

    #[test]
    fn tiles_and_bar_glide_the_short_way_and_settle() {
        let mut g = Glide { at: 0, count: 0, tiles: 0., bar: 0. };
        assert_eq!(g.step(1000, 0, 4), (0., 0.), "in place at once when opened");
        // From the first song round to the last: the tiles go back one, the bar all the way.
        let (tiles, bar) = g.step(1016, 3, 4);
        assert!(tiles < 0. && tiles > -1. && bar > 0. && bar < 1.);
        let mut last = (tiles, bar);
        for t in (1032..1600).step_by(16) {
            let next = g.step(t, 3, 4);
            assert!(next.1 >= last.1);
            last = next;
        }
        assert_eq!(last, (3., 1.));
        assert_eq!(g.step(1610, 0, 1), (0., 0.));
    }

    #[test]
    fn an_empty_list_is_harmless() {
        let mut r = open(1);
        r.publish(Playing::default());
        r.key(1000, b'M', false);
        r.key(1000, b'E', false);
        assert_eq!(run(&mut r, 1000, 2000, 1), None);
        assert_ne!(cover_key("A2VpR8HahKc"), cover_key("PvM79DJ2PmM"));
    }

    /// Writes what the row draws, one call per line, to ROW_DRAWING, to look at outside the game.
    #[test]
    #[ignore = "for looking at"]
    fn drawing() {
        use std::{fmt::Write, mem::MaybeUninit};
        static OUT: Mutex<String> = Mutex::new(String::new());
        fn put(line: String) {
            writeln!(OUT.lock().unwrap(), "{line}").unwrap();
        }
        fn str(t: Utf8) -> &'static str {
            unsafe { std::str::from_utf8(std::slice::from_raw_parts(t.data, t.len)).unwrap() }
        }
        unsafe extern "C" fn rect(_: usize, x: f32, y: f32, w: f32, h: f32, r: f32, g: f32, b: f32, a: f32, k: f32) {
            put(format!("rect\t{x}\t{y}\t{w}\t{h}\t{r}\t{g}\t{b}\t{a}\t{k}"));
        }
        unsafe extern "C" fn text(_: usize, x: f32, y: f32, t: Utf8, s: f32, r: f32, g: f32, b: f32, a: f32, l: i32) {
            put(format!("text\t{x}\t{y}\t{s}\t{r}\t{g}\t{b}\t{a}\t{l}\t{}", str(t)));
        }
        unsafe extern "C" fn measure(_: usize, t: Utf8, s: f32, w: *mut f32, h: *mut f32) {
            unsafe { (*w, *h) = (str(t).chars().count() as f32 * s * 8., s * 16.) };
        }
        unsafe extern "C" fn load(_: usize, _: u64, _: *const u8, _: usize, _: *mut u32, _: *mut u32) -> i32 {
            1
        }
        unsafe extern "C" fn clip(_: usize, x: f32, y: f32, w: f32, h: f32) {
            put(format!("clip\t{x}\t{y}\t{w}\t{h}"));
        }
        unsafe extern "C" fn pop(_: usize) {}
        unsafe extern "C" fn no_canvas(_: usize, _: u32, _: u32) -> u32 {
            0
        }
        unsafe extern "C" fn image(
            _: usize, k: u64, x: f32, y: f32, w: f32, h: f32, r: f32, _: f32, _: f32, _: f32, _: i32,
        ) -> i32 {
            put(format!("image\t{x}\t{y}\t{w}\t{h}\t{r}\t{k}"));
            1
        }
        unsafe extern "C" fn line(_: usize, x: f32, y: f32, p: f32, q: f32, r: f32, _: f32, _: f32, _: f32, t: f32) {
            put(format!("line\t{x}\t{y}\t{p}\t{q}\t{r}\t{t}"));
        }
        #[rustfmt::skip]
        unsafe extern "C" fn tri(_: usize, a: f32, b: f32, c: f32, d: f32, e: f32, f: f32, _: f32, _: f32, _: f32, _: f32) {
            put(format!("tri\t{a}\t{b}\t{c}\t{d}\t{e}\t{f}"));
        }
        #[rustfmt::skip]
        unsafe extern "C" fn circle(_: usize, x: f32, y: f32, r: f32, c: f32, _: f32, _: f32, a: f32, _: f32) {
            put(format!("rect\t{}\t{}\t{}\t{}\t{c}\t{c}\t{c}\t{a}\t{r}", x - r, y - r, r * 2., r * 2.));
        }
        unsafe extern "C" fn fade(_: usize, x: f32, y: f32, w: f32, h: f32, _: *const [f32; 4]) {
            put(format!("fade\t{x}\t{y}\t{w}\t{h}"));
        }
        let mut o = MaybeUninit::<Overlay>::zeroed();
        // SAFETY: only the fields set here are read by `draw`.
        let o = unsafe {
            let p = o.as_mut_ptr();
            (&raw mut (*p).width).write(2560.);
            (&raw mut (*p).height).write(1440.);
            (&raw mut (*p).rect).cast::<usize>().write(rect as *const () as usize);
            (&raw mut (*p).text).cast::<usize>().write(text as *const () as usize);
            (&raw mut (*p).line).cast::<usize>().write(line as *const () as usize);
            (&raw mut (*p).triangle).cast::<usize>().write(tri as *const () as usize);
            (&raw mut (*p).rect_gradient).cast::<usize>().write(fade as *const () as usize);
            (&raw mut (*p).circle).cast::<usize>().write(circle as *const () as usize);
            // No pictures of text: the names are listed as plain text instead.
            (&raw mut (*p).canvas_create).cast::<usize>().write(no_canvas as *const () as usize);
            (&raw mut (*p).measure).cast::<usize>().write(measure as *const () as usize);
            (&raw mut (*p).image_load_memory).cast::<usize>().write(load as *const () as usize);
            (&raw mut (*p).push_clip).cast::<usize>().write(clip as *const () as usize);
            (&raw mut (*p).pop_clip).cast::<usize>().write(pop as *const () as usize);
            (&raw mut (*p).image_draw_memory).cast::<usize>().write(image as *const () as usize);
            &*p.cast_const()
        };
        let list = [
            ("A2VpR8HahKc", "One More Time", "Daft Punk"),
            ("PvM79DJ2PmM", "The Less I Know The Better", "Tame Impala"),
            ("TmKh7lAwnBI", "DÁKITI", "Bad Bunny, JHAY CORTEZ"),
            ("acEOASYioGY", "CALLAÍTA", "Bad Bunny"),
        ];
        let songs = list.map(|(id, t, a)| Song { id: id.into(), title: t.into(), artist: a.into() }).to_vec();
        for (id, ..) in &list {
            set_cover(id, vec![1]);
            put(format!("key\t{}\t{id}", cover_key(id)));
        }
        let t = ms();
        with(|r| {
            *r = open(1);
            r.publish(Playing { songs: Arc::new(songs), id: "PvM79DJ2PmM".into(), note: String::new() });
            r.observe(t, true, rows(2));
            r.volume = 0.75;
        });
        draw(o);
        put("next".into());
        crate::wheel::tests::set_curtain(1);
        with(|r| {
            (r.active, r.car, r.power) = (true, r.seated, true);
        });
        draw(o);
        std::fs::write(std::env::var("ROW_DRAWING").unwrap(), &*OUT.lock().unwrap()).unwrap();
    }
}
