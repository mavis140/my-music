// SPDX-License-Identifier: GPL-3.0-or-later
//! My Music's songs: the list, and the files kept on disk. A song is loaded from YouTube by
//! yt-dlp (with Deno), run through PengVIn's programs helper since the game itself is offline.
use crate::{run::{curl, read_all, start, words}, tools::Tools};
use std::{
    collections::HashMap,
    fs::File,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant, SystemTime},
};

/// The list, one song per line: YouTube id, title, artist, separated by tabs.
pub const LIST: &str = "songs.txt";
/// What is kept on disk, about 200 songs. The ones played longest ago go first.
const KEEP_BYTES: u64 = 1024 * 1024 * 1024;
/// A song that could not be loaded is tried again after this long.
const RETRY: Duration = Duration::from_secs(120);
/// The longest one song may take to load.
const TIMEOUT: Duration = Duration::from_secs(120);

/// The list a new installation starts with: none yet.
const NEW_LIST: &str = "# My Music. One song per line: YouTube id, title, artist, separated by tabs.\n";

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Song {
    pub id: String,
    pub title: String,
    pub artist: String,
}

/// YouTube's ids are 11 of these characters: nothing else ever reaches a command or a path.
fn valid_id(id: &str) -> bool {
    id.len() == 11 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// The songs in `text`, each id once; lines that make no sense are left out.
pub fn parse(text: &str) -> Vec<Song> {
    let mut songs: Vec<Song> = Vec::new();
    for line in text.lines().filter(|l| !l.starts_with('#')) {
        let mut parts = line.split('\t').map(str::trim);
        let id = parts.next().unwrap_or_default();
        if !valid_id(id) || songs.iter().any(|s| s.id == id) {
            continue;
        }
        let title = parts.next().filter(|t| !t.is_empty()).unwrap_or(id);
        songs.push(Song { id: id.into(), title: title.into(), artist: parts.next().unwrap_or_default().into() });
    }
    songs
}

pub enum Status {
    Ready(PathBuf),
    Loading,
    Failed(String),
}

pub struct Library {
    dir: PathBuf,
    tools: Tools,
    cache: PathBuf,
    /// The songs to have on disk, most urgent first.
    wanted: Mutex<Vec<String>>,
    failed: Mutex<HashMap<String, (String, Instant)>>,
    /// Songs being loaded now.
    loading: Mutex<Vec<String>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Library {
    pub fn new(data: &Path) -> Self {
        let dir = data.to_path_buf();
        let cache = dir.join("cache");
        let _ = std::fs::create_dir_all(&cache);
        let list = dir.join(LIST);
        if !list.exists() {
            let _ = std::fs::write(list, NEW_LIST);
        }
        Self { tools: Tools::new(&dir), dir, cache, wanted: Mutex::default(), failed: Mutex::default(), loading: Mutex::default() }
    }
    /// What the player is to know while songs can't load yet.
    pub fn note(&self) -> Option<String> {
        self.tools.note()
    }
    pub fn songs(&self) -> Vec<Song> {
        parse(&std::fs::read_to_string(self.dir.join(LIST)).unwrap_or_default())
    }
    /// Writes the list, keeping its notes. The old one stays if that fails.
    pub fn save(&self, songs: &[Song]) -> std::io::Result<()> {
        let list = self.dir.join(LIST);
        let old = std::fs::read_to_string(&list).unwrap_or_else(|_| NEW_LIST.into());
        let mut text: String = old.lines().filter(|l| l.starts_with('#')).map(|l| format!("{l}\n")).collect();
        for song in songs {
            let clean = |t: &str| t.replace(char::is_control, " ");
            text += &format!("{}\t{}\t{}\n", song.id, clean(&song.title), clean(&song.artist));
        }
        let part = list.with_extension("part");
        std::fs::write(&part, text)?;
        std::fs::rename(part, list)
    }
    /// Changes when the list is edited.
    pub fn list_changed(&self) -> Option<SystemTime> {
        std::fs::metadata(self.dir.join(LIST)).ok()?.modified().ok()
    }
    fn file(&self, id: &str) -> PathBuf {
        self.cache.join(format!("{id}.m4a"))
    }
    pub fn status(&self, id: &str) -> Status {
        let file = self.file(id);
        if file.is_file() {
            return Status::Ready(file);
        }
        match lock(&self.failed).get(id) {
            Some((why, at)) if at.elapsed() < RETRY => Status::Failed(why.clone()),
            _ => Status::Loading,
        }
    }
    /// Marks a song as just played, so it is among the last to be cleared away.
    pub fn played(&self, id: &str) {
        if let Ok(file) = File::options().append(true).open(self.file(id)) {
            let _ = file.set_modified(SystemTime::now());
        }
    }
    /// The file of `id` does not play: it goes, and the song counts as failed.
    pub fn damaged(&self, id: &str) {
        let _ = std::fs::remove_file(self.file(id));
        self.fail(id, "The file was damaged");
    }
    fn fail(&self, id: &str, why: &str) {
        lock(&self.failed).insert(id.into(), (why.into(), Instant::now()));
    }
    pub fn want(&self, ids: Vec<String>) {
        *lock(&self.wanted) = ids;
    }

    /// Loads the most urgent song missing, if any, and says which and how it went. Several
    /// threads may do so at once; one that is `reserved` waits for the very first song wanted.
    pub fn load_next(&self, reserved: bool, stop: &dyn Fn() -> bool) -> Option<(String, Result<(), String>)> {
        let missing = |id: &String| matches!(self.status(id), Status::Loading);
        let first = lock(&self.wanted).iter().find(|id| missing(id)).cloned()?;
        if let Err(why) = self.tools.ready(stop)? {
            for id in lock(&self.wanted).iter().filter(|id| missing(id)) {
                self.fail(id, &why);
            }
            return Some((first, Err(why)));
        }
        let id = {
            let wanted = lock(&self.wanted).clone();
            let mut loading = lock(&self.loading);
            let count = if reserved { 1 } else { wanted.len() };
            let id = wanted
                .into_iter()
                .take(count)
                .find(|id| !loading.contains(id) && missing(id))?;
            loading.push(id.clone());
            id
        };
        let mut result = self.load(&id, stop);
        if result.as_ref().is_err_and(|why| why == NO_REASON) && self.tools.update(stop) {
            result = self.load(&id, stop);
        }
        lock(&self.loading).retain(|l| *l != id);
        match &result {
            Ok(()) => {
                lock(&self.failed).remove(&id);
                self.clear_old(KEEP_BYTES);
            }
            Err(why) => self.fail(&id, why),
        }
        Some((id, result))
    }
    fn load(&self, id: &str, stop: &dyn Fn() -> bool) -> Result<(), String> {
        let (output, errors) = start(&command(&self.dir, &self.cache, id))?;
        let began = Instant::now();
        let cancelled = || stop() || began.elapsed() > TIMEOUT;
        // yt-dlp is told to be quiet: only its last words matter, and only if it failed. Both
        // end when it does.
        let said = words(errors, cancelled);
        drop(output);
        if self.file(id).is_file() {
            return Ok(());
        }
        Err(said.map_or("Took too long to load", |said| reason(&said)).to_string())
    }
    /// A song's cover, from disk or from YouTube. None if it can't be had now.
    pub fn load_cover(&self, id: &str, stop: &dyn Fn() -> bool) -> Option<Vec<u8>> {
        let file = self.dir.join("covers").join(format!("{id}.jpg"));
        if let Ok(bytes) = std::fs::read(&file) {
            return Some(bytes);
        }
        let bytes = self.fetch_cover(id, stop)?;
        let _ = std::fs::create_dir_all(file.parent()?);
        let part = file.with_extension("part");
        if std::fs::write(&part, &bytes).is_ok() {
            let _ = std::fs::rename(part, file);
        }
        Some(bytes)
    }
    /// A cover from YouTube, not kept on disk.
    pub fn fetch_cover(&self, id: &str, stop: &dyn Fn() -> bool) -> Option<Vec<u8>> {
        const LARGEST: usize = 1024 * 1024;
        let url = format!("https://i.ytimg.com/vi/{id}/mqdefault.jpg");
        let (output, _errors) = start(&curl(&url, LARGEST as u64, 8, &[])).ok()?;
        let mut bytes = vec![0; LARGEST];
        let n = read_all(output, &mut bytes, stop)?;
        bytes.truncate(n);
        // A JPEG, whole: anything else is tried again later.
        if !bytes.starts_with(&[0xff, 0xd8]) || !bytes.ends_with(&[0xff, 0xd9]) {
            return None;
        }
        Some(bytes)
    }
    /// Songs for some words, as YouTube Music's own song search ranks them.
    pub fn search(&self, words: &str, stop: &dyn Fn() -> bool) -> Result<Vec<Found>, String> {
        const LARGEST: usize = 4 * 1024 * 1024;
        let (output, errors) = start(&search_command(words))?;
        let began = Instant::now();
        let cancelled = || stop() || began.elapsed() > SEARCH_TIMEOUT;
        let mut text = vec![0; LARGEST];
        let n = read_all(output, &mut text, cancelled).ok_or("Took too long")?;
        if n == 0 {
            let n = read_all(errors, &mut text, cancelled).unwrap_or(0);
            return Err(reason(&String::from_utf8_lossy(&text[..n])).into());
        }
        found(&text[..n]).ok_or_else(|| "YouTube Music's answer can't be read".into())
    }
    /// Deletes the songs played longest ago until at most `keep` bytes are left. Wanted ones stay.
    fn clear_old(&self, keep: u64) {
        let wanted = lock(&self.wanted).clone();
        let Ok(entries) = std::fs::read_dir(&self.cache) else { return };
        let mut files: Vec<(SystemTime, u64, PathBuf)> = entries
            .flatten()
            .filter_map(|e| {
                let meta = e.metadata().ok().filter(|m| m.is_file())?;
                Some((meta.modified().ok()?, meta.len(), e.path()))
            })
            .collect();
        files.sort();
        let mut total: u64 = files.iter().map(|f| f.1).sum();
        for (_, size, path) in files {
            if total <= keep {
                break;
            }
            let song = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
            if path.extension().is_some_and(|e| e == "m4a")
                && !wanted.iter().any(|w| w == song)
                && std::fs::remove_file(&path).is_ok()
            {
                total -= size;
            }
        }
    }
}

/// The yt-dlp command for one song: its AAC audio, as YouTube has it, in one file. It is written
/// under another name until it is whole.
fn command(dir: &Path, cache: &Path, id: &str) -> Vec<String> {
    let bin = dir.join("bin");
    let mut argv: Vec<String> = vec![bin.join("yt-dlp").to_string_lossy().into_owned()];
    argv.extend(
        ["--no-config", "--quiet", "--no-warnings", "--no-progress", "--no-playlist", "--no-mtime", "--fixup", "never",
         "--socket-timeout", "15", "--retries", "3", "--max-filesize", "100M", "-f", "140/bestaudio[ext=m4a]"]
            .map(String::from),
    );
    argv.extend(["--js-runtimes".into(), format!("deno:{}", bin.join("deno").display())]);
    argv.extend(["--cache-dir".into(), dir.join("yt-dlp-cache").to_string_lossy().into_owned()]);
    argv.extend(["--paths".into(), cache.to_string_lossy().into_owned(), "-o".into(), "%(id)s.%(ext)s".into()]);
    argv.extend(["--".into(), format!("https://www.youtube.com/watch?v={id}")]);
    argv
}

/// The longest a search may take, and the longest song it offers, in seconds.
const SEARCH_TIMEOUT: Duration = Duration::from_secs(20);
const LONGEST: u32 = 30 * 60;
/// A song found on YouTube Music.
#[derive(Clone, PartialEq, Debug)]
pub struct Found {
    pub song: Song,
    pub seconds: u32,
}
/// The request YouTube Music's own page makes for its "Songs" filter (`params`). It is not a
/// published interface: if YouTube changes it, `found` says the answer can't be read.
fn search_command(words: &str) -> Vec<String> {
    let body = serde_json::json!({
        "context": {"client": {"clientName": "WEB_REMIX", "clientVersion": "1.20261201.01.00", "hl": "en"}},
        "query": words,
        "params": "EgWKAQIIAWoKEAkQBRAKEAMQBA==",
    });
    // --data-raw: words that begin with @ are not a file.
    curl("https://music.youtube.com/youtubei/v1/search?prettyPrint=false", 4 * 1024 * 1024, 15, &[
        "--compressed", "--header", "Content-Type: application/json", "--header", "Origin: https://music.youtube.com",
        "--data-raw", &body.to_string(),
    ])
}
/// The songs in YouTube Music's answer; `None` if it isn't one.
fn found(answer: &[u8]) -> Option<Vec<Found>> {
    use serde_json::Value;
    fn rows<'a>(value: &'a Value, out: &mut Vec<&'a Value>) {
        match value {
            Value::Object(map) => {
                for (key, value) in map {
                    if key == "musicResponsiveListItemRenderer" { out.push(value) } else { rows(value, out) }
                }
            }
            Value::Array(all) => all.iter().for_each(|v| rows(v, out)),
            _ => {}
        }
    }
    let answer: Value = serde_json::from_slice(answer).ok()?;
    let contents = answer.get("contents")?;
    let mut all = Vec::new();
    rows(contents, &mut all);
    let mut out: Vec<Found> = Vec::new();
    for row in &all {
        // Title; then artists, album and length with dots between them.
        let column = |i: usize| -> String {
            let runs = &row["flexColumns"][i]["musicResponsiveListItemFlexColumnRenderer"]["text"]["runs"];
            runs.as_array().into_iter().flatten().filter_map(|r| r["text"].as_str()).collect()
        };
        let id = row["playlistItemData"]["videoId"].as_str().unwrap_or_default();
        let (title, about) = (column(0), column(1));
        let mut about = about.split(" \u{2022} ");
        let artist = about.next().unwrap_or_default().trim().to_string();
        let Some(seconds) = about.last().and_then(seconds).filter(|s| (1..=LONGEST).contains(s)) else { continue };
        if valid_id(id) && !title.trim().is_empty() && !out.iter().any(|f| f.song.id == id) {
            out.push(Found { song: Song { id: id.into(), title: title.trim().into(), artist }, seconds });
        }
    }
    // Rows, but none understood: their form has changed.
    if out.is_empty() && !all.is_empty() {
        return None;
    }
    out.truncate(12);
    Some(out)
}
/// "3:22" or "1:02:03" in seconds.
fn seconds(length: &str) -> Option<u32> {
    let parts: Vec<u32> = length.trim().split(':').map(|p| p.parse().ok()).collect::<Option<_>>()?;
    match parts[..] {
        [m, s] => m.checked_mul(60)?.checked_add(s),
        [h, m, s] => h.checked_mul(3600)?.checked_add(m.checked_mul(60)?)?.checked_add(s),
        _ => None,
    }
}

/// What to tell the player about yt-dlp's `errors`.
pub const NO_REASON: &str = "YouTube didn't send it";
pub fn reason(errors: &str) -> &'static str {
    let has = |words: &[&str]| words.iter().any(|w| errors.contains(w));
    if has(&["not a bot"]) {
        "YouTube blocked it. Is the VPN on?"
    } else if has(&["name resolution", "Name or service not known", "Could not resolve", "Failed to connect", "Could not connect", "Network is unreachable", "timed out"]) {
        "No internet connection"
    } else if has(&["confirm your age", "Private video", "unavailable", "not available", "copyright"]) {
        "Not available on YouTube"
    } else {
        NO_REASON
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("my-music-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
    /// A stand-in for yt-dlp: `script` runs with $id and $cache set.
    pub(crate) fn fake(dir: &Path, script: &str) {
        use std::os::unix::fs::PermissionsExt;
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("deno"), "").unwrap();
        let text = format!("#!/bin/sh\nfor last; do :; done\nid=${{last#*v=}}\ncache='{}'\n{script}\n", dir.join("cache").display());
        std::fs::write(bin.join("yt-dlp"), text).unwrap();
        std::fs::set_permissions(bin.join("yt-dlp"), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    const A: &str = "aaaaaaaaaaa";
    const B: &str = "bbbbbbbbbbb";

    #[test]
    fn an_answer_is_read_and_a_strange_one_refused() {
        let row = |id: &str, title: &str, about: &[&str]| {
            let column = |texts: &[&str]| {
                let runs: Vec<_> = texts.iter().map(|t| serde_json::json!({"text": t})).collect();
                serde_json::json!({"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": runs}}})
            };
            serde_json::json!({"musicResponsiveListItemRenderer":
                {"playlistItemData": {"videoId": id}, "flexColumns": [column(&[title]), column(about)]}})
        };
        let read = |rows: Vec<serde_json::Value>| {
            found(serde_json::json!({"contents": {"deep": [{"contents": rows}]}}).to_string().as_bytes())
        };
        let dot = " \u{2022} ";
        let songs = read(vec![
            row(A, "Tarot", &["Bad Bunny", " & ", "Jhay Cortez", dot, "Un Verano Sin Ti", dot, "3:58"]),
            row(A, "Again", &["X", dot, "Y", dot, "1:00"]),
            row(B, "A whole day", &["X", dot, "Y", dot, "24:00:00"]),
            row("../etc", "Bad id", &["X", dot, "1:00"]),
            row("ccccccccccc", "No length", &["X", dot, "Y"]),
        ]).unwrap();
        assert_eq!(songs, [Found {
            song: Song { id: A.into(), title: "Tarot".into(), artist: "Bad Bunny & Jhay Cortez".into() },
            seconds: 238,
        }]);
        assert_eq!(read(vec![]), Some(vec![]), "nothing found");
        assert_eq!(read(vec![row(A, "New form", &["X"])]), None);
        assert_eq!(found(b"{}"), None);
        assert_eq!(found(b"<html>"), None);
        assert_eq!(seconds("99999999:99"), None);
    }

    #[test]
    fn the_words_stay_words() {
        let words = "@/etc/passwd \"},\"params\":\"x \\ --url é";
        let argv = search_command(words);
        let at = argv.iter().position(|a| a == "--data-raw").unwrap();
        let body: serde_json::Value = serde_json::from_str(&argv[at + 1]).unwrap();
        assert_eq!(body["query"], words);
        assert_eq!(body["params"], "EgWKAQIIAWoKEAkQBRAKEAMQBA==");
    }

    #[test]
    #[ignore = "uses the network"]
    fn a_real_search() {
        let dir = temp("search");
        let library = Library::new(&dir);
        for (words, title, artist) in [
            ("daft punk one more time", "One More Time", "Daft Punk"),
            ("Bad Bunny DtMF", "DtMF", "Bad Bunny"),
            ("beyoncé \"halo\"", "Halo", "Beyonc\u{e9}"),
        ] {
            let began = Instant::now();
            let songs = library.search(words, &|| false).unwrap();
            eprintln!("{} songs in {:?}", songs.len(), began.elapsed());
            for f in &songs {
                eprintln!("{} | {} | {} | {}", f.song.id, f.song.title, f.song.artist, f.seconds);
            }
            assert!(songs.iter().any(|f| f.song.title == title && f.song.artist == artist));
            assert!(library.fetch_cover(&songs[0].song.id, &|| false).is_some());
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_list_is_saved_with_its_notes() {
        let dir = temp("save");
        let library = Library::new(&dir);
        assert!(library.songs().is_empty(), "it starts empty");
        let mut songs = parse(&[A, B, "ccccccccccc", "ddddddddddd"].map(|id| format!("{id}\tOne\tTwo\n")).concat());
        songs.swap(0, 3);
        songs.remove(1);
        songs[0].title = "Tab\there".into();
        library.save(&songs).unwrap();
        let text = std::fs::read_to_string(dir.join(LIST)).unwrap();
        assert!(text.starts_with("# My Music."));
        songs[0].title = "Tab here".into();
        assert_eq!(library.songs(), songs);
        library.save(&[]).unwrap();
        assert!(library.songs().is_empty() && Library::new(&dir).songs().is_empty(), "an empty list stays empty");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_list_is_read_carefully() {
        let songs = parse("# note\naaaaaaaaaaa\tOne\tTwo\r\nbbbbbbbbbbb\naaaaaaaaaaa\tAgain\n../../../etc\tx\n--exec=evil\tx\n\n");
        assert_eq!(songs.len(), 2);
        assert_eq!((songs[0].title.as_str(), songs[0].artist.as_str()), ("One", "Two"));
        assert_eq!(songs[1].title, B);
    }

    #[test]
    fn missing_songs_load_in_order_and_failures_wait() {
        let dir = temp("load");
        let lib = Library::new(&dir);
        fake(&dir, &format!("[ $id = {A} ] && {{ echo 'ERROR: Sign in to confirm you’re not a bot.' >&2; exit 1; }}\necho x > \"$cache/$id.m4a\""));
        lib.want(vec![A.into(), B.into()]);
        let never = || false;
        assert_eq!(lib.load_next(false, &never), Some((A.into(), Err("YouTube blocked it. Is the VPN on?".into()))));
        assert!(matches!(lib.status(A), Status::Failed(_)));
        assert_eq!(lib.load_next(false, &never), Some((B.into(), Ok(()))));
        assert!(matches!(lib.status(B), Status::Ready(_)));
        assert_eq!(lib.load_next(false, &never), None, "a failure is not retried at once");
        lib.damaged(B);
        assert!(matches!(lib.status(B), Status::Failed(_)));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn songs_load_side_by_side_and_one_loader_waits_for_the_first() {
        let dir = temp("side");
        let lib = Library::new(&dir);
        fake(&dir, "sleep 0.3; echo x > \"$cache/$id.m4a\"");
        lib.want(vec![A.into(), B.into()]);
        let load = |reserved| lib.load_next(reserved, &|| false).map(|l| l.0);
        std::thread::scope(|s| {
            let first = s.spawn(|| load(false));
            std::thread::sleep(Duration::from_millis(100));
            assert_eq!(load(true), None, "A is being loaded, and B is not the first");
            assert_eq!(load(false).as_deref(), Some(B));
            assert_eq!(first.join().unwrap().as_deref(), Some(A));
        });
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_broken_tool_and_a_stopped_load_are_reported() {
        let dir = temp("stop");
        let lib = Library::new(&dir);
        fake(&dir, "exec sleep 5");
        std::fs::set_permissions(dir.join("bin/yt-dlp"), std::os::unix::fs::PermissionsExt::from_mode(0o644)).unwrap();
        lib.want(vec![A.into()]);
        assert!(lib.load_next(false, &|| false).unwrap().1.unwrap_err().starts_with("Couldn't start yt-dlp"));
        fake(&dir, "exec sleep 5");
        lib.want(vec![B.into()]);
        let began = Instant::now();
        assert!(lib.load_next(false, &|| began.elapsed() > Duration::from_millis(100)).unwrap().1.is_err());
        assert!(began.elapsed() < Duration::from_secs(2), "the game does not wait for a load when it closes");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn old_songs_make_room_but_wanted_ones_stay() {
        let dir = temp("room");
        let lib = Library::new(&dir);
        for (i, id) in [A, B, "ccccccccccc"].iter().enumerate() {
            std::fs::write(lib.file(id), [0; 100]).unwrap();
            let at = SystemTime::now() - Duration::from_secs(1000 - i as u64 * 100);
            File::options().append(true).open(lib.file(id)).unwrap().set_modified(at).unwrap();
        }
        lib.want(vec![A.into()]);
        lib.clear_old(200);
        assert!(lib.file(A).exists() && !lib.file(B).exists() && lib.file("ccccccccccc").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Needs the internet and the tools: MY_MUSIC_BIN=<folder> cargo test -- --ignored
    #[test]
    #[ignore = "loads a real song"]
    fn a_real_song_loads_and_decodes() {
        let dir = temp("real");
        let lib = Library::new(&dir);
        std::os::unix::fs::symlink(std::env::var("MY_MUSIC_BIN").unwrap(), dir.join("bin")).unwrap();
        // One of the first songs, and one as the phone's search gives it.
        let found = lib.search("Bad Bunny DtMF", &|| false).unwrap().remove(0);
        for (id, length) in [("PvM79DJ2PmM", 216), (&found.song.id, found.seconds)] {
            lib.want(vec![id.into()]);
            assert_eq!(lib.load_next(false, &|| false).unwrap().1, Ok(()));
            let mut decoder = crate::decode::Decoder::open(&lib.file(id)).unwrap();
            let (mut frames, mut peak, mut out) = (0, 0f32, Vec::new());
            while decoder.read(&mut out) {
                frames += out.len() / 2;
                peak = out.iter().fold(peak, |p, v| p.max(v.abs()));
                out.clear();
            }
            let seconds = frames as f64 / f64::from(decoder.rate);
            println!("{id}: decoded {seconds:.0} s of {length} at {} Hz, peak {peak:.2}", decoder.rate);
            assert!((seconds - f64::from(length)).abs() < 5. && peak > 0.3);
            let cover = lib.load_cover(id, &|| false).unwrap();
            println!("cover of {} bytes", cover.len());
            assert_eq!(std::fs::read(dir.join(format!("covers/{id}.jpg"))).unwrap(), cover);
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
