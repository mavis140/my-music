// SPDX-License-Identifier: GPL-3.0-or-later
//! My Music's threads: one plays the list into its own PengVIn stream, others load songs, covers
//! and searches, so nothing ever waits in the title's own threads.
use crate::{
    game::Services,
    library::{Library, Song},
    log,
    mix::{self, Mixer, State},
    phone,
    player::{Info, Player},
    resample::RATE,
    row,
};
use pengvin_mod::Host;
use std::{
    path::Path,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

/// Songs kept ready: the one playing and the two after it.
const READY: usize = 3;
/// About 100 ms queued in the stream: enough to open the next file without a gap.
const QUEUED_FRAMES: usize = 4800;
const BLOCK_FRAMES: usize = 480;

pub static SHUFFLE: AtomicBool = AtomicBool::new(false);
/// The player's own volume for the songs, in percent.
pub static VOLUME: AtomicU32 = AtomicU32::new(100);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    state: Mutex<State>,
    info: Mutex<Info>,
    note: Mutex<Option<String>>,
    songs: Mutex<Arc<Vec<Song>>>,
    select: Mutex<Option<String>>,
    /// The list as edited in the title, to save and play from.
    edited: Mutex<Option<Vec<Song>>>,
    /// What to look for, with the number of the search.
    search: Mutex<Option<(u32, String)>>,
}
impl Shared {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
}

pub struct Station {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}
impl Station {
    pub fn start(host: Host, s: Services) -> Result<Self, String> {
        let stream = host.audio().stream_open(RATE, 2, 1.).ok_or("PengVIn gave no sound stream")?;
        let shared = Arc::new(Shared::default());
        let worker = shared.clone();
        let thread = std::thread::Builder::new().name("my-music".into()).spawn(move || {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                run(host, s, stream, &worker, &Library::new(Path::new(host.data_dir())));
            }));
            host.audio().stream_close(stream);
        });
        match thread {
            Ok(thread) => Ok(Self { shared, thread: Some(thread) }),
            Err(e) => {
                host.audio().stream_close(stream);
                Err(format!("its thread didn't start: {e}"))
            }
        }
    }
    /// What the title is doing, once a tick.
    pub fn publish(&self, state: State) {
        *lock(&self.shared.state) = state;
    }
    /// Looks for songs; the phone's app is told what is found.
    pub fn search(&self, number: u32, words: String) {
        *lock(&self.shared.search) = Some((number, words));
    }
    /// Makes this the list, on disk too.
    pub fn set_list(&self, songs: Vec<Song>) {
        *lock(&self.shared.songs) = Arc::new(songs.clone());
        *lock(&self.shared.edited) = Some(songs);
    }
    /// Plays this song of the list now.
    pub fn select(&self, id: String) {
        *lock(&self.shared.select) = Some(id);
    }
    /// The list and the song playing, for the row of tiles.
    pub fn playing(&self) -> row::Playing {
        let songs = lock(&self.shared.songs).clone();
        let info = lock(&self.shared.info);
        row::Playing { songs, id: info.id.clone(), note: info.note.clone() }
    }
    /// How far the first set-up is, while it runs.
    pub fn note(&self) -> Option<String> {
        lock(&self.shared.note).clone()
    }
}
impl Drop for Station {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn spawn<'s>(scope: &'s std::thread::Scope<'s, '_>, name: &str, work: impl FnOnce() + Send + 's) {
    if let Err(e) = std::thread::Builder::new().name(name.into()).spawn_scoped(scope, work) {
        log(&format!("{name} didn't start: {e}"));
    }
}
fn run(host: Host, s: Services, stream: u32, shared: &Shared, library: &Library) {
    std::thread::scope(|scope| {
        // One of them only loads the song being waited for, so picking one never queues behind
        // songs being made ready.
        for reserved in [true, false, false] {
            spawn(scope, "my-music-load", move || load(shared, library, reserved));
        }
        spawn(scope, "my-music-covers", || covers(shared, library));
        spawn(scope, "my-music-search", || searches(shared, library));
        play(host, s, stream, shared, library);
    });
}
fn load(shared: &Shared, library: &Library, reserved: bool) {
    let stopped = &|| shared.stopped();
    while !stopped() {
        match library.load_next(reserved, stopped) {
            Some((id, Ok(()))) => log(&format!("loaded {id}")),
            Some((id, Err(why))) if !stopped() => log(&format!("{id} not loaded: {why}")),
            _ => {}
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}
fn covers(shared: &Shared, library: &Library) {
    let mut failed: Vec<(String, Instant)> = Vec::new();
    while !shared.stopped() {
        failed.retain(|f| f.1.elapsed() < Duration::from_secs(120));
        let songs = lock(&shared.songs).clone();
        for song in songs.iter() {
            if shared.stopped() || row::has_cover(&song.id) || failed.iter().any(|f| f.0 == song.id) {
                continue;
            }
            match library.load_cover(&song.id, &|| shared.stopped()) {
                Some(cover) => row::set_cover(&song.id, cover),
                None => failed.push((song.id.clone(), Instant::now())),
            }
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}
fn searches(shared: &Shared, library: &Library) {
    while !shared.stopped() {
        let asked = lock(&shared.search).take();
        let Some((number, words)) = asked else {
            std::thread::sleep(Duration::from_millis(50));
            continue;
        };
        // A newer search ends this one.
        let over = &|| shared.stopped() || lock(&shared.search).is_some();
        let found = library.search(&words, over);
        if let Err(why) = &found {
            log(&format!("a search failed: {why}"));
        }
        let ids: Vec<String> = found.iter().flatten().map(|f| f.song.id.clone()).collect();
        phone::found(number, found);
        // Their covers, a few at a time. Only songs on the list keep theirs on disk.
        std::thread::scope(|scope| {
            for part in 0..3 {
                let ids = &ids;
                scope.spawn(move || {
                    for id in ids.iter().skip(part).step_by(3) {
                        if !over() && !row::has_cover(id) && let Some(cover) = library.fetch_cover(id, over) {
                            row::set_cover(id, cover);
                        }
                    }
                });
            }
        });
    }
}

fn play(host: Host, s: Services, stream: u32, shared: &Shared, library: &Library) {
    let audio = host.audio();
    let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64);
    let songs = library.songs();
    log(&format!("{} songs on the list", songs.len()));
    let mut edited = library.list_changed();
    let mut player = Player::new(songs, SHUFFLE.load(Ordering::Relaxed), seed);
    let mut mixer = Mixer::default();
    let mut block = Vec::with_capacity(BLOCK_FRAMES * 2);
    let list = |player: &Player| *lock(&shared.songs) = Arc::new(player.songs().to_vec());
    list(&player);
    let mut looked = Instant::now();
    let mut was_heard = false;
    while !shared.stopped() {
        let list_edited = lock(&shared.edited).take();
        if let Some(songs) = list_edited {
            match library.save(&songs) {
                Ok(()) => player.set_songs(songs),
                Err(e) => {
                    log(&format!("the list can't be saved: {e}"));
                    list(&player);
                }
            }
            edited = library.list_changed();
        } else if looked.elapsed() > Duration::from_secs(1) {
            looked = Instant::now();
            let now = library.list_changed();
            if now != edited {
                edited = now;
                player.set_songs(library.songs());
                list(&player);
            }
        }
        player.set_shuffle(SHUFFLE.load(Ordering::Relaxed));
        let selected = lock(&shared.select).take();
        if let Some(id) = selected {
            player.select(&id);
            // What was queued of the last song would play on for a moment.
            audio.stream_flush(stream);
        }
        library.want(player.wanted(READY));
        *lock(&shared.note) = library.note();
        let state = *lock(&shared.state);
        // Ticks stop while the title is paused, so that is read here too.
        if !state.heard(mix::now()) || s.paused() != Some(false) {
            // The song waits where it is until it is heard again.
            if was_heard {
                audio.stream_flush(stream);
                mixer = Mixer::default();
            }
            was_heard = false;
            std::thread::sleep(Duration::from_millis(10));
            continue;
        }
        was_heard = true;
        for _ in 0..32 {
            if audio.stream_queued(stream) >= QUEUED_FRAMES {
                break;
            }
            block.clear();
            player.read(BLOCK_FRAMES, library, &mut block);
            mixer.render(&state, VOLUME.load(Ordering::Relaxed) as f32 / 100., &mut block);
            audio.stream_write(stream, &block);
        }
        let mut info = lock(&shared.info);
        if info.revision != player.info().revision {
            *info = player.info().clone();
        }
        drop(info);
        std::thread::sleep(Duration::from_millis(5));
    }
}
