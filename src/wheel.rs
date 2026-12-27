// SPDX-License-Identifier: GPL-3.0-or-later
//! The title's radio wheel: which of its rows is up, and hiding it while My Music's row stands in
//! for it. Runs in the title's layout pass. How its widgets are read is from Nubston Radio Manager.
use crate::game::Services;
use std::{
    cell::RefCell,
    collections::HashMap,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
};
const SCREEN: u32 = 0x2c790e9c;
const TEXT: usize = 0x61a2c90;
const LIST: usize = 0x631b060;
/// The station's name under the wheel.
const MEDIA: u32 = 0xf73ec61a;
/// The names of the wheel's rows.
const LABEL: u32 = 0x37ed7580;
/// The dark circle behind the mouse beside the selected row, and the rows it is hidden in.
const DISC: (usize, u32) = (0x61a7660, 0x8ee8a1c3);
const ROWS: [u32; 3] = [0xa43da9d0, 0x72074564, 0x7f74e03f];
#[derive(Clone, Copy, Default)]
struct Span {
    y: f32,
    h: f32,
}
impl Span {
    /// Where a widget is from top to bottom.
    fn read(s: &Services, widget: usize) -> Option<Self> {
        let f = [0x11c, 0x124].map(|at| s.u32(widget + at).map(f32::from_bits));
        let (h, y) = (f[0]?, f[1]?);
        (h.abs() < 100000. && y.abs() < 100000.).then_some(Self { y, h })
    }
}
struct Registry {
    context: usize,
    slots: usize,
    count: usize,
    media: usize,
    list: usize,
    labels: Vec<usize>,
    discs: Vec<usize>,
}
thread_local! { static REGISTRY:RefCell<Option<Registry>>=const {RefCell::new(None)}; }
fn widget(s: &Services, r: &Registry, index: usize, class: usize, name: u32) -> Option<usize> {
    if index >= r.count {
        return None;
    }
    let w = s.ptr(r.slots + index * 8)?;
    (s.ptr(w)? == s.base + class
        && s.u32(w + 0x80)? == SCREEN
        && s.u32(w + 0x130)? == index as u32
        && s.u32(w + 0x134)? == name)
        .then_some(w)
}
/// Finds the wheel's widgets, if this is its screen.
fn find(s: &Services, context: usize, slots: usize, count: usize) -> Option<()> {
    // Ignore other screens before scanning. The active radio registry grows as
    // the vehicle carousel is created (over 2,200 entries on this title build).
    if s.u32(s.ptr(slots)? + 0x80)? != SCREEN {
        return None;
    }
    REGISTRY.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some(r) = cache.as_ref()
            && (r.context, r.slots, r.count) == (context, slots, count)
            && widget(s, r, r.media, TEXT, MEDIA).is_some()
        {
            return Some(());
        }
        let mut r = Registry {
            context,
            slots,
            count,
            media: count,
            list: 0,
            labels: Vec::new(),
            discs: Vec::new(),
        };
        for i in 0..count {
            let Some(w) = s.ptr(slots + i * 8) else {
                continue;
            };
            if s.u32(w + 0x80) != Some(SCREEN) || s.u32(w + 0x130) != Some(i as u32) {
                continue;
            }
            let class = s.ptr(w)?;
            let name = s.u32(w + 0x134)?;
            if class == s.base + TEXT {
                if name == MEDIA && std::mem::replace(&mut r.media, i) != count {
                    return None;
                }
                if name == LABEL {
                    r.labels.push(i);
                }
            } else if class == s.base + LIST && name == 0x01d5b133 {
                r.list = i;
            } else if class == s.base + DISC.0 && name == DISC.1 {
                r.discs.push(i);
            }
        }
        (r.media != count).then_some(())?;
        *cache = Some(r);
        Some(())
    })
}
fn visible(s: &Services, mut w: usize, root: usize) -> bool {
    // The native UI forwards +0x155 to its render object's visibility setter
    // (0x591980 / 0x5915b0). Layout and app activation alone do not imply
    // visibility: the radio carousel remains allocated behind the weapon menu.
    for _ in 0..64 {
        if s.u8(w + 0x155) != Some(1) {
            return false;
        }
        if w == root {
            return true;
        }
        let Some(parent) = s.ptr(w + 0x70) else {
            return false;
        };
        w = parent;
    }
    false
}
/// Tells My Music's row which of the title's rows is up.
fn look(s: &Services, context: usize) {
    let seen = REGISTRY.with(|r| {
        let r = r.borrow();
        let r = r.as_ref().filter(|r| r.context == context)?;
        let root = context + 0x18;
        let list = widget(s, r, r.list, LIST, 0x01d5b133);
        let list_up = list.is_some_and(|w| visible(s, w, root));
        let name_up = widget(s, r, r.media, TEXT, MEDIA).is_some_and(|w| visible(s, w, root));
        let mut look = crate::row::Look {
            cells: list.and_then(|w| s.u32(w + 0x1c4)).unwrap_or(0),
            list: list_up,
            rows: Vec::new(),
            selected: None,
        };
        if list_up || name_up {
            // The row names from top to bottom; the selected one is set larger.
            let mut rows: Vec<(f32, f32, u32)> = Vec::new();
            for i in &r.labels {
                let Some(w) = widget(s, r, *i, TEXT, LABEL).filter(|w| visible(s, *w, root)) else { continue };
                let row = s.ptr(w + 0x70).and_then(|w| s.ptr(w + 0x70)).and_then(|w| s.u32(w + 0x134));
                if let (Some(at), Some(row)) = (Span::read(s, w), row) {
                    rows.push((at.y + at.h * 0.5, at.h, row));
                }
            }
            rows.sort_by(|a, b| a.0.total_cmp(&b.0));
            let small = rows.iter().map(|r| r.1).fold(f32::MAX, f32::min);
            let mut large = rows.iter().enumerate().filter(|(_, r)| r.1 > small + 4.);
            look.selected = match (large.next(), large.next()) {
                (Some((i, _)), None) => Some(i),
                _ => None,
            };
            look.rows = rows.iter().map(|r| r.2).collect();
        }
        Some((list_up || name_up, look))
    });
    if let Some((open, look)) = seen {
        crate::row::observe(open, look);
    }
}
/// Whether the title's own wheel is out of sight behind My Music's row: 0 not yet, 1 hidden,
/// 2 it can't be hidden.
static CURTAIN: AtomicU8 = AtomicU8::new(0);
pub fn curtain() -> u8 {
    CURTAIN.load(Ordering::Acquire)
}
/// Shows or hides a widget as the title's own layout pass does (0x530d83f): its render object is
/// at +0xc8, 0x530d6f0 says whether that is there, and 0x5915b0 sets it visible or not. The
/// widget's own flag at +0x155 is left alone, so putting it back is showing what the flag says.
fn show(s: &Services, widget: usize, on: bool) -> Result<(), &'static str> {
    static KNOWN: OnceLock<bool> = OnceLock::new();
    let known = KNOWN.get_or_init(|| {
        s.matches(0x5915b0, &[
            0x56, 0x53, 0x48, 0x83, 0xec, 0x28, 0x89, 0xd3, 0x48, 0x89, 0xce, 0xe8, 0x30, 0xc1, 0xd7, 0x04, 0x84,
            0xc0, 0x74, 0x11, 0x48, 0x8b, 0x4e, 0x08, 0x89, 0xda,
        ]) && s.matches(0x530d6f0, &[0x56, 0x57, 0x48, 0x83, 0xec, 0x38, 0x48, 0x89, 0xce, 0x48, 0x8b, 0x49, 0x08])
            && s.matches(0x530d7aa, &[0x48, 0x8d, 0xb1, 0xc8, 0, 0, 0])
    });
    let object = widget as u64 + 0xc8;
    if !known {
        return Err("the game's code is not the known one");
    }
    if s.call(0x530d6f0, &[object]).ok_or("the check failed")? & 0xff == 0 {
        return Err("nothing is drawn for it");
    }
    s.call(0x5915b0, &[object, u64::from(on)]).map(|_| ()).ok_or("the call failed")
}
/// The widget holding the wheel's row names, tiles and prompts, by its name.
const WHEEL_BOX: u32 = 0xe9915b1e;
/// What is hidden of the title's wheel.
#[derive(Default)]
struct Hidden {
    context: usize,
    /// Each widget's index and address.
    widgets: Vec<(usize, usize)>,
    /// When the row came up.
    since: u64,
    /// Told the log how it went.
    told: bool,
    tree: Tree,
}
/// What is in what, as last read.
#[derive(Default)]
struct Tree {
    of: (usize, usize),
    at: u64,
    children: HashMap<usize, Vec<(usize, usize)>>,
}
static HIDDEN: Mutex<Option<Hidden>> = Mutex::new(None);
/// When the menu opens on this row, the title has yet to draw its wheel, or parts of it: how long
/// to go on looking for them before the shade takes over, how often what is there is read
/// again meanwhile, and how often after that.
const APPEARS_MS: u64 = 1000;
const REREAD_MS: u64 = 100;
const RETRY_MS: u64 = 500;
/// The widget at `index`, if it is one of the wheel's screen.
fn at(s: &Services, slots: usize, index: usize) -> Option<usize> {
    let w = s.ptr(slots + index * 8)?;
    (s.u32(w + 0x80)? == SCREEN && s.u32(w + 0x130)? as usize == index).then_some(w)
}
/// The box around the radio's own list. The weapon wheel on the same screen has one of that name.
fn wheel_box(s: &Services, context: usize, slots: usize) -> Option<usize> {
    let list = REGISTRY.with(|r| r.borrow().as_ref().filter(|r| r.context == context).map(|r| r.list))?;
    let mut w = at(s, slots, list)?;
    for _ in 0..12 {
        if s.u32(w + 0x134)? == WHEEL_BOX {
            return Some(w);
        }
        w = s.ptr(w + 0x70)?;
    }
    None
}
/// Hides a widget, or what is in it if nothing is drawn for the widget itself.
fn hide_tree(s: &Services, slots: usize, tree: &Tree, (index, w): (usize, usize), depth: usize, hidden: &mut Vec<(usize, usize)>) -> Result<(), &'static str> {
    if hidden.contains(&(index, w)) {
        return Ok(());
    }
    if at(s, slots, index) != Some(w) {
        return Err("it is no longer there");
    }
    match show(s, w, false) {
        Ok(()) => {
            hidden.push((index, w));
            Ok(())
        }
        Err(why) if depth == 0 => Err(why),
        Err(why) => {
            let mut done = Err(why);
            for child in tree.children.get(&w).into_iter().flatten() {
                if hide_tree(s, slots, tree, *child, depth - 1, hidden).is_ok() {
                    done = Ok(());
                }
            }
            done
        }
    }
}
/// The widgets of the screen being laid out: where their list is, and how many.
fn registry(s: &Services, context: usize) -> Option<(usize, usize)> {
    let count = s.u32(context + 0x12e4)? as usize;
    if count == 0 || count > 4096 {
        return None;
    }
    Some((s.ptr(context + 0x12e8)?, count))
}
/// The title's layout pass, for every screen, before the title's own work.
pub fn pass(s: &Services, context: usize) -> Option<()> {
    let (slots, count) = registry(s, context)?;
    hide(s, context, slots, count);
    plain_mouse(s, context);
    crate::sound::pass(s);
    find(s, context, slots, count)?;
    look(s, context);
    Some(())
}
/// Hides the title's wheel while My Music's row is up, and puts it back afterwards.
fn hide(s: &Services, context: usize, slots: usize, count: usize) {
    hide_at(s, context, slots, count, crate::row::ms());
}
fn hide_at(s: &Services, context: usize, slots: usize, count: usize, now: u64) {
    if s.ptr(slots).and_then(|w| s.u32(w + 0x80)) != Some(SCREEN) {
        return;
    }
    let Ok(mut state) = HIDDEN.try_lock() else { return };
    let active = crate::row::active();
    if let Some(h) = state.as_mut() {
        let had = !h.widgets.is_empty();
        // Any the title made anew were never hidden.
        h.widgets.retain(|(i, w)| h.context == context && *i < count && at(s, slots, *i) == Some(*w));
        for (_, w) in &h.widgets {
            // The title shows it again whenever something in it changes.
            let _ = show(s, *w, !active && s.u8(w + 0x155) == Some(1));
        }
        if !active || h.context != context || had && h.widgets.is_empty() {
            *state = None;
        }
    }
    if !active {
        CURTAIN.store(0, Ordering::Release);
        return;
    }
    let h = state.get_or_insert_with(|| Hidden { context, since: now, ..Hidden::default() });
    let passed = now.saturating_sub(h.since);
    let early = passed < APPEARS_MS;
    if !early && (!h.widgets.is_empty() || curtain() == 2 && now.saturating_sub(h.tree.at) < RETRY_MS) {
        return;
    }
    let done = match wheel_box(s, context, slots) {
        None => {
            h.tree.at = now;
            Err("its box was not found")
        }
        Some(w) => {
            if h.tree.of != (w, count) || now.saturating_sub(h.tree.at) >= REREAD_MS {
                h.tree = Tree { of: (w, count), at: now, children: HashMap::new() };
                for i in 0..count {
                    if let Some(child) = at(s, slots, i)
                        && let Some(parent) = s.ptr(child + 0x70)
                    {
                        h.tree.children.entry(parent).or_default().push((i, child));
                    }
                }
            }
            let index = s.u32(w + 0x130).unwrap_or(0) as usize;
            hide_tree(s, slots, &h.tree, (index, w), 5, &mut h.widgets)
        }
    };
    let good = done.is_ok() || !h.widgets.is_empty();
    // Until the shade is due, nothing is drawn: nor is the title's wheel yet.
    CURTAIN.store(if good { 1 } else if early { 0 } else { 2 }, Ordering::Release);
    static TOLD: AtomicU8 = AtomicU8::new(0);
    if (good || !early) && !std::mem::replace(&mut h.told, true) && (passed > 0 || TOLD.load(Ordering::Relaxed) == 0) {
        let told = TOLD.fetch_add(1, Ordering::Relaxed);
        if told < 12 {
            crate::row::note(match done {
                Err(why) if !good => format!("the game's wheel can't be hidden: {why}"),
                _ => format!("the game's wheel is hidden ({} parts) after {passed} ms", h.widgets.len()),
            });
        } else {
            TOLD.store(12, Ordering::Relaxed);
        }
    }
}
/// Keeps the dark circle behind the mouse out of sight. With a controller the title's own choice
/// stands. Runs in the title's layout pass, after [`hide`].
fn plain_mouse(s: &Services, context: usize) {
    static HID: AtomicBool = AtomicBool::new(false);
    static TOLD: AtomicBool = AtomicBool::new(false);
    let pad = crate::row::on_pad();
    if pad && !HID.load(Ordering::Relaxed) || crate::row::active() {
        return;
    }
    REGISTRY.with(|r| {
        let r = r.borrow();
        let Some(r) = r.as_ref().filter(|r| r.context == context) else { return };
        for i in &r.discs {
            let Some(w) = widget(s, r, *i, DISC.0, DISC.1) else { continue };
            let row = s.ptr(w + 0x70).and_then(|w| s.ptr(w + 0x70)).and_then(|w| s.ptr(w + 0x70));
            if !row.and_then(|w| s.u32(w + 0x134)).is_some_and(|name| ROWS.contains(&name)) {
                continue;
            }
            let wanted = s.u8(w + 0x155) == Some(1);
            let done = show(s, w, pad && wanted);
            if !TOLD.swap(true, Ordering::Relaxed) {
                crate::row::note(format!("the circle behind the mouse: the game wants it {wanted}, {done:?}"));
            }
        }
    });
    HID.store(!pad, Ordering::Relaxed);
}
#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::tests::{put, services};
    fn word(at: usize, v: usize) {
        put(at, &(v as u64).to_le_bytes());
    }
    fn number(at: usize, v: u32) {
        put(at, &v.to_le_bytes());
    }
    fn rect(at: usize, x: f32, y: f32, w: f32, h: f32) {
        put(
            at + 0x118,
            &[w, h, x, y]
                .into_iter()
                .flat_map(f32::to_le_bytes)
                .collect::<Vec<_>>(),
        );
    }
    pub fn set_curtain(to: u8) {
        CURTAIN.store(to, Ordering::Release);
    }
    #[test]
    fn the_titles_wheel_is_hidden_and_put_back() {
        static SHOWN: Mutex<Vec<(u64, u64)>> = Mutex::new(Vec::new());
        /// Render objects the title has yet to make.
        static UNDRAWN: Mutex<Vec<usize>> = Mutex::new(Vec::new());
        unsafe extern "C" fn call(at: usize, args: *const u64, n: usize, out: *mut u64, _: *mut u32) -> bool {
            let args = unsafe { std::slice::from_raw_parts(args, n) };
            unsafe { *out = u64::from(!UNDRAWN.lock().unwrap().contains(&(args[0] as usize))) };
            if at & 0xfff_ffff == 0x5915b0 {
                SHOWN.lock().unwrap().push((args[0], args[1]));
            }
            true
        }
        let _guard = crate::row::TEST.lock().unwrap_or_else(|e| e.into_inner());
        let s = Services { call_win64: call, ..services() };
        let code = |at: usize, bytes: &[u8]| put(s.base + at, bytes);
        #[rustfmt::skip]
        code(0x5915b0, &[0x56, 0x53, 0x48, 0x83, 0xec, 0x28, 0x89, 0xd3, 0x48, 0x89, 0xce, 0xe8, 0x30, 0xc1, 0xd7,
            0x04, 0x84, 0xc0, 0x74, 0x11, 0x48, 0x8b, 0x4e, 0x08, 0x89, 0xda]);
        code(0x530d6f0, &[0x56, 0x57, 0x48, 0x83, 0xec, 0x38, 0x48, 0x89, 0xce, 0x48, 0x8b, 0x49, 0x08]);
        code(0x530d7aa, &[0x48, 0x8d, 0xb1, 0xc8, 0, 0, 0]);
        let (context, slots) = (0xa00000000, 0xa00010000);
        let make = |index: usize, w: usize, name: u32| {
            put(w, &[0; 0x220]);
            word(slots + index * 8, w);
            number(w + 0x80, SCREEN);
            number(w + 0x130, index as u32);
            number(w + 0x134, name);
            put(w + 0x155, &[1]);
        };
        make(0, 0xa00020000, 1);
        make(1, 0xa00021000, WHEEL_BOX);
        make(2, 0xa00022000, 0x01d5b133);
        word(0xa00022000 + 0x70, 0xa00021000);
        // The weapon wheel has a box of the same name.
        make(3, 0xa00025000, WHEEL_BOX);
        REGISTRY.with(|r| {
            *r.borrow_mut() = Some(Registry { context, slots, count: 8, media: 0, list: 2, labels: vec![], discs: vec![4] });
        });
        // The circle behind the mouse: in its button, in the dot, in the row.
        for (i, name) in [(4, DISC.1), (5, 0x9e51f70c), (6, 0x58b9d06c), (7, ROWS[1])] {
            make(i, 0xa00030000 + i * 0x1000, name);
            word(0xa00030000 + i * 0x1000 + 0x70, 0xa00031000 + i * 0x1000);
        }
        word(0xa00034000, s.base + DISC.0);
        let shown = || std::mem::take(&mut *SHOWN.lock().unwrap());
        let pass_at = |active: bool, now: u64| {
            crate::row::force(active);
            hide_at(&s, context, slots, 4, now);
        };
        let pass = |active: bool| pass_at(active, 5000);
        pass(false);
        assert_eq!((shown(), curtain()), (vec![], 0));
        pass(true);
        assert_eq!((shown(), curtain()), (vec![(0xa000210c8, 0)], 1));
        pass(true);
        assert_eq!(shown(), [(0xa000210c8, 0)], "kept hidden");
        pass(false);
        assert_eq!((shown(), curtain()), (vec![(0xa000210c8, 1)], 0));
        pass(false);
        assert_eq!(shown(), []);
        plain_mouse(&s, context);
        assert_eq!(shown(), [(0xa000340c8, 0)], "no circle");
        number(0xa00037000 + 0x134, 5);
        plain_mouse(&s, context);
        assert_eq!(shown(), [], "not in the weapon wheel");
        // A wheel made anew while the row is up is hidden too, and the old one left alone.
        pass(true);
        make(1, 0xa00023000, WHEEL_BOX);
        word(0xa00022000 + 0x70, 0xa00023000);
        shown();
        pass(true);
        assert_eq!(shown(), [(0xa000230c8, 0)]);
        // One the title itself had hidden stays so.
        put(0xa00023000 + 0x155, &[0]);
        pass(false);
        assert_eq!(shown(), [(0xa000230c8, 0)]);
        // Without that widget the row falls back to its shade.
        make(1, 0xa00023000, 5);
        pass(true);
        assert_eq!((shown(), curtain()), (vec![], 0), "it may still come");
        pass_at(true, 5999);
        assert_eq!((shown(), curtain()), (vec![], 0));
        pass_at(true, 6000);
        assert_eq!((shown(), curtain()), (vec![], 2));
        // It came late after all: the shade goes.
        make(1, 0xa00023000, WHEEL_BOX);
        pass_at(true, 6100);
        assert_eq!((shown(), curtain()), (vec![], 2));
        pass_at(true, 6600);
        assert_eq!((shown(), curtain()), (vec![(0xa000230c8, 0)], 1));
        pass(false);
        shown();
        // The menu opens on this row: the wheel's parts come one after the other.
        const LATE: usize = 0xa00023000;
        let undrawn = |w: usize, is: bool| UNDRAWN.lock().unwrap().retain(|u| *u != w + 0xc8 || is);
        UNDRAWN.lock().unwrap().extend([LATE + 0xc8, 0xa000220c8, 0xa000200c8]);
        word(0xa00020000 + 0x70, LATE);
        pass_at(true, 9000);
        assert_eq!((shown(), curtain()), (vec![], 0));
        undrawn(0xa00020000, false);
        pass_at(true, 9016);
        assert_eq!((shown(), curtain()), (vec![(0xa000200c8, 0)], 1));
        undrawn(0xa00022000, false);
        pass_at(true, 9032);
        assert_eq!(shown(), [(0xa000200c8, 0), (0xa000220c8, 0)]);
        pass_at(true, 10_100);
        assert_eq!(shown(), [(0xa000200c8, 0), (0xa000220c8, 0)], "kept hidden");
        pass_at(false, 10_200);
        assert_eq!(shown(), [(0xa000200c8, 1), (0xa000220c8, 1)]);
        UNDRAWN.lock().unwrap().clear();
    }
    #[test]
    fn the_wheels_rows_are_read_and_its_widgets_found_again() {
        let _guard = crate::row::TEST.lock().unwrap_or_else(|e| e.into_inner());
        let s = services();
        let (context, slots, count) = (0x900000000, 0x900010000, 2223);
        put(slots, &vec![0; count * 8]);
        let make = |index: usize, class: usize, name: u32| {
            let w = context + 0x20000 + index * 0x400;
            put(w, &[0; 0x220]);
            word(slots + index * 8, w);
            word(w, s.base + class);
            number(w + 0x80, SCREEN);
            number(w + 0x130, index as u32);
            number(w + 0x134, name);
            put(w + 0x155, &[1]);
            word(w + 0x70, context + 0x18);
            w
        };
        number(context + 0x12e4, count as u32);
        word(context + 0x12e8, slots);
        put(context + 0x18 + 0x155, &[1]);
        make(0, 0x619f590, 0xd07eca29);
        make(2100, TEXT, MEDIA);
        make(2200, LIST, 0x01d5b133);
        for (i, name) in ROWS.into_iter().enumerate() {
            let (row, between) = (make(20 + i, LIST, name), make(30 + i, LIST, 7));
            let label = make(40 + i, TEXT, LABEL);
            word(between + 0x70, row);
            word(label + 0x70, between);
            rect(label, 0., 100. * i as f32, 90., if i == 1 { 40. } else { 30. });
        }
        REGISTRY.with(|r| *r.borrow_mut() = None);
        crate::row::force(false);
        assert_eq!(find(&s, context, slots, count), Some(()));
        look(&s, context);
        assert_eq!(crate::row::seen(), (ROWS.to_vec(), Some(1)), "the taller name is the row that is up");
        assert_eq!(find(&s, context, slots, count), Some(()));
        // One recycled for something else is looked for anew, and two of a name are refused.
        number(context + 0x20000 + 2100 * 0x400 + 0x134, 5);
        assert_eq!(find(&s, context, slots, count), None);
        make(2101, TEXT, MEDIA);
        assert_eq!(find(&s, context, slots, count), Some(()));
        make(2102, TEXT, MEDIA);
        REGISTRY.with(|r| *r.borrow_mut() = None);
        assert_eq!(find(&s, context, slots, count), None);
        number(context + 0x20000 + 0x80, 1);
        assert_eq!(find(&s, context, slots, count), None, "another screen");
    }
}
