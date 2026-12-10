//! Pixel comparison of a capture against a golden exported from the FigCraft file (docs/TELAS.md §8.3).
//!
//! Both images are flattened over black and compared at full size, per channel, **tolerant to 1 px**: a pixel of the
//! capture counts as different only when it differs by more than [`CHANNEL_TOLERANCE`] from *every* pixel of the golden
//! in the 3 × 3 neighbourhood around it, and the same the other way round (this absorbs the sub-pixel placement and
//! the anti-aliasing that Pango and the design tool do differently, and nothing bigger). The comparison **fails** when
//! more than [`max_different`] of the pixels differ (1.5 % wide, 3 % narrow), or when any [`BLOCK`] × [`BLOCK`] block
//! has more than [`MAX_BLOCK`] of them.
//!
//! Used by `kalango-mind-app --comparar` (the lab's comparisons) and by the display test (`display_tests.rs`), which
//! writes each screen's numbers and difference map next to its captures.

/// Per-channel difference (out of 255) from which a pixel counts as different.
pub const CHANNEL_TOLERANCE: u8 = 12;
/// Share of different pixels the whole image may have.
pub const MAX_DIFFERENT: f64 = 0.015;
/// The same for the narrow window (480 px): its text is a larger share of the picture.
pub const MAX_DIFFERENT_NARROW: f64 = 0.03;
/// Windows narrower than this are the narrow variant.
pub const NARROW_BELOW: usize = 700;
/// Reach of the tolerance, in pixels.
pub const RADIUS: isize = 1;

/// The radius in use: [`RADIUS`], or `$KALANGO_MIND_RAIO` (a measurement aid, to say how far the text drifts).
fn radius() -> isize {
    std::env::var("KALANGO_MIND_RAIO")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|r| (0..=8).contains(r))
        .unwrap_or(RADIUS)
}
/// Side of the blocks (in pixels) whose local share is limited.
pub const BLOCK: usize = 64;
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
        let tex = gtk::gdk::Texture::from_filename(path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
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
        tex.save_to_png(path)
            .map_err(|e| format!("{}: {e}", path.display()))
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
                    let s = px(2 * x, 2 * y, c)
                        + px(2 * x + 1, 2 * y, c)
                        + px(2 * x, 2 * y + 1, c)
                        + px(2 * x + 1, 2 * y + 1, c);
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
    /// Width of the compared images (selects the limit).
    pub width: usize,
}

/// The share of different pixels allowed for an image `width` px wide.
pub fn max_different(width: usize) -> f64 {
    if width < NARROW_BELOW {
        MAX_DIFFERENT_NARROW
    } else {
        MAX_DIFFERENT
    }
}

impl Diff {
    pub fn ok(&self) -> bool {
        self.size_mismatch.is_none()
            && self.different <= max_different(self.width)
            && self.worst_block <= MAX_BLOCK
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
    for (pa, pb) in a
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.rgba.as_chunks::<4>().0)
    {
        for (x, y) in pa[..3].iter().zip(&pb[..3]) {
            sum += u64::from(x.abs_diff(*y));
            n += 1;
        }
    }
    if n == 0 {
        0.0
    } else {
        sum as f64 / (n as f64 * 255.0)
    }
}

/// `kalango-mind-app --comparar <captura.png> <ouro.png> <mapa.png> [x,y,w,h ...]`: prints the numbers as JSON (test aid).
pub fn cli(
    capture: &std::path::Path,
    golden: &std::path::Path,
    map: &std::path::Path,
    masks: &[(usize, usize, usize, usize)],
) -> Result<(), String> {
    let (c, g) = (Image::load(capture)?, Image::load(golden)?);
    let (d, m) = compare_masked(&c, &g, masks);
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

impl Image {
    /// Over black, full size (RGBA with alpha 255).
    pub fn flatten(&self) -> Image {
        let mut rgba = vec![255u8; self.width * self.height * 4];
        for (o, p) in rgba
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(self.rgba.as_chunks::<4>().0)
        {
            let a = u32::from(p[3]);
            for c in 0..3 {
                o[c] = ((u32::from(p[c]) * a + 127) / 255) as u8;
            }
        }
        Image {
            width: self.width,
            height: self.height,
            rgba,
        }
    }
}

/// Whether the pixel (x, y) of `a` matches some pixel of `b` within [`RADIUS`].
fn matches_near(a: &Image, b: &Image, x: usize, y: usize) -> bool {
    let (w, h) = (a.width as isize, a.height as isize);
    let i = (y * a.width + x) * 4;
    let r = radius();
    for dy in -r..=r {
        for dx in -r..=r {
            let (nx, ny) = (x as isize + dx, y as isize + dy);
            if nx < 0 || ny < 0 || nx >= w || ny >= h {
                continue;
            }
            let j = (ny as usize * b.width + nx as usize) * 4;
            if !differs(&a.rgba[i..i + 4], &b.rgba[j..j + 4]) {
                return true;
            }
        }
    }
    false
}

/// Compares two images (the same size) tolerant to 1 px; also returns the map of differing pixels.
#[cfg(test)]
pub fn compare(capture: &Image, golden: &Image) -> (Diff, Image) {
    compare_masked(capture, golden, &[])
}

/// The same, ignoring the rectangles `(x, y, w, h)` of the golden (regions the app has no data for: the graph, the
/// confidence calculation). Masked pixels never count as different.
pub fn compare_masked(
    capture: &Image,
    golden: &Image,
    masks: &[(usize, usize, usize, usize)],
) -> (Diff, Image) {
    let (a, b) = (capture.flatten(), golden.flatten());
    if (a.width, a.height) != (b.width, b.height) {
        return (
            Diff {
                different: 1.0,
                worst_block: 1.0,
                worst_at: (0, 0),
                size_mismatch: Some((
                    (capture.width, capture.height),
                    (golden.width, golden.height),
                )),
                width: capture.width,
            },
            a,
        );
    }
    let (w, h) = (a.width, a.height);
    let masked = |x: usize, y: usize| {
        masks
            .iter()
            .any(|&(mx, my, mw, mh)| x >= mx && x < mx + mw && y >= my && y < my + mh)
    };
    let mut map = Image {
        width: w,
        height: h,
        rgba: vec![0; w * h * 4],
    };
    let mut count = 0usize;
    let mut counted = 0usize;
    let mut blocks = vec![0usize; w.div_ceil(BLOCK) * h.div_ceil(BLOCK)];
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) * 4;
            if masked(x, y) {
                for c in 0..3 {
                    map.rgba[i + c] = b.rgba[i + c] / 8;
                }
                map.rgba[i + 3] = 255;
                continue;
            }
            counted += 1;
            if differs(&a.rgba[i..i + 4], &b.rgba[i..i + 4])
                && (!matches_near(&a, &b, x, y) || !matches_near(&b, &a, x, y))
            {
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
            different: count as f64 / counted.max(1) as f64,
            worst_block: worst,
            worst_at: at,
            size_mismatch: None,
            width: w,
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
        Image {
            width: w,
            height: h,
            rgba,
        }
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

    /// A striped picture (text-like edges), moved by `dx`.
    fn stripes(shift: usize) -> Image {
        let (w, h) = (256, 128);
        let mut img = solid(w, h, [20, 21, 25]);
        for y in 0..h {
            for x in 0..w {
                if (x + shift) % 8 < 2 && y % 16 < 10 {
                    let i = (y * w + x) * 4;
                    img.rgba[i..i + 3].copy_from_slice(&[220, 220, 230]);
                }
            }
        }
        img
    }

    #[test]
    fn one_pixel_of_shift_is_inside_the_tolerance_and_three_is_not() {
        let (one, _) = compare(&stripes(0), &stripes(1));
        assert!(one.different < 0.005, "{one:?}");
        assert!(one.ok());
        let (three, _) = compare(&stripes(0), &stripes(3));
        assert!(!three.ok(), "{three:?}");
    }

    #[test]
    fn the_narrow_window_has_the_wider_limit() {
        assert!(max_different(480) > max_different(1640));
    }

    #[test]
    fn a_masked_region_never_counts() {
        let a = solid(128, 128, [20, 21, 25]);
        let mut b = a.clone();
        for y in 0..64 {
            for x in 0..64 {
                b.rgba[(y * 128 + x) * 4] = 250;
            }
        }
        assert!(!compare(&a, &b).0.ok());
        let (d, _) = compare_masked(&a, &b, &[(0, 0, 64, 64)]);
        assert!(d.ok() && d.different == 0.0, "{d:?}");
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
