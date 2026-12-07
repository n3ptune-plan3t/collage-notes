//! Layout engine: justified rows that fill A4 pages, rows-per-page search,
//! smart ordering and rotation. A faithful port of the original Python.
use crate::model::*;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::time::Instant;

/// Split pictures (in order) into rows whose height is close to T*weight.
/// Every row is stretched to exactly fill width `w`. Returns (i, j, height).
pub fn justify(asp: &[f64], wts: &[f64], w: f64, g: f64, t: f64, hmax: f64, maxrow: usize) -> Vec<(usize, usize, f64)> {
    let n = asp.len();
    let mut s = vec![0.0];
    for a in asp { s.push(s[s.len() - 1] + a); }
    let inf = 1e18;
    let (mut best, mut prev) = (vec![inf; n + 1], vec![0usize; n + 1]);
    best[0] = 0.0;
    for j in 1..=n {
        let mut wm = 0.0f64;
        for i in (j.saturating_sub(maxrow)..j).rev() {
            wm = wm.max(wts[i]);
            let h = (w - (j - i - 1) as f64 * g) / (s[j] - s[i]);
            let tt = t * wm;
            let mut c = ((h - tt) / tt).powi(2) + 0.03;
            if h > hmax { c += 4.0 * ((h - hmax) / tt).powi(2); }
            let v = best[i] + c;
            if v < best[j] { best[j] = v; prev[j] = i; }
        }
    }
    let (mut rows, mut j) = (vec![], n);
    while j > 0 {
        let i = prev[j];
        let h = (w - (j - i - 1) as f64 * g) / (s[j] - s[i]);
        rows.push((i, j, h.min(hmax)));
        j = i;
    }
    rows.reverse();
    rows
}

fn rows_height(rows: &[(usize, usize, f64)], g: f64) -> f64 {
    rows.iter().map(|r| r.2).sum::<f64>() + g * (rows.len() as f64 - 1.0)
}

/// Assign `.cell` to every flowing picture (`auto` = indices into `pics`).
/// Returns the number of pages.
pub fn compute_layout(pics: &mut [Pic], auto: &[usize], cfg: &Cfg) -> usize {
    if auto.is_empty() { return 1; }
    let (m, g) = (cfg.margin, cfg.gap);
    let (w, hp) = (A4_W - 2.0 * m, A4_H - 2.0 * m);
    let asp: Vec<f64> = auto.iter().map(|&i| pics[i].aspect()).collect();
    let wts: Vec<f64> = auto.iter().map(|&i| pics[i].weight).collect();
    let hmax = hp * 0.8;
    let t = (hp - g * (cfg.rows - 1.0)) / cfg.rows;

    let rows = justify(&asp, &wts, w, g, t, hmax, cfg.max_row);
    let (mut pages, mut cur, mut used) = (vec![], vec![], 0.0f64);
    for &(i, j, h) in &rows { // greedy pagination by rows
        let mut need = h + if cur.is_empty() { 0.0 } else { g };
        if !cur.is_empty() && used + need > hp + 1e-6 {
            let c: &Vec<(usize, usize, f64)> = &cur;
            pages.push((c[0].0, c[c.len() - 1].1));
            cur = vec![];
            used = 0.0;
            need = h;
        }
        cur.push((i, j, h));
        used += need;
    }
    pages.push((cur[0].0, cur[cur.len() - 1].1));

    let np = pages.len();
    for (pi, &(lo, hi)) in pages.iter().enumerate() { // refit each page to fill it
        let last = pi == np - 1;
        let (sa, sw) = (&asp[lo..hi], &wts[lo..hi]);
        let attempt = |t: f64| {
            let r = justify(sa, sw, w, g, t, hmax, cfg.max_row);
            let h = rows_height(&r, g);
            (r, h)
        };
        let top = t * if last { 1.35 } else { 2.2 };
        let (mut r, tot) = attempt(top);
        if tot > hp {
            let (mut lo_t, mut hi_t) = (t * 0.15, top);
            r = attempt(lo_t).0;
            for _ in 0..16 {
                let mid = (lo_t + hi_t) / 2.0;
                let (rr, tt) = attempt(mid);
                if tt <= hp { lo_t = mid; r = rr; } else { hi_t = mid; }
            }
        }
        let mut y = pi as f64 * (A4_H + PAGE_GAP) + m;
        for &(i, j, h) in &r {
            let widths: Vec<f64> = (i..j).map(|k| asp[lo + k] * h).collect();
            let mut x = m + (w - (widths.iter().sum::<f64>() + g * (j - i - 1) as f64)) / 2.0;
            for (k, wd) in (i..j).zip(widths) {
                pics[auto[lo + k]].cell = Some([x, y, wd, h]);
                x += wd + g;
            }
            y += h + g;
        }
    }
    np
}

fn sd_of(v: &[f64]) -> f64 {
    let mean = v.iter().sum::<f64>() / v.len() as f64;
    (v.iter().map(|a| (a - mean).powi(2)).sum::<f64>() / v.len() as f64).sqrt()
}
fn cell(p: &Pic) -> [f64; 4] { p.cell.unwrap_or([0.0; 4]) }

fn layout_score(pics: &[Pic], auto: &[usize], npages: usize) -> f64 {
    let areas: Vec<f64> = auto.iter().map(|&i| (cell(&pics[i])[2] * cell(&pics[i])[3]).max(1.0).ln()).collect();
    npages as f64 * 10.0 + sd_of(&areas)
}

/// Lower = better: few pages, every picture close to the target row height,
/// similar sizes and no half-empty last page.
fn fit_score(pics: &[Pic], auto: &[usize], npages: usize, cfg: &Cfg) -> f64 {
    let (m, g) = (cfg.margin, cfg.gap);
    let hp = A4_H - 2.0 * m;
    let t = (hp - g * (cfg.rows - 1.0)) / cfg.rows;
    let n = auto.len() as f64;
    let dev = auto.iter().map(|&i| (cell(&pics[i])[3] / (t * pics[i].weight)).max(1e-3).ln().powi(2)).sum::<f64>() / n;
    let areas: Vec<f64> = auto.iter().map(|&i| (cell(&pics[i])[2] * cell(&pics[i])[3]).max(1.0).ln()).collect();
    let y0 = (npages - 1) as f64 * (A4_H + PAGE_GAP) + m;
    let bottom = auto.iter().map(|&i| cell(&pics[i])[1] + cell(&pics[i])[3]).fold(f64::MIN, f64::max);
    let waste = (1.0 - (bottom - y0) / hp).max(0.0);
    npages as f64 * 10.0 + 2.0 * dev + sd_of(&areas) + waste
}

/// Score used by "Auto rows": judged against an absolute preferred size (mm),
/// so different row counts compare fairly.
fn auto_score(pics: &[Pic], auto: &[usize], npages: usize, cfg: &Cfg) -> f64 {
    let n = auto.len() as f64;
    let sides: Vec<f64> = auto.iter().map(|&i| (cell(&pics[i])[2] * cell(&pics[i])[3]).max(1.0).sqrt()).collect();
    let dev = sides.iter().map(|s| (s / cfg.ideal_side).ln().powi(2)).sum::<f64>() / n;
    let small = sides.iter().map(|s| (1.0 - s / cfg.min_side).max(0.0).powi(2)).sum::<f64>() / n;
    let la: Vec<f64> = sides.iter().map(|s| 2.0 * s.ln()).collect();
    let hp = A4_H - 2.0 * cfg.margin;
    let y0 = (npages - 1) as f64 * (A4_H + PAGE_GAP) + cfg.margin;
    let bottom = auto.iter().map(|&i| cell(&pics[i])[1] + cell(&pics[i])[3]).fold(f64::MIN, f64::max);
    let waste = (1.0 - (bottom - y0) / hp).max(0.0);
    let smallest = sides.iter().cloned().fold(f64::MAX, f64::min);
    let worst = (1.0 - smallest / cfg.min_side).max(0.0).powi(2);
    let mut txt = 0.0;
    if cfg.guard && cfg.text_frac > 0.0 {
        txt = auto.iter().map(|&i| match pics[i].text_pt(cfg) {
            Some(t) => (1.0 - t / cfg.min_text_pt).max(0.0).powi(2), None => 0.0 }).sum::<f64>() / n;
    }
    let pc = if cfg.pages > 0 { 40.0 * (npages as f64 - cfg.pages as f64).abs() } else { 4.0 * npages as f64 };
    pc + 10.0 * dev + 60.0 * small + 25.0 * worst + 120.0 * txt + sd_of(&la) + 3.0 * waste
}

fn score(pics: &[Pic], auto: &[usize], npages: usize, cfg: &Cfg) -> f64 {
    if cfg.auto_rows { auto_score(pics, auto, npages, cfg) } else { fit_score(pics, auto, npages, cfg) }
}

fn ev(pics: &mut [Pic], order: &[usize], cfg: &Cfg) -> f64 {
    let n = compute_layout(pics, order, cfg);
    score(pics, order, n, cfg)
}

/// Try many rows-per-page values for this order, keep the best.
fn choose_rows(pics: &mut [Pic], order: &[usize], cfg: &mut Cfg) -> f64 {
    let user = cfg.rows;
    let step = if order.len() <= 30 { 0.25 } else { 0.5 };
    let (mut best_r, mut best_s, mut r) = (user, 1e18, 1.0);
    while r <= 10.0 + 1e-9 {
        cfg.rows = r;
        let n = compute_layout(pics, order, cfg);
        let s = auto_score(pics, order, n, cfg);
        if s < best_s - 1e-9 { best_r = r; best_s = s; }
        r += step;
    }
    cfg.rows = user;
    best_r
}

/// Remembers the last arrangement so the layout stays stable between edits.
#[derive(Default)]
pub struct Cache {
    smart_key: u64,
    smart_order: Vec<u64>,
    ar_key: u64,
    ar_rows: f64,
    ar_order: Vec<u64>,
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 7; self.0 ^= self.0 << 17; self.0 }
    fn below(&mut self, n: usize) -> usize { (self.next() % n as u64) as usize }
    fn f(&mut self) -> f64 { (self.next() >> 11) as f64 / (1u64 << 53) as f64 }
}

fn key_of(pics: &[Pic], auto: &[usize], cfg: &Cfg, with_rows: bool) -> u64 {
    let mut h = DefaultHasher::new();
    for &i in auto { (pics[i].id, (pics[i].aspect() * 1e4).round() as i64, pics[i].weight.to_bits()).hash(&mut h); }
    for v in [cfg.gap, cfg.margin, cfg.ideal_side, cfg.text_frac, cfg.min_text_pt] { v.to_bits().hash(&mut h); }
    (cfg.max_row, cfg.pages, cfg.guard, cfg.auto_rows, cfg.smart).hash(&mut h);
    if with_rows { cfg.rows.to_bits().hash(&mut h); }
    h.finish()
}

fn by_ids(pics: &[Pic], ids: &[u64], auto: &[usize]) -> Vec<usize> {
    ids.iter().filter_map(|id| auto.iter().copied().find(|&i| pics[i].id == *id)).collect()
}

/// Reorder the flowing pictures (paste order ignored) for the best page fill:
/// try sensible seeds, then hill-climb with swaps/moves.
fn smart_order(pics: &mut [Pic], auto: &[usize], cfg: &Cfg, cache: &mut Cache, budget: f64) -> Vec<usize> {
    let n = auto.len();
    if n < 3 { return auto.to_vec(); }
    let key = key_of(pics, auto, cfg, true);
    if cache.smart_key == key && cache.smart_order.len() == n {
        let o = by_ids(pics, &cache.smart_order, auto);
        if o.len() == n { return o; }
    }
    let mut seeded = by_ids(pics, &cache.smart_order, auto); // keeps old layout stable
    for &i in auto { if !seeded.contains(&i) { seeded.push(i); } }
    let mut by_asp = auto.to_vec();
    by_asp.sort_by(|&a, &b| pics[a].aspect().partial_cmp(&pics[b].aspect()).unwrap());
    let mut inter = vec![];
    let (mut lo, mut hi) = (0usize, n as i64 - 1);
    while lo as i64 <= hi {
        inter.push(by_asp[hi as usize]);
        hi -= 1;
        if lo as i64 <= hi { inter.push(by_asp[lo]); lo += 1; }
    }
    let rev: Vec<usize> = by_asp.iter().rev().copied().collect();
    let (mut best, mut bs) = (auto.to_vec(), 1e18);
    for c in [seeded, auto.to_vec(), by_asp, rev, inter] {
        let s = ev(pics, &c, cfg);
        if s < bs { bs = s; best = c; }
    }
    let (mut rnd, t0) = (Rng(7), Instant::now());
    while t0.elapsed().as_secs_f64() < budget {
        let mut c = best.clone();
        if rnd.f() < 0.5 {
            let i = rnd.below(n);
            let mut j = rnd.below(n - 1);
            if j >= i { j += 1; }
            c.swap(i, j);
        } else {
            let x = c.remove(rnd.below(n));
            c.insert(rnd.below(n), x);
        }
        let s = ev(pics, &c, cfg);
        if s < bs - 1e-9 { bs = s; best = c; }
    }
    cache.smart_key = key;
    cache.smart_order = best.iter().map(|&i| pics[i].id).collect();
    best
}

/// Auto rows: choose rows-per-page and (with smart order) the order together.
fn auto_fit(pics: &mut [Pic], auto: &[usize], cfg: &mut Cfg, cache: &mut Cache) -> (Vec<usize>, f64) {
    let key = key_of(pics, auto, cfg, false);
    if cache.ar_key == key && cache.ar_order.len() == auto.len() {
        let o = by_ids(pics, &cache.ar_order, auto);
        if o.len() == auto.len() { return (o, cache.ar_rows); }
    }
    let user = cfg.rows;
    let mut order = auto.to_vec();
    let mut rows = choose_rows(pics, &order, cfg);
    if cfg.smart {
        cfg.rows = rows;
        order = smart_order(pics, &order, cfg, cache, 0.1);
        cfg.rows = user;
        rows = choose_rows(pics, &order, cfg);
    }
    cfg.rows = user;
    cache.ar_key = key;
    cache.ar_rows = rows;
    cache.ar_order = order.iter().map(|&i| pics[i].id).collect();
    (order, rows)
}

fn ext(p: &Pic) -> f64 { p.aspect().max(1.0 / p.aspect()) }

/// One-shot: turn some images 90 degrees when that gives a better A4 fit.
/// Hand-rotated images are left alone. Returns how many were turned.
pub fn optimize_rotations(pics: &mut [Pic], cfg: &mut Cfg, cache: &mut Cache) -> usize {
    let mut auto: Vec<usize> = (0..pics.len()).filter(|&i| !pics[i].free).collect();
    for &i in &auto { // bake current auto rotation
        pics[i].rot90 = (pics[i].rot90 + pics[i].auto_rot).rem_euclid(4);
        pics[i].auto_rot = 0;
    }
    if auto.len() < 2 { return 0; }
    let user_rows = cfg.rows;
    if cfg.auto_rows {
        let (o, r) = auto_fit(pics, &auto, cfg, cache);
        auto = o;
        cfg.rows = r;
    } else if cfg.smart {
        auto = smart_order(pics, &auto, cfg, cache, 0.1);
    }
    let mut cands: Vec<usize> = auto.iter().copied().filter(|&i| !pics[i].lock_rot && ext(&pics[i]) >= 1.3).collect();
    cands.sort_by(|&a, &b| ext(&pics[b]).partial_cmp(&ext(&pics[a])).unwrap());
    let mut best = ev(pics, &auto, cfg);
    for _ in 0..3 { // repeat until nothing improves
        let mut improved = false;
        for &i in &cands {
            pics[i].auto_rot ^= 1;
            let s = ev(pics, &auto, cfg);
            if s < best - 0.03 { best = s; improved = true; } else { pics[i].auto_rot ^= 1; }
        }
        if !improved { break; }
    }
    cfg.rows = user_rows;
    let mut n = 0;
    for &i in &cands {
        if pics[i].auto_rot != 0 {
            pics[i].rot90 = (pics[i].rot90 + 1).rem_euclid(4);
            pics[i].auto_rot = 0;
            n += 1;
        }
    }
    n
}

fn layout_inner(pics: &mut [Pic], auto: &[usize], cfg: &mut Cfg) -> usize {
    cfg.order = auto.iter().map(|&i| pics[i].id).collect();
    let n = compute_layout(pics, auto, cfg);
    if cfg.autorot && auto.len() > 1 {
        let mut best = layout_score(pics, auto, n);
        let mut cands: Vec<usize> = auto.iter().copied().filter(|&i| !pics[i].lock_rot && ext(&pics[i]) >= 1.3).collect();
        cands.sort_by(|&a, &b| ext(&pics[b]).partial_cmp(&ext(&pics[a])).unwrap());
        for i in cands {
            pics[i].auto_rot = 1;
            let n2 = compute_layout(pics, auto, cfg);
            let s2 = layout_score(pics, auto, n2);
            if s2 < best - 0.05 { best = s2; } else { pics[i].auto_rot = 0; }
        }
        return compute_layout(pics, auto, cfg);
    }
    n
}

/// Lay out everything; returns the number of pages.
pub fn layout_all(pics: &mut [Pic], cfg: &mut Cfg, cache: &mut Cache) -> usize {
    let mut auto: Vec<usize> = (0..pics.len()).filter(|&i| !pics[i].free).collect();
    for &i in &auto { if !pics[i].lock_rot { pics[i].auto_rot = 0; } }
    let user_rows = cfg.rows;
    if !auto.is_empty() && cfg.auto_rows {
        let (o, r) = auto_fit(pics, &auto, cfg, cache);
        auto = o;
        cfg.rows = r;
    } else if cfg.smart {
        auto = smart_order(pics, &auto, cfg, cache, 0.1);
    }
    cfg.rows_used = cfg.rows;
    let n = layout_inner(pics, &auto, cfg);
    cfg.rows = user_rows;
    n
}
