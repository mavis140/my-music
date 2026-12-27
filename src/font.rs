// SPDX-License-Identifier: GPL-3.0-or-later
//! The title's own font, for the text of My Music's row.
//!
//! The title reads its font library (a movie of `DefineFont3` tags) into memory once, as it
//! starts. PengVIn takes two faces from it there for its key caps; this mod does the same, after
//! PengVIn, at the same place. They stay in memory: nothing is written to disk.
//!
//! The hook's contract and the font reader are adapted from PengVIn's `rico` crate
//! (`prompts/hook.rs`, `prompts/gamefont.rs`, GPL-3.0-or-later).
use crate::marks::{self, Mark};
use pengvin_mod::overlay::Overlay;
use std::{
    collections::HashMap,
    ffi::c_void,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Face {
    /// Key caps.
    Bold,
    /// The line under the wheel's title.
    Under,
    /// The wheel's arrows, `<` and `>`.
    Marks,
    /// Everything else on the wheel.
    Condensed,
}
type Point = [f32; 2];
/// Closed outlines in cap heights, y down from the baseline, and how far to the next letter.
struct Glyph {
    outlines: Vec<Vec<Point>>,
    advance: f32,
}
struct Fonts {
    bold: HashMap<char, Glyph>,
    /// The heavy face the wheel is set in, or the bold one if the library has no heavy one.
    condensed: HashMap<char, Glyph>,
    /// The condensed bold one, if there is a heavy one beside it.
    under: Option<HashMap<char, Glyph>>,
}
static FONTS: OnceLock<Fonts> = OnceLock::new();

// --- Taking the font as the title loads it ---

/// The title's pointer to the function that says where a movie is (1.0.2.1, as PengVIn has it).
const BUILDER: usize = 0x62f_3388;
static PREVIOUS: AtomicUsize = AtomicUsize::new(0);
type Build = unsafe extern "win64" fn(*mut c_void, *mut usize, *const u32);

/// The change to stage before the title starts: where, what is there, and what goes there.
/// What is there is PengVIn's own hook, which ours calls first.
pub fn change(base: usize, read: impl Fn(usize) -> Option<u64>) -> Option<(usize, [u8; 8], [u8; 8])> {
    let before = read(base + BUILDER).filter(|p| *p != 0)?;
    PREVIOUS.store(before as usize, Ordering::Release);
    Some((base + BUILDER, before.to_le_bytes(), (movie_address as *const () as usize as u64).to_le_bytes()))
}
extern "win64" fn movie_address(this: *mut c_void, out: *mut usize, location: *const u32) {
    let previous = PREVIOUS.load(Ordering::Acquire);
    // SAFETY: what the title's pointer held, called with the title's own arguments.
    unsafe { std::mem::transmute::<usize, Build>(previous)(this, out, location) };
    if FONTS.get().is_some() || out.is_null() || location.is_null() {
        return;
    }
    let _ = std::panic::catch_unwind(|| {
        // SAFETY: the caller's record and answer. Kind 0: the movie has just been read into the
        // memory the answer names, and is readable during this call.
        unsafe {
            if location.read_unaligned() != 0 {
                return;
            }
            let Some((address, len)) = answer(out.read_unaligned()) else { return };
            let movie = std::slice::from_raw_parts(address as *const u8, len);
            if let Some(fonts) = read(movie) {
                *NAMES.lock().unwrap_or_else(|e| e.into_inner()) = names(movie);
                let _ = FONTS.set(fonts);
            }
        }
    });
}
/// Reads `memory:$<address>,<size>,...` from a string of the title's UI.
unsafe fn answer(string: usize) -> Option<(usize, usize)> {
    let block = string & !3;
    if block == 0 {
        return None;
    }
    let mut text = Vec::new();
    for i in 0..96 {
        // SAFETY: the text starts 12 bytes into its block and ends in a NUL.
        match unsafe { ((block + 12 + i) as *const u8).read() } {
            0 => break,
            b => text.push(b),
        }
    }
    named(std::str::from_utf8(&text).ok()?)
}
fn named(text: &str) -> Option<(usize, usize)> {
    let mut fields = text.strip_prefix("memory:$")?.split(',');
    let address = usize::from_str_radix(fields.next()?, 16).ok()?;
    let len = fields.next()?.parse().ok()?;
    // The font library is far larger than the other movies.
    (address != 0 && (256 << 10..=16 << 20).contains(&len)).then_some((address, len))
}

// --- Reading it ---

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(*b.get(at..)?.first_chunk()?))
}
fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*b.get(at..)?.first_chunk()?))
}
fn read(movie: &[u8]) -> Option<Fonts> {
    if !matches!(movie.get(..3)?, b"GFX" | b"FWS") {
        return None;
    }
    let bits = usize::from(movie.get(8)? >> 3);
    let mut at = 8 + (5 + 4 * bits).div_ceil(8) + 4;
    let (mut bold, mut condensed, mut heavy) = (None, None, None);
    while bold.is_none() || heavy.is_none() || condensed.is_none() {
        let head = u16_at(movie, at)?;
        let (body, len) = if head & 0x3f == 0x3f {
            (at + 6, u32_at(movie, at + 2)? as usize)
        } else {
            (at + 2, usize::from(head & 0x3f))
        };
        let end = body.checked_add(len)?;
        let tag = movie.get(body..end)?;
        match head >> 6 {
            0 => break,
            75 => {
                let name = tag.get(5..5 + usize::from(*tag.get(4)?))?;
                match std::str::from_utf8(name).unwrap_or("").trim_end_matches('\0') {
                    "gta_art_deco_bold" if bold.is_none() => bold = font(tag),
                    "gta_art_deco_condensed_bold" if condensed.is_none() => condensed = font(tag),
                    "gta_art_deco_condensed_heavy" if heavy.is_none() => heavy = font(tag),
                    _ => {}
                }
            }
            _ => {}
        }
        at = end;
    }
    let (condensed, under) = match heavy {
        Some(heavy) => (heavy, condensed),
        None => (condensed?, None),
    };
    Some(Fonts { bold: bold?, condensed, under })
}
/// The faces in the title's library, for the log: one may suit the wheel better.
static NAMES: Mutex<Vec<String>> = Mutex::new(Vec::new());
pub fn take_names() -> Vec<String> {
    std::mem::take(&mut *NAMES.lock().unwrap_or_else(|e| e.into_inner()))
}
fn names(movie: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let mut at = 8 + (5 + 4 * usize::from(movie[8] >> 3)).div_ceil(8) + 4;
    while let Some(head) = u16_at(movie, at).filter(|h| h >> 6 != 0) {
        let (body, len) = match head & 0x3f {
            0x3f => (at + 6, u32_at(movie, at + 2).unwrap_or(u32::MAX) as usize),
            n => (at + 2, usize::from(n)),
        };
        if head >> 6 == 75
            && let Some(tag) = movie.get(body..)
            && let Some(name) = tag.get(4).and_then(|n| tag.get(5..5 + usize::from(*n)))
        {
            out.push(String::from_utf8_lossy(name).trim_end_matches('\0').to_string());
        }
        at = body + len;
    }
    out
}
fn font(tag: &[u8]) -> Option<HashMap<char, Glyph>> {
    let flags = *tag.get(2)?;
    let table = 5 + usize::from(*tag.get(4)?) + 2;
    let count = usize::from(u16_at(tag, table - 2)?);
    let offset = |i: usize| {
        if flags & 8 != 0 { u32_at(tag, table + 4 * i).map(|v| v as usize) } else { u16_at(tag, table + 2 * i).map(usize::from) }
    };
    let codes = table + offset(count)?;
    let wide = flags & 4 != 0;
    let layout = codes + count * if wide { 2 } else { 1 };
    let mut glyphs = HashMap::new();
    for i in 0..count {
        let code = if wide { u32::from(u16_at(tag, codes + 2 * i)?) } else { u32::from(*tag.get(codes + i)?) };
        let advance =
            if flags & 0x80 != 0 { f32::from(u16_at(tag, layout + 6 + 2 * i)?.cast_signed()) } else { 12288. };
        let outlines = shape(tag.get(table + offset(i)?..)?)?;
        if let Some(c) = char::from_u32(code) {
            glyphs.insert(c, Glyph { outlines, advance });
        }
    }
    let ys = || glyphs.get(&'H').into_iter().flat_map(|g| g.outlines.iter().flatten().map(|p| p[1]));
    let cap = ys().fold(f32::MIN, f32::max) - ys().fold(f32::MAX, f32::min);
    if !(cap > 0.) {
        return None;
    }
    for g in glyphs.values_mut() {
        g.advance /= cap;
        g.outlines.iter_mut().flatten().flatten().for_each(|v| *v /= cap);
    }
    Some(glyphs)
}
struct Bits<'a>(&'a [u8], usize);
impl Bits<'_> {
    fn take(&mut self, count: u32) -> Option<u32> {
        let mut value = 0;
        for _ in 0..count {
            value = value << 1 | u32::from(*self.0.get(self.1 / 8)? >> (7 - self.1 % 8) & 1);
            self.1 += 1;
        }
        Some(value)
    }
    fn signed(&mut self, count: u32) -> Option<i32> {
        let value = i64::from(self.take(count)?);
        Some(if count > 0 && value >> (count - 1) != 0 { value - (1 << count) } else { value } as i32)
    }
}
fn shape(bytes: &[u8]) -> Option<Vec<Vec<Point>>> {
    let mut b = Bits(bytes, 0);
    let (fill, line) = (b.take(4)?, b.take(4)?);
    let mut out: Vec<Vec<Point>> = Vec::new();
    let (mut x, mut y) = (0i32, 0i32);
    let point = |x: i32, y: i32| [x as f32, y as f32];
    loop {
        if b.take(1)? == 0 {
            let flags = b.take(5)?;
            if flags == 0 {
                break;
            }
            if flags & 1 != 0 {
                let n = b.take(5)?;
                (x, y) = (b.signed(n)?, b.signed(n)?);
                out.push(vec![point(x, y)]);
            }
            for (flag, width) in [(2, fill), (4, fill), (8, line)] {
                if flags & flag != 0 {
                    b.take(width)?;
                }
            }
            if flags & 16 != 0 {
                return None;
            }
            continue;
        }
        if out.is_empty() {
            out.push(vec![point(x, y)]);
        }
        let current = out.last_mut()?;
        let straight = b.take(1)? == 1;
        let n = b.take(4)? + 2;
        if straight {
            if b.take(1)? == 1 {
                x += b.signed(n)?;
                y += b.signed(n)?;
            } else if b.take(1)? == 1 {
                y += b.signed(n)?;
            } else {
                x += b.signed(n)?;
            }
            current.push(point(x, y));
        } else {
            let from = point(x, y);
            let (cx, cy) = (x + b.signed(n)?, y + b.signed(n)?);
            (x, y) = (cx + b.signed(n)?, cy + b.signed(n)?);
            let (control, to) = (point(cx, cy), point(x, y));
            for step in 1..=6 {
                let t = step as f32 / 6.;
                current.push(std::array::from_fn(|i| {
                    (1. - t) * (1. - t) * from[i] + 2. * t * (1. - t) * control[i] + t * t * to[i]
                }));
            }
        }
    }
    Some(out)
}

// --- Drawing a line of text ---

/// How much of each pixel the outlines cover, by signed areas (as font-rs does).
struct Area {
    w: usize,
    h: usize,
    sums: Vec<f32>,
}
impl Area {
    fn new(w: usize, h: usize) -> Self {
        Self { w, h, sums: vec![0.; w * h + 4] }
    }
    fn edge(&mut self, a: Point, b: Point) {
        if a[1] == b[1] {
            return;
        }
        let (dir, a, b) = if a[1] < b[1] { (1., a, b) } else { (-1., b, a) };
        let slope = (b[0] - a[0]) / (b[1] - a[1]);
        let mut x = if a[1] < 0. { a[0] - a[1] * slope } else { a[0] };
        for y in a[1].max(0.) as usize..self.h.min(b[1].ceil().max(0.) as usize) {
            let dy = (y as f32 + 1.).min(b[1]) - (y as f32).max(a[1]);
            let next = x + slope * dy;
            let limit = self.w as f32 - 2.;
            let (x0, x1) = (x.min(next).clamp(0., limit), x.max(next).clamp(0., limit));
            let (d, row) = (dy * dir, y * self.w);
            let first = x0 as usize;
            // Share the edge's height among the pixels it crosses.
            let last = (x1.ceil() as usize).max(first + 1);
            for px in first..last {
                let (l, r) = (x0.max(px as f32), x1.min(px as f32 + 1.));
                let part = if x1 - x0 > 1e-6 { d * (r - l) / (x1 - x0) } else { d };
                let right = (l + r) * 0.5 - px as f32;
                self.sums[row + px] += part * (1. - right);
                self.sums[row + px + 1] += part * right;
            }
            x = next;
        }
    }
    fn cover(&self) -> Vec<f32> {
        let mut out = vec![0.; self.w * self.h];
        for y in 0..self.h {
            let mut sum = 0.;
            for x in 0..self.w {
                sum += self.sums[y * self.w + x];
                out[y * self.w + x] = sum.abs().min(1.);
            }
        }
        out
    }
}
struct Picture {
    w: usize,
    h: usize,
    rgba: Vec<u8>,
}
/// The wheel's `<` and `>`, as high as a capital, measured in a screenshot: 12.6 by 19.2 pixels.
fn arrows() -> &'static HashMap<char, Glyph> {
    static MARKS: OnceLock<HashMap<char, Glyph>> = OnceLock::new();
    const HIGH: f32 = 19.2;
    const LEFT: [Point; 8] = [[7.7, 0.], [12.6, 0.], [12.6, 2.9], [5.9, 9.6], [12.6, 16.3], [12.6, 19.2], [7.7, 19.2], [0., 9.6]];
    MARKS.get_or_init(|| {
        let glyph = |at: &dyn Fn(f32) -> f32| Glyph {
            outlines: vec![LEFT.iter().map(|p| [at(p[0]) / HIGH, p[1] / HIGH - 1.]).collect()],
            advance: 12.6 / HIGH,
        };
        HashMap::from([('<', glyph(&|x| x)), ('>', glyph(&|x| 12.6 - x))])
    })
}
fn glyphs(face: Face) -> Option<&'static HashMap<char, Glyph>> {
    if face == Face::Marks {
        return Some(arrows());
    }
    let fonts = FONTS.get()?;
    Some(match face {
        Face::Bold => &fonts.bold,
        Face::Under => fonts.under.as_ref().unwrap_or(&fonts.condensed),
        Face::Condensed | Face::Marks => &fonts.condensed,
    })
}
/// The width of `text` in cap heights. None if the font is not there or lacks a letter.
pub fn width(face: Face, text: &str) -> Option<f32> {
    measure(glyphs(face)?, text)
}
fn measure(font: &HashMap<char, Glyph>, text: &str) -> Option<f32> {
    text.chars().map(|c| font.get(&c).map(|g| g.advance)).sum()
}
/// Empty pixels around the text, for its outline and for letters above the capitals.
fn margins(cap: f32, edge: f32) -> (usize, usize) {
    (edge.ceil() as usize + 2, (cap * 0.45 + edge).ceil() as usize + 1)
}
/// How a line is set. Sizes are in pixels.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Style {
    pub face: Face,
    pub cap: f32,
    /// Added between letters.
    pub gap: f32,
    /// How wide the edge around the letters is, and its grey.
    pub edge: f32,
    pub edge_ink: u8,
    pub ink: u8,
}
/// Text in `ink` with an edge around it; just the text when that is 0 wide. `shift` moves it right
/// and down by part of a pixel.
fn paint(font: &HashMap<char, Glyph>, text: &str, style: Style, shift: [f32; 2]) -> Option<Picture> {
    let Style { cap, gap, edge, ink, .. } = style;
    let (side, above) = margins(cap, edge);
    let wide = measure(font, text)? * cap + gap * text.chars().count() as f32;
    let (w, h) = (wide.ceil() as usize + side * 2 + 2, cap.ceil() as usize + above * 2);
    if w > 4096 || h > 512 {
        return None;
    }
    let mut area = Area::new(w, h);
    let (mut pen, base) = (side as f32 + shift[0], above as f32 + cap + shift[1]);
    for c in text.chars() {
        let glyph = font.get(&c)?;
        let place = |p: Point| [pen + p[0] * cap, base + p[1] * cap];
        for o in &glyph.outlines {
            for (i, p) in o.iter().enumerate() {
                area.edge(place(*p), place(o[(i + 1) % o.len()]));
            }
        }
        pen += glyph.advance * cap + gap;
    }
    let cover = area.cover();
    let reach = edge.ceil() as isize;
    let mut disc = Vec::new();
    for dy in -reach..=reach {
        for dx in -reach..=reach {
            let weight = (edge + 1. - ((dx * dx + dy * dy) as f32).sqrt()).clamp(0., 1.);
            if weight > 0. {
                disc.push((dx, dy, weight));
            }
        }
    }
    let mut rgba = vec![0; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let mut around = 0f32;
            for &(dx, dy, weight) in &disc {
                let (nx, ny) = (x as isize + dx, y as isize + dy);
                if nx >= 0 && ny >= 0 && (nx as usize) < w && (ny as usize) < h {
                    around = around.max(cover[ny as usize * w + nx as usize] * weight);
                }
            }
            let fill = cover[y * w + x];
            let alpha = around.max(fill);
            if alpha > 0. {
                let grey = ((f32::from(ink) * fill + f32::from(style.edge_ink) * (alpha - fill)) / alpha) as u8;
                rgba[(y * w + x) * 4..][..4].copy_from_slice(&[grey, grey, grey, (alpha * 255.) as u8]);
            }
        }
    }
    Some(Picture { w, h, rgba })
}

/// How much of each pixel a line of text covers, and the empty pixels at its left and top.
pub struct Line {
    pub w: usize,
    pub side: usize,
    pub above: usize,
    pub cover: Vec<u8>,
}
pub fn line(face: Face, text: &str, cap: f32) -> Option<Line> {
    let p = paint(glyphs(face)?, text, Style { face, cap, gap: 0., edge: 0., edge_ink: 0, ink: 255 }, [0.; 2])?;
    let (side, above) = margins(cap, 0.);
    Some(Line { w: p.w, side, above, cover: p.rgba.as_chunks::<4>().0.iter().map(|p| p[3]).collect() })
}
/// `text` in capitals, without letters the wheel's font lacks.
pub fn known(text: &str) -> String {
    let text = text.to_uppercase();
    let Some(font) = glyphs(Face::Condensed) else { return text };
    let kept: String = text.chars().filter(|c| font.contains_key(c)).collect();
    kept.trim().to_string()
}

#[derive(PartialEq, Clone)]
struct Key {
    text: String,
    style: Style,
    /// Which eighth of a pixel it starts at, across and down.
    eighth: [u8; 2],
}
/// Lines painted so far, the last used at the end.
static PAINTED: Mutex<Vec<(Key, u32, usize, usize)>> = Mutex::new(Vec::new());

/// Draws a line with its capitals centred on `y`, its left edge at `x`. False if it can't.
pub fn draw(o: &Overlay, text: &str, x: f32, y: f32, style: Style) -> bool {
    let Some(font) = glyphs(style.face) else { return false };
    let (side, above) = margins(style.cap, style.edge);
    let corner = (x - side as f32, y - style.cap / 2. - above as f32);
    show(o, text, style, corner, |shift| paint(font, text, style, shift))
}
/// Draws a mark around `x`, `y` for a screen `unit` times 1440 high. False if it can't.
pub fn mark(o: &Overlay, mark: Mark, x: f32, y: f32, unit: f32) -> bool {
    let (left, above) = marks::margins(mark, unit);
    // Kept with the text: a name no text has, and the size.
    let name = if mark == Mark::Dot { "\u{1}dot" } else { "\u{1}mouse" };
    let style = Style { face: Face::Marks, cap: unit, gap: 0., edge: 0., edge_ink: 0, ink: 0 };
    show(o, name, style, (x - left as f32, y - above as f32), |shift| {
        let p = marks::paint(mark, unit, shift);
        Some(Picture { w: p.w, h: p.h, rgba: p.rgba })
    })
}
/// Draws a picture with its corner at `x`, `y`, painting it if it is not at hand.
fn show(o: &Overlay, text: &str, style: Style, (x, y): (f32, f32), paint: impl Fn([f32; 2]) -> Option<Picture>) -> bool {
    // The picture itself goes on whole pixels, so the text stays sharp; the rest of the place, as
    // the title has it, is painted into it.
    let split = |v: f32| {
        let v = (v * 8.).round() / 8.;
        (v.floor(), ((v - v.floor()) * 8.) as u8)
    };
    let ((left, across), (top, down)) = (split(x), split(y));
    let eighth = [across, down];
    let key = Key { text: text.into(), style, eighth };
    let mut painted = PAINTED.lock().unwrap_or_else(|e| e.into_inner());
    let entry = if let Some(at) = painted.iter().position(|p| p.0 == key) {
        painted.remove(at)
    } else {
        let Some(p) = paint(eighth.map(|e| f32::from(e) / 8.)) else { return false };
        if painted.len() >= 32 {
            let old = painted.remove(0);
            unsafe { (o.canvas_destroy)(o.ctx, old.1) };
        }
        let id = unsafe { (o.canvas_create)(o.ctx, p.w as u32, p.h as u32) };
        if id == 0 {
            return false;
        }
        if unsafe { (o.canvas_update)(o.ctx, id, p.rgba.as_ptr(), p.rgba.len(), 0) } == 0 {
            unsafe { (o.canvas_destroy)(o.ctx, id) };
            return false;
        }
        (key, id, p.w, p.h)
    };
    let drawn =
        unsafe { (o.canvas_draw)(o.ctx, entry.1, left, top, entry.2 as f32, entry.3 as f32, 1., 1., 1., 1.) } != 0;
    if drawn {
        painted.push(entry);
    } else {
        // The overlay was made anew: painted again next time.
        unsafe { (o.canvas_destroy)(o.ctx, entry.1) };
    }
    drawn
}

#[cfg(test)]
pub mod tests {
    use super::*;

    #[derive(Default)]
    struct Writer(Vec<bool>);
    impl Writer {
        fn put(&mut self, value: i32, count: u32) {
            self.0.extend((0..count).rev().map(|i| value >> i & 1 == 1));
        }
        fn go(&mut self, x: i32, y: i32) {
            self.put(0b000001, 6);
            self.put(16, 5);
            self.put(x, 16);
            self.put(y, 16);
        }
        fn line(&mut self, x: i32, y: i32) {
            self.put(0b11, 2);
            self.put(14, 4);
            self.put(1, 1);
            self.put(x, 16);
            self.put(y, 16);
        }
        fn curve(&mut self, a: [i32; 4]) {
            self.put(0b10, 2);
            self.put(14, 4);
            a.iter().for_each(|v| self.put(*v, 16));
        }
        fn bytes(&self) -> Vec<u8> {
            self.0.chunks(8).map(|c| c.iter().enumerate().fold(0, |b, (i, v)| b | u8::from(*v) << (7 - i))).collect()
        }
    }
    /// H is a block 5000 wide and 10000 high; O is the same with a hole and a rounded top.
    fn movie(names: [&str; 2]) -> Vec<u8> {
        let mut h = Writer::default();
        h.put(0x10, 8);
        h.go(1000, -10000);
        [(5000, 0), (0, 10000), (-5000, 0), (0, -10000)].iter().for_each(|l| h.line(l.0, l.1));
        h.put(0, 6);
        let mut o = Writer::default();
        o.put(0x10, 8);
        o.go(1000, -10000);
        o.curve([2500, -1000, 2500, 1000]);
        [(0, 10000), (-5000, 0), (0, -10000)].iter().for_each(|l| o.line(l.0, l.1));
        o.go(2500, -8000);
        [(0, 6000), (2000, 0), (0, -6000), (-2000, 0)].iter().for_each(|l| o.line(l.0, l.1));
        o.put(0, 6);
        let (h, o) = (h.bytes(), o.bytes());
        let mut out = b"GFX\x08\0\0\0\0\0\0\0\0\0".to_vec();
        for name in names {
            let mut tag = vec![1, 0, 0x84, 0, name.len() as u8 + 1];
            tag.extend(name.bytes().chain([0]));
            tag.extend(2u16.to_le_bytes());
            for offset in [6, 6 + h.len(), 6 + h.len() + o.len()] {
                tag.extend((offset as u16).to_le_bytes());
            }
            tag.extend(h.iter().chain(&o));
            tag.extend([b'H', 0, b'O', 0]);
            tag.extend([0; 6]);
            tag.extend([7000u16, 7000].iter().flat_map(|v| v.to_le_bytes()));
            out.extend((75u16 << 6 | 0x3f).to_le_bytes());
            out.extend((tag.len() as u32).to_le_bytes());
            out.extend(tag);
        }
        out.extend([0, 0]);
        out
    }

    #[test]
    fn the_titles_font_is_read_and_painted_with_an_edge() {
        let fonts = read(&movie(["gta_art_deco_condensed_heavy", "gta_art_deco_bold"])).unwrap();
        assert!(read(&movie(["gta_art_deco_condensed_bold", "gta_art_deco_bold"])).is_some(), "without a heavy one");
        assert!((measure(&fonts.condensed, "HO").unwrap() - 1.4).abs() < 1e-4);
        assert_eq!(names(&movie(["a", "b"])), ["a", "b"]);
        assert!(measure(&fonts.condensed, "HX").is_none(), "a missing letter");
        let (cap, edge) = (40., 2.);
        let style = Style { face: Face::Condensed, cap, gap: 0., edge, edge_ink: 0, ink: 255 };
        let p = paint(&fonts.condensed, "HO", style, [0.; 2]).unwrap();
        let (side, above) = margins(cap, edge);
        let at = |x: usize, y: usize| {
            let i = ((above + y) * p.w + side + x) * 4;
            (p.rgba[i], p.rgba[i + 3])
        };
        assert_eq!(at(14, 20), (255, 255), "inside H");
        assert_eq!(at(2, 20), (0, 255), "its black edge");
        assert_eq!(at(0, 20).1, 0, "outside");
        assert_eq!(at(42, 20).1, 0, "the hole in O");
        assert_eq!(at(34, 20), (255, 255), "beside the hole");
        // Nothing leaks along a row to the picture's end.
        assert!((0..p.h).all(|y| p.rgba[(y * p.w + p.w - 1) * 4 + 3] == 0));
        assert!((0..p.w).all(|x| p.rgba[x * 4 + 3] == 0 && p.rgba[((p.h - 1) * p.w + x) * 4 + 3] == 0));
        // Wider set, with a grey edge of a pixel and a half, a quarter of a pixel to the right.
        let style = Style { gap: 4., edge: 1.5, edge_ink: 32, ..style };
        let q = paint(&fonts.condensed, "HO", style, [0.25, 0.]).unwrap();
        assert!(q.w >= p.w + 7);
        let row = (margins(cap, 1.5).1 + 20) * q.w + margins(cap, 1.5).0;
        let at = |x: usize| (q.rgba[(row + x) * 4], q.rgba[(row + x) * 4 + 3]);
        assert_eq!(at(3), (32, 191), "its grey edge, as soft as H's own");
        assert_eq!(at(14), (255, 255));
        assert!((180..200).contains(&at(4).0), "three quarters of a pixel of H: {:?}", at(4));
        assert_eq!(at(38), (255, 255), "O is further along");
        // The arrows: one closed shape each, the other's mirror image.
        let style = Style { face: Face::Marks, gap: 0., edge: 0., cap: 38.4, ..style };
        let [a, b] = ["<", ">"].map(|t| paint(arrows(), t, style, [0.; 2]).unwrap());
        let ink = |p: &Picture| p.rgba.chunks(4).map(|c| f32::from(c[3]) / 255.).sum::<f32>();
        assert!((ink(&a) - ink(&b)).abs() < 1. && (485. ..500.).contains(&ink(&a)), "{} {}", ink(&a), ink(&b));
        // The lighter face is kept beside the heavy one.
        let all = [movie(["gta_art_deco_condensed_heavy", "gta_art_deco_bold"]), movie(["gta_art_deco_condensed_bold", "a"])];
        let both = [&all[0][..all[0].len() - 2], &all[1][13..]].concat();
        assert!(read(&both).unwrap().under.is_some() && fonts.under.is_none());
    }

    #[test]
    fn other_movies_and_broken_ones_are_refused() {
        let good = movie(["gta_art_deco_condensed_bold", "gta_art_deco_bold"]);
        assert!(read(&movie(["gta_art_deco_bold", "another"])).is_none());
        assert!(read(b"CFX").is_none() && read(&[]).is_none());
        for len in 0..good.len() - 2 {
            assert!(read(&good[..len]).is_none(), "cut at {len}");
        }
        assert_eq!(named("memory:$00000000DEADBEEF,900000,0:font"), Some((0xdeadbeef, 900000)));
        assert_eq!(named("memory:$00000000DEADBEEF,28000,0:icons"), None);
        assert_eq!(named("platform:/x.gfx"), None);
    }

    #[test]
    fn the_hook_calls_what_was_there_first() {
        static CALLED: AtomicUsize = AtomicUsize::new(0);
        extern "win64" fn before(_: *mut c_void, out: *mut usize, _: *const u32) {
            CALLED.fetch_add(1, Ordering::SeqCst);
            unsafe { *out = 0 };
        }
        let there = before as *const () as usize as u64;
        let (at, old, new) = change(0x1000, |_| Some(there)).unwrap();
        assert_eq!((at, old), (0x1000 + BUILDER, there.to_le_bytes()));
        let hook: Build = unsafe { std::mem::transmute(u64::from_le_bytes(new) as usize) };
        let mut out = 7;
        unsafe { hook(std::ptr::null_mut(), &mut out, &0) };
        assert_eq!((CALLED.load(Ordering::SeqCst), out), (1, 0));
        assert!(change(0x1000, |_| None).is_none());
    }
}
