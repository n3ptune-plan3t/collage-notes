//! Data model: pictures and layout settings. No UI code in here.
use crate::imgops::{enhance_lowres, Img};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

pub const A4_W: f64 = 210.0; // mm; the whole scene is measured in mm
pub const A4_H: f64 = 297.0;
pub const PAGE_GAP: f64 = 14.0;
pub const MAX_SIDE: u32 = 2600; // cap pasted images (keeps RAM low)
pub const FIX_MAX_UP: f64 = 4.0; // "fix low-res" never enlarges more than this
pub const FIX_MAX_PIXELS: f64 = 24e6; // ... nor beyond this many pixels

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Cfg {
    pub rows: f64,        // target rows per page (fewer rows = bigger pictures)
    pub gap: f64,         // mm between pictures (negative = overlap)
    pub margin: f64,      // mm page margin
    pub autorot: bool,
    pub smart: bool,      // ignore paste order, search for the best arrangement
    pub auto_rows: bool,  // pick rows-per-page automatically
    pub ideal_side: f64,  // mm: preferred picture size (sqrt of area)
    pub max_row: usize,   // max pictures in one row
    pub pages: usize,     // 0 = any; N = try to fit everything on N pages
    pub guard: bool,      // warn about pictures that print too small / low-res
    pub min_dpi: f64,
    pub min_side: f64,
    pub fix_dpi: f64,
    /// x-height of the smallest body text as % of picture height
    /// (Legge & Bigelow 2011: ~8 pt body text is the critical print size).
    pub text_frac: f64,
    pub min_text_pt: f64,
    pub border: bool,
    pub guides: bool,
    #[serde(skip)]
    pub rows_used: f64,
    #[serde(skip)]
    pub order: Vec<u64>, // final on-page order (pic ids), used by commit_order
}

impl Default for Cfg {
    fn default() -> Self {
        Cfg {
            rows: 4.0, gap: 2.0, margin: 8.0, autorot: false, smart: true, auto_rows: true,
            ideal_side: 70.0, max_row: 6, pages: 0, guard: true, min_dpi: 110.0, min_side: 35.0,
            fix_dpi: 150.0, text_frac: 1.2, min_text_pt: 8.0, border: true, guides: true,
            rows_used: 4.0, order: vec![],
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct PicState {
    pub crop: [f64; 4],
    pub rot90: i32,
    pub lock_rot: bool,
    pub fine: f64,
    pub weight: f64,
    pub free: bool,
    pub rect: [f64; 4],
    pub z: i64,
}

#[derive(Clone)]
pub struct Pic {
    pub id: u64,
    pub img: Arc<Img>,
    pub crop: [f64; 4], // x0,y0,x1,y1 normalised
    pub rot90: i32,     // user rotation (quarter turns, cw)
    pub auto_rot: i32,  // chosen by auto-rotate
    pub lock_rot: bool, // user rotated -> auto leaves it
    pub fine: f64,      // free tilt in degrees (floating only)
    pub weight: f64,    // relative size inside the flow
    pub free: bool,     // floating: ignored by the flow
    pub rect: [f64; 4], // floating rect in scene mm
    pub z: i64,
    pub cell: Option<[f64; 4]>, // set by layout
}

impl Pic {
    pub fn new(id: u64, img: Img) -> Pic {
        Pic { id, img: Arc::new(img), crop: [0.0, 0.0, 1.0, 1.0], rot90: 0, auto_rot: 0,
              lock_rot: false, fine: 0.0, weight: 1.0, free: false, rect: [0.0, 0.0, 50.0, 50.0],
              z: 0, cell: None }
    }
    pub fn iw(&self) -> f64 { self.img.pm.width() as f64 }
    pub fn ih(&self) -> f64 { self.img.pm.height() as f64 }
    pub fn total_rot(&self) -> i32 { (self.rot90 + self.auto_rot).rem_euclid(4) }
    pub fn odd(&self) -> bool { self.total_rot() % 2 == 1 }
    pub fn aspect(&self) -> f64 {
        let c = self.crop;
        let a = ((c[2] - c[0]) * self.iw()) / ((c[3] - c[1]) * self.ih()).max(1e-6);
        if self.odd() { 1.0 / a } else { a }
    }
    pub fn geom(&self) -> [f64; 4] {
        if self.free { self.rect } else { self.cell.unwrap_or([0.0, 0.0, 40.0, 40.0]) }
    }
    /// Printed body size (pt) of the smallest text, from its x-height.
    pub fn text_pt(&self, cfg: &Cfg) -> Option<f64> {
        if cfg.text_frac <= 0.0 { return None; }
        let w = self.geom()[2];
        let c = self.crop;
        let (pw, full_h) = if self.odd() { ((c[3] - c[1]) * self.ih(), self.iw()) }
                           else { ((c[2] - c[0]) * self.iw(), self.ih()) };
        let mm_per_px = w / pw.max(1e-6);
        Some(cfg.text_frac / 100.0 * full_h * mm_per_px * 2.86 / 0.5)
    }
    /// Effective resolution (dpi) of the visible part at its printed size.
    pub fn dpi(&self) -> f64 {
        let w = self.geom()[2];
        let c = self.crop;
        let pw = if self.odd() { (c[3] - c[1]) * self.ih() } else { (c[2] - c[0]) * self.iw() };
        pw / (w / 25.4).max(1e-6)
    }
    /// Enlarge + sharpen so the picture reaches `target` dpi. True if changed.
    pub fn fix_lowres(&mut self, target: f64) -> bool {
        let d = self.dpi();
        if d >= target { return false; }
        let (iw, ih) = (self.iw(), self.ih());
        let f = (target / d).min(FIX_MAX_UP).min((FIX_MAX_PIXELS / (iw * ih).max(1.0)).sqrt());
        if f < 1.1 { return false; }
        self.img = Arc::new(Img::new(enhance_lowres(&self.img.pm, f)));
        true
    }
    pub fn flags(&self, cfg: &Cfg) -> Vec<String> {
        let g = self.geom();
        let mut out = vec![];
        let dpi = self.dpi();
        if dpi < cfg.min_dpi { out.push(format!("{} dpi", dpi as i64)); }
        let side = (g[2] * g[3]).max(0.0).sqrt();
        if side < cfg.min_side { out.push(format!("small {} mm", side as i64)); }
        if let Some(tp) = self.text_pt(cfg) {
            if tp < cfg.min_text_pt { out.push(format!("text {:.1} pt", tp)); }
        }
        out
    }
    pub fn refit_free(&mut self) {
        let [x, y, w, h] = self.rect;
        let (cx, cy, a) = (x + w / 2.0, y + h / 2.0, self.aspect());
        let nw = (w * h * a).sqrt();
        let nh = nw / a;
        self.rect = [cx - nw / 2.0, cy - nh / 2.0, nw, nh];
    }
    pub fn state(&self) -> PicState {
        PicState { crop: self.crop, rot90: self.rot90, lock_rot: self.lock_rot, fine: self.fine,
                   weight: self.weight, free: self.free, rect: self.rect, z: self.z }
    }
    pub fn set_state(&mut self, s: &PicState) {
        self.crop = s.crop; self.rot90 = s.rot90; self.lock_rot = s.lock_rot; self.fine = s.fine;
        self.weight = s.weight; self.free = s.free; self.rect = s.rect; self.z = s.z;
    }
}
