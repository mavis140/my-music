// SPDX-License-Identifier: GPL-3.0-or-later
//! yt-dlp and Deno, which load songs from YouTube. The mod fetches them itself the first time a
//! song is wanted: these exact releases from their own GitHub pages, and only if their SHA-256 is
//! the one here. YouTube often breaks older versions of yt-dlp, so when a song won't load for no
//! other reason, yt-dlp updates itself, at most once a day.
use crate::run::{curl, start, words};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant, SystemTime},
};

pub struct Tool {
    name: &'static str,
    url: &'static str,
    /// Of the file as it is fetched.
    size: u64,
    sha256: &'static str,
    /// The size of the program in it, when it is a zip of just that.
    zipped: Option<u64>,
}
const TOOLS: [Tool; 2] = [
    Tool {
        name: "yt-dlp",
        url: "https://github.com/yt-dlp/yt-dlp/releases/download/2026.12.12/yt-dlp_linux",
        size: 41_443_808,
        sha256: "57fb976d662123be366065e364f0f4a8924007c2988c7b1ca3b309201333cc7a",
        zipped: None,
    },
    Tool {
        name: "deno",
        url: "https://github.com/denoland/deno/releases/download/v2.9.10/deno-x86_64-unknown-linux-gnu.zip",
        size: 43_006_120,
        sha256: "8ce63c0f2940d01c56d01c24669876398f2308ace98791f0648e882e09cb2b63",
        zipped: Some(99_100_152),
    },
];
/// The longest one download may take, in seconds.
const TIMEOUT: u32 = 30 * 60;
const UPDATE_EVERY: Duration = Duration::from_secs(24 * 60 * 60);
const UPDATE_TIMEOUT: Duration = Duration::from_secs(5 * 60);

pub struct Tools {
    pub bin: PathBuf,
    /// Held by whoever is fetching or updating.
    busy: Mutex<()>,
    /// What to tell the player meanwhile.
    note: Mutex<Option<String>>,
}
type Stop<'a> = &'a dyn Fn() -> bool;

impl Tools {
    pub fn new(dir: &Path) -> Self {
        Self { bin: dir.join("bin"), busy: Mutex::default(), note: Mutex::default() }
    }
    /// How far the first set-up is.
    pub fn note(&self) -> Option<String> {
        self.note.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    fn say(&self, note: Option<String>) {
        *self.note.lock().unwrap_or_else(|e| e.into_inner()) = note;
    }
    fn has(&self, tool: &Tool) -> bool {
        self.bin.join(tool.name).is_file()
    }
    /// Fetches what is missing. `None` while another thread is at it.
    pub fn ready(&self, stop: Stop) -> Option<Result<(), String>> {
        self.ready_with(&TOOLS, stop, &fetch)
    }
    fn ready_with(&self, tools: &[Tool], stop: Stop, get: &dyn Fn(&Tool, &Path, Stop) -> Result<(), String>) -> Option<Result<(), String>> {
        if tools.iter().all(|t| self.has(t)) {
            return Some(Ok(()));
        }
        let _busy = self.busy.try_lock().ok()?;
        let all: u64 = tools.iter().map(|t| t.size).sum();
        let mut done = 0;
        let mut result = Ok(());
        for tool in tools {
            if !self.has(tool) {
                let part = self.bin.join(format!("{}.part", tool.name));
                let progress = || {
                    let here = std::fs::metadata(&part).map_or(0, |m| m.len()).min(tool.size);
                    self.say(Some(format!("Setting up, first time only: {}%", (done + here) * 100 / all)));
                    stop()
                };
                result = std::fs::create_dir_all(&self.bin)
                    .map_err(|e| format!("Couldn't save {}: {e}", tool.name))
                    .and_then(|()| get(tool, &part, &progress))
                    .and_then(|()| self.install(tool, &part));
                let _ = std::fs::remove_file(&part);
                if result.is_err() {
                    break;
                }
                crate::log(&format!("{} is set up", tool.name));
            }
            done += tool.size;
        }
        self.say(None);
        Some(result)
    }
    /// Checks a fetched file and puts its program in place, whole or not at all.
    fn install(&self, tool: &Tool, part: &Path) -> Result<(), String> {
        let failed = |e: std::io::Error| format!("Couldn't save {}: {e}", tool.name);
        let digest: String =
            Sha256::digest(std::fs::read(part).map_err(failed)?).iter().map(|b| format!("{b:02x}")).collect();
        if digest != tool.sha256 {
            return Err(format!("The download of {} was damaged", tool.name));
        }
        let new = self.bin.join(format!("{}.new", tool.name));
        let done = (|| {
            use std::os::unix::fs::PermissionsExt;
            match tool.zipped {
                Some(size) => unzip(part, &new, size)?,
                None => std::fs::rename(part, &new)?,
            }
            std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755))?;
            std::fs::rename(&new, self.bin.join(tool.name))
        })();
        let _ = std::fs::remove_file(&new);
        done.map_err(failed)
    }
    /// Lets yt-dlp update itself, if it hasn't tried for a day. True if it is another one now.
    pub fn update(&self, stop: Stop) -> bool {
        let Ok(_busy) = self.busy.try_lock() else { return false };
        let (tool, tried) = (self.bin.join("yt-dlp"), self.bin.join("yt-dlp.update-tried"));
        let changed = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
        if changed(&tried).is_some_and(|at| at.elapsed().is_ok_and(|t| t < UPDATE_EVERY)) {
            return false;
        }
        let _ = File::create(&tried).and_then(|f| f.set_modified(SystemTime::now()));
        let before = changed(&tool);
        let began = Instant::now();
        let argv = [&tool.to_string_lossy(), "--no-config", "--no-progress", "--update"].map(String::from);
        let said = start(&argv).map(|(_output, errors)| {
            words(errors, || stop() || began.elapsed() > UPDATE_TIMEOUT).unwrap_or_default()
        });
        let new = changed(&tool) != before;
        crate::log(&match said {
            _ if new => "yt-dlp has updated itself".to_string(),
            Ok(said) if said.trim().is_empty() => "there is no newer yt-dlp".into(),
            Ok(why) | Err(why) => format!("yt-dlp couldn't update: {}", why.trim()),
        });
        new
    }
}

/// Fetches a tool's file with curl.
fn fetch(tool: &Tool, part: &Path, stop: Stop) -> Result<(), String> {
    let part_name = part.to_string_lossy();
    // GitHub sends its downloads on to another address.
    let argv = curl(tool.url, tool.size, TIMEOUT, &[
        "--location", "--max-redirs", "5", "--retry", "2", "--speed-limit", "1000", "--speed-time", "30", "--output", &part_name,
    ]);
    let (output, errors) = start(&argv)?;
    let Some(said) = words(errors, stop) else {
        // curl writes to its file, not to the pipe: what it still writes there is of no use, and it
        // ends by itself.
        return Err("Stopped".into());
    };
    drop(output);
    if std::fs::metadata(part).is_ok_and(|m| m.len() == tool.size) {
        return Ok(());
    }
    crate::log(&format!("{} could not be fetched: {}", tool.name, said.trim()));
    Err(match crate::library::reason(&said) {
        crate::library::NO_REASON => format!("Couldn't download {}", tool.name),
        why => why.into(),
    })
}

/// Unpacks the only file of a zip, `size` bytes long.
fn unzip(zip: &Path, to: &Path, size: u64) -> std::io::Result<()> {
    let bad = || std::io::Error::new(std::io::ErrorKind::InvalidData, "not the expected zip");
    let mut file = File::open(zip)?;
    let mut head = [0u8; 30];
    file.read_exact(&mut head)?;
    let u16_at = |i: usize| u16::from_le_bytes([head[i], head[i + 1]]);
    // A local file header, and the file deflated.
    if head[..4] != *b"PK\x03\x04" || u16_at(8) != 8 {
        return Err(bad());
    }
    let skip = u64::from(u16_at(26)) + u64::from(u16_at(28));
    std::io::copy(&mut (&mut file).take(skip), &mut std::io::sink())?;
    let mut out = File::create(to)?;
    let mut data = flate2::read::DeflateDecoder::new(file).take(size + 1);
    if std::io::copy(&mut data, &mut out)? != size {
        return Err(bad());
    }
    out.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::tests::temp;
    use std::cell::Cell;

    /// "hello" in a zip.
    fn zip() -> Vec<u8> {
        let mut deflated = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        deflated.write_all(b"hello").unwrap();
        let mut zip = b"PK\x03\x04\x14\0\0\0\x08\0".to_vec();
        zip.extend([0; 16]);
        zip.extend([4, 0, 2, 0]);
        zip.extend(b"denoxx");
        zip.extend(deflated.finish().unwrap());
        zip.extend(b"PK\x01\x02 the rest");
        zip
    }
    fn sum(bytes: &[u8]) -> &'static str {
        Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect::<String>().leak()
    }

    #[test]
    fn tools_are_checked_unpacked_and_fetched_once() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp("tools");
        let zip = zip();
        let tool = |name, bytes: &[u8], zipped| Tool { name, url: "", size: bytes.len() as u64, sha256: sum(bytes), zipped };
        let all = [tool("one", b"program", None), tool("two", &zip, Some(5))];
        let tools = Tools::new(&dir);
        let fetched = Cell::new(0);
        let get = |t: &Tool, part: &Path, tick: Stop| {
            fetched.set(fetched.get() + 1);
            std::fs::write(part, if t.name == "one" { b"program".as_slice() } else { &zip }).unwrap();
            assert!(!tick());
            let note = tools.note().unwrap();
            assert!(note.starts_with("Setting up, first time only: "), "{note}");
            assert_eq!(note.ends_with(" 100%"), t.name == "two");
            Ok(())
        };
        assert_eq!(tools.ready_with(&all, &|| false, &get), Some(Ok(())));
        assert_eq!(std::fs::read(tools.bin.join("one")).unwrap(), b"program");
        assert_eq!(std::fs::read(tools.bin.join("two")).unwrap(), b"hello");
        assert_eq!(std::fs::metadata(tools.bin.join("two")).unwrap().permissions().mode() & 0o777, 0o755);
        assert_eq!(std::fs::read_dir(&tools.bin).unwrap().count(), 2, "nothing left over");
        assert_eq!(tools.ready_with(&all, &|| false, &get), Some(Ok(())));
        assert_eq!((fetched.get(), tools.note()), (2, None));
        let _ = std::fs::remove_dir_all(dir);
    }
    #[test]
    fn a_wrong_file_is_never_put_in_place() {
        let dir = temp("wrong");
        let tools = Tools::new(&dir);
        let zip = zip();
        let tool = |sha256, zipped| [Tool { name: "deno", url: "", size: 9, sha256, zipped }];
        let get = |_: &Tool, part: &Path, _: Stop| {
            std::fs::write(part, &zip).unwrap();
            Ok(())
        };
        let damaged = Some(Err("The download of deno was damaged".into()));
        assert_eq!(tools.ready_with(&tool(sum(b"other"), None), &|| false, &get), damaged);
        for size in [4, 6] {
            assert!(tools.ready_with(&tool(sum(&zip), Some(size)), &|| false, &get).unwrap().is_err());
        }
        let refused = |_: &Tool, _: &Path, _: Stop| Err("No internet connection".to_string());
        assert_eq!(tools.ready_with(&tool("", None), &|| false, &refused), Some(Err("No internet connection".into())));
        assert_eq!(std::fs::read_dir(&tools.bin).unwrap().count(), 0);
        let _busy = tools.busy.lock().unwrap();
        assert_eq!(tools.ready_with(&tool("", None), &|| false, &get), None, "another thread is at it");
        let _ = std::fs::remove_dir_all(dir);
    }
    #[test]
    fn an_update_is_tried_once_a_day() {
        let dir = temp("update");
        let tools = Tools::new(&dir);
        crate::library::tests::fake(&dir, "echo x >> \"$0.count\"; [ -e \"$0.none\" ] && exit; sleep 0.02; cp \"$0\" \"$0.2\"; mv \"$0.2\" \"$0\"");
        assert!(tools.update(&|| false));
        assert!(!tools.update(&|| false));
        let count = || std::fs::read_to_string(tools.bin.join("yt-dlp.count")).unwrap().len() / 2;
        assert_eq!(count(), 1);
        let old = SystemTime::now() - UPDATE_EVERY;
        File::options().append(true).open(tools.bin.join("yt-dlp.update-tried")).unwrap().set_modified(old).unwrap();
        std::fs::write(tools.bin.join("yt-dlp.none"), "").unwrap();
        assert!(!tools.update(&|| false), "nothing newer");
        assert_eq!(count(), 2);
        let _ = std::fs::remove_dir_all(dir);
    }
    /// The real thing: about 84 MB.
    #[test]
    #[ignore = "downloads the tools"]
    fn the_real_tools_are_fetched_and_run() {
        let dir = temp("real-tools");
        let tools = Tools::new(&dir);
        let began = Instant::now();
        std::thread::scope(|s| {
            let ready = s.spawn(|| tools.ready(&|| false));
            while !ready.is_finished() {
                if let Some(note) = tools.note() {
                    println!("{:.1} s {note}", began.elapsed().as_secs_f32());
                }
                std::thread::sleep(Duration::from_millis(500));
            }
            assert_eq!(ready.join().unwrap(), Some(Ok(())));
        });
        for tool in ["yt-dlp", "deno"] {
            let out = std::process::Command::new(tools.bin.join(tool)).arg("--version").output().unwrap();
            println!("{tool}: {}", String::from_utf8_lossy(&out.stdout).lines().next().unwrap());
            assert!(out.status.success());
        }
        println!("newer yt-dlp: {}", tools.update(&|| false));
        let _ = std::fs::remove_dir_all(dir);
    }
}
