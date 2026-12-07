//! Immediate-mode UI drawn straight onto the pixmap: toolbar, settings panel,
//! popup menu, crop overlay and the path prompt. Every frame it also records
//! the clickable regions (`app.hits`) that the input code uses.
use crate::app::*;
use crate::render::*;
use tiny_skia::{FillRule, FilterQuality, Paint, Pattern, Pixmap, Rect, SpreadMode, Transform};

const BG: [u8; 3] = [84, 86, 92];
const PANEL: [u8; 3] = [42, 44, 48];
const BAR: [u8; 3] = [52, 54, 59];
const FG: [u8; 3] = [226, 228, 232];
const DIM: [u8; 3] = [130, 134, 142];
const BTN: [u8; 3] = [68, 71, 78];
const HOVER: [u8; 3] = [88, 92, 102];

struct G<'a> { pm: &'a mut Pixmap, f: &'a mut Fonts, s: f32 }

impl G<'_> {
    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, c: [u8; 3], r: f32) {
        let s = self.s;
        fill(self.pm, &rrect_path(x * s, y * s, w * s, h * s, r * s), &paint(c, 255), Transform::identity());
    }
    fn line_rect(&mut self, x: f32, y: f32, w: f32, h: f32, c: [u8; 3]) {
        let s = self.s;
        stroke(self.pm, &rrect_path(x * s, y * s, w * s, h * s, 3.0 * s), &paint(c, 255), s, None, Transform::identity());
    }
    fn text(&mut self, x: f32, y: f32, h: f32, size: f32, c: [u8; 3], t: &str) {
        let s = self.s;
        self.f.draw(self.pm, x * s, (y + h / 2.0 + size * 0.36) * s, size * s, c, t);
    }
    fn width(&mut self, t: &str, size: f32) -> f32 { self.f.width(t, size * self.s) / self.s }
    fn hover(&self, app: &App, r: [f32; 4]) -> bool {
        app.mouse.0 >= r[0] && app.mouse.0 < r[0] + r[2] && app.mouse.1 >= r[1] && app.mouse.1 < r[1] + r[3]
    }
}

fn checked(app: &App, c: Cmd) -> Option<bool> {
    match c { Cmd::Capture => Some(app.capture), Cmd::Border => Some(app.cfg.border), Cmd::Guides => Some(app.cfg.guides), _ => None }
}

pub fn draw(app: &mut App, pm: &mut Pixmap, fonts: &mut Fonts, s: f32) {
    app.hits.clear();
    pm.fill(tiny_skia::Color::from_rgba8(BG[0], BG[1], BG[2], 255));
    let crop_id = if let Mode::Crop(c) = &app.mode { Some(c.id) } else { None };
    if crop_id.is_none() {
        let base = app.base_transform(s);
        let sv = app.scene_view();
        draw_scene(pm, fonts, base, &sv);
    }
    let mut g = G { pm, f: fonts, s };
    let (w, h) = app.win;
    if let Some(id) = crop_id { crop_overlay(app, &mut g, id); }
    panel(app, &mut g, w, h);
    toolbar(app, &mut g, w);
    // status bar
    g.rect(0.0, h - STATUS_H, w, STATUS_H, BAR, 0.0);
    let msg = if app.status.is_empty() { "Drag: reorder \u{b7} Shift+drag: float \u{b7} Double-click: crop \u{b7} Ctrl+wheel: zoom".to_string() } else { app.status.clone() };
    g.text(10.0, h - STATUS_H, STATUS_H, 12.0, if app.status.is_empty() { DIM } else { FG }, &msg);
    let sw = g.width(&app.stats, 12.0);
    g.text(w - sw - 10.0, h - STATUS_H, STATUS_H, 12.0, FG, &app.stats.clone());
    if let Some(m) = &app.menu { menu(app, &mut g, m.x, m.y, m.items); }
    if let Mode::Prompt(p) = &app.mode { prompt(&mut g, w, h, &p.label, &p.text); }
}

fn toolbar(app: &mut App, g: &mut G, w: f32) {
    g.rect(0.0, 0.0, w, TOOLBAR_H, BAR, 0.0);
    let items: [Option<Cmd>; 14] = [Some(Cmd::Menu), None, Some(Cmd::Paste), Some(Cmd::RotCw), Some(Cmd::Crop), Some(Cmd::Bigger),
        Some(Cmd::Smaller), Some(Cmd::Float), Some(Cmd::Delete), Some(Cmd::Undo), None, Some(Cmd::Pdf), Some(Cmd::CopyPage), Some(Cmd::Capture)];
    let mut x = 6.0;
    for it in items {
        let Some(c) = it else { x += 10.0; continue };
        let label = match c { Cmd::Menu => "Menu", Cmd::RotCw => "Rotate", Cmd::Pdf => "PDF", Cmd::CopyPage => "Copy page", Cmd::Capture => "Capture", c => c.label().trim_end_matches("...") };
        let label = if c == Cmd::Float { "Float" } else { label };
        let mark = checked(app, c).map(|v| if v { "\u{2611} " } else { "\u{2610} " }.to_string()).unwrap_or_default();
        let _ = mark;
        let text = match checked(app, c) { Some(true) => format!("[x] {}", label), Some(false) => format!("[ ] {}", label), None => label.to_string() };
        let bw = g.width(&text, 13.0) + 18.0;
        let r = [x, 5.0, bw, TOOLBAR_H - 10.0];
        let on = checked(app, c) == Some(true);
        g.rect(r[0], r[1], r[2], r[3], if g.hover(app, r) { HOVER } else if on { [58, 90, 130] } else { BTN }, 4.0);
        g.text(r[0] + 9.0, r[1], r[3], 13.0, FG, &text);
        app.hits.push(Hit { r, act: Act::Cmd(c) });
        x += bw + 4.0;
    }
}

fn panel(app: &mut App, g: &mut G, w: f32, h: f32) {
    let px = w - PANEL_W;
    g.rect(px, TOOLBAR_H, PANEL_W, h - TOOLBAR_H, PANEL, 0.0);
    let mut y = TOOLBAR_H + 10.0 + app.panel_scroll;
    let (x, iw) = (px + 12.0, PANEL_W - 24.0);
    let auto = app.cfg.auto_rows;
    let check = |app: &mut App, g: &mut G, y: &mut f32, label: &str, k: K| {
        let r = [x, *y, iw, 22.0];
        let v = k.get(&app.cfg) > 0.5;
        g.rect(x, *y + 4.0, 14.0, 14.0, if v { [ACCENT[0], ACCENT[1], ACCENT[2]] } else { BTN }, 3.0);
        if v { g.text(x + 2.0, *y + 4.0, 14.0, 12.0, [255, 255, 255], "x"); }
        g.text(x + 22.0, *y, 22.0, 12.5, FG, label);
        app.hits.push(Hit { r, act: Act::Toggle(k) });
        *y += 26.0;
    };
    let slider = |app: &mut App, g: &mut G, y: &mut f32, label: &str, k: K, dec: usize, on: bool| {
        let v = k.get(&app.cfg);
        let col = if on { FG } else { DIM };
        g.text(x, *y, 18.0, 12.5, col, &format!("{}: {:.*}", label, dec, v));
        let (lo, hi, _) = k.range();
        let t = ((v - lo) / (hi - lo)).clamp(0.0, 1.0) as f32;
        let tr = [x, *y + 20.0, iw, 14.0];
        g.rect(x, tr[1] + 5.0, iw, 4.0, BTN, 2.0);
        if on {
            g.rect(x, tr[1] + 5.0, iw * t, 4.0, [ACCENT[0], ACCENT[1], ACCENT[2]], 2.0);
            g.rect(x + iw * t - 6.0, tr[1] + 1.0, 12.0, 12.0, [235, 235, 240], 6.0);
            app.hits.push(Hit { r: tr, act: Act::Slide(k) });
        }
        *y += 40.0;
    };
    let stepper = |app: &mut App, g: &mut G, y: &mut f32, label: &str, k: K, dec: usize, on: bool| {
        let v = k.get(&app.cfg);
        let st = k.range().2;
        let col = if on { FG } else { DIM };
        g.text(x, *y, 24.0, 12.5, col, label);
        let vs = format!("{:.*}", dec, v);
        let (bx, vw) = (x + iw - 24.0 - 52.0 - 24.0, 52.0);
        let tw = g.width(&vs, 12.5);
        g.text(bx + 24.0 + (vw - tw) / 2.0, *y, 24.0, 12.5, col, &vs);
        for (dx, t, d) in [(0.0, "-", -st), (24.0 + vw, "+", st)] {
            let r = [bx + dx, *y, 24.0, 24.0];
            g.rect(r[0], r[1], r[2], r[3], if on && g.hover(app, r) { HOVER } else { BTN }, 4.0);
            g.text(r[0] + 8.0, r[1], 24.0, 14.0, col, t);
            if on { app.hits.push(Hit { r, act: Act::Step(k, d) }); }
        }
        *y += 30.0;
    };
    let button = |app: &mut App, g: &mut G, y: &mut f32, label: &str, c: Cmd| {
        let r = [x, *y, iw, 26.0];
        g.rect(r[0], r[1], r[2], r[3], if g.hover(app, r) { HOVER } else { BTN }, 4.0);
        let tw = g.width(label, 12.5);
        g.text(x + (iw - tw) / 2.0, *y, 26.0, 12.5, FG, label);
        app.hits.push(Hit { r, act: Act::Cmd(c) });
        *y += 32.0;
    };
    g.text(x, y, 18.0, 11.0, DIM, "LAYOUT");
    y += 22.0;
    check(app, g, &mut y, "Auto rows & columns (best fit)", K::AutoRows);
    slider(app, g, &mut y, "Preferred picture size (mm)", K::Ideal, 0, auto);
    slider(app, g, &mut y, "Rows per page", K::Rows, 1, !auto);
    slider(app, g, &mut y, "Gap (mm)", K::Gap, 1, true);
    slider(app, g, &mut y, "Page margin (mm)", K::Margin, 1, true);
    stepper(app, g, &mut y, "Max pictures per row", K::MaxRow, 0, true);
    stepper(app, g, &mut y, "Fit into pages (0 = any)", K::Pages, 0, auto);
    check(app, g, &mut y, "Smart order (ignore paste order)", K::Smart);
    check(app, g, &mut y, "Auto-rotate to fit", K::Autorot);
    button(app, g, &mut y, "Auto-rotate images now", Cmd::AutoRot);
    g.text(x, y, 18.0, 11.0, DIM, "PRINT CHECKS");
    y += 22.0;
    check(app, g, &mut y, "Warn: too small / low-res", K::Guard);
    stepper(app, g, &mut y, "Smallest text (%)", K::TextFrac, 1, true);
    stepper(app, g, &mut y, "Min body text (pt)", K::MinTextPt, 1, true);
    button(app, g, &mut y, "Select flagged pictures", Cmd::SelectFlagged);
    stepper(app, g, &mut y, "Fix up to (dpi)", K::FixDpi, 0, true);
    button(app, g, &mut y, "Fix low-res pictures", Cmd::Fix);
    y += 6.0;
    for l in ["Drag: reorder", "Shift+drag: float / overlap", "Corner drag: resize", "Double-click: crop",
              "R rotate \u{b7} F float \u{b7} +/- size", "Ctrl+wheel: zoom \u{b7} middle-drag: pan"] {
        g.text(x, y, 16.0, 11.5, DIM, l);
        y += 16.0;
    }
}

fn menu(app: &App, g: &mut G, mx: f32, my: f32, items: &[Option<Cmd>]) {
    let (w, ih) = (300.0, 26.0);
    let total: f32 = items.iter().map(|i| if i.is_some() { ih } else { 8.0 }).sum::<f32>() + 8.0;
    let x = mx.min(app.win.0 - w - 4.0).max(0.0);
    let y = my.min(app.win.1 - total - 4.0).max(0.0);
    g.rect(x - 1.0, y - 1.0, w + 2.0, total + 2.0, [20, 21, 24], 5.0);
    g.rect(x, y, w, total, [50, 52, 58], 5.0);
    let mut yy = y + 4.0;
    for it in items {
        match it {
            None => { g.rect(x + 8.0, yy + 3.0, w - 16.0, 1.0, [90, 93, 100], 0.0); yy += 8.0; }
            Some(c) => {
                let r = [x, yy, w, ih];
                if g.hover(app, r) { g.rect(x + 3.0, yy, w - 6.0, ih, [70, 100, 145], 4.0); }
                let m = match checked(app, *c) { Some(true) => "[x] ", Some(false) => "[ ] ", None => "" };
                g.text(x + 12.0, yy, ih, 13.0, FG, &format!("{}{}", m, c.label()));
                let sc = c.shortcut();
                let sw = g.width(sc, 12.0);
                g.text(x + w - sw - 12.0, yy, ih, 12.0, DIM, sc);
                yy += ih;
            }
        }
    }
}

fn prompt(g: &mut G, w: f32, h: f32, label: &str, text: &str) {
    let (bw, bh) = (620.0f32.min(w - 20.0), 118.0);
    let (x, y) = ((w - bw) / 2.0, h / 3.0);
    g.rect(x - 1.0, y - 1.0, bw + 2.0, bh + 2.0, [20, 21, 24], 6.0);
    g.rect(x, y, bw, bh, [50, 52, 58], 6.0);
    g.text(x + 16.0, y + 8.0, 24.0, 13.0, FG, label);
    g.rect(x + 16.0, y + 38.0, bw - 32.0, 32.0, [30, 31, 34], 4.0);
    g.line_rect(x + 16.0, y + 38.0, bw - 32.0, 32.0, [ACCENT[0], ACCENT[1], ACCENT[2]]);
    let shown: String = { let t: Vec<char> = text.chars().collect(); let n = 64; t[t.len().saturating_sub(n)..].iter().collect() };
    g.text(x + 26.0, y + 38.0, 32.0, 13.5, FG, &shown);
    let cw = g.width(&shown, 13.5);
    g.rect(x + 27.0 + cw, y + 45.0, 1.5, 18.0, FG, 0.0);
    g.text(x + 16.0, y + 82.0, 24.0, 12.0, DIM, "Enter = OK \u{b7} Esc = cancel \u{b7} ~/ is your home folder");
}

fn crop_overlay(app: &mut App, g: &mut G, id: u64) {
    let c = app.canvas();
    g.rect(c[0], c[1], c[2], c[3], [50, 52, 56], 0.0);
    let t = app.crop_target(id);
    let Mode::Crop(cs) = &app.mode else { return };
    let crop = cs.c;
    let Some(p) = app.pics.iter().find(|p| p.id == id) else { return };
    // the picture in its original orientation
    let (lp, _) = p.img.level(t[2] as f64 * g.s as f64 / p.iw());
    let (lw, lh) = (lp.width() as f32, lp.height() as f32);
    let mut pp = Paint::default();
    pp.shader = Pattern::new(lp.as_ref(), SpreadMode::Pad, FilterQuality::Bilinear, 1.0, Transform::identity());
    let tf = Transform::from_scale(g.s, g.s).pre_translate(t[0], t[1]).pre_scale(t[2] / lw, t[3] / lh);
    if let Some(r) = Rect::from_xywh(0.0, 0.0, lw, lh) { g.pm.fill_rect(r, &pp, tf, None); }
    let (l, r) = (t[0] + crop[0] as f32 * t[2], t[0] + crop[2] as f32 * t[2]);
    let (tp, bt) = (t[1] + crop[1] as f32 * t[3], t[1] + crop[3] as f32 * t[3]);
    let shade = |g: &mut G, x: f32, y: f32, w: f32, h: f32| {
        let s = g.s;
        if w > 0.0 && h > 0.0 { if let Some(r) = Rect::from_xywh(x * s, y * s, w * s, h * s) { g.pm.fill_rect(r, &paint([0, 0, 0], 150), Transform::identity(), None); } }
    };
    shade(g, t[0], t[1], t[2], tp - t[1]);
    shade(g, t[0], bt, t[2], t[1] + t[3] - bt);
    shade(g, t[0], tp, l - t[0], bt - tp);
    shade(g, r, tp, t[0] + t[2] - r, bt - tp);
    g.line_rect(l, tp, r - l, bt - tp, [ACCENT[0], ACCENT[1], ACCENT[2]]);
    let hs: Vec<(&str, f32, f32)> = vec![("", l, tp), ("", r, tp), ("", r, bt), ("", l, bt), ("", (l + r) / 2.0, tp), ("", (l + r) / 2.0, bt), ("", l, (tp + bt) / 2.0), ("", r, (tp + bt) / 2.0)];
    for (_, x, y) in hs { g.rect(x - 5.0, y - 5.0, 10.0, 10.0, [255, 255, 255], 1.0); }
    g.text(c[0] + 12.0, c[1] + c[3] - 46.0, 36.0, 12.5, DIM, "Crop (original orientation): drag the edges to cut ads / watermarks");
    let by = c[1] + c[3] - 40.0;
    let mut bx = c[0] + c[2] - 12.0;
    for (label, act) in [("Apply", Act::CropApply), ("Cancel", Act::CropCancel), ("Reset", Act::CropReset)] {
        let bw = g.width(label, 13.0) + 28.0;
        bx -= bw;
        let r = [bx, by, bw, 30.0];
        let col = if matches!(act, Act::CropApply) { [ACCENT[0], ACCENT[1], ACCENT[2]] } else if g.hover(app, r) { HOVER } else { BTN };
        g.rect(r[0], r[1], r[2], r[3], col, 4.0);
        g.text(r[0] + 14.0, r[1], 30.0, 13.0, [255, 255, 255], label);
        app.hits.push(Hit { r, act });
        bx -= 8.0;
    }
    let _ = FillRule::Winding;
}
