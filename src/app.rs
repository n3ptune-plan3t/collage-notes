//! Application state and every user action. Knows nothing about Wayland, so
//! the same code runs in the window and in headless export mode.
use crate::imgops::{decode, jpeg_bytes, png_bytes, signature};
use crate::layout::{layout_all, optimize_rotations, Cache};
use crate::model::*;
use crate::pdf::{write_pdf, z_order};
use crate::render::{draw_scene, DragVis, Fonts, SceneView};
use cursor_icon::CursorIcon;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tiny_skia::{Pixmap, Transform};

pub const TOOLBAR_H: f32 = 38.0;
pub const STATUS_H: f32 = 26.0;
pub const PANEL_W: f32 = 262.0;

// ------------------------------------------------------------------ commands
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Cmd {
    Menu, Open, Save, SaveAs, Pdf, Print, CopyPage, Quit, Paste, Undo, Delete, SelectAll, Unfloat,
    RotCw, RotCcw, AutoRot, Crop, Fix, Bigger, Smaller, Float, Earlier, Later, Front, Back,
    TiltR, TiltL, ZoomIn, ZoomOut, Fit, Capture, Border, Guides, SelectFlagged,
}

impl Cmd {
    pub fn label(self) -> &'static str {
        use Cmd::*;
        match self {
            Menu => "Menu", Open => "Open...", Save => "Save", SaveAs => "Save as...", Pdf => "Export PDF...",
            Print => "Print...", CopyPage => "Copy page to clipboard", Quit => "Quit", Paste => "Paste image",
            Undo => "Undo", Delete => "Delete", SelectAll => "Select all", Unfloat => "Return all floating to flow",
            RotCw => "Rotate right", RotCcw => "Rotate left", AutoRot => "Auto-rotate images to fit (once)",
            Crop => "Crop...", Fix => "Fix low-res pictures", Bigger => "Bigger", Smaller => "Smaller",
            Float => "Float / back to flow", Earlier => "Move earlier", Later => "Move later",
            Front => "Bring to front", Back => "Send to back", TiltR => "Tilt right 5\u{b0}", TiltL => "Tilt left 5\u{b0}",
            ZoomIn => "Zoom in", ZoomOut => "Zoom out", Fit => "Fit page width", Capture => "Auto-capture clipboard",
            Border => "Frames around images", Guides => "Margin guides", SelectFlagged => "Select flagged pictures",
        }
    }
    pub fn shortcut(self) -> &'static str {
        use Cmd::*;
        match self {
            Open => "Ctrl+O", Save => "Ctrl+S", SaveAs => "Ctrl+Shift+S", Pdf => "Ctrl+E", Print => "Ctrl+P",
            CopyPage => "Ctrl+Shift+C", Quit => "Ctrl+Q", Paste => "Ctrl+V", Undo => "Ctrl+Z", Delete => "Del",
            SelectAll => "Ctrl+A", RotCw => "R", RotCcw => "Shift+R", AutoRot => "Ctrl+Shift+R", Crop => "C",
            Fix => "Ctrl+Shift+F", Bigger => "+", Smaller => "-", Float => "F", Earlier => "Ctrl+Left",
            Later => "Ctrl+Right", Front => "]", Back => "[", TiltR => ".", TiltL => ",", ZoomIn => "Ctrl++",
            ZoomOut => "Ctrl+-", Fit => "Ctrl+0", _ => "",
        }
    }
}

pub const FILE_MENU: &[Option<Cmd>] = &[
    Some(Cmd::Open), Some(Cmd::Save), Some(Cmd::SaveAs), None, Some(Cmd::Pdf), Some(Cmd::Print), Some(Cmd::CopyPage),
    None, Some(Cmd::Paste), Some(Cmd::Undo), Some(Cmd::SelectAll), Some(Cmd::Unfloat), None,
    Some(Cmd::AutoRot), Some(Cmd::Fix), Some(Cmd::SelectFlagged), None, Some(Cmd::ZoomIn), Some(Cmd::ZoomOut),
    Some(Cmd::Fit), Some(Cmd::Border), Some(Cmd::Guides), None, Some(Cmd::Quit),
];
pub const ITEM_MENU: &[Option<Cmd>] = &[
    Some(Cmd::Crop), Some(Cmd::Fix), Some(Cmd::RotCw), Some(Cmd::RotCcw), None, Some(Cmd::Bigger), Some(Cmd::Smaller),
    None, Some(Cmd::Float), Some(Cmd::Earlier), Some(Cmd::Later), Some(Cmd::Front), Some(Cmd::Back), None, Some(Cmd::Delete),
];

// ------------------------------------------------------------------ settings keys
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum K { AutoRows, Ideal, Rows, Gap, Margin, MaxRow, Pages, Smart, Autorot, Guard, TextFrac, MinTextPt, FixDpi }

impl K {
    pub fn get(self, c: &Cfg) -> f64 {
        let b = |v: bool| if v { 1.0 } else { 0.0 };
        match self {
            K::AutoRows => b(c.auto_rows), K::Ideal => c.ideal_side, K::Rows => c.rows, K::Gap => c.gap,
            K::Margin => c.margin, K::MaxRow => c.max_row as f64, K::Pages => c.pages as f64, K::Smart => b(c.smart),
            K::Autorot => b(c.autorot), K::Guard => b(c.guard), K::TextFrac => c.text_frac,
            K::MinTextPt => c.min_text_pt, K::FixDpi => c.fix_dpi,
        }
    }
    pub fn set(self, c: &mut Cfg, v: f64) {
        match self {
            K::AutoRows => c.auto_rows = v > 0.5, K::Ideal => c.ideal_side = v, K::Rows => c.rows = v,
            K::Gap => c.gap = v, K::Margin => c.margin = v, K::MaxRow => c.max_row = v.round() as usize,
            K::Pages => c.pages = v.round() as usize, K::Smart => c.smart = v > 0.5, K::Autorot => c.autorot = v > 0.5,
            K::Guard => c.guard = v > 0.5, K::TextFrac => c.text_frac = v, K::MinTextPt => c.min_text_pt = v,
            K::FixDpi => c.fix_dpi = v,
        }
    }
    /// (min, max, step)
    pub fn range(self) -> (f64, f64, f64) {
        match self {
            K::Ideal => (40.0, 140.0, 1.0), K::Rows => (2.0, 8.0, 0.1), K::Gap => (-6.0, 10.0, 0.1),
            K::Margin => (3.0, 25.0, 0.1), K::MaxRow => (1.0, 8.0, 1.0), K::Pages => (0.0, 30.0, 1.0),
            K::TextFrac => (0.0, 6.0, 0.1), K::MinTextPt => (4.0, 14.0, 0.5), K::FixDpi => (100.0, 300.0, 10.0),
            _ => (0.0, 1.0, 1.0),
        }
    }
    pub fn set_clamped(self, c: &mut Cfg, v: f64) {
        let (lo, hi, st) = self.range();
        self.set(c, ((v / st).round() * st).clamp(lo, hi));
    }
}

// ------------------------------------------------------------------ input
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Key { Char(char), Delete, Left, Right, Escape, Enter, Backspace, Insert, Other }

#[derive(Clone, Copy, Default, Debug)]
#[allow(dead_code)]
pub struct Mods { pub ctrl: bool, pub shift: bool, pub alt: bool }

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Btn { Left, Middle, Right }

#[derive(Clone, Copy, Debug)]
pub enum Act { Cmd(Cmd), Toggle(K), Slide(K), Step(K, f64), CropApply, CropReset, CropCancel }

pub struct Hit { pub r: [f32; 4], pub act: Act }

pub enum Effect { Paste, CopyPng(Vec<u8>), Quit }

pub enum PromptKind { Open, Save, Pdf }
pub struct Prompt { pub label: String, pub text: String, pub kind: PromptKind, pub fresh: bool }
pub struct CropState { pub id: u64, pub c: [f64; 4], pub drag: Option<(&'static str, (f32, f32), [f64; 4])> }
pub enum Mode { Normal, Crop(CropState), Prompt(Prompt) }

#[derive(PartialEq, Clone, Copy)]
enum DM { Move, Resize, Rubber, Pan }
struct Drag { id: u64, mode: DM, p0: (f64, f64), s0: (f32, f32), pos0: [f64; 2], moved: bool, k: f64, undone: bool,
              ctr: (f64, f64), d0: f64, r0: [f64; 4], pos: [f64; 2], shift: bool, ctrl: bool, view0: (f64, f64) }

pub struct Menu { pub x: f32, pub y: f32, pub items: &'static [Option<Cmd>] }

#[derive(Serialize, Deserialize)]
struct PicMeta { #[serde(flatten)] st: PicState, file: String }
#[derive(Serialize, Deserialize)]
struct Meta { version: u32, cfg: Cfg, pics: Vec<PicMeta> }

// ------------------------------------------------------------------ app
pub struct App {
    pub pics: Vec<Pic>,
    pub cfg: Cfg,
    pub cache: Cache,
    pub selected: Vec<u64>,
    pub npages: usize,
    pub ppm: f64,
    pub x0: f64,
    pub y0: f64,
    pub fit: bool,
    pub win: (f32, f32),
    pub mode: Mode,
    pub menu: Option<Menu>,
    pub capture: bool,
    pub status: String,
    status_until: Option<Instant>,
    pub stats: String,
    pub effects: Vec<Effect>,
    pub hits: Vec<Hit>,
    pub mouse: (f32, f32),
    pub panel_scroll: f32,
    pub cursor: CursorIcon,
    pub dirty: bool,
    pub path: Option<PathBuf>,
    undo: Vec<Vec<Pic>>,
    next_id: u64,
    drag: Option<Drag>,
    slide: Option<K>,
    hint: Option<[f64; 4]>,
    rubber: Option<[f64; 4]>,
    last_click: Option<(Instant, f32, f32)>,
    last_sig: Option<u64>,
    self_clip_until: Option<Instant>,
    relayout_at: Option<Instant>,
    pub quit: bool,
}

fn expand(p: &str) -> PathBuf {
    match (p.strip_prefix("~/"), std::env::var("HOME")) {
        (Some(rest), Ok(h)) => PathBuf::from(h).join(rest),
        _ => PathBuf::from(p),
    }
}

impl App {
    pub fn new() -> App {
        let mut a = App {
            pics: vec![], cfg: Cfg::default(), cache: Cache::default(), selected: vec![], npages: 1, ppm: 3.0, x0: 0.0,
            y0: -14.0, fit: true, win: (1180.0, 860.0), mode: Mode::Normal, menu: None, capture: false,
            status: String::new(), status_until: None, stats: String::new(), effects: vec![], hits: vec![],
            mouse: (0.0, 0.0), panel_scroll: 0.0, cursor: CursorIcon::Default, dirty: true, path: None, undo: vec![],
            next_id: 1, drag: None, slide: None, hint: None, rubber: None, last_click: None, last_sig: None,
            self_clip_until: None, relayout_at: None, quit: false,
        };
        a.relayout();
        a
    }

    pub fn say(&mut self, msg: impl Into<String>, secs: u64) {
        self.status = msg.into();
        self.status_until = Some(Instant::now() + Duration::from_secs(secs));
        self.dirty = true;
    }

    /// Canvas rectangle (logical px): x, y, w, h.
    pub fn canvas(&self) -> [f32; 4] {
        [0.0, TOOLBAR_H, (self.win.0 - PANEL_W).max(100.0), (self.win.1 - TOOLBAR_H - STATUS_H).max(100.0)]
    }

    /// Called every loop iteration: runs due work, returns when to wake next.
    pub fn tick(&mut self) -> Option<Duration> {
        let now = Instant::now();
        let mut next: Option<Duration> = None;
        if let Some(t) = self.relayout_at {
            if t <= now { self.relayout_at = None; self.relayout(); } else { next = Some(t - now); }
        }
        if let Some(t) = self.status_until {
            if t <= now { self.status_until = None; self.status.clear(); self.dirty = true; }
            else { next = Some(next.map_or(t - now, |n| n.min(t - now))); }
        }
        next
    }

    fn schedule_relayout(&mut self, ms: u64) { self.relayout_at = Some(Instant::now() + Duration::from_millis(ms)); }

    // ---- view -----------------------------------------------------------
    pub fn on_resize(&mut self, w: f32, h: f32) {
        self.win = (w, h);
        if self.fit { self.fit_width(); } else { self.clamp_view(); }
        self.dirty = true;
    }
    pub fn fit_width(&mut self) {
        let c = self.canvas();
        self.fit = true;
        self.ppm = (((c[2] - 30.0) as f64) / (A4_W + 8.0)).max(0.8);
        self.x0 = A4_W / 2.0 - c[2] as f64 / self.ppm / 2.0;
        self.clamp_view();
    }
    fn zoom(&mut self, f: f64, at: Option<(f32, f32)>) {
        let c = self.canvas();
        let (ax, ay) = at.unwrap_or((c[0] + c[2] / 2.0, c[1] + c[3] / 2.0));
        let (sx, sy) = self.to_scene(ax, ay);
        self.fit = false;
        self.ppm = (self.ppm * f).clamp(0.8, 25.0);
        self.x0 = sx - (ax - c[0]) as f64 / self.ppm;
        self.y0 = sy - (ay - c[1]) as f64 / self.ppm;
        self.clamp_view();
    }
    pub fn scene_h(&self) -> f64 { self.npages as f64 * (A4_H + PAGE_GAP) + 8.0 }
    fn clamp_view(&mut self) {
        let c = self.canvas();
        let (vw, vh) = (c[2] as f64 / self.ppm, c[3] as f64 / self.ppm);
        let (sw, sh) = (A4_W + 28.0, self.scene_h());
        self.x0 = if vw >= sw { A4_W / 2.0 - vw / 2.0 } else { self.x0.clamp(-14.0, -14.0 + sw - vw) };
        self.y0 = if vh >= sh { -14.0 } else { self.y0.clamp(-14.0, -14.0 + sh - vh) };
    }
    pub fn to_scene(&self, x: f32, y: f32) -> (f64, f64) {
        let c = self.canvas();
        (self.x0 + (x - c[0]) as f64 / self.ppm, self.y0 + (y - c[1]) as f64 / self.ppm)
    }
    pub fn base_transform(&self, s: f32) -> Transform {
        let c = self.canvas();
        Transform::from_scale(s, s).pre_translate(c[0], c[1]).pre_scale(self.ppm as f32, self.ppm as f32)
            .pre_translate(-self.x0 as f32, -self.y0 as f32)
    }
    fn ensure_visible(&mut self, id: u64) {
        let Some(p) = self.pics.iter().find(|p| p.id == id) else { return };
        let g = p.geom();
        let c = self.canvas();
        let (vw, vh) = (c[2] as f64 / self.ppm, c[3] as f64 / self.ppm);
        let m = 30.0 / self.ppm;
        if g[1] < self.y0 + m { self.y0 = g[1] - m; }
        if g[1] + g[3] > self.y0 + vh - m { self.y0 = g[1] + g[3] + m - vh; }
        if g[0] < self.x0 + m { self.x0 = g[0] - m; }
        if g[0] + g[2] > self.x0 + vw - m { self.x0 = g[0] + g[2] + m - vw; }
        self.clamp_view();
    }

    pub fn scene_view(&self) -> SceneView<'_> {
        let c = self.canvas();
        let drag = self.drag.as_ref().filter(|d| matches!(d.mode, DM::Move | DM::Resize)).map(|d| DragVis {
            id: d.id, pos: if d.moved && d.mode == DM::Move { d.pos } else { [f64::NAN, 0.0] },
            scale: if d.mode == DM::Resize { d.k } else { 1.0 } });
        SceneView { pics: &self.pics, cfg: &self.cfg, npages: self.npages, selected: &self.selected, exporting: false,
                    ppm: self.ppm, vis: [self.x0, self.y0, c[2] as f64 / self.ppm, c[3] as f64 / self.ppm], drag,
                    hint: self.hint, rubber: self.rubber }
    }

    // ---- model plumbing ------------------------------------------------------
    fn push_undo(&mut self) {
        self.undo.push(self.pics.clone());
        if self.undo.len() > 60 { self.undo.remove(0); }
    }
    pub fn do_undo(&mut self) {
        if let Some(s) = self.undo.pop() {
            self.pics = s;
            self.selected.retain(|id| self.pics.iter().any(|p| p.id == *id));
            self.relayout();
        }
    }
    pub fn relayout(&mut self) {
        let mut n = layout_all(&mut self.pics, &mut self.cfg, &mut self.cache);
        let pitch = A4_H + PAGE_GAP;
        for p in self.pics.iter().filter(|p| p.free) {
            n = n.max((((p.rect[1] + p.rect[3] / 2.0).max(0.0)) / pitch).floor() as usize + 1);
        }
        self.npages = n;
        let mut t = format!("{} images \u{b7} {} page{}", self.pics.len(), n, if n == 1 { "" } else { "s" });
        if self.cfg.auto_rows && !self.pics.is_empty() { t += &format!(" \u{b7} auto {:.1} rows", self.cfg.rows_used); }
        let bad = if self.cfg.guard { self.pics.iter().filter(|p| !p.flags(&self.cfg).is_empty()).count() } else { 0 };
        if bad > 0 { t += &format!(" \u{b7} ! {} too small/hard to read", bad); }
        self.stats = t;
        if self.fit { self.fit_width(); } else { self.clamp_view(); }
        self.dirty = true;
    }
    pub fn selected_idx(&self) -> Vec<usize> {
        (0..self.pics.len()).filter(|&i| self.selected.contains(&self.pics[i].id)).collect()
    }
    fn each_selected(&mut self, f: impl Fn(&mut Pic)) {
        let sel = self.selected_idx();
        if sel.is_empty() { return; }
        self.push_undo();
        for i in sel { f(&mut self.pics[i]); }
        self.relayout();
    }

    // ---- commands -------------------------------------------------------------
    pub fn run(&mut self, cmd: Cmd) {
        use Cmd::*;
        self.menu = None;
        match cmd {
            Menu => { self.menu = Some(self::Menu { x: 4.0, y: TOOLBAR_H, items: FILE_MENU }); }
            Open => self.prompt("Open project (.collage) or image path:", "", PromptKind::Open),
            Save => if let Some(p) = self.path.clone() { self.save_project(p) } else { self.run(SaveAs) },
            SaveAs => {
                let d = self.path.as_ref().map(|p| p.display().to_string()).unwrap_or("notes.collage".into());
                self.prompt("Save project as:", &d, PromptKind::Save)
            }
            Pdf => self.prompt("Export PDF to:", "notes.pdf", PromptKind::Pdf),
            Print => self.print(),
            CopyPage => self.copy_page(),
            Quit => { self.quit = true; self.effects.push(Effect::Quit); }
            Paste => self.effects.push(Effect::Paste),
            Undo => self.do_undo(),
            Delete => {
                let sel = self.selected.clone();
                if !sel.is_empty() { self.push_undo(); self.pics.retain(|p| !sel.contains(&p.id)); self.selected.clear(); self.relayout(); }
            }
            SelectAll => { self.selected = self.pics.iter().map(|p| p.id).collect(); self.dirty = true; }
            Unfloat => if self.pics.iter().any(|p| p.free) {
                self.push_undo();
                for p in &mut self.pics { p.free = false; }
                self.relayout();
            },
            RotCw => self.rotate(1),
            RotCcw => self.rotate(-1),
            AutoRot => self.auto_rotate_now(),
            Crop => self.crop_selected(),
            Fix => self.fix_lowres(),
            Bigger => self.scale_sel(1.15),
            Smaller => self.scale_sel(1.0 / 1.15),
            Float => self.each_selected(|p| { if p.free { p.free = false } else { p.rect = p.geom(); p.free = true } }),
            Earlier => self.move_order(-1),
            Later => self.move_order(1),
            Front | Back => {
                let zs: Vec<i64> = self.pics.iter().map(|q| q.z).collect();
                let (mx, mn) = (zs.iter().max().copied().unwrap_or(0), zs.iter().min().copied().unwrap_or(0));
                self.each_selected(move |p| p.z = if cmd == Front { mx + 1 } else { mn - 1 });
            }
            TiltR => self.tilt(5.0),
            TiltL => self.tilt(-5.0),
            ZoomIn => self.zoom(1.25, None),
            ZoomOut => self.zoom(0.8, None),
            Fit => self.fit_width(),
            Capture => self.set_capture(!self.capture),
            Border => { self.cfg.border = !self.cfg.border; self.dirty = true; }
            Guides => { self.cfg.guides = !self.cfg.guides; self.dirty = true; }
            SelectFlagged => {
                self.selected = self.pics.iter().filter(|p| !p.flags(&self.cfg).is_empty()).map(|p| p.id).collect();
                let n = self.selected.len();
                self.say(format!("{} picture{} flagged (too small or low resolution)", n, if n == 1 { "" } else { "s" }), 5);
            }
        }
        self.dirty = true;
    }

    fn rotate(&mut self, d: i32) {
        self.each_selected(|p| {
            p.rot90 = (p.rot90 + p.auto_rot + d).rem_euclid(4);
            p.auto_rot = 0;
            p.lock_rot = true;
            if p.free { p.refit_free(); }
        });
    }
    fn scale_sel(&mut self, k: f64) {
        self.each_selected(|p| {
            if p.free {
                let [x, y, w, h] = p.rect;
                p.rect = [x + w / 2.0 - w * k / 2.0, y + h / 2.0 - h * k / 2.0, w * k, h * k];
            } else { p.weight = (p.weight * k).clamp(0.25, 4.0); }
        });
    }
    fn tilt(&mut self, d: f64) {
        self.each_selected(|p| {
            if !p.free { p.rect = p.geom(); p.free = true; }
            p.fine = (p.fine + d).rem_euclid(360.0);
        });
    }
    fn auto_rotate_now(&mut self) {
        if self.pics.iter().filter(|p| !p.free).count() < 2 { return; }
        self.push_undo();
        let n = optimize_rotations(&mut self.pics, &mut self.cfg, &mut self.cache);
        if n == 0 { self.undo.pop(); }
        self.relayout();
        self.say(if n > 0 { format!("Rotated {} image{} to fit better (Ctrl+Z to undo)", n, if n == 1 { "" } else { "s" }) }
                 else { "Layout is already a good fit - nothing rotated".into() }, 5);
    }
    fn fix_lowres(&mut self) {
        let todo: Vec<usize> = (0..self.pics.len()).filter(|&i| self.pics[i].dpi() < self.cfg.min_dpi).collect();
        if todo.is_empty() { return self.say("No low-resolution pictures to fix", 4); }
        self.push_undo();
        let target = self.cfg.fix_dpi.max(self.cfg.min_dpi * 1.05);
        let n = todo.iter().filter(|&&i| self.pics[i].fix_lowres(target)).count();
        self.relayout();
        let left = todo.iter().filter(|&&i| self.pics[i].dpi() < self.cfg.min_dpi).count();
        let mut m = format!("Enlarged + sharpened {} picture{}", n, if n == 1 { "" } else { "s" });
        if left > 0 { m += &format!(" \u{b7} {} still below {} dpi: print them smaller or use a bigger source", left, self.cfg.min_dpi as i64); }
        self.say(m, 8);
    }
    /// Make the current on-screen order the real order, then stop auto-ordering.
    fn commit_order(&mut self) {
        if !self.cfg.smart { return; }
        let slots: Vec<usize> = (0..self.pics.len()).filter(|&i| !self.pics[i].free).collect();
        if self.cfg.order.len() == slots.len() {
            let old = self.pics.clone();
            for (slot, id) in slots.iter().zip(self.cfg.order.clone()) {
                if let Some(p) = old.iter().find(|p| p.id == id) { self.pics[*slot] = p.clone(); }
            }
        }
        self.cfg.smart = false;
    }
    fn move_order(&mut self, d: i64) {
        self.commit_order();
        let sel = self.selected_idx();
        if sel.len() != 1 { return; }
        let i = sel[0] as i64;
        let mut j = i + d;
        while j >= 0 && (j as usize) < self.pics.len() && self.pics[j as usize].free { j += d; }
        if j >= 0 && (j as usize) < self.pics.len() {
            self.push_undo();
            self.pics.swap(i as usize, j as usize);
            self.relayout();
        }
    }
    fn crop_selected(&mut self) {
        let sel = self.selected_idx();
        if sel.len() == 1 {
            let p = &self.pics[sel[0]];
            self.mode = Mode::Crop(CropState { id: p.id, c: p.crop, drag: None });
            self.menu = None;
            self.dirty = true;
        }
    }
    fn drop_target(&self, pt: (f64, f64), exclude: u64) -> Option<(usize, bool)> {
        let cand: Vec<usize> = (0..self.pics.len()).filter(|&i| !self.pics[i].free && self.pics[i].id != exclude && self.pics[i].cell.is_some()).collect();
        let d2 = |i: usize| { let c = self.pics[i].cell.unwrap(); (pt.0 - (c[0] + c[2] / 2.0)).powi(2) + (pt.1 - (c[1] + c[3] / 2.0)).powi(2) };
        let best = cand.into_iter().min_by(|&a, &b| d2(a).partial_cmp(&d2(b)).unwrap())?;
        let [x, y, w, h] = self.pics[best].cell.unwrap();
        let before = if (pt.1 - (y + h / 2.0)).abs() < h / 2.0 { pt.0 < x + w / 2.0 } else { pt.1 < y + h / 2.0 };
        Some((best, before))
    }
    fn reorder_to(&mut self, id: u64, pt: (f64, f64)) {
        self.commit_order();
        if let Some((best, before)) = self.drop_target(pt, id) {
            let bid = self.pics[best].id;
            if let Some(from) = self.pics.iter().position(|p| p.id == id) {
                let p = self.pics.remove(from);
                let i = self.pics.iter().position(|q| q.id == bid).unwrap();
                self.pics.insert(if before { i } else { i + 1 }, p);
            }
        }
        self.relayout();
    }

    // ---- adding pictures ----------------------------------------------------
    pub fn add_images(&mut self, imgs: Vec<crate::imgops::Img>) -> bool {
        if imgs.is_empty() { return false; }
        self.push_undo();
        let mut last = 0;
        for im in imgs {
            last = self.next_id;
            self.pics.push(Pic::new(self.next_id, im));
            self.next_id += 1;
        }
        self.relayout();
        self.selected = vec![last];
        self.ensure_visible(last);
        true
    }
    /// Encoded image bytes (clipboard / drop). Returns true if something was added.
    pub fn add_bytes(&mut self, data: &[u8]) -> bool {
        match decode(data) { Some(im) => self.add_images(vec![im]), None => false }
    }
    pub fn add_uri_list(&mut self, text: &str) -> bool {
        let mut imgs = vec![];
        for line in text.lines().map(str::trim).filter(|l| l.starts_with("file://")) {
            let path = percent_decode(&line[7..]);
            if path.ends_with(".collage") { self.open_project(PathBuf::from(&path)); continue; }
            if let Some(im) = std::fs::read(&path).ok().and_then(|b| decode(&b)) { imgs.push(im); }
        }
        self.add_images(imgs)
    }
    pub fn add_path(&mut self, p: &str) {
        let pb = expand(p);
        if p.ends_with(".collage") { return self.open_project(pb); }
        match std::fs::read(&pb).ok().and_then(|b| decode(&b)) {
            Some(im) => { self.add_images(vec![im]); }
            None => self.say(format!("Cannot read image: {}", p), 5),
        }
    }
    pub fn clip_data(&mut self, mime: &str, data: &[u8], from_capture: bool) {
        if mime == "text/uri-list" { if !self.add_uri_list(&String::from_utf8_lossy(data)) { self.say("No image in the clipboard", 3); } return; }
        if from_capture {
            let Some(im) = decode(data) else { return };
            let sig = signature(&im.pm);
            if self.last_sig == Some(sig) { return; }
            self.last_sig = Some(sig);
            self.add_images(vec![im]);
        } else if !self.add_bytes(data) { self.say("No image in the clipboard", 3); }
    }
    pub fn set_capture(&mut self, on: bool) {
        self.capture = on;
        self.last_sig = None;
        self.say(if on { "Auto-capture ON - copy images anywhere (Wayland: window must be focused)" } else { "Auto-capture off" }, 4);
    }
    /// True while we are the clipboard owner (ignore our own "copy page").
    pub fn capture_allowed(&self) -> bool {
        self.capture && self.self_clip_until.map_or(true, |t| Instant::now() > t)
    }

    // ---- output ---------------------------------------------------------------
    pub fn page_png(&mut self, k: usize, fonts: &mut Fonts) -> Vec<u8> {
        let mut pm = Pixmap::new(1654, 2339).unwrap();
        pm.fill(tiny_skia::Color::WHITE);
        let s = 1654.0 / A4_W as f32;
        let top = k as f64 * (A4_H + PAGE_GAP);
        let base = Transform::from_scale(s, s).pre_translate(0.0, -top as f32);
        let sv = SceneView { pics: &self.pics, cfg: &self.cfg, npages: self.npages, selected: &[], exporting: true, ppm: s as f64,
                             vis: [0.0, top, A4_W, A4_H], drag: None, hint: None, rubber: None };
        draw_scene(&mut pm, fonts, base, &sv);
        png_bytes(&pm)
    }
    fn copy_page(&mut self) {
        let c = self.canvas();
        let mid = self.y0 + c[3] as f64 / self.ppm / 2.0;
        let k = ((mid / (A4_H + PAGE_GAP)).floor().max(0.0) as usize).min(self.npages - 1);
        self.effects.push(Effect::CopyPng(vec![k as u8])); // wl layer renders (it owns the fonts)
        self.self_clip_until = Some(Instant::now() + Duration::from_millis(1200));
        self.say(format!("Page {} copied to clipboard", k + 1), 4);
    }
    pub fn export_pdf(&mut self, path: &str) {
        let pb = expand(path);
        let data = write_pdf(&self.pics, self.npages, &self.cfg);
        match std::fs::write(&pb, data) {
            Ok(_) => self.say(format!("Saved {}", pb.display()), 5),
            Err(e) => self.say(format!("Cannot write {}: {}", pb.display(), e), 6),
        }
    }
    fn print(&mut self) {
        let tmp = std::env::temp_dir().join(format!("collage-notes-{}.pdf", std::process::id()));
        if std::fs::write(&tmp, write_pdf(&self.pics, self.npages, &self.cfg)).is_err() { return self.say("Cannot write temporary PDF", 5); }
        match std::process::Command::new("lp").arg(&tmp).spawn() {
            Ok(_) => self.say("Sent to the default printer (lp)", 5),
            Err(_) => self.say(format!("No 'lp' found - use Export PDF instead ({})", tmp.display()), 8),
        }
    }

    // ---- project files (same .collage zip format as the Python version) --------
    pub fn save_project(&mut self, path: PathBuf) {
        use std::io::Write;
        let res = (|| -> Result<(), String> {
            let f = std::fs::File::create(&path).map_err(|e| e.to_string())?;
            let mut z = zip::ZipWriter::new(f);
            let opt = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
            let mut metas = vec![];
            for (i, p) in self.pics.iter().enumerate() {
                let name = format!("img{:03}.jpg", i);
                z.start_file(&name, opt).map_err(|e| e.to_string())?;
                z.write_all(&jpeg_bytes(&p.img.pm, 95)).map_err(|e| e.to_string())?;
                metas.push(PicMeta { st: p.state(), file: name });
            }
            z.start_file("project.json", opt).map_err(|e| e.to_string())?;
            let meta = Meta { version: 1, cfg: self.cfg.clone(), pics: metas };
            z.write_all(serde_json::to_string(&meta).map_err(|e| e.to_string())?.as_bytes()).map_err(|e| e.to_string())?;
            z.finish().map_err(|e| e.to_string())?;
            Ok(())
        })();
        match res {
            Ok(_) => { self.say(format!("Saved {}", path.display()), 4); self.path = Some(path); }
            Err(e) => self.say(format!("Save failed: {}", e), 6),
        }
    }
    pub fn open_project(&mut self, path: PathBuf) {
        use std::io::Read;
        let res = (|| -> Result<(Meta, Vec<Vec<u8>>), String> {
            let mut z = zip::ZipArchive::new(std::fs::File::open(&path).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
            let mut js = String::new();
            z.by_name("project.json").map_err(|e| e.to_string())?.read_to_string(&mut js).map_err(|e| e.to_string())?;
            let meta: Meta = serde_json::from_str(&js).map_err(|e| e.to_string())?;
            let mut blobs = vec![];
            for p in &meta.pics {
                let mut b = vec![];
                z.by_name(&p.file).map_err(|e| e.to_string())?.read_to_end(&mut b).map_err(|e| e.to_string())?;
                blobs.push(b);
            }
            Ok((meta, blobs))
        })();
        match res {
            Ok((meta, blobs)) => {
                let mut pics = vec![];
                for (m, b) in meta.pics.iter().zip(blobs) {
                    if let Some(im) = decode(&b) {
                        let mut p = Pic::new(self.next_id, im);
                        self.next_id += 1;
                        p.set_state(&m.st);
                        pics.push(p);
                    }
                }
                self.cfg = meta.cfg;
                self.pics = pics;
                self.undo.clear();
                self.selected.clear();
                self.path = Some(path);
                self.relayout();
            }
            Err(e) => self.say(format!("Open failed: {}", e), 6),
        }
    }
    fn prompt(&mut self, label: &str, text: &str, kind: PromptKind) {
        self.mode = Mode::Prompt(Prompt { label: label.into(), text: text.into(), kind, fresh: true });
        self.dirty = true;
    }

    // ---- keyboard -------------------------------------------------------------
    pub fn on_key(&mut self, key: Key, m: Mods, text: Option<&str>) {
        self.dirty = true;
        if let Mode::Prompt(p) = &mut self.mode {
            match key {
                Key::Escape => self.mode = Mode::Normal,
                Key::Backspace => { if p.fresh { p.text.clear(); } else { p.text.pop(); } p.fresh = false; }
                Key::Enter => {
                    let (t, kind) = (p.text.trim().to_string(), match p.kind { PromptKind::Open => 0, PromptKind::Save => 1, PromptKind::Pdf => 2 });
                    self.mode = Mode::Normal;
                    if !t.is_empty() {
                        match kind { 0 => self.add_path(&t), 1 => self.save_project(expand(&t)), _ => self.export_pdf(&t) }
                    }
                }
                _ => if !m.ctrl { if let Some(t) = text {
                    let t: String = t.chars().filter(|c| !c.is_control()).collect();
                    if !t.is_empty() { if p.fresh { p.text.clear(); p.fresh = false; } p.text.push_str(&t); }
                } },
            }
            return;
        }
        if let Mode::Crop(_) = &self.mode {
            match key {
                Key::Escape => self.mode = Mode::Normal,
                Key::Enter => self.crop_apply(),
                _ => {}
            }
            return;
        }
        if key == Key::Escape { self.menu = None; self.selected.clear(); return; }
        use Cmd::*;
        let c = match key {
            Key::Delete => Some(Delete),
            Key::Left if m.ctrl => Some(Earlier),
            Key::Right if m.ctrl => Some(Later),
            Key::Insert if m.shift => Some(Paste),
            Key::Char(ch) => match (m.ctrl, m.shift, ch.to_ascii_lowercase()) {
                (true, false, 'o') => Some(Open), (true, false, 's') => Some(Save), (true, true, 's') => Some(SaveAs),
                (true, _, 'e') => Some(Pdf), (true, _, 'p') => Some(Print), (true, true, 'c') => Some(CopyPage),
                (true, _, 'q') => Some(Quit), (true, false, 'v') => Some(Paste), (true, false, 'z') => Some(Undo),
                (true, false, 'a') => Some(SelectAll), (true, true, 'r') => Some(AutoRot), (true, true, 'f') => Some(Fix),
                (true, _, '+') | (true, _, '=') => Some(ZoomIn), (true, _, '-') => Some(ZoomOut), (true, _, '0') => Some(Fit),
                (false, false, 'r') => Some(RotCw), (false, true, 'r') => Some(RotCcw), (false, _, 'c') => Some(Crop),
                (false, _, 'f') => Some(Float), (false, _, '+') | (false, _, '=') => Some(Bigger), (false, _, '-') => Some(Smaller),
                (false, _, ']') => Some(Front), (false, _, '[') => Some(Back), (false, _, '.') => Some(TiltR), (false, _, ',') => Some(TiltL),
                _ => None,
            },
            _ => None,
        };
        if let Some(c) = c { self.run(c); }
    }

    // ---- pointer --------------------------------------------------------------
    pub fn item_at(&self, x: f64, y: f64) -> Option<u64> {
        for &i in z_order(&self.pics).iter().rev() {
            let p = &self.pics[i];
            let g = p.geom();
            let (mut px, mut py) = (x - (g[0] + g[2] / 2.0), y - (g[1] + g[3] / 2.0));
            if p.free && p.fine != 0.0 { // undo the tilt
                let (s, c) = (-p.fine).to_radians().sin_cos();
                (px, py) = (px * c - py * s, px * s + py * c);
            }
            let hs = if self.selected.contains(&p.id) { 6.0 / self.ppm.max(0.3) } else { 0.0 };
            if px.abs() <= g[2] / 2.0 + hs && py.abs() <= g[3] / 2.0 + hs { return Some(p.id); }
        }
        None
    }
    fn on_handle(&self, id: u64, x: f64, y: f64) -> bool {
        let Some(p) = self.pics.iter().find(|p| p.id == id) else { return false };
        let g = p.geom();
        let (mut px, mut py) = (x - (g[0] + g[2] / 2.0), y - (g[1] + g[3] / 2.0));
        if p.free && p.fine != 0.0 {
            let (s, c) = (-p.fine).to_radians().sin_cos();
            (px, py) = (px * c - py * s, px * s + py * c);
        }
        let hs = 6.0 / self.ppm.max(0.3) * 1.3;
        (px.abs() - g[2] / 2.0).abs() <= hs && (py.abs() - g[3] / 2.0).abs() <= hs
    }

    pub fn pointer_move(&mut self, x: f32, y: f32, m: Mods) {
        self.mouse = (x, y);
        self.dirty = true;
        if let Mode::Crop(_) = self.mode { return self.crop_move(x, y); }
        if let Some(k) = self.slide { return self.slider_to(k, x); }
        let Some(d) = self.drag.as_ref() else {
            self.cursor = CursorIcon::Default;
            return;
        };
        let (mode, p0, id) = (d.mode, d.p0, d.id);
        let pt = self.to_scene(x, y);
        let (dx, dy) = (pt.0 - p0.0, pt.1 - p0.1);
        match mode {
            DM::Pan => {
                let d = self.drag.as_ref().unwrap();
                let (sx, sy) = (d.s0.0, d.s0.1);
                self.fit = false;
                self.x0 = d.view0.0 - (x - sx) as f64 / self.ppm;
                self.y0 = d.view0.1 - (y - sy) as f64 / self.ppm;
                self.clamp_view();
                self.cursor = CursorIcon::Grabbing;
            }
            DM::Rubber => {
                let (a, b) = (p0, pt);
                self.rubber = Some([a.0.min(b.0), a.1.min(b.1), (a.0 - b.0).abs(), (a.1 - b.1).abs()]);
            }
            DM::Move => {
                let pos0 = self.drag.as_ref().unwrap().pos0;
                let moved = self.drag.as_ref().unwrap().moved;
                if !moved && (dx.abs() + dy.abs()) * self.ppm < 5.0 { return; }
                if !moved { self.push_undo(); }
                let free = self.pics.iter().find(|p| p.id == id).map_or(false, |p| p.free);
                self.hint = None;
                if !free && !m.shift {
                    if let Some((best, before)) = self.drop_target(pt, id) {
                        let c = self.pics[best].cell.unwrap();
                        self.hint = Some([(if before { c[0] } else { c[0] + c[2] }) - 0.7, c[1], 1.4, c[3]]);
                    }
                }
                let d = self.drag.as_mut().unwrap();
                d.moved = true;
                d.shift = m.shift;
                d.pos = [pos0[0] + dx, pos0[1] + dy];
            }
            DM::Resize => {
                let d = self.drag.as_ref().unwrap();
                let dd = ((pt.0 - d.ctr.0).powi(2) + (pt.1 - d.ctr.1).powi(2)).sqrt();
                let (k, undone, r0) = ((dd / d.d0).max(0.2), d.undone, d.r0);
                if !undone { self.push_undo(); }
                let free = self.pics.iter().find(|p| p.id == id).map_or(false, |p| p.free);
                if free {
                    let [x0, y0, w, h] = r0;
                    if let Some(p) = self.pics.iter_mut().find(|p| p.id == id) {
                        p.rect = [x0 + w / 2.0 - w * k / 2.0, y0 + h / 2.0 - h * k / 2.0, w * k, h * k];
                    }
                }
                let d = self.drag.as_mut().unwrap();
                d.k = if free { 1.0 } else { k };
                d.undone = true;
            }
        }
    }

    pub fn pointer_down(&mut self, b: Btn, x: f32, y: f32, m: Mods) {
        self.mouse = (x, y);
        self.dirty = true;
        if let Mode::Prompt(_) = self.mode { return; }
        if let Mode::Crop(_) = self.mode { return self.crop_down(x, y); }
        if self.menu.is_some() { return self.menu_click(x, y); }
        let c = self.canvas();
        let in_canvas = x >= c[0] && x < c[0] + c[2] && y >= c[1] && y < c[1] + c[3];
        if !in_canvas {
            if b == Btn::Left {
                let hit = self.hits.iter().rev().find(|h| x >= h.r[0] && x < h.r[0] + h.r[2] && y >= h.r[1] && y < h.r[1] + h.r[3]).map(|h| (h.act, h.r));
                if let Some((act, r)) = hit { self.do_act(act, x, r); }
            }
            return;
        }
        let pt = self.to_scene(x, y);
        match b {
            Btn::Middle => {
                self.drag = Some(Drag { id: 0, mode: DM::Pan, p0: pt, s0: (x, y), pos0: [0.0; 2], moved: true, k: 1.0, undone: false,
                                        ctr: pt, d0: 1.0, r0: [0.0; 4], pos: [0.0; 2], shift: false, ctrl: false, view0: (self.x0, self.y0) });
            }
            Btn::Right => {
                if let Some(id) = self.item_at(pt.0, pt.1) {
                    if !self.selected.contains(&id) { self.selected = vec![id]; }
                    self.menu = Some(Menu { x, y, items: ITEM_MENU });
                }
            }
            Btn::Left => {
                let now = Instant::now();
                let dbl = self.last_click.map_or(false, |(t, lx, ly)| now.duration_since(t).as_millis() < 400 && (lx - x).abs() + (ly - y).abs() < 6.0);
                self.last_click = Some((now, x, y));
                let single = if self.selected.len() == 1 { Some(self.selected[0]) } else { None };
                let id = single.filter(|&s| self.on_handle(s, pt.0, pt.1)).or_else(|| self.item_at(pt.0, pt.1));
                let mut d = Drag { id: id.unwrap_or(0), mode: DM::Rubber, p0: pt, s0: (x, y), pos0: [0.0; 2], moved: false, k: 1.0, undone: false,
                                   ctr: pt, d0: 1.0, r0: [0.0; 4], pos: [0.0; 2], shift: m.shift, ctrl: m.ctrl, view0: (0.0, 0.0) };
                if let Some(id) = id {
                    if dbl { self.selected = vec![id]; self.drag = None; return self.run(Cmd::Crop); }
                    if m.ctrl { if let Some(i) = self.selected.iter().position(|s| *s == id) { self.selected.remove(i); } else { self.selected.push(id); } }
                    else if !self.selected.contains(&id) { self.selected = vec![id]; }
                    let p = self.pics.iter().find(|p| p.id == id).unwrap();
                    let g = p.geom();
                    d.mode = DM::Move;
                    d.pos0 = [g[0], g[1]];
                    d.ctr = (g[0] + g[2] / 2.0, g[1] + g[3] / 2.0);
                    d.d0 = ((pt.0 - d.ctr.0).powi(2) + (pt.1 - d.ctr.1).powi(2)).sqrt().max(1e-3);
                    d.r0 = p.rect;
                    if self.selected.len() == 1 && single == Some(id) && self.on_handle(id, pt.0, pt.1) { d.mode = DM::Resize; }
                } else if !m.ctrl { self.selected.clear(); }
                self.drag = Some(d);
            }
        }
    }

    pub fn pointer_up(&mut self, b: Btn, x: f32, y: f32, m: Mods) {
        self.dirty = true;
        if let Mode::Crop(c) = &mut self.mode { c.drag = None; return; }
        if b == Btn::Left { self.slide = None; }
        let Some(d) = self.drag.take() else { return };
        if (b == Btn::Middle) != (d.mode == DM::Pan) { self.drag = Some(d); return; }
        self.hint = None;
        self.rubber = None;
        let pt = self.to_scene(x, y);
        match d.mode {
            DM::Move if d.moved => {
                let free = self.pics.iter().find(|p| p.id == d.id).map_or(false, |p| p.free);
                if free {
                    if let Some(p) = self.pics.iter_mut().find(|p| p.id == d.id) { p.rect[0] = d.pos[0]; p.rect[1] = d.pos[1]; }
                    self.relayout();
                } else if m.shift {
                    if let Some(p) = self.pics.iter_mut().find(|p| p.id == d.id) {
                        let g = p.geom();
                        p.free = true;
                        p.rect = [d.pos[0], d.pos[1], g[2], g[3]];
                    }
                    self.relayout();
                } else { self.reorder_to(d.id, pt); }
            }
            DM::Resize if (d.k - 1.0).abs() > 1e-3 => {
                if let Some(p) = self.pics.iter_mut().find(|p| p.id == d.id) { if !p.free { p.weight = (p.weight * d.k).clamp(0.25, 4.0); } }
                self.relayout();
            }
            DM::Resize => self.relayout(),
            DM::Rubber => {
                let (a, bb) = (d.p0, pt);
                let r = [a.0.min(bb.0), a.1.min(bb.1), a.0.max(bb.0), a.1.max(bb.1)];
                let hit: Vec<u64> = self.pics.iter().filter(|p| {
                    let g = p.geom();
                    g[0] < r[2] && g[0] + g[2] > r[0] && g[1] < r[3] && g[1] + g[3] > r[1]
                }).map(|p| p.id).collect();
                if (r[2] - r[0]) * self.ppm > 3.0 || (r[3] - r[1]) * self.ppm > 3.0 {
                    if !d.ctrl { self.selected.clear(); }
                    for id in hit { if !self.selected.contains(&id) { self.selected.push(id); } }
                }
            }
            _ => {}
        }
    }

    pub fn scroll(&mut self, dx: f32, dy: f32, m: Mods) {
        self.dirty = true;
        let (x, y) = self.mouse;
        let c = self.canvas();
        if x >= c[0] + c[2] {
            self.panel_scroll = (self.panel_scroll - dy * 2.0).min(0.0);
        } else if m.ctrl {
            self.zoom(1.0015f64.powf(-dy as f64 * 4.0), Some((x, y)));
        } else {
            self.y0 += dy as f64 * 0.25 / self.ppm * 4.0;
            self.x0 += dx as f64 / self.ppm;
            self.clamp_view();
        }
    }

    // ---- UI actions -------------------------------------------------------------
    fn do_act(&mut self, act: Act, x: f32, r: [f32; 4]) {
        match act {
            Act::Cmd(c) => self.run(c),
            Act::Toggle(k) => { let v = k.get(&self.cfg); k.set(&mut self.cfg, 1.0 - v); self.schedule_relayout(10); }
            Act::Slide(k) => { self.slide = Some(k); self.slider_to(k, x); let _ = r; }
            Act::Step(k, d) => { let v = k.get(&self.cfg); k.set_clamped(&mut self.cfg, v + d); self.schedule_relayout(10); }
            Act::CropApply => self.crop_apply(),
            Act::CropReset => if let Mode::Crop(c) = &mut self.mode { c.c = [0.0, 0.0, 1.0, 1.0] },
            Act::CropCancel => self.mode = Mode::Normal,
        }
    }
    fn slider_to(&mut self, k: K, x: f32) {
        // find the track rect recorded for this slider
        let tr = self.hits.iter().find(|h| matches!(h.act, Act::Slide(kk) if kk == k)).map(|h| h.r);
        if let Some(r) = tr {
            let t = ((x - r[0]) / r[2]).clamp(0.0, 1.0) as f64;
            let (lo, hi, _) = k.range();
            k.set_clamped(&mut self.cfg, lo + (hi - lo) * t);
            self.schedule_relayout(40);
        }
    }
    fn menu_click(&mut self, x: f32, y: f32) {
        if let Some(m) = self.menu.take() {
            let (w, ih) = (300.0, 26.0);
            let mut yy = m.y + 4.0;
            for it in m.items {
                let h = if it.is_some() { ih } else { 8.0 };
                if let Some(c) = it { if x >= m.x && x < m.x + w && y >= yy && y < yy + h { return self.run(*c); } }
                yy += h;
            }
        }
    }

    // ---- crop mode ------------------------------------------------------------
    pub fn crop_target(&self, id: u64) -> [f32; 4] {
        let c = self.canvas();
        let Some(p) = self.pics.iter().find(|p| p.id == id) else { return c };
        let (iw, ih) = (p.iw() as f32, p.ih() as f32);
        let s = ((c[2] - 24.0) / iw).min((c[3] - 24.0 - 52.0) / ih);
        [c[0] + (c[2] - iw * s) / 2.0, c[1] + (c[3] - 52.0 - ih * s) / 2.0, iw * s, ih * s]
    }
    fn crop_handles(t: [f32; 4], c: [f64; 4]) -> Vec<(&'static str, f32, f32)> {
        let (l, r) = (t[0] + c[0] as f32 * t[2], t[0] + c[2] as f32 * t[2]);
        let (tp, bt) = (t[1] + c[1] as f32 * t[3], t[1] + c[3] as f32 * t[3]);
        let (cx, cy) = ((l + r) / 2.0, (tp + bt) / 2.0);
        vec![("tl", l, tp), ("tr", r, tp), ("br", r, bt), ("bl", l, bt), ("t", cx, tp), ("b", cx, bt), ("l", l, cy), ("r", r, cy)]
    }
    fn crop_down(&mut self, x: f32, y: f32) {
        let hit = self.hits.iter().rev().find(|h| x >= h.r[0] && x < h.r[0] + h.r[2] && y >= h.r[1] && y < h.r[1] + h.r[3]).map(|h| h.act);
        if let Some(a) = hit { return self.do_act(a, x, [0.0; 4]); }
        let id = if let Mode::Crop(c) = &self.mode { c.id } else { return };
        let t = self.crop_target(id);
        if let Mode::Crop(cs) = &mut self.mode {
            let mut name = None;
            for (n, hx, hy) in Self::crop_handles(t, cs.c) { if (x - hx).abs() <= 10.0 && (y - hy).abs() <= 10.0 { name = Some(n); break; } }
            if name.is_none() {
                let (l, r) = (t[0] + cs.c[0] as f32 * t[2], t[0] + cs.c[2] as f32 * t[2]);
                let (tp, bt) = (t[1] + cs.c[1] as f32 * t[3], t[1] + cs.c[3] as f32 * t[3]);
                if x >= l && x <= r && y >= tp && y <= bt { name = Some("move"); }
            }
            if let Some(n) = name { cs.drag = Some((n, (x, y), cs.c)); }
        }
    }
    fn crop_move(&mut self, x: f32, y: f32) {
        let id = if let Mode::Crop(c) = &self.mode { c.id } else { return };
        let t = self.crop_target(id);
        let Mode::Crop(cs) = &mut self.mode else { return };
        let Some((mode, p0, c0)) = cs.drag else {
            let mut icon = CursorIcon::Default;
            for (n, hx, hy) in Self::crop_handles(t, cs.c) {
                if (x - hx).abs() <= 10.0 && (y - hy).abs() <= 10.0 {
                    icon = match n { "tl" | "br" => CursorIcon::NwseResize, "tr" | "bl" => CursorIcon::NeswResize,
                                     "t" | "b" => CursorIcon::NsResize, _ => CursorIcon::EwResize };
                }
            }
            self.cursor = icon;
            return;
        };
        let (dx, dy) = (((x - p0.0) / t[2]) as f64, ((y - p0.1) / t[3]) as f64);
        let cl = |v: f64, a: f64, b: f64| v.clamp(a, b.max(a));
        let (mut c, mn) = (c0, 0.04);
        if mode == "move" {
            let (w, h) = (c0[2] - c0[0], c0[3] - c0[1]);
            let (nx, ny) = (cl(c0[0] + dx, 0.0, 1.0 - w), cl(c0[1] + dy, 0.0, 1.0 - h));
            c = [nx, ny, nx + w, ny + h];
        } else {
            if mode.contains('l') { c[0] = cl(c0[0] + dx, 0.0, c0[2] - mn); }
            if mode.contains('r') { c[2] = cl(c0[2] + dx, c0[0] + mn, 1.0); }
            if mode.contains('t') { c[1] = cl(c0[1] + dy, 0.0, c0[3] - mn); }
            if mode.contains('b') { c[3] = cl(c0[3] + dy, c0[1] + mn, 1.0); }
        }
        cs.c = c;
    }
    fn crop_apply(&mut self) {
        let Mode::Crop(cs) = &self.mode else { return };
        let (id, c) = (cs.id, cs.c);
        self.mode = Mode::Normal;
        self.push_undo();
        if let Some(p) = self.pics.iter_mut().find(|p| p.id == id) {
            p.crop = c.map(|v| v.clamp(0.0, 1.0));
            if p.free { p.refit_free(); }
        }
        self.relayout();
    }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() + 0 && i + 2 <= b.len() - 1 + 0 {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) { out.push(v); i += 3; continue; }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
