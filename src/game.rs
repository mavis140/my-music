// SPDX-License-Identifier: GPL-3.0-or-later
//! What this mod reads from the title, and asks of it. Contracts for build 1.0.2.1, from Spotify
//! Radio's native port by way of Nubston Radio Manager (see NOTICE).
use pengvin_mod::{Host, hooks::{MemoryApi, NativesApi}};

/// The build this mod knows.
const TIMESTAMP: u32 = 1794606036;
const IMAGE_SIZE: u32 = 0x0b06d000;

/// The title's memory and functions. Every read is guarded: an address that isn't there is `None`.
#[derive(Clone, Copy)]
pub struct Services {
    pub base: usize,
    pub image_size: u32,
    pub read: unsafe extern "C" fn(usize, *mut u8, usize) -> bool,
    pub call_win64: unsafe extern "C" fn(usize, *const u64, usize, *mut u64, *mut u32) -> bool,
    pub invoke: unsafe extern "C" fn(u64, *const u64, usize, *mut u64, usize) -> bool,
}
impl Services {
    pub fn new(host: Host) -> Option<Self> {
        let (memory, natives): (&MemoryApi, &NativesApi) = (&host.raw().memory, &host.raw().natives);
        let s = Self {
            base: host.title_base(),
            image_size: host.title_image_size(),
            read: memory.read,
            call_win64: memory.call_win64,
            invoke: natives.invoke,
        };
        (s.base != 0 && host.title_timestamp() == TIMESTAMP && s.image_size == IMAGE_SIZE && s.known()).then_some(s)
    }
    /// Whether every function and field this mod relies on is as expected.
    pub fn known(&self) -> bool {
        SIGNATURES.iter().all(|(at, code)| self.matches(*at, code))
    }
    pub fn bytes(&self, address: usize, out: &mut [u8]) -> Option<()> {
        // SAFETY: a guarded read into a buffer of that length.
        unsafe { (self.read)(address, out.as_mut_ptr(), out.len()) }.then_some(())
    }
    pub fn u8(&self, a: usize) -> Option<u8> {
        let mut b = [0; 1];
        self.bytes(a, &mut b)?;
        Some(b[0])
    }
    pub fn u16(&self, a: usize) -> Option<u16> {
        let mut b = [0; 2];
        self.bytes(a, &mut b)?;
        Some(u16::from_le_bytes(b))
    }
    pub fn u32(&self, a: usize) -> Option<u32> {
        let mut b = [0; 4];
        self.bytes(a, &mut b)?;
        Some(u32::from_le_bytes(b))
    }
    pub fn u64(&self, a: usize) -> Option<u64> {
        let mut b = [0; 8];
        self.bytes(a, &mut b)?;
        Some(u64::from_le_bytes(b))
    }
    pub fn ptr(&self, a: usize) -> Option<usize> {
        self.u64(a).map(|v| v as usize).filter(|v| *v != 0)
    }
    pub fn matches(&self, rva: usize, expected: &[u8]) -> bool {
        if rva.checked_add(expected.len()).is_none_or(|end| end > self.image_size as usize) {
            return false;
        }
        let mut actual = vec![0; expected.len()];
        self.bytes(self.base + rva, &mut actual).is_some() && actual == expected
    }
    pub fn call(&self, rva: usize, args: &[u64]) -> Option<u64> {
        let (mut result, mut signal) = (0, 0);
        // SAFETY: a function whose code was checked, with its own arguments; the host catches faults.
        unsafe { (self.call_win64)(self.base + rva, args.as_ptr(), args.len(), &mut result, &mut signal) }
            .then_some(result)
    }
    /// Calls a script function. Only on the script thread.
    pub fn native(&self, hash: u64, args: &[u64]) -> Option<[u64; 4]> {
        let mut result = [0; 4];
        // SAFETY: the arguments are the function's own; `result` is as long as said.
        unsafe { (self.invoke)(hash, args.as_ptr(), args.len(), result.as_mut_ptr(), 4) }.then_some(result)
    }
    /// The title's lock on its radio, held until the answer is dropped.
    pub fn lock(&self) -> Option<RadioLock<'_>> {
        self.call(0x4b40, &[(self.base + 0xaad44e0) as u64])?;
        Some(RadioLock(self))
    }
    // The title's radio calls 0x53a58c0 with category 1 (0x317c8e). Its settings callback at
    // 0x57f9a20 publishes the 0..10 radio and master sliders here. This is the same calculation,
    // category * 0.01 * master, on the values the title has applied.
    pub fn radio_volume(&self) -> Option<f32> {
        let radio = self.u32(self.base + 0x9f15e98)?;
        let master = self.u32(self.base + 0x9f15eac)?;
        (radio <= 10 && master <= 10).then_some(radio as f32 * 0.01 * master as f32)
    }
    /// Whether the title is paused. Guarded reads only, so for any thread: script ticks stop with
    /// the pause.
    pub fn paused(&self) -> Option<bool> {
        let manager = self.ptr(self.base + 0x999abd8)?;
        let table = self.ptr(manager + 0x20)?;
        let count = self.u16(manager + 0x28)? as usize;
        if count == 0 || count > 1024 {
            return None;
        }
        let mut paused = false;
        for key in [0x8646b488, 0x01c46ad2] {
            let (mut first, mut end) = (0, count);
            while first < end {
                let mid = first + (end - first) / 2;
                if self.u32(table + mid * 16)? < key { first = mid + 1 } else { end = mid }
            }
            if first == count || self.u32(table + first * 16)? != key {
                continue;
            }
            let app = self.ptr(table + first * 16 + 8)?;
            let vtable = self.ptr(app)?;
            if self.ptr(vtable + 0x28)? != self.base + 0x4df8430 {
                return None;
            }
            paused |= self.u8(app + 0x3a)? >= 2;
        }
        if self.ptr(manager + 0x20)? != table || self.u16(manager + 0x28)? as usize != count {
            return None;
        }
        Some(paused)
    }
}
pub struct RadioLock<'a>(&'a Services);
impl Drop for RadioLock<'_> {
    fn drop(&mut self) {
        if self.0.call(0x4d9dab0, &[(self.0.base + 0xaad44e0) as u64]).is_none() {
            crate::log("the title's radio lock could not be released");
        }
    }
}

/// The title's layout pass, which the mod hooks: whole, position-independent instructions.
pub const LAYOUT: (usize, &[u8]) = (0x530d5e0, &[0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20]);
/// The code this mod calls or relies on. Checked before anything is changed.
#[rustfmt::skip]
pub const SIGNATURES: &[(usize, &[u8])] = &[
    (0x53a58c0, &[0x89, 0xc8, 0x48, 0x8d, 0x15, 0xcb, 0x05, 0xb7, 0x04, 0x8b, 0x04, 0x82, 0xc4, 0xe1, 0xfa, 0x2a, 0xc0, 0xc5, 0xfa, 0x59, 0x05, 0x07, 0x61, 0xdb, 0x00, 0x8b, 0x05, 0xcd, 0x05, 0xb7, 0x04, 0xc4, 0xe1, 0xf2, 0x2a, 0xc8, 0xc5, 0xfa, 0x59, 0xc1, 0xc3]),
    (0x615b9e0, &[0x0b, 0xd7, 0x23, 0x3c]),
    (0x57f9a25, &[0x8b, 0x42, 0x34, 0x48, 0x89, 0xd6, 0x89, 0x05, 0x63, 0xc4, 0x71, 0x04, 0xc4, 0xe3, 0x79, 0x04, 0x42, 0x38, 0x27, 0xc5, 0xf8, 0x11, 0x05, 0x58, 0xc4, 0x71, 0x04, 0x8b, 0x42, 0x30, 0x89, 0x05, 0x63, 0xc4, 0x71, 0x04]),
    (0x317c8e, &[0xb9, 0x01, 0x00, 0x00, 0x00, 0xe8, 0x28, 0xdc, 0x08, 0x05]),
    (0x4b40, &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x28, 0x8b, 0x69, 0x1c, 0x48]),
    (0x4d9dab0, &[0x48, 0x8b, 0x01, 0xff, 0x49, 0x10, 0x75, 0x2a, 0x49, 0xb8, 0, 0, 0, 0, 0xff, 0xff]),
    (0x350170, &[0x56, 0x48, 0x83, 0xec, 0x20, 0xe8, 0x56, 0x71, 0x0e, 0x00]),
    (0x1be5130, &[0x0f, 0xb6, 0x41, 0x30, 0x49, 0x89, 0xc8, 0x83, 0xf8, 0x02, 0x75, 0x08]),
    (0x4c083d2, &[0x8a, 0x80, 0xd7, 0x03, 0, 0]),
    (0x520bd90, &[0xc5, 0xf9, 0x6f, 0x15, 0xd8, 0x11, 0xe2, 0x04, 0xc5, 0xfc, 0x10, 0x05, 0xb0, 0x11, 0xe2, 0x04, 0xc5, 0xfc, 0x10, 0x1d, 0x98, 0x11, 0xe2, 0x04]),
    (0x6e640, &[0x56, 0x66, 0x85, 0xd2, 0x74, 0x57, 0x0f, 0xb7, 0xd2]),
    (0x4ec8b50, &[0x48, 0x8b, 0x05, 0x81, 0x20, 0xad, 0x04, 0xc3]),
    (0x4df8430, &[0x48, 0x8d, 0x41, 0x18, 0xc3]),
    (0x119a790, &[0x0f, 0xb7, 0x50, 0x28, 0x48, 0x8b, 0x48, 0x20, 0x41, 0xb8, 0x88, 0xb4, 0x46, 0x86]),
    (0x119a7b6, &[0x0f, 0xb7, 0x50, 0x28, 0x48, 0x8b, 0x48, 0x20, 0x41, 0xb8, 0xd2, 0x6a, 0xc4, 0x01]),
    (0x12ac20, &[0x48, 0x8b, 0x05, 0xb1, 0xff, 0x86, 0x09, 0x0f, 0xb7, 0x50, 0x28, 0x41, 0xb8, 0x9c, 0x0e, 0x79, 0x2c, 0x48, 0x8b, 0x48, 0x20, 0xe9, 0x76, 0xdb, 0xfb, 0xff]),
    (0xe87b0, &[0x56, 0x66, 0x85, 0xd2, 0x74, 0x57, 0x0f, 0xb7, 0xd2]),
    (0x5229600, &[0x80, 0xf9, 0x02, 0x0f, 0x94, 0xc0, 0xc3]),
    // The layout pass: its start, its caller, and where it keeps the widgets.
    (0x530d5e0, &[0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20, 0x8b]),
    (0x530d3f2, &[0x48, 0x89, 0xf1, 0xe8, 0xe6, 0x01, 0x00, 0x00]),
    (0x530d61d, &[0x48, 0x8b, 0x86, 0xe8, 0x12, 0x00, 0x00, 0x48, 0x8b, 0x0c, 0xf8]),
];
