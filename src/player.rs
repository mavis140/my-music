// SPDX-License-Identifier: GPL-3.0-or-later
//! My Music: the list as a radio station, one song after another.
use crate::{
    decode::Decoder,
    library::{Library, Song, Status},
    resample::Resampler,
};
/// What the station shows for the current track.
#[derive(Clone, Default, Debug)]
pub struct Info {
    pub title: String,
    pub artist: String,
    /// Changes with every track.
    pub revision: u64,
    /// The song's id, and what holds it up, if anything does.
    pub id: String,
    pub note: String,
}

struct Playing {
    decoder: Decoder,
    resampler: Resampler,
    /// Decoded 48 kHz stereo not yet handed out.
    pending: Vec<f32>,
    /// Frames handed out, at 48 kHz.
    played: u64,
}

pub struct Player {
    songs: Vec<Song>,
    /// The order they play in: places in `songs`.
    order: Vec<usize>,
    at: usize,
    shuffle: bool,
    rng: u64,
    current: Option<Playing>,
    info: Info,
    /// The song picked by hand: if it can't play, that is said rather than skipped over.
    chosen: Option<String>,
    raw: Vec<f32>,
}

impl Player {
    pub fn new(songs: Vec<Song>, shuffle: bool, seed: u64) -> Self {
        let mut player = Self {
            songs: Vec::new(),
            order: Vec::new(),
            at: 0,
            shuffle,
            rng: seed | 1,
            current: None,
            info: Info::default(),
            chosen: None,
            raw: Vec::new(),
        };
        player.set_songs(songs);
        player
    }
    fn song(&self) -> Option<&Song> {
        self.order.get(self.at).map(|&i| &self.songs[i])
    }
    pub fn info(&self) -> &Info {
        &self.info
    }
    fn show(&mut self, title: String, artist: String, note: &str) {
        let id = self.song().map(|s| s.id.clone()).unwrap_or_default();
        if self.info.title != title || self.info.artist != artist || self.info.id != id || self.info.note != note {
            self.info = Info { title, artist, revision: self.info.revision + 1, id, note: note.into() };
        }
    }
    pub fn songs(&self) -> &[Song] {
        &self.songs
    }
    /// Plays this song now, if it is on the list.
    pub fn select(&mut self, id: &str) {
        if let Some(at) = self.order.iter().position(|&i| self.songs[i].id == id) {
            self.at = at;
            self.current = None;
            self.chosen = Some(id.into());
        }
    }
    /// The edited list. The song playing carries on if it is still there.
    pub fn set_songs(&mut self, songs: Vec<Song>) {
        let playing = self.song().map(|s| s.id.clone());
        self.songs = songs;
        self.reorder(playing.as_deref());
    }
    pub fn set_shuffle(&mut self, shuffle: bool) {
        if self.shuffle != shuffle {
            self.shuffle = shuffle;
            let playing = self.song().map(|s| s.id.clone());
            self.reorder(playing.as_deref());
        }
    }
    fn reorder(&mut self, playing: Option<&str>) {
        self.order = (0..self.songs.len()).collect();
        if self.shuffle {
            for i in (1..self.order.len()).rev() {
                // xorshift64*
                self.rng ^= self.rng >> 12;
                self.rng ^= self.rng << 25;
                self.rng ^= self.rng >> 27;
                let j = (self.rng.wrapping_mul(0x2545_f491_4f6c_dd1d) % (i as u64 + 1)) as usize;
                self.order.swap(i, j);
            }
        }
        match self.order.iter().position(|&i| Some(self.songs[i].id.as_str()) == playing) {
            Some(at) => self.at = at,
            None => {
                self.current = None;
                self.at = self.at.min(self.order.len().saturating_sub(1));
            }
        }
    }
    /// The songs to have ready: this one, then the ones after it.
    pub fn wanted(&self, count: usize) -> Vec<String> {
        let n = self.order.len();
        (0..count.min(n)).map(|k| self.songs[self.order[(self.at + k) % n]].id.clone()).collect()
    }
    pub fn next(&mut self) {
        self.current = None;
        self.chosen = None;
        self.at = (self.at + 1) % self.order.len().max(1);
    }
    /// Opens the current song, or the next one that can play. False while there is nothing to hear.
    fn open(&mut self, library: &Library) -> bool {
        let mut why = String::new();
        for _ in 0..self.order.len() {
            let Some(song) = self.song().cloned() else { break };
            match library.status(&song.id) {
                Status::Loading => {
                    let note = library.note().unwrap_or_else(|| "Loading…".into());
                    self.show(format!("Loading: {}", song.title), song.artist, &note);
                    return false;
                }
                Status::Ready(path) => match Decoder::open(&path) {
                    Ok(decoder) => {
                        library.played(&song.id);
                        self.chosen = None;
                        self.show(song.title, song.artist, "");
                        let resampler = Resampler::new(decoder.rate);
                        self.current = Some(Playing { decoder, resampler, pending: Vec::new(), played: 0 });
                        return true;
                    }
                    Err(_) => library.damaged(&song.id),
                },
                Status::Failed(reason) => {
                    if self.chosen.as_ref() == Some(&song.id) {
                        self.show(song.title, song.artist, &reason);
                        return false;
                    }
                    why = reason;
                }
            }
            self.next();
        }
        if self.order.is_empty() {
            self.show("No songs yet".into(), String::new(), "");
        } else if !why.is_empty() {
            self.show("Can't play My Music".into(), why.clone(), &why);
        }
        false
    }

    /// Exactly `frames` frames of 48 kHz stereo, silence when nothing plays.
    pub fn read(&mut self, frames: usize, library: &Library, out: &mut Vec<f32>) {
        let start = out.len();
        let want = frames * 2;
        while out.len() - start < want {
            if self.current.is_none() && !self.open(library) {
                break;
            }
            let Some(playing) = self.current.as_mut() else { break };
            if playing.pending.is_empty() {
                self.raw.clear();
                if !playing.decoder.read(&mut self.raw) {
                    if playing.played == 0 {
                        // It opened but holds no sound: without this, a list of such files
                        // would go round here for ever.
                        if let Some(song) = self.song() {
                            library.damaged(&song.id);
                        }
                    }
                    self.next();
                    continue;
                }
                playing.resampler.process(&self.raw, &mut playing.pending);
                continue;
            }
            let take = (want - (out.len() - start)).min(playing.pending.len());
            out.extend(playing.pending.drain(..take));
            playing.played += take as u64 / 2;
        }
        out.resize(start + want, 0.);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::{parse, tests::temp};
    use std::path::Path;

    /// A mono 16-bit WAV at a constant level; the decoder goes by content, not by name.
    fn wav(path: &Path, rate: u32, seconds: u32, level: i16) {
        let bytes = rate * seconds * 2;
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + bytes).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
        b.extend_from_slice(&rate.to_le_bytes());
        b.extend_from_slice(&(rate * 2).to_le_bytes());
        b.extend_from_slice(&[2, 0, 16, 0]);
        b.extend_from_slice(b"data");
        b.extend_from_slice(&bytes.to_le_bytes());
        for _ in 0..rate * seconds {
            b.extend_from_slice(&level.to_le_bytes());
        }
        std::fs::write(path, b).unwrap();
    }
    const LIST: &str = "aaaaaaaaaaa\tA\tx\nbbbbbbbbbbb\tB\ty\nccccccccccc\tC\tz\n";
    fn setup(name: &str, have: &[&str]) -> (std::path::PathBuf, Library, Player) {
        let dir = temp(name);
        let library = Library::new(&dir);
        for id in have {
            let level = (id.as_bytes()[0] - b'a' + 1) as i16 * 1000;
            wav(&dir.join(format!("cache/{id}.m4a")), 44_100, 1, level);
        }
        (dir, library, Player::new(parse(LIST), false, 7))
    }
    fn hear(player: &mut Player, library: &Library, frames: usize) -> (String, i16) {
        let mut out = Vec::new();
        player.read(frames, library, &mut out);
        assert_eq!(out.len(), frames * 2);
        (player.info().title.clone(), (out[out.len() / 2] * 32768.).round() as i16)
    }
    const ALL: [&str; 3] = ["aaaaaaaaaaa", "bbbbbbbbbbb", "ccccccccccc"];

    #[test]
    fn songs_play_one_after_another_and_round_again() {
        let (dir, library, mut player) = setup("order", &ALL);
        let mut heard = Vec::new();
        for i in 0..8 {
            let h = hear(&mut player, &library, 24_000);
            if i % 2 == 0 {
                heard.push(h);
            }
        }
        let h = |t: &str, l| (t.to_string(), l);
        assert_eq!(heard, [h("A", 1000), h("B", 2000), h("C", 3000), h("A", 1000)]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn controls_and_an_edited_list() {
        let (dir, library, mut player) = setup("controls", &ALL);
        assert_eq!(hear(&mut player, &library, 480).0, "A");
        assert_eq!(player.wanted(2), ["aaaaaaaaaaa", "bbbbbbbbbbb"]);
        player.next();
        player.next();
        assert_eq!(hear(&mut player, &library, 480).0, "C");
        assert_eq!(player.wanted(9), ["ccccccccccc", "aaaaaaaaaaa", "bbbbbbbbbbb"]);
        // Reordered: C plays on without starting over.
        player.set_songs(parse("ccccccccccc\tC\nbbbbbbbbbbb\tB\n"));
        assert!(player.current.is_some());
        player.next();
        assert_eq!(hear(&mut player, &library, 480).0, "B");
        // The song playing is removed: the next one starts.
        player.set_songs(parse("ccccccccccc\tC\n"));
        assert_eq!(hear(&mut player, &library, 480), ("C".into(), 3000));
        player.set_songs(Vec::new());
        player.next();
        assert_eq!(hear(&mut player, &library, 480), ("No songs yet".into(), 0));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_song_not_there_yet_is_waited_for() {
        let (dir, library, mut player) = setup("wait", &["bbbbbbbbbbb"]);
        assert_eq!(hear(&mut player, &library, 480), ("Loading: A".into(), 0));
        wav(&dir.join("cache/aaaaaaaaaaa.m4a"), 48_000, 1, 1000);
        assert_eq!(hear(&mut player, &library, 480), ("A".into(), 1000));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn songs_that_fail_are_passed_over_and_a_list_of_them_is_silent() {
        let (dir, library, mut player) = setup("fail", &["bbbbbbbbbbb"]);
        library.damaged("aaaaaaaaaaa");
        assert_eq!(hear(&mut player, &library, 480), ("B".into(), 2000));
        // Files with no sound in them, and files that are no music at all.
        wav(&dir.join("cache/bbbbbbbbbbb.m4a"), 48_000, 0, 0);
        std::fs::write(dir.join("cache/ccccccccccc.m4a"), "not music").unwrap();
        player.next();
        assert_eq!(hear(&mut player, &library, 480), ("Can't play My Music".into(), 0));
        assert_eq!(player.info().artist, "The file was damaged");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_picked_song_plays_or_says_why_not() {
        let (dir, library, mut player) = setup("pick", &["aaaaaaaaaaa", "ccccccccccc"]);
        player.select("ccccccccccc");
        assert_eq!(hear(&mut player, &library, 480), ("C".into(), 3000));
        assert_eq!(player.info().id, "ccccccccccc");
        player.select("bbbbbbbbbbb");
        hear(&mut player, &library, 480);
        assert_eq!(player.info().note, "Loading…");
        library.damaged("bbbbbbbbbbb");
        assert_eq!(hear(&mut player, &library, 480), ("B".into(), 0));
        assert_eq!(player.info().note, "The file was damaged");
        player.next();
        assert_eq!(hear(&mut player, &library, 480).0, "C");
        player.select("not on it");
        assert_eq!(hear(&mut player, &library, 480).0, "C");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn shuffle_keeps_the_song_playing_and_every_song() {
        let (dir, library, mut player) = setup("shuffle", &ALL);
        player.next();
        assert_eq!(hear(&mut player, &library, 480).0, "B");
        player.set_shuffle(true);
        assert!(player.current.is_some());
        let mut all = player.wanted(3);
        assert_eq!(all[0], "bbbbbbbbbbb");
        all.sort();
        assert_eq!(all, ALL);
        let _ = std::fs::remove_dir_all(dir);
    }
}
