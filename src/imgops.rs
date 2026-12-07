//! Pixel work: decoding, mip pyramid, low-res enhancement, JPEG/PNG encoding.
use crate::model::{Pic, MAX_SIDE};
use image::{imageops, ImageEncoder, RgbImage, RgbaImage};
use std::sync::OnceLock;
use tiny_skia::Pixmap;

/// A decoded, opaque picture plus a lazily built half-size pyramid
/// (so zoomed-out drawing stays smooth without a slow big-box filter).
pub struct Img {
    pub pm: Pixmap,
    mips: OnceLock<Vec<Pixmap>>,
}

impl Img {
    pub fn new(pm: Pixmap) -> Img { Img { pm, mips: OnceLock::new() } }

    /// Best pixmap for drawing at `scale` screen px per source px.
    /// Returns (pixmap, size ratio vs the full image).
    pub fn level(&self, scale: f64) -> (&Pixmap, f64) {
        if scale >= 0.99 { return (&self.pm, 1.0); }
        let mips = self.mips.get_or_init(|| {
            let mut v = vec![];
            let mut cur = halve(&self.pm);
            while cur.width() > 24 && cur.height() > 24 && v.len() < 8 {
                let next = halve(&cur);
                v.push(cur);
                cur = next;
            }
            v.push(cur);
            v
        });
        let k = ((1.0 / scale).log2().floor() as usize).clamp(0, mips.len());
        if k == 0 { (&self.pm, 1.0) } else { (&mips[k - 1], 1.0 / (1u32 << k) as f64) }
    }
}

fn halve(src: &Pixmap) -> Pixmap {
    let (w, h) = (src.width() as usize, src.height() as usize);
    let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
    let mut out = Pixmap::new(nw as u32, nh as u32).unwrap();
    let s = src.data();
    let d = out.data_mut();
    for y in 0..nh {
        let (y0, y1) = ((y * 2).min(h - 1), (y * 2 + 1).min(h - 1));
        for x in 0..nw {
            let (x0, x1) = ((x * 2).min(w - 1), (x * 2 + 1).min(w - 1));
            for c in 0..4 {
                let sum = s[(y0 * w + x0) * 4 + c] as u32 + s[(y0 * w + x1) * 4 + c] as u32
                        + s[(y1 * w + x0) * 4 + c] as u32 + s[(y1 * w + x1) * 4 + c] as u32;
                d[(y * nw + x) * 4 + c] = (sum / 4) as u8;
            }
        }
    }
    out
}

pub fn pm_from_rgba(img: &RgbaImage) -> Pixmap {
    let mut pm = Pixmap::new(img.width().max(1), img.height().max(1)).unwrap();
    pm.data_mut().copy_from_slice(img.as_raw()); // opaque, so premultiplied == straight
    pm
}

pub fn rgba_from_pm(pm: &Pixmap) -> RgbaImage {
    RgbaImage::from_raw(pm.width(), pm.height(), pm.data().to_vec()).unwrap()
}

/// Decode any common image format, flatten transparency onto white paper and
/// cap the size at MAX_SIDE.
pub fn decode(bytes: &[u8]) -> Option<Img> {
    let mut im = image::load_from_memory(bytes).ok()?.to_rgba8();
    for px in im.pixels_mut() {
        let a = px[3] as u32;
        if a < 255 {
            for c in 0..3 { px[c] = ((px[c] as u32 * a + 255 * (255 - a)) / 255) as u8; }
            px[3] = 255;
        }
    }
    if im.width().max(im.height()) > MAX_SIDE {
        let s = MAX_SIDE as f64 / im.width().max(im.height()) as f64;
        let (nw, nh) = (((im.width() as f64 * s).round() as u32).max(1), ((im.height() as f64 * s).round() as u32).max(1));
        im = imageops::resize(&im, nw, nh, imageops::FilterType::Lanczos3);
    }
    Some(Img::new(pm_from_rgba(&im)))
}

/// Cheap fingerprint (size + 16x16 samples) to skip duplicate clipboard grabs.
pub fn signature(pm: &Pixmap) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let (w, hh) = (pm.width() as usize, pm.height() as usize);
    (w, hh).hash(&mut h);
    for gy in 0..16 {
        for gx in 0..16 {
            let i = ((gy * hh / 16) * w + gx * w / 16) * 4;
            (pm.data()[i] >> 2, pm.data()[i + 1] >> 2, pm.data()[i + 2] >> 2).hash(&mut h);
        }
    }
    h.finish()
}

fn blur_axis(src: &[u8], dst: &mut [u8], len: usize, lines: usize, step: usize, line: usize, r: usize) {
    let n = (2 * r + 1) as i32;
    for l in 0..lines {
        for c in 0..3 {
            let at = |i: usize| src[l * line + i * step + c] as i32;
            let mut sum = 0i32;
            for k in 0..=(2 * r) { sum += at(k.saturating_sub(r).min(len - 1)); }
            for i in 0..len {
                dst[l * line + i * step + c] = (sum / n) as u8;
                sum += at((i + r + 1).min(len - 1)) - at(i.saturating_sub(r));
            }
        }
    }
}

/// Separable box blur on the RGB channels (alpha untouched).
fn box_blur(data: &mut [u8], w: usize, h: usize, r: usize) {
    let mut tmp = data.to_vec();
    blur_axis(data, &mut tmp, w, h, 4, w * 4, r);
    blur_axis(&tmp, data, h, w, w * 4, 4, r);
}

/// Enlarge by `factor` in smooth <=2x steps, then sharpen the edges so text on
/// enlarged posters stays crisp in print. It cannot invent lost detail.
pub fn enhance_lowres(pm: &Pixmap, factor: f64) -> Pixmap {
    let tw = ((pm.width() as f64 * factor).round() as u32).max(1);
    let th = ((pm.height() as f64 * factor).round() as u32).max(1);
    let mut cur = rgba_from_pm(pm);
    while cur.width() < tw || cur.height() < th {
        let (nw, nh) = (tw.min(cur.width() * 2), th.min(cur.height() * 2));
        cur = imageops::resize(&cur, nw, nh, imageops::FilterType::Lanczos3);
    }
    let (w, h) = (cur.width() as usize, cur.height() as usize);
    let orig = cur.as_raw().clone();
    let mut blur = orig.clone();
    let r = ((factor * 1.5).round() as usize).max(1);
    for _ in 0..3 { box_blur(&mut blur, w, h, r); }
    let out = cur.as_mut();
    for i in 0..out.len() {
        if i % 4 == 3 { continue; }
        let v = orig[i] as f32 + 1.6 * (orig[i] as f32 - blur[i] as f32);
        out[i] = v.clamp(0.0, 255.0) as u8;
    }
    pm_from_rgba(&cur)
}

fn rgb_of(pm: &Pixmap) -> RgbImage {
    RgbImage::from_fn(pm.width(), pm.height(), |x, y| {
        let i = ((y * pm.width() + x) * 4) as usize;
        image::Rgb([pm.data()[i], pm.data()[i + 1], pm.data()[i + 2]])
    })
}

pub fn jpeg_bytes(pm: &Pixmap, q: u8) -> Vec<u8> {
    jpeg_rgb(&rgb_of(pm), q)
}

pub fn jpeg_rgb(im: &RgbImage, q: u8) -> Vec<u8> {
    let mut out = vec![];
    let _ = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, q)
        .encode(im.as_raw(), im.width(), im.height(), image::ExtendedColorType::Rgb8);
    out
}

pub fn png_bytes(pm: &Pixmap) -> Vec<u8> {
    let mut out = vec![];
    let _ = image::codecs::png::PngEncoder::new(&mut out)
        .write_image(&rgb_of(pm), pm.width(), pm.height(), image::ExtendedColorType::Rgb8);
    out
}

/// The visible part of a picture (crop + quarter-turn rotation applied),
/// ready to embed in a PDF.
pub fn cropped_rotated(p: &Pic) -> RgbImage {
    let full = rgb_of(&p.img.pm);
    let c = p.crop;
    let (iw, ih) = (full.width() as f64, full.height() as f64);
    let x0 = (c[0] * iw).round() as u32;
    let y0 = (c[1] * ih).round() as u32;
    let w = (((c[2] - c[0]) * iw).round() as u32).max(1).min(full.width() - x0.min(full.width() - 1));
    let h = (((c[3] - c[1]) * ih).round() as u32).max(1).min(full.height() - y0.min(full.height() - 1));
    let mut im = imageops::crop_imm(&full, x0.min(full.width() - 1), y0.min(full.height() - 1), w, h).to_image();
    for _ in 0..p.total_rot() { im = imageops::rotate90(&im); }
    im
}
