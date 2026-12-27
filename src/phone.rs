// SPDX-License-Identifier: GPL-3.0-or-later
//! My Music on the in-game phone: find songs on YouTube Music and add them to the list the car's wheel
//! plays, move them and remove them. It plays nothing itself.
//!
//! PengVIn hands an app the phone's screen as a picture of 512 by 1024 pixels and sends it the
//! player's presses. While you type, the keyboard is this app's alone. What the app wants done is
//! left in `actions` for this mod's tick.
use crate::{
    font::{self, Face},
    library::{Found, Song},
};
use pengvin_mod::phone::{App, Listing, PRESS_ACCEPT, PRESS_BACK, PRESS_DOWN, PRESS_FIRST, PRESS_SECOND, PRESS_UP};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Debug, PartialEq, Clone)]
pub enum Action {
    /// The list as it is to be from now on.
    List(Vec<Song>),
    /// Look for these words; the number comes back with the answer.
    Search(u32, String),
}
#[derive(Default, PartialEq)]
enum Mode {
    #[default]
    List,
    /// The song at the cursor moves with it; this is the list as it was.
    Moving(Arc<Vec<Song>>, usize),
    /// Asking whether to remove the song at the cursor.
    Asking,
    /// Words are being typed.
    Typing,
    Waiting,
    Results(Vec<Found>),
    /// Why there is nothing to show.
    Failed(String),
}
#[derive(Default)]
struct Phone {
    id: u32,
    open: bool,
    dirty: bool,
    songs: Arc<Vec<Song>>,
    pad: bool,
    mode: Mode,
    /// The search bar has the cursor, above the rows.
    bar: bool,
    at: usize,
    top: usize,
    text: String,
    /// The number of the last search.
    search: u32,
    actions: Vec<Action>,
    covers: HashMap<String, Option<Vec<u8>>>,
    /// How far the first set-up is, while it runs.
    note: Option<String>,
}
static PHONE: Mutex<Option<Phone>> = Mutex::new(None);
static HOST: OnceLock<pengvin_mod::Host> = OnceLock::new();
/// The controller was used last, not the keyboard or mouse.
pub static PAD: AtomicBool = AtomicBool::new(false);
/// As much as fits a search.
const MOST_TEXT: usize = 60;

fn with<T>(f: impl FnOnce(&mut Phone) -> T) -> T {
    f(PHONE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default())
}
/// The keyboard is ours: other mods' hotkeys rest, and what is typed is collected.
fn take_keyboard(on: bool) {
    if let Some(host) = HOST.get() {
        host.input().focus(on);
        host.input_ext().set_want_text(on);
    }
}

// --- What the presses do ---

impl Phone {
    fn rows(&self) -> usize {
        match &self.mode {
            Mode::List | Mode::Moving(..) | Mode::Asking => self.songs.len(),
            Mode::Results(found) => found.len(),
            _ => 0,
        }
    }
    fn go(&mut self, mode: Mode) {
        if (mode == Mode::Typing) != (self.mode == Mode::Typing) {
            take_keyboard(mode == Mode::Typing);
        }
        self.mode = mode;
        (self.at, self.top) = (0, 0);
        self.bar = !matches!(&self.mode, Mode::Results(found) if !found.is_empty());
        self.dirty = true;
    }
    fn step(&mut self, by: isize) {
        self.dirty = true;
        let Some(last) = self.rows().checked_sub(1) else { return };
        match self.mode {
            Mode::Asking => return,
            Mode::Moving(..) => {}
            _ if self.bar => {
                self.bar = by < 0;
                return;
            }
            _ if by < 0 && self.at == 0 => {
                self.bar = true;
                return;
            }
            _ => {}
        }
        let to = self.at.saturating_add_signed(by).min(last);
        if matches!(self.mode, Mode::Moving(..)) && to != self.at {
            let mut songs = (*self.songs).clone();
            let song = songs.remove(self.at);
            songs.insert(to, song);
            self.songs = Arc::new(songs);
        }
        self.at = to;
    }
    /// True if the app used it; a Back it did not use closes the app.
    fn press(&mut self, press: u32, again: bool) -> bool {
        self.dirty = true;
        match press {
            PRESS_UP => self.step(-1),
            PRESS_DOWN => self.step(1),
            _ if again => {}
            PRESS_BACK => return self.back(),
            PRESS_ACCEPT | PRESS_FIRST | PRESS_SECOND => self.act(press),
            _ => {}
        }
        true
    }
    fn back(&mut self) -> bool {
        match std::mem::take(&mut self.mode) {
            Mode::List => return false,
            Mode::Moving(songs, at) => (self.songs, self.at) = (songs, at),
            Mode::Asking => {}
            mode => {
                self.mode = mode;
                self.go(Mode::List);
            }
        }
        true
    }
    fn act(&mut self, press: u32) {
        if self.mode == Mode::Typing {
            if press == PRESS_ACCEPT {
                self.submit();
            }
            return;
        }
        if self.bar {
            if press == PRESS_ACCEPT {
                self.text.clear();
                self.go(Mode::Typing);
            }
            return;
        }
        match (std::mem::take(&mut self.mode), press) {
            (Mode::List, PRESS_SECOND) => self.mode = Mode::Asking,
            (Mode::List, _) => self.mode = Mode::Moving(self.songs.clone(), self.at),
            (Mode::Moving(before, _), PRESS_ACCEPT | PRESS_FIRST) => {
                if *before != *self.songs {
                    self.actions.push(Action::List((*self.songs).clone()));
                }
            }
            (Mode::Asking, PRESS_ACCEPT) => {
                let mut songs = (*self.songs).clone();
                if self.at < songs.len() {
                    songs.remove(self.at);
                }
                self.at = self.at.min(songs.len().saturating_sub(1));
                self.bar = songs.is_empty();
                self.change(songs);
            }
            (Mode::Results(found), PRESS_ACCEPT) => {
                if let Some(f) = found.get(self.at)
                    && !self.has(&f.song.id)
                {
                    let mut songs = (*self.songs).clone();
                    songs.push(f.song.clone());
                    self.change(songs);
                }
                self.mode = Mode::Results(found);
            }
            // Any other button leaves things as they are.
            (mode, _) => self.mode = mode,
        }
    }
    fn has(&self, id: &str) -> bool {
        self.songs.iter().any(|s| s.id == id)
    }
    fn change(&mut self, songs: Vec<Song>) {
        self.actions.push(Action::List(songs.clone()));
        self.songs = Arc::new(songs);
    }
    fn submit(&mut self) {
        let words = self.text.trim().to_string();
        if words.is_empty() {
            return;
        }
        self.search += 1;
        self.actions.push(Action::Search(self.search, words));
        self.go(Mode::Waiting);
    }
    /// A key while typing, and what was typed with it.
    fn typed(&mut self, vk: u8, again: bool, typed: &str) {
        self.dirty = true;
        for c in typed.chars().filter(|c| !c.is_control()) {
            if self.text.chars().count() < MOST_TEXT {
                self.text.push(c);
            }
        }
        match vk {
            0x08 => _ = self.text.pop(),
            0x0d if !again => self.submit(),
            0x1b if !again => self.go(Mode::List),
            _ => {}
        }
    }
    fn found(&mut self, number: u32, found: Result<Vec<Found>, String>) {
        // Not if you have gone back or asked for something else.
        if self.mode != Mode::Waiting || number != self.search {
            return;
        }
        self.go(match found {
            Ok(found) if found.is_empty() => Mode::Failed("NOTHING FOUND".into()),
            Ok(found) => Mode::Results(found),
            Err(why) => Mode::Failed(why),
        });
    }
    fn publish(&mut self, songs: Arc<Vec<Song>>, pad: bool) {
        self.dirty |= pad != self.pad;
        self.pad = pad;
        // Not under your hands: a song being moved, or a change the station has yet to make.
        let settled = !matches!(self.mode, Mode::Moving(..) | Mode::Asking)
            && !self.actions.iter().any(|a| matches!(a, Action::List(_)));
        if settled && *songs != *self.songs {
            self.songs = songs;
            self.at = self.at.min(self.rows().saturating_sub(1));
            self.bar |= self.rows() == 0;
            self.dirty = true;
        }
    }
}

struct MyMusic;
impl App for MyMusic {
    fn opened(&self) {
        with(|p| {
            p.open = true;
            p.go(Mode::List);
            p.show();
        });
    }
    fn press(&self, press: u32, again: bool) -> bool {
        with(|p| {
            let used = p.press(press, again);
            p.show();
            used
        })
    }
    fn wheel(&self, notches: i32) {
        with(|p| {
            p.step(-(notches.signum() as isize));
            p.show();
        });
    }
    fn closed(&self, _: u32) {
        with(|p| {
            p.open = false;
            // Put away while moving a song: it goes back.
            p.back();
            p.go(Mode::List);
        });
    }
}
/// A key, before anything else sees it. True keeps it from the game and the phone.
pub fn key(vk: u8, down: bool, again: bool) -> bool {
    // The function keys stay what they are.
    if !down || (0x70..=0x87).contains(&vk) {
        return false;
    }
    with(|p| {
        if !p.open || p.mode != Mode::Typing {
            return false;
        }
        let mut typed = String::new();
        if let Some(host) = HOST.get() {
            host.input_ext().drain_typed(&mut typed);
        }
        p.typed(vk, again, &typed);
        true
    })
}
/// Gives the game a key.
pub fn inject(vk: u8, down: bool) {
    if let Some(host) = HOST.get() {
        host.input_ext().inject_key(vk, down);
    }
}
/// Puts the app on the phone. Only while the mod loads.
pub fn add(host: pengvin_mod::Host) -> bool {
    let icon = icon();
    let listing =
        Listing { key: "my-music", name: "My Music", icon: Some((ICON as u32, ICON as u32, &icon)), ..Listing::default() };
    let _ = HOST.set(host);
    let Some(id) = host.phone().add(&listing, Arc::new(MyMusic)) else { return false };
    with(|p| p.id = id);
    true
}
/// Once a tick: the station's list, a line to show under it, and what the app wants done.
pub fn tick(songs: Arc<Vec<Song>>, note: Option<String>) -> Vec<Action> {
    with(|p| {
        p.dirty |= p.note != note;
        p.note = note;
        p.publish(songs, PAD.load(Ordering::Relaxed));
        if p.open {
            p.dirty |= p.ids().iter().any(|id| !p.covers.contains_key(id) && crate::row::has_cover(id));
            if p.dirty {
                p.show();
            }
        }
        std::mem::take(&mut p.actions)
    })
}
/// What a search found.
pub fn found(number: u32, found: Result<Vec<Found>, String>) {
    with(|p| p.found(number, found));
}

// --- The picture ---

type Rgb = [u8; 3];
const WIDTH: usize = pengvin_mod::phone::SCREEN_WIDTH as usize;
const HEIGHT: usize = pengvin_mod::phone::SCREEN_HEIGHT as usize;
const GROUND: Rgb = [17, 17, 22];
const TILE: Rgb = [31, 32, 40];
const CHOSEN: Rgb = [52, 54, 68];
const WHITE: Rgb = [242, 242, 242];
const GREY: Rgb = [160, 162, 172];
const PINK: Rgb = [255, 98, 146];
const ROWS: usize = 6;
const FIRST_ROW: f32 = 236.;
const PITCH: f32 = 104.;
const COVER: usize = 76;

struct Picture {
    w: usize,
    h: usize,
    rgba: Vec<u8>,
    /// Without the game's font, as in the tests, what would be written: place, size, side, colour.
    #[cfg(test)]
    texts: Vec<(f32, f32, f32, i8, Rgb, String)>,
}
/// How much of a point is in a rounded box; `x`, `y` from its middle, `hw`, `hh` its half sides.
fn inside(x: f32, y: f32, hw: f32, hh: f32, corner: f32) -> f32 {
    let (dx, dy) = (x.abs() - hw + corner, y.abs() - hh + corner);
    (0.5 - (dx.max(0.).hypot(dy.max(0.)) + dx.max(dy).min(0.) - corner)).clamp(0., 1.)
}
fn text_width(text: &str, cap: f32) -> f32 {
    // Without the font a guess, for the tests.
    font::width(Face::Condensed, text).unwrap_or(text.chars().count() as f32 * 0.62) * cap
}
/// `text` cut to `room`, with dots.
fn fitted(text: &str, cap: f32, room: f32) -> String {
    if text_width(text, cap) <= room {
        return text.into();
    }
    let mut cut = text.to_string();
    while cut.pop().is_some() {
        let dotted = format!("{}...", cut.trim_end());
        if text_width(&dotted, cap) <= room {
            return dotted;
        }
    }
    String::new()
}
impl Picture {
    fn new(w: usize, h: usize, [r, g, b]: Rgb, alpha: u8) -> Self {
        Self {
            w,
            h,
            rgba: [r, g, b, alpha].repeat(w * h),
            #[cfg(test)]
            texts: Vec::new(),
        }
    }
    fn blend(&mut self, x: usize, y: usize, colour: Rgb, share: f32) {
        if x < self.w && y < self.h && share > 0. {
            let pixel = &mut self.rgba[(y * self.w + x) * 4..][..4];
            for (p, c) in pixel.iter_mut().zip(colour) {
                *p = (f32::from(*p) + (f32::from(c) - f32::from(*p)) * share).round() as u8;
            }
        }
    }
    fn rounded(&mut self, [x, y, w, h]: [f32; 4], corner: f32, colour: Rgb) {
        let (mx, my) = (x + w / 2., y + h / 2.);
        for py in y.max(0.) as usize..((y + h).ceil() as usize).min(self.h) {
            for px in x.max(0.) as usize..((x + w).ceil() as usize).min(self.w) {
                let share = inside(px as f32 + 0.5 - mx, py as f32 + 0.5 - my, w / 2., h / 2., corner);
                self.blend(px, py, colour, share);
            }
        }
    }
    /// Text with its capitals centred on `y`; `side` 0 starts at `x`, 1 is centred, 2 ends there.
    fn text(&mut self, text: &str, x: f32, y: f32, cap: f32, side: i8, colour: Rgb) {
        let left = x - text_width(text, cap) * f32::from(side) / 2.;
        if let Some(line) = font::line(Face::Condensed, text, cap) {
            let (ox, oy) = ((left - line.side as f32).round() as isize, (y - cap / 2. - line.above as f32).round() as isize);
            for (i, alpha) in line.cover.iter().enumerate().filter(|(_, a)| **a > 0) {
                let (px, py) = (ox + (i % line.w) as isize, oy + (i / line.w) as isize);
                if let (Ok(px), Ok(py)) = (usize::try_from(px), usize::try_from(py)) {
                    self.blend(px, py, colour, f32::from(*alpha) / 255.);
                }
            }
        }
        #[cfg(test)]
        self.texts.push((x, y, cap, side, colour, text.into()));
    }
    /// A key cap and what it does; returns where the next one goes.
    fn hint(&mut self, key: &str, what: &str, x: f32, y: f32) -> f32 {
        let wide = (text_width(key, 14.) + 16.).max(30.);
        self.rounded([x, y - 15., wide, 30.], 6., WHITE);
        self.text(key, x + wide / 2., y, 14., 1, GROUND);
        self.text(what, x + wide + 8., y, 16., 0, WHITE);
        x + wide + 8. + text_width(what, 16.) + 20.
    }
}
/// The middle square of a song's JPEG, COVER pixels wide, as RGB.
fn cover(jpeg: &[u8]) -> Option<Vec<u8>> {
    let mut decoder = zune_jpeg::JpegDecoder::new(zune_jpeg::zune_core::bytestream::ZCursor::new(jpeg));
    let pixels = decoder.decode().ok()?;
    let (w, h) = decoder.dimensions()?;
    if w * h == 0 || pixels.len() != w * h * 3 {
        return None;
    }
    let side = w.min(h);
    let (left, top) = ((w - side) / 2, (h - side) / 2);
    let mut out = Vec::with_capacity(COVER * COVER * 3);
    for y in 0..COVER {
        for x in 0..COVER {
            // The average of the pixels each one stands for.
            let span = |i: usize| i * side / COVER..((i + 1) * side / COVER).max(i * side / COVER + 1);
            let (mut sum, mut count) = ([0u32; 3], 0);
            for sy in span(y) {
                for sx in span(x) {
                    let p = &pixels[((top + sy) * w + left + sx) * 3..][..3];
                    sum.iter_mut().zip(p).for_each(|(s, v)| *s += u32::from(*v));
                    count += 1;
                }
            }
            out.extend(sum.map(|s| (s / count) as u8));
        }
    }
    Some(out)
}
/// One row of the screen.
struct Line {
    id: String,
    title: String,
    under: String,
    /// The line under the title stands out.
    loud: bool,
}
impl Phone {
    /// The songs on the screen's list.
    fn ids(&self) -> Vec<String> {
        match &self.mode {
            Mode::Results(found) => found.iter().map(|f| f.song.id.clone()).collect(),
            _ => self.songs.iter().map(|s| s.id.clone()).collect(),
        }
    }
    fn show(&mut self) {
        self.dirty = false;
        for id in self.ids() {
            if !self.covers.contains_key(&id)
                && let Some(jpeg) = crate::row::cover(&id)
            {
                self.covers.insert(id, cover(&jpeg));
            }
        }
        let picture = self.paint();
        if let Some(host) = HOST.get() {
            host.phone().paint(self.id, &picture.rgba);
        }
    }
    fn lines(&self) -> Vec<Line> {
        let title = |song: &Song| match font::known(&song.title) {
            title if title.is_empty() => song.id.clone(),
            title => title,
        };
        match &self.mode {
            Mode::List | Mode::Moving(..) | Mode::Asking => {
                let asking = |i| self.mode == Mode::Asking && i == self.at;
                let line = |(i, song): (usize, &Song)| Line {
                    id: song.id.clone(),
                    title: title(song),
                    under: if asking(i) { "REMOVE THIS SONG?".into() } else { font::known(&song.artist) },
                    loud: asking(i),
                };
                self.songs.iter().enumerate().map(line).collect()
            }
            Mode::Results(found) => {
                let line = |f: &Found| {
                    let has = self.has(&f.song.id);
                    let length = format!("{}:{:02}", f.seconds / 60, f.seconds % 60);
                    let about = [length.as_str(), &font::known(&f.song.artist)];
                    let about: Vec<&str> = about.into_iter().filter(|t| !t.is_empty()).collect();
                    let under = if has { "IN MY MUSIC".into() } else { about.join("  ") };
                    Line { id: f.song.id.clone(), title: title(&f.song), under, loud: has }
                };
                found.iter().map(line).collect()
            }
            _ => Vec::new(),
        }
    }
    fn paint(&mut self) -> Picture {
        let mut p = Picture::new(WIDTH, HEIGHT, GROUND, 255);
        p.text("MY MUSIC", 36., 112., 32., 0, WHITE);
        let lines = self.lines();
        let count = lines.len();
        if count > 0 {
            let place = if self.bar { count.to_string() } else { format!("{} / {count}", self.at + 1) };
            p.text(&place, 476., 116., 18., 2, GREY);
        }
        self.search_bar(&mut p);
        let says = match &self.mode {
            Mode::Typing => "TYPE A SONG OR ARTIST".to_string(),
            Mode::Waiting => "SEARCHING...".into(),
            Mode::Failed(why) => font::known(why),
            Mode::List if count == 0 => "NO SONGS YET".into(),
            _ => String::new(),
        };
        p.text(&fitted(&says, 20., 440.), 256., 470., 20., 1, GREY);
        self.top = self.top.min(self.at).max((self.at + 1).saturating_sub(ROWS)).min(count.saturating_sub(ROWS));
        for (i, line) in lines.iter().enumerate().skip(self.top).take(ROWS) {
            self.row(&mut p, line, FIRST_ROW + (i - self.top) as f32 * PITCH, i == self.at && !self.bar);
        }
        // Where you are in a list longer than the screen.
        if count > ROWS {
            let all = ROWS as f32 * PITCH - 8.;
            let high = all * ROWS as f32 / count as f32;
            let down = (all - high) * self.top as f32 / (count - ROWS) as f32;
            p.rounded([498., FIRST_ROW + down, 5., high], 2.5, GREY);
        }
        if let Some(note) = &self.note {
            p.text(&fitted(&font::known(&note.to_uppercase()), 16., 440.), 256., 888., 16., 1, PINK);
        }
        let key = |key, button| if self.pad { button } else { key };
        let (yes, no) = (key("ENTER", "A"), key("ESC", "B"));
        let added = matches!(&self.mode, Mode::Results(f) if f.get(self.at).is_some_and(|f| self.has(&f.song.id)));
        let hints = match self.mode {
            Mode::Typing => vec![("ENTER", "SEARCH"), ("ESC", "CANCEL")],
            Mode::Waiting => vec![(no, "CANCEL")],
            _ if self.bar => vec![(yes, "TYPE"), (no, "BACK")],
            Mode::List => vec![(yes, "MOVE"), (key("TAB", "Y"), "REMOVE"), (no, "BACK")],
            Mode::Moving(..) => vec![(yes, "PUT HERE"), (no, "CANCEL")],
            Mode::Asking => vec![(yes, "REMOVE"), (no, "KEEP")],
            _ if added => vec![(no, "BACK")],
            _ => vec![(yes, "ADD"), (no, "BACK")],
        };
        let mut x = 28.;
        for (key, what) in hints {
            x = p.hint(key, what, x, 938.);
        }
        p
    }
    fn search_bar(&self, p: &mut Picture) {
        let typing = self.mode == Mode::Typing;
        if self.bar {
            p.rounded([21., 155., 470., 62.], 17., if typing { PINK } else { WHITE });
        }
        p.rounded([24., 158., 464., 56.], 14., if self.bar { CHOSEN } else { TILE });
        // The glass: a ring and its handle.
        p.rounded([42., 172., 22., 22.], 11., GREY);
        p.rounded([46., 176., 14., 14.], 7., if self.bar { CHOSEN } else { TILE });
        for i in 0..18 {
            p.rounded([58.5 + i as f32 * 0.5, 188.5 + i as f32 * 0.5, 4.5, 4.5], 2., GREY);
        }
        let searching = !matches!(self.mode, Mode::List | Mode::Moving(..) | Mode::Asking);
        if !searching {
            p.text("ADD A SONG", 84., 186., 20., 0, if self.bar { WHITE } else { GREY });
            return;
        }
        // The end of what is typed, when it is longer than the bar.
        let mut text = self.text.to_uppercase();
        while text_width(&font::known(&text), 20.) > 370. {
            text.remove(0);
        }
        let shown = font::known(&text);
        p.text(&shown, 84., 186., 20., 0, WHITE);
        if typing {
            let ends = text.len() > text.trim_end().len();
            let x = 84. + text_width(&shown, 20.) + if ends { 11. } else { 5. };
            p.rounded([x, 173., 3., 26.], 0., PINK);
        }
    }
    fn row(&self, p: &mut Picture, line: &Line, y: f32, chosen: bool) {
        let moving = chosen && matches!(self.mode, Mode::Moving(..));
        let left = if moving { 34. } else { 24. };
        if chosen {
            p.rounded([left - 3., y - 3., 470., 102.], 17., if moving { PINK } else { WHITE });
        }
        p.rounded([left, y, 464., 96.], 14., if chosen { CHOSEN } else { TILE });
        let (cx, cy) = (left as usize + 10, y as usize + 10);
        match self.covers.get(&line.id) {
            Some(Some(cover)) => {
                for (at, rgb) in cover.as_chunks::<3>().0.iter().enumerate() {
                    let (px, py) = (at % COVER, at / COVER);
                    let half = COVER as f32 / 2.;
                    let share = inside(px as f32 + 0.5 - half, py as f32 + 0.5 - half, half, half, 8.);
                    p.blend(cx + px, cy + py, [rgb[0], rgb[1], rgb[2]], share);
                }
            }
            _ => p.rounded([cx as f32, cy as f32, COVER as f32, COVER as f32], 8., GROUND),
        }
        p.text(&fitted(&line.title, 21., 346.), left + 102., y + 34., 21., 0, WHITE);
        p.text(&fitted(&line.under, 16., 346.), left + 102., y + 66., 16., 0, if line.loud { PINK } else { GREY });
    }
}
const ICON: usize = 192;
/// Two notes joined, white on a pink disc.
fn icon() -> Vec<u8> {
    let mut p = Picture::new(ICON, ICON, PINK, 0);
    let half = ICON as f32 / 2.;
    for i in 0..ICON * ICON {
        let (x, y) = ((i % ICON) as f32 + 0.5 - half, (i / ICON) as f32 + 0.5 - half);
        p.rgba[i * 4 + 3] = ((half - 1. - x.hypot(y) + 0.5).clamp(0., 1.) * 255.) as u8;
    }
    for x in [64., 116.] {
        p.rounded([x - 19., 114., 34., 28.], 14., WHITE);
        p.rounded([x + 6., 56., 9., 74.], 0., WHITE);
    }
    p.rounded([70., 50., 61., 20.], 0., WHITE);
    p.rgba
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(c: char) -> Song {
        Song { id: c.into(), title: format!("Song {c}"), artist: "Someone".into() }
    }
    fn songs(names: &str) -> Arc<Vec<Song>> {
        Arc::new(names.chars().map(song).collect())
    }
    fn results(names: &str) -> Vec<Found> {
        names.chars().map(|c| Found { song: song(c), seconds: 200 }).collect()
    }
    fn order(p: &Phone) -> String {
        p.songs.iter().map(|s| s.id.as_str()).collect()
    }
    /// Opened, with the cursor on the first song.
    fn phone(names: &str) -> Phone {
        let mut p = Phone::default();
        p.publish(songs(names), false);
        p.go(Mode::List);
        assert!(p.bar, "it opens ready to search");
        p.press(PRESS_DOWN, false);
        p
    }
    fn list(names: &str) -> Vec<Action> {
        vec![Action::List((*songs(names)).clone())]
    }

    #[test]
    fn a_song_is_searched_and_added() {
        let mut p = phone("ab");
        p.press(PRESS_UP, false);
        p.press(PRESS_ACCEPT, false);
        assert!(p.mode == Mode::Typing);
        p.typed(0x0d, true, "\r");
        p.typed(0x0d, false, "\r");
        assert!(p.mode == Mode::Typing && p.actions.is_empty(), "nothing to look for yet");
        for (vk, text) in [(b'W', "w"), (b'S', "S"), (0x20, " "), (b'X', "x"), (0x08, "\u{8}"), (b'D', "é")] {
            p.typed(vk, false, text);
            p.paint();
        }
        assert_eq!(p.text, "wS é");
        p.typed(0x0d, false, "\r");
        assert_eq!(std::mem::take(&mut p.actions), [Action::Search(1, "wS é".into())]);
        p.paint();
        p.found(7, Ok(results("z")));
        assert!(p.mode == Mode::Waiting, "another search's answer");
        p.found(1, Ok(results("xby")));
        assert!(!p.bar && p.at == 0);
        p.press(PRESS_ACCEPT, false);
        assert_eq!(std::mem::take(&mut p.actions), list("abx"));
        p.press(PRESS_ACCEPT, false);
        p.press(PRESS_DOWN, false);
        p.press(PRESS_ACCEPT, false);
        assert_eq!(p.actions, [], "each only once");
        p.press(PRESS_DOWN, false);
        p.press(PRESS_ACCEPT, false);
        assert_eq!(order(&p), "abxy");
        p.paint();
        assert!(p.press(PRESS_BACK, false) && p.mode == Mode::List);
        assert!(!p.press(PRESS_BACK, false), "back closes the app");
    }

    #[test]
    fn a_search_can_fail_or_be_left() {
        let mut p = phone("a");
        let ask = |p: &mut Phone| {
            p.bar = true;
            p.press(PRESS_ACCEPT, false);
            p.typed(b'Q', false, "q");
            p.press(PRESS_ACCEPT, false);
            assert!(p.mode == Mode::Waiting);
            p.search
        };
        let first = ask(&mut p);
        p.press(PRESS_BACK, false);
        p.found(first, Ok(results("x")));
        assert!(p.mode == Mode::List, "left");
        let next = ask(&mut p);
        p.found(next, Ok(vec![]));
        assert!(p.bar && matches!(p.mode, Mode::Failed(_)));
        p.press(PRESS_DOWN, false);
        p.paint();
        let next = ask(&mut p);
        p.found(next, Err("No internet connection".into()));
        p.press(PRESS_ACCEPT, false);
        p.typed(0x1b, false, "");
        assert!(p.mode == Mode::List);
        p.typed(b'A', false, &"a".repeat(500));
        assert_eq!(p.text.len(), MOST_TEXT);
        p.mode = Mode::Typing;
        p.paint();
    }

    #[test]
    fn a_song_is_moved_or_put_back() {
        let mut p = phone("abcd");
        p.press(PRESS_ACCEPT, false);
        p.press(PRESS_ACCEPT, true);
        p.press(PRESS_DOWN, false);
        p.press(PRESS_DOWN, true);
        assert_eq!((order(&p).as_str(), p.at), ("bcad", 2));
        // The station still has the old order: it does not undo the move.
        p.publish(songs("abcd"), false);
        assert_eq!(order(&p), "bcad");
        assert!(p.press(PRESS_BACK, false));
        assert_eq!((order(&p).as_str(), p.at, p.actions.len()), ("abcd", 0, 0));
        p.press(PRESS_ACCEPT, false);
        p.press(PRESS_UP, false);
        assert!(!p.bar, "not into the search bar");
        p.press(PRESS_ACCEPT, false);
        assert_eq!(p.actions, [], "nowhere to go: nothing to save");
        p.press(PRESS_ACCEPT, false);
        p.press(PRESS_DOWN, false);
        p.press(PRESS_ACCEPT, false);
        assert_eq!(std::mem::take(&mut p.actions), list("bacd"));
    }

    #[test]
    fn removing_asks_first() {
        let mut p = phone("abc");
        p.step(9);
        p.press(PRESS_SECOND, false);
        p.press(PRESS_UP, false);
        assert_eq!(p.at, 2, "the question is about this song");
        assert!(p.press(PRESS_BACK, false));
        assert_eq!(order(&p), "abc");
        p.press(PRESS_SECOND, false);
        p.press(PRESS_SECOND, false);
        assert_eq!(order(&p), "abc", "the same button twice is not a yes");
        p.press(PRESS_ACCEPT, false);
        assert_eq!((order(&p).as_str(), p.at), ("ab", 1));
        assert_eq!(std::mem::take(&mut p.actions), list("ab"));
        for _ in 0..2 {
            p.press(PRESS_SECOND, false);
            p.press(PRESS_ACCEPT, false);
        }
        assert!(order(&p).is_empty() && p.bar);
        for press in [PRESS_FIRST, PRESS_SECOND, PRESS_UP, PRESS_DOWN] {
            p.press(press, false);
            p.paint();
        }
    }

    #[test]
    fn a_long_list_scrolls() {
        let mut p = phone("abcdefghijkl");
        for (by, at, top) in [(5, 5, 0), (1, 6, 1), (9, 11, 6), (-3, 8, 6), (-6, 2, 2)] {
            p.step(by);
            p.paint();
            assert_eq!((p.at, p.top), (at, top));
        }
    }

    /// Writes the app's screens for a look: PHONE_DRAWING=<folder>, PHONE_COVERS=<folder of JPEGs>.
    #[test]
    #[ignore = "writes pictures"]
    fn drawing() {
        let Ok(out) = std::env::var("PHONE_DRAWING") else { return };
        let covers = std::env::var("PHONE_COVERS").unwrap();
        let known = [
            ("A2VpR8HahKc", "One More Time", "Daft Punk"),
            ("PvM79DJ2PmM", "The Less I Know The Better", "Tame Impala"),
            ("TmKh7lAwnBI", "DÁKITI", "Bad Bunny, JHAY CORTEZ"),
            ("acEOASYioGY", "CALLAÍTA", "Bad Bunny"),
        ];
        let all: Vec<Song> =
            known.iter().map(|s| Song { id: s.0.into(), title: s.1.into(), artist: s.2.into() }).collect();
        let mut p = Phone::default();
        for s in &all {
            p.covers.insert(s.id.clone(), cover(&std::fs::read(format!("{covers}/{}.jpg", s.id)).unwrap()));
            assert!(p.covers[&s.id].is_some());
        }
        p.publish(Arc::new(all.clone()), false);
        let save = |name: &str, picture: Picture| {
            let head = format!("P7\nWIDTH {}\nHEIGHT {}\nDEPTH 4\nMAXVAL 255\nTUPLTYPE RGB_ALPHA\nENDHDR\n", picture.w, picture.h);
            std::fs::write(format!("{out}/{name}.pam"), [head.as_bytes(), &picture.rgba].concat()).unwrap();
            let lines: Vec<_> = picture.texts.iter()
                .map(|t| format!("{}\t{}\t{}\t{}\t{:?}\t{}", t.0, t.1, t.2, t.3, t.4, t.5)).collect();
            std::fs::write(format!("{out}/{name}.txt"), lines.join("\n")).unwrap();
        };
        p.go(Mode::List);
        p.note = Some("Setting up, first time only: 42%".into());
        save("list", p.paint());
        p.note = None;
        p.press(PRESS_ACCEPT, false);
        p.typed(b'D', false, "daft punk");
        save("typing", p.paint());
        p.songs = Arc::new(all[..1].to_vec());
        p.go(Mode::Results(all.iter().map(|s| Found { song: s.clone(), seconds: 321 }).collect()));
        p.step(1);
        save("results", p.paint());
        let rgba = icon();
        save("icon", Picture { w: ICON, h: ICON, rgba, texts: vec![] });
    }
}
