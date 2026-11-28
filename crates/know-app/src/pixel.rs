//! Pixel comparison of a capture against a golden exported from the FigCraft file (docs/TELAS.md §8.3).
//!
//! Both images are flattened over black, reduced to half with a box filter (absorbs the different text
//! anti-aliasing of FigCraft and Pango), then compared per channel. The comparison **fails** when more than
//! [`MAX_DIFFERENT`] of the pixels differ by more than [`CHANNEL_TOLERANCE`] in some channel, or when any
//! [`BLOCK`] × [`BLOCK`] block has more than [`MAX_BLOCK`] of them. The numbers are frozen in `tests/pixel.toml`
//! (any raise per screen needs a note in the commit saying why: text, font).
// load/save serve the golden comparisons of the screens' tests, which come with each slice.
#![allow(dead_code)]


/// Per-channel difference (out of 255) from which a pixel counts as different.
pub const CHANNEL_TOLERANCE: u8 = 12;
/// Share of different pixels the whole image may have.
pub const MAX_DIFFERENT: f64 = 0.015;
/// Side of the blocks (in half-size pixels) whose local share is limited.
pub const BLOCK: usize = 32;
/// Share of different pixels one block may have.
pub const MAX_BLOCK: f64 = 0.08;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub width: usize,
    pub height: usize,
    /// RGBA, 4 bytes per pixel, row after row.
    pub rgba: Vec<u8>,
}

use gtk::gdk::prelude::TextureExt;

impl Image {
    /// Decodes a PNG (no display needed).
    pub fn load(path: &std::path::Path) -> Result<Image, String> {
        let tex = gtk::gdk::Texture::from_filename(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let (w, h) = (tex.width() as usize, tex.height() as usize);
        let mut dl = gtk::gdk::TextureDownloader::new(&tex);
        dl.set_format(gtk::gdk::MemoryFormat::R8g8b8a8);
        let (bytes, stride) = dl.download_bytes();
        let mut rgba = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            rgba.extend_from_slice(&bytes[y * stride..y * stride + w * 4]);
        }
        Ok(Image {
            width: w,
            height: h,
            rgba,
        })
    }

    /// Writes the image as a PNG.
    pub fn save(&self, path: &std::path::Path) -> Result<(), String> {
        let bytes = gtk::glib::Bytes::from(&self.rgba[..]);
        let tex = gtk::gdk::MemoryTexture::new(
            self.width as i32,
            self.height as i32,
            gtk::gdk::MemoryFormat::R8g8b8a8,
            &bytes,
            self.width * 4,
        );
        tex.save_to_png(path).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Over black, then half size by averaging 2 × 2 boxes (odd edges are dropped).
    pub fn flatten_and_halve(&self) -> Image {
        let (w, h) = (self.width / 2, self.height / 2);
        let mut rgba = vec![255u8; w * h * 4];
        let px = |x: usize, y: usize, c: usize| -> u32 {
            let i = (y * self.width + x) * 4;
            let a = u32::from(self.rgba[i + 3]);
            (u32::from(self.rgba[i + c]) * a + 127) / 255
        };
        for y in 0..h {
            for x in 0..w {
                for c in 0..3 {
                    let s = px(2 * x, 2 * y, c) + px(2 * x + 1, 2 * y, c) + px(2 * x, 2 * y + 1, c) + px(2 * x + 1, 2 * y + 1, c);
                    rgba[(y * w + x) * 4 + c] = ((s + 2) / 4) as u8;
                }
            }
        }
        Image {
            width: w,
            height: h,
            rgba,
        }
    }
}

/// The result of a comparison.
#[derive(Clone, Debug, PartialEq)]
pub struct Diff {
    /// Share of pixels that differ by more than the tolerance (0..1).
    pub different: f64,
    /// The worst block's share and its top-left corner, in half-size pixels.
    pub worst_block: f64,
    pub worst_at: (usize, usize),
    /// The two images do not have the same size: nothing else is meaningful.
    pub size_mismatch: Option<((usize, usize), (usize, usize))>,
}

impl Diff {
    pub fn ok(&self) -> bool {
        self.size_mismatch.is_none() && self.different <= MAX_DIFFERENT && self.worst_block <= MAX_BLOCK
    }
}

fn differs(a: &[u8], b: &[u8]) -> bool {
    (0..3).any(|c| a[c].abs_diff(b[c]) > CHANNEL_TOLERANCE)
}

/// Mean absolute difference per channel (0..1) of the two images after the same flatten-and-halve step.
pub fn mean_abs_diff(capture: &Image, golden: &Image) -> f64 {
    let (a, b) = (capture.flatten_and_halve(), golden.flatten_and_halve());
    if (a.width, a.height) != (b.width, b.height) {
        return 1.0;
    }
    let mut sum = 0u64;
    let mut n = 0u64;
    for (pa, pb) in a.rgba.as_chunks::<4>().0.iter().zip(b.rgba.as_chunks::<4>().0) {
        for (x, y) in pa[..3].iter().zip(&pb[..3]) {
            sum += u64::from(x.abs_diff(*y));
            n += 1;
        }
    }
    if n == 0 { 0.0 } else { sum as f64 / (n as f64 * 255.0) }
}

/// `kalango-mind-app --comparar <captura.png> <ouro.png> <mapa.png>`: prints the numbers as JSON (test aid).
pub fn cli(capture: &std::path::Path, golden: &std::path::Path, map: &std::path::Path) -> Result<(), String> {
    let (c, g) = (Image::load(capture)?, Image::load(golden)?);
    let (d, m) = compare(&c, &g);
    let _ = m.save(map);
    println!(
        "{}",
        serde_json::json!({
            "ok": d.ok(), "different": d.different, "worst_block": d.worst_block,
            "worst_at": [d.worst_at.0, d.worst_at.1], "size_mismatch": d.size_mismatch,
            "mean": mean_abs_diff(&c, &g),
        })
    );
    Ok(())
}

/// Compares two images (already the same size) the way the plan says; also returns the map of differing pixels.
pub fn compare(capture: &Image, golden: &Image) -> (Diff, Image) {
    let (a, b) = (capture.flatten_and_halve(), golden.flatten_and_halve());
    if (a.width, a.height) != (b.width, b.height) {
        return (
            Diff {
                different: 1.0,
                worst_block: 1.0,
                worst_at: (0, 0),
                size_mismatch: Some(((capture.width, capture.height), (golden.width, golden.height))),
            },
            a,
        );
    }
    let (w, h) = (a.width, a.height);
    let mut map = Image {
        width: w,
        height: h,
        rgba: vec![0; w * h * 4],
    };
    let mut count = 0usize;
    let mut blocks = vec![0usize; w.div_ceil(BLOCK) * h.div_ceil(BLOCK)];
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) * 4;
            if differs(&a.rgba[i..i + 4], &b.rgba[i..i + 4]) {
                count += 1;
                blocks[(y / BLOCK) * w.div_ceil(BLOCK) + x / BLOCK] += 1;
                map.rgba[i..i + 4].copy_from_slice(&[255, 40, 60, 255]);
            } else {
                // the golden, dimmed, so the map says where the differences are
                for c in 0..3 {
                    map.rgba[i + c] = b.rgba[i + c] / 4;
                }
                map.rgba[i + 3] = 255;
            }
        }
    }
    let per_row = w.div_ceil(BLOCK);
    let (mut worst, mut at) = (0.0f64, (0, 0));
    for (bi, n) in blocks.iter().enumerate() {
        let (bx, by) = (bi % per_row, bi / per_row);
        let pw = BLOCK.min(w - bx * BLOCK);
        let ph = BLOCK.min(h - by * BLOCK);
        let share = *n as f64 / (pw * ph) as f64;
        if share > worst {
            worst = share;
            at = (bx * BLOCK, by * BLOCK);
        }
    }
    (
        Diff {
            different: count as f64 / (w * h) as f64,
            worst_block: worst,
            worst_at: at,
            size_mismatch: None,
        },
        map,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: usize, h: usize, rgb: [u8; 3]) -> Image {
        let mut rgba = Vec::new();
        for _ in 0..w * h {
            rgba.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
        }
        Image { width: w, height: h, rgba }
    }

    #[test]
    fn equal_images_pass() {
        let a = solid(128, 64, [20, 21, 25]);
        let (d, _) = compare(&a, &a);
        assert!(d.ok());
        assert_eq!(d.different, 0.0);
    }

    #[test]
    fn a_small_colour_drift_is_inside_the_tolerance() {
        let (d, _) = compare(&solid(64, 64, [20, 21, 25]), &solid(64, 64, [30, 31, 35]));
        assert!(d.ok(), "{d:?}");
    }

    #[test]
    fn a_wrong_panel_colour_fails() {
        let (d, _) = compare(&solid(64, 64, [20, 21, 25]), &solid(64, 64, [60, 21, 25]));
        assert!(!d.ok());
        assert_eq!(d.different, 1.0);
    }

    #[test]
    fn a_local_defect_fails_by_block_even_when_the_whole_is_fine() {
        let a = solid(512, 512, [20, 21, 25]);
        let mut b = a.clone();
        // a 40 × 40 (full size) patch of another colour: 0.2 % of the image but a whole block
        for y in 0..40 {
            for x in 0..40 {
                let i = (y * 512 + x) * 4;
                b.rgba[i] = 200;
            }
        }
        let (d, _) = compare(&a, &b);
        assert!(d.different < MAX_DIFFERENT);
        assert!(!d.ok(), "{d:?}");
    }

    #[test]
    fn different_sizes_fail() {
        let (d, _) = compare(&solid(64, 64, [0, 0, 0]), &solid(64, 66, [0, 0, 0]));
        assert!(!d.ok());
        assert!(d.size_mismatch.is_some());
    }

    #[test]
    fn transparent_corners_flatten_to_black() {
        let mut a = solid(4, 4, [200, 200, 200]);
        for p in a.rgba.chunks_mut(4) {
            p[3] = 0;
        }
        let h = a.flatten_and_halve();
        assert_eq!(&h.rgba[0..4], &[0, 0, 0, 255]);
    }
}
