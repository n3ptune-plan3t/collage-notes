//! Minimal PDF writer: A4 pages, each picture embedded as a JPEG (crop and
//! quarter-turns already applied), placed with an exact transform.
use crate::imgops::{cropped_rotated, jpeg_rgb};
use crate::model::*;
use std::collections::HashMap;
use std::io::Write;

const MM: f64 = 72.0 / 25.4; // PDF points per mm

pub fn z_order(pics: &[Pic]) -> Vec<usize> {
    let key = |i: usize| (if pics[i].free { 1000.0 } else { 0.0 }) + i as f64 * 0.001 + pics[i].z as f64;
    let mut o: Vec<usize> = (0..pics.len()).collect();
    o.sort_by(|&a, &b| key(a).partial_cmp(&key(b)).unwrap());
    o
}

/// PDF matrix [a b c d e f] mapping the unit image square onto the rect
/// (x,y,w,h in page mm, y down) tilted by `deg` clockwise about its centre.
fn matrix(g: [f64; 4], deg: f64, page_h_mm: f64) -> [f64; 6] {
    let [x, y, w, h] = g;
    let (s, c) = deg.to_radians().sin_cos();
    let (cx, cy) = (x + w / 2.0, y + h / 2.0);
    [MM * w * c, -MM * w * s, MM * h * s, MM * h * c,
     MM * (cx - 0.5 * w * c - 0.5 * h * s),
     MM * page_h_mm - MM * (cy - 0.5 * w * s + 0.5 * h * c)]
}

pub fn write_pdf(pics: &[Pic], npages: usize, cfg: &Cfg) -> Vec<u8> {
    let mut objs: Vec<Vec<u8>> = vec![vec![], vec![]]; // 1 = catalog, 2 = page tree
    let mut img_obj: HashMap<usize, usize> = HashMap::new();
    let mut page_ids = vec![];
    let order = z_order(pics);
    for k in 0..npages {
        let off = k as f64 * (A4_H + PAGE_GAP);
        let mut content = String::new();
        let mut used = vec![];
        for &i in &order {
            let p = &pics[i];
            let g = p.geom();
            let deg = if p.free { p.fine } else { 0.0 };
            let r = (g[2] * g[2] + g[3] * g[3]).sqrt() / 2.0; // safe bounding radius
            let (cx, cy) = (g[0] + g[2] / 2.0, g[1] + g[3] / 2.0 - off);
            if cy + r < 0.0 || cy - r > A4_H || cx + r < 0.0 || cx - r > A4_W { continue; }
            let id = *img_obj.entry(i).or_insert_with(|| {
                let im = cropped_rotated(p);
                let jpg = jpeg_rgb(&im, 92);
                let mut o = format!("<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceRGB \
                                     /BitsPerComponent 8 /Filter /DCTDecode /Length {} >>\nstream\n",
                                    im.width(), im.height(), jpg.len()).into_bytes();
                o.extend(jpg);
                o.extend(b"\nendstream");
                objs.push(o);
                objs.len()
            });
            used.push((i, id));
            let m = matrix([g[0], g[1] - off, g[2], g[3]], deg, A4_H);
            content += &format!("q 0 0 {:.3} {:.3} re W n\n{:.5} {:.5} {:.5} {:.5} {:.4} {:.4} cm /Im{} Do Q\n",
                                A4_W * MM, A4_H * MM, m[0], m[1], m[2], m[3], m[4], m[5], i);
            if cfg.border {
                let pt = |u: f64, v: f64| (m[0] * u + m[2] * v + m[4], m[1] * u + m[3] * v + m[5]);
                let (a, b, c, d) = (pt(0.0, 0.0), pt(1.0, 0.0), pt(1.0, 1.0), pt(0.0, 1.0));
                content += &format!("q 0.567 w 0.275 0.275 0.275 RG {:.3} {:.3} m {:.3} {:.3} l {:.3} {:.3} l {:.3} {:.3} l h S Q\n",
                                    a.0, a.1, b.0, b.1, c.0, c.1, d.0, d.1);
            }
        }
        let mut stream = format!("<< /Length {} >>\nstream\n", content.len()).into_bytes();
        stream.extend(content.as_bytes());
        stream.extend(b"endstream");
        objs.push(stream);
        let cobj = objs.len();
        let xo: String = used.iter().map(|(i, id)| format!("/Im{} {} 0 R ", i, id)).collect();
        objs.push(format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {:.4} {:.4}] /Contents {} 0 R \
                           /Resources << /XObject << {}>> >> >>", A4_W * MM, A4_H * MM, cobj, xo).into_bytes());
        page_ids.push(objs.len());
    }
    objs[0] = b"<< /Type /Catalog /Pages 2 0 R >>".to_vec();
    let kids: String = page_ids.iter().map(|i| format!("{} 0 R ", i)).collect();
    objs[1] = format!("<< /Type /Pages /Kids [{}] /Count {} >>", kids, page_ids.len()).into_bytes();

    let mut out: Vec<u8> = b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offs = vec![];
    for (n, o) in objs.iter().enumerate() {
        offs.push(out.len());
        write!(out, "{} 0 obj\n", n + 1).unwrap();
        out.extend(o);
        out.extend(b"\nendobj\n");
    }
    let xref = out.len();
    write!(out, "xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).unwrap();
    for o in offs { write!(out, "{:010} 00000 n \n", o).unwrap(); }
    write!(out, "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{}\n%%EOF\n", objs.len() + 1, xref).unwrap();
    out
}
