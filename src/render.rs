//! CPU renderer: text (fontdue) and the collage scene (tiny-skia).
//! Used for the window and for the "copy page" PNG, so both look identical.
use crate::model::*;
use crate::pdf::z_order;
use std::collections::HashMap;
use tiny_skia::*;

pub const ACCENT: [u8; 3] = [30, 136, 229];

// ---------------------------------------------------------------- text
pub struct Fonts {
    font: fontdue::Font,
    cache: HashMap<(char, u32), (fontdue::Metrics, Vec<u8>)>,
}

impl Fonts {
    /// Pick a sans-serif system font; no font is bundled.
    pub fn load() -> Option<Fonts> {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        let want = ["Inter", "Noto Sans", "DejaVu Sans", "Liberation Sans", "Cantarell", "Ubuntu", "Roboto", "FreeSans", "Arimo"];
        let id = want.iter()
            .find_map(|n| db.query(&fontdb::Query { families: &[fontdb::Family::Name(n)], ..Default::default() }))
            .or_else(|| db.faces().next().map(|f| f.id))?;
        let font = db.with_face_data(id, |data, idx| {
            fontdue::Font::from_bytes(data, fontdue::FontSettings { collection_index: idx, ..Default::default() }).ok()
        })??;
        Some(Fonts { font, cache: HashMap::new() })
    }

    fn glyph(&mut self, ch: char, px: f32) -> &(fontdue::Metrics, Vec<u8>) {
        let font = &self.font;
        self.cache.entry((ch, (px * 4.0) as u32)).or_insert_with(|| font.rasterize(ch, px))
    }

    pub fn width(&mut self, s: &str, px: f32) -> f32 {
        s.chars().map(|c| self.glyph(c, px).0.advance_width).sum()
    }

    /// Draw `s` with its baseline at `base` onto an opaque pixmap.
    pub fn draw(&mut self, pm: &mut Pixmap, x: f32, base: f32, px: f32, col: [u8; 3], s: &str) {
        if px < 1.5 { return; }
        let (w, h) = (pm.width() as i32, pm.height() as i32);
        let mut pen = x;
        for ch in s.chars() {
            let (m, bmp) = self.glyph(ch, px);
            let (gx, gy) = ((pen + m.xmin as f32).round() as i32, (base - m.height as f32 - m.ymin as f32).round() as i32);
            let data = pm.data_mut();
            for yy in 0..m.height as i32 {
                let py = gy + yy;
                if py < 0 || py >= h { continue; }
                for xx in 0..m.width as i32 {
                    let px_ = gx + xx;
                    if px_ < 0 || px_ >= w { continue; }
                    let a = bmp[(yy as usize) * m.width + xx as usize] as i32;
                    if a == 0 { continue; }
                    let i = ((py * w + px_) * 4) as usize;
                    for c in 0..3 {
                        let d = data[i + c] as i32;
                        data[i + c] = (d + (col[c] as i32 - d) * a / 255) as u8;
                    }
                }
            }
            pen += m.advance_width;
        }
    }
}

// ---------------------------------------------------------------- shape helpers
pub fn paint(c: [u8; 3], a: u8) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color_rgba8(c[0], c[1], c[2], a);
    p.anti_alias = true;
    p
}

pub fn rect_path(x: f64, y: f64, w: f64, h: f64) -> Option<Path> {
    Rect::from_xywh(x as f32, y as f32, w.max(0.0001) as f32, h.max(0.0001) as f32).map(PathBuilder::from_rect)
}

pub fn rrect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<Path> {
    let r = r.min(w / 2.0).min(h / 2.0);
    let mut b = PathBuilder::new();
    b.move_to(x + r, y);
    b.line_to(x + w - r, y);
    b.quad_to(x + w, y, x + w, y + r);
    b.line_to(x + w, y + h - r);
    b.quad_to(x + w, y + h, x + w - r, y + h);
    b.line_to(x + r, y + h);
    b.quad_to(x, y + h, x, y + h - r);
    b.line_to(x, y + r);
    b.quad_to(x, y, x + r, y);
    b.close();
    b.finish()
}

pub fn fill(pm: &mut Pixmap, path: &Option<Path>, p: &Paint, t: Transform) {
    if let Some(path) = path { pm.fill_path(path, p, FillRule::Winding, t, None); }
}

pub fn stroke(pm: &mut Pixmap, path: &Option<Path>, p: &Paint, w: f32, dash: Option<(f32, f32)>, t: Transform) {
    if let Some(path) = path {
        let mut s = Stroke { width: w, ..Default::default() };
        if let Some((a, b)) = dash { s.dash = StrokeDash::new(vec![a, b], 0.0); }
        pm.stroke_path(path, p, &s, t, None);
    }
}

// ---------------------------------------------------------------- scene
pub struct DragVis { pub id: u64, pub pos: [f64; 2], pub scale: f64 }

pub struct SceneView<'a> {
    pub pics: &'a [Pic],
    pub cfg: &'a Cfg,
    pub npages: usize,
    pub selected: &'a [u64],
    pub exporting: bool,
    pub ppm: f64,            // screen pixels per mm (sizes of handles, hairlines)
    pub vis: [f64; 4],       // visible scene rect, for culling
    pub drag: Option<DragVis>,
    pub hint: Option<[f64; 4]>,
    pub rubber: Option<[f64; 4]>,
}

/// `base` maps scene mm to pixels.
pub fn draw_scene(pm: &mut Pixmap, fonts: &mut Fonts, base: Transform, sv: &SceneView) {
    let ppm = sv.ppm.max(0.01);
    for k in 0..sv.npages {
        let top = k as f64 * (A4_H + PAGE_GAP);
        if top > sv.vis[1] + sv.vis[3] || top + A4_H + 12.0 < sv.vis[1] { continue; }
        let t = base.pre_translate(0.0, top as f32);
        if !sv.exporting {
            fill(pm, &rect_path(1.2, 1.2, A4_W, A4_H), &paint([0, 0, 0], 70), t);
        }
        fill(pm, &rect_path(0.0, 0.0, A4_W, A4_H), &paint([255, 255, 255], 255), t);
        if sv.exporting { continue; }
        if sv.cfg.guides {
            let m = sv.cfg.margin;
            stroke(pm, &rect_path(m, m, A4_W - 2.0 * m, A4_H - 2.0 * m), &paint([150, 150, 150], 140),
                   (1.0 / ppm) as f32, Some((4.0 / ppm as f32, 3.0 / ppm as f32)), t);
        }
        let s = base.sx;
        let label = format!("Page {}", k + 1);
        let px = 4.2 * s;
        let wd = fonts.width(&label, px);
        fonts.draw(pm, t.tx + (A4_W as f32 * s - wd) / 2.0, t.ty + (A4_H as f32 + 1.5 + 4.0) * s, px, [215, 215, 215], &label);
        if k == 0 && sv.pics.is_empty() {
            for (n, line) in ["Ctrl+V to paste an image", "(or copy images with", "'Auto-capture clipboard' on)"].iter().enumerate() {
                let px = 7.0 * s;
                let wd = fonts.width(line, px);
                fonts.draw(pm, t.tx + (A4_W as f32 * s - wd) / 2.0, t.ty + (A4_H as f32 / 2.0 - 8.0 + n as f32 * 9.0) * s,
                           px, [150, 150, 150], line);
            }
        }
    }
    for i in z_order(sv.pics) {
        let p = &sv.pics[i];
        let selected = !sv.exporting && sv.selected.contains(&p.id);
        let (mut g, mut k, mut op) = (p.geom(), 1.0, 1.0f32);
        if let Some(d) = &sv.drag {
            if d.id == p.id {
                if p.free && d.scale != 1.0 { g = p.rect; }
                if d.pos[0].is_finite() { g[0] = d.pos[0]; g[1] = d.pos[1]; op = 0.8; }
                k = d.scale;
            }
        }
        let r = (g[2] * g[2] + g[3] * g[3]).sqrt() * k / 2.0 + 4.0;
        let (cx, cy) = (g[0] + g[2] / 2.0, g[1] + g[3] / 2.0);
        if cx + r < sv.vis[0] || cx - r > sv.vis[0] + sv.vis[2] || cy + r < sv.vis[1] || cy - r > sv.vis[1] + sv.vis[3] { continue; }
        draw_pic(pm, fonts, base, sv, p, g, k, op, selected, ppm);
    }
    if let Some(h) = sv.hint {
        fill(pm, &rect_path(h[0], h[1], h[2], h[3]), &paint(ACCENT, 255), base);
    }
    if let Some(r) = sv.rubber {
        fill(pm, &rect_path(r[0], r[1], r[2], r[3]), &paint(ACCENT, 40), base);
        stroke(pm, &rect_path(r[0], r[1], r[2], r[3]), &paint(ACCENT, 255), (1.0 / ppm) as f32, None, base);
    }
}

fn draw_pic(pm: &mut Pixmap, fonts: &mut Fonts, base: Transform, sv: &SceneView, p: &Pic, g: [f64; 4], k: f64,
            opacity: f32, selected: bool, ppm: f64) {
    let [x, y, w, h] = g;
    let deg = if p.free { p.fine as f32 } else { 0.0 };
    let t = base.pre_translate((x + w / 2.0) as f32, (y + h / 2.0) as f32).pre_rotate(deg)
        .pre_scale(k as f32, k as f32).pre_translate(-(w / 2.0) as f32, -(h / 2.0) as f32);
    let odd = p.odd();
    let (dw, dh) = if odd { (h, w) } else { (w, h) };
    let c = p.crop;
    // screen pixels per source pixel decides which mip level to sample
    let scale = base.sx as f64 * k * dw / ((c[2] - c[0]) * p.iw()).max(1e-6);
    let (lp, ratio) = p.img.level(scale);
    let (lw, lh) = (lp.width() as f64, lp.height() as f64);
    let _ = ratio;
    let (sx, sy, sw, sh) = (c[0] * lw, c[1] * lh, (c[2] - c[0]) * lw, (c[3] - c[1]) * lh);
    let it = t.pre_translate((w / 2.0) as f32, (h / 2.0) as f32).pre_rotate(90.0 * p.total_rot() as f32)
        .pre_translate(-(dw / 2.0) as f32, -(dh / 2.0) as f32)
        .pre_scale((dw / sw.max(1e-6)) as f32, (dh / sh.max(1e-6)) as f32)
        .pre_translate(-sx as f32, -sy as f32);
    let q = if scale * ratio > 1.2 { FilterQuality::Bicubic } else { FilterQuality::Bilinear };
    let mut pp = Paint::default();
    pp.anti_alias = true;
    pp.shader = Pattern::new(lp.as_ref(), SpreadMode::Pad, q, opacity, Transform::identity());
    if let Some(r) = Rect::from_xywh(sx as f32, sy as f32, sw as f32, sh as f32) {
        pm.fill_rect(r, &pp, it, None);
    }
    let outline = rect_path(0.0, 0.0, w, h);
    if sv.cfg.border {
        let bw = if sv.exporting { 0.2 } else { (0.2f64).max(0.9 / ppm / k) };
        stroke(pm, &outline, &paint([70, 70, 70], (opacity * 255.0) as u8), bw as f32, None, t);
    }
    if !sv.exporting && sv.cfg.guard {
        let fl = p.flags(sv.cfg);
        if !fl.is_empty() {
            let txt = format!("! {}", fl.join(" / "));
            let px = (3.0 * base.sx as f64 * k) as f32;
            let tw = (fonts.width(&txt, px) as f64 / (base.sx as f64 * k) + 2.6).min((w - 1.6).max(4.0));
            fill(pm, &rrect_path(0.8, 0.8, tw as f32, 4.8, 0.8), &paint([230, 110, 0], 235), t);
            let mut pt = [tiny_skia::Point::from_xy(2.0, 4.2)];
            t.map_points(&mut pt);
            fonts.draw(pm, pt[0].x, pt[0].y, px, [255, 255, 255], &txt);
        }
    }
    if selected {
        let dash = if p.free { Some((6.0 / ppm as f32, 4.0 / ppm as f32)) } else { None };
        stroke(pm, &outline, &paint(ACCENT, 255), (2.0 / ppm / k) as f32, dash, t);
        let hs = 6.0 / ppm.max(0.3);
        for (cx, cy) in [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)] {
            let r = rect_path(cx * w - hs, cy * h - hs, 2.0 * hs, 2.0 * hs);
            fill(pm, &r, &paint([255, 255, 255], 255), t);
            stroke(pm, &r, &paint(ACCENT, 255), (1.5 / ppm / k) as f32, None, t);
        }
    }
}
