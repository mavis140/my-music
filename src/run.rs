// SPDX-License-Identifier: GPL-3.0-or-later
//! Programs with the network. PengVIn keeps the title itself off it, so what this mod loads comes
//! through programs that PengVIn's helper starts (`network = true` in mod.toml).
use std::{ffi::c_int, fs::File, io::Read, os::fd::AsRawFd};

/// How often a program being waited on is asked whether it is still wanted.
const POLL_MS: c_int = 100;

#[repr(C)]
struct PollFd {
    fd: c_int,
    events: i16,
    revents: i16,
}
const POLLIN: i16 = 1;
unsafe extern "C" {
    fn poll(fds: *mut PollFd, count: std::ffi::c_ulong, timeout: c_int) -> c_int;
}

/// A curl command: https only, whatever it is sent on to, and bounded in time and size.
pub fn curl(url: &str, most: u64, seconds: u32, more: &[&str]) -> Vec<String> {
    let (most, seconds) = (most.to_string(), seconds.to_string());
    let mut argv = vec![
        "curl", "--disable", "--silent", "--show-error", "--fail", "--globoff", "--proto", "=https", "--proto-redir",
        "=https", "--connect-timeout", "15", "--max-time", &seconds, "--max-filesize", &most,
    ];
    argv.extend(more);
    argv.extend(["--url", url]);
    argv.into_iter().map(String::from).collect()
}

/// Starts a program with the network; its output and errors, or why not.
pub fn start(argv: &[String]) -> Result<(File, File), String> {
    let name = argv[0].rsplit('/').next().unwrap_or_default();
    launch(argv).map_err(|e| match e.raw_os_error() {
        Some(2) => format!("{name} is missing"),
        _ => format!("Couldn't start {name} ({e})"),
    })
}
#[cfg(not(test))]
fn launch(argv: &[String]) -> std::io::Result<(File, File)> {
    let host = crate::host().ok_or(std::io::ErrorKind::NotConnected)?;
    let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
    host.programs().start(&argv, None, 0, true).map(|s| (s.output, s.errors))
}
/// The tests have no PengVIn around them.
#[cfg(test)]
fn launch(argv: &[String]) -> std::io::Result<(File, File)> {
    use std::{os::fd::OwnedFd, process::{Command, Stdio}};
    let mut child = Command::new(&argv[0])
        .args(&argv[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let files = (
        File::from(OwnedFd::from(child.stdout.take().unwrap())),
        File::from(OwnedFd::from(child.stderr.take().unwrap())),
    );
    std::thread::spawn(move || child.wait());
    Ok(files)
}

/// Reads `output` to its end into `out`; `None` if it holds more than `out`, or once `cancelled`
/// says so. Returning drops the pipe, which ends a program still writing to it.
pub fn read_all(mut output: File, out: &mut [u8], cancelled: impl Fn() -> bool) -> Option<usize> {
    let mut n = 0;
    loop {
        if cancelled() {
            return None;
        }
        let mut wait = PollFd { fd: output.as_raw_fd(), events: POLLIN, revents: 0 };
        // SAFETY: one valid descriptor, borrowed for the call.
        match unsafe { poll(&mut wait, 1, POLL_MS) } {
            0 => continue,
            r if r < 0 => {
                if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return None;
            }
            // Data, the end, or an error: a read below says which, without waiting.
            _ => {}
        }
        if n == out.len() {
            // One more byte is too much.
            return matches!(output.read(&mut [0u8; 1]), Ok(0)).then_some(n);
        }
        match output.read(&mut out[n..]) {
            Ok(0) => return Some(n),
            Ok(read) => n += read,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
}
/// The end of what a program says, or `None` if it was cancelled.
pub fn words(errors: File, cancelled: impl Fn() -> bool) -> Option<String> {
    let mut text = vec![0; 64 * 1024];
    let n = read_all(errors, &mut text, cancelled)?;
    Some(String::from_utf8_lossy(&text[..n]).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curl_is_bounded_and_takes_an_address_as_nothing_else() {
        let c = curl("https://i.ytimg.com/vi/[1-9]/x.jpg", 4096, 8, &["--location"]);
        let at = |flag: &str| c.iter().position(|a| a == flag).map(|i| c[i + 1].as_str());
        assert_eq!(c[..2], ["curl", "--disable"], "--disable only counts first");
        assert_eq!((at("--proto"), at("--proto-redir")), (Some("=https"), Some("=https")));
        assert_eq!((at("--max-filesize"), at("--max-time")), (Some("4096"), Some("8")));
        assert_eq!(at("--url"), Some("https://i.ytimg.com/vi/[1-9]/x.jpg"));
        assert!(c.iter().any(|a| a == "--globoff"));
    }
    /// A pipe holding `bytes`, its writing end kept open by the caller when `keep` is set.
    fn pipe(bytes: &[u8], keep: bool) -> (File, Option<std::io::PipeWriter>) {
        use std::io::Write;
        let (reader, mut writer) = std::io::pipe().unwrap();
        writer.write_all(bytes).unwrap();
        (File::from(std::os::fd::OwnedFd::from(reader)), keep.then_some(writer))
    }
    #[test]
    fn output_is_read_whole_and_refused_when_too_large() {
        let mut out = [0u8; 4];
        assert_eq!(read_all(pipe(b"abc", false).0, &mut out, || false), Some(3));
        assert_eq!(&out[..3], b"abc");
        assert_eq!(read_all(pipe(b"abcd", false).0, &mut out, || false), Some(4));
        assert_eq!(read_all(pipe(b"abcde", false).0, &mut out, || false), None);
    }
    #[test]
    fn a_stalled_program_is_given_up_soon_after_it_is_cancelled() {
        let (output, _writer) = pipe(b"ab", true);
        let began = std::time::Instant::now();
        let cancel_at = began + std::time::Duration::from_millis(150);
        assert_eq!(read_all(output, &mut [0u8; 16], || std::time::Instant::now() >= cancel_at), None);
        assert!(began.elapsed() < std::time::Duration::from_millis(500), "{:?}", began.elapsed());
    }
}
