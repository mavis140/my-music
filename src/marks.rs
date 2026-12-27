// SPDX-License-Identifier: GPL-3.0-or-later
//! The dots and the mouse beside the wheel's row names, painted with soft edges as the game's are.
//! Their measures and greys were taken from screenshots of the game's own rows.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mark {
    Dot,
    Mouse,
}
/// Samples across and down in a pixel.
const FINE: usize = 8;

impl Mark {
    /// How far it reaches from its middle, on a screen 1440 high.
    fn reach(self) -> (f32, f32) {
        match self {
            Mark::Dot => (11., 11.),
            Mark::Mouse => (13.2, 29.5),
        }
    }
    /// The colour at a place from the middle.
    fn at(self, x: f32, y: f32) -> Option<[u8; 3]> {
        match self {
            Mark::Dot => {
                let far = x.hypot(y);
                (far < 10.95).then_some(if far < 9.1 { [247; 3] } else { [27, 27, 38] })
            }
            Mark::Mouse => mouse(x, y),
        }
    }
}
/// How far a place is inside (below 0) or outside a rounded box around the middle.
fn round_box(x: f32, y: f32, w: f32, h: f32, r: f32) -> f32 {
    let (dx, dy) = (x.abs() - w / 2. + r, y.abs() - h / 2. + r);
    dx.max(0.).hypot(dy.max(0.)) + dx.max(dy).min(0.) - r
}
fn mouse(x: f32, y: f32) -> Option<[u8; 3]> {
    const BLACK: Option<[u8; 3]> = Some([0; 3]);
    // The arrows above and below: tip, base, and half the base's width.
    let up = y.abs();
    let (tip, base, half) = (27.9, 22.55, 4.);
    let wide = (tip - up) / (tip - base) * half;
    if up > base && x.abs() < wide {
        return Some([252; 3]);
    }
    let under = if y > 0. { 1.95 } else { 1. };
    if up > base - under && up < tip + 1.5 && x.abs() < wide + 1.6 && x.abs() < half + 0.9 {
        return if up < base && up > base - 1. { Some([24; 3]) } else { BLACK };
    }
    // The body.
    let edge = round_box(x, y, 22.45, 36.57, 10.9);
    if edge > 0. {
        return (edge < 1.55).then_some([0; 3]);
    }
    // Its wheel, the line down to that and on to the seam, and the seam.
    let wheel = round_box(x, y + 11.3, 3.05, 7.7, 1.5);
    if wheel < 0. {
        return Some([252; 3]);
    }
    if wheel < 1.45 {
        return Some([if x.abs() > 1.5 && wheel > 0.2 { 14 } else { 0 }; 3]);
    }
    if y < -3.6 && x.abs() < 0.75 || (y + 3.08).abs() < 0.59 {
        return BLACK;
    }
    Some([104; 3])
}
pub struct Picture {
    pub w: usize,
    pub h: usize,
    pub rgba: Vec<u8>,
}
/// Empty pixels and half the mark, left of and above its middle.
pub fn margins(mark: Mark, unit: f32) -> (usize, usize) {
    let (w, h) = mark.reach();
    ((w * unit).ceil() as usize + 1, (h * unit).ceil() as usize + 1)
}
/// `shift` moves it right and down by part of a pixel.
pub fn paint(mark: Mark, unit: f32, shift: [f32; 2]) -> Picture {
    let (left, above) = margins(mark, unit);
    let (w, h) = (left * 2 + 1, above * 2 + 1);
    let mut rgba = vec![0; w * h * 4];
    let place = |pixel: usize, sample: usize, middle: usize, shift: f32| {
        (pixel as f32 + (sample as f32 + 0.5) / FINE as f32 - middle as f32 - shift) / unit
    };
    for (i, out) in rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (mut sum, mut hits) = ([0u32; 3], 0);
        for sample in 0..FINE * FINE {
            let x = place(i % w, sample % FINE, left, shift[0]);
            let y = place(i / w, sample / FINE, above, shift[1]);
            if let Some(c) = mark.at(x, y) {
                hits += 1;
                sum.iter_mut().zip(c).for_each(|(s, c)| *s += u32::from(c));
            }
        }
        if hits > 0 {
            for (o, s) in out.iter_mut().zip(sum) {
                *o = (s / hits) as u8;
            }
            out[3] = (hits * 255 / (FINE * FINE) as u32) as u8;
        }
    }
    Picture { w, h, rgba }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_are_whole_and_stay_in_their_picture() {
        for mark in [Mark::Dot, Mark::Mouse] {
            for unit in [0.75, 1., 1.5] {
                for shift in [[0.; 2], [0.875; 2]] {
                    let p = paint(mark, unit, shift);
                    let alpha = |x: usize, y: usize| p.rgba[(y * p.w + x) * 4 + 3];
                    assert_eq!(alpha(p.w / 2, p.h / 2), 255);
                    assert!((0..p.w).all(|x| alpha(x, 0) == 0 && alpha(x, p.h - 1) == 0), "{mark:?} {unit}");
                    assert!((0..p.h).all(|y| alpha(0, y) == 0 && alpha(p.w - 1, y) == 0), "{mark:?} {unit}");
                }
            }
        }
    }

    /// Writes both for a comparison with screenshots: MARKS=<folder>.
    #[test]
    #[ignore = "writes pictures"]
    fn drawing() {
        let Ok(out) = std::env::var("MARKS") else { return };
        for (name, mark, shift) in [("dot", Mark::Dot, [0.875, 0.5]), ("mouse", Mark::Mouse, [0.625, 0.375])] {
            let p = paint(mark, 1., shift);
            std::fs::write(format!("{out}/{name}-{}x{}.rgba", p.w, p.h), p.rgba).unwrap();
        }
    }
}
