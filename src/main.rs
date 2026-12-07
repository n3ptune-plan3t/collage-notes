//! collage-notes: paste images, get an auto-arranged A4 collage page.
//! Native Wayland (no GTK, no Qt). Headless flags are handy for scripts and CI.
mod app; mod imgops; mod layout; mod model; mod pdf; mod render; mod ui; mod wl;
use app::App;

const HELP: &str = "collage-notes [FILES...] [--pdf out.pdf] [--png page1.png]
  FILES      images or .collage projects to load
  --pdf F    export the layout as PDF and exit (no window)
  --png F    render page 1 as PNG and exit (no window)
  --set K=V,...  override settings (rows, gap, margin, smart, auto_rows, text_frac)";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") { println!("{}", HELP); return; }
    let mut a = App::new();
    let (mut pdf, mut png) = (None, None);
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--pdf" => { i += 1; pdf = args.get(i).cloned(); }
            "--png" => { i += 1; png = args.get(i).cloned(); }
            "--set" => {
                i += 1;
                for kv in args.get(i).map(String::as_str).unwrap_or("").split(',') {
                    let Some((k, v)) = kv.split_once('=') else { continue };
                    let Ok(v) = v.parse::<f64>() else { continue };
                    match k {
                        "smart" => a.cfg.smart = v > 0.5, "auto_rows" => a.cfg.auto_rows = v > 0.5, "rows" => a.cfg.rows = v,
                        "gap" => a.cfg.gap = v, "margin" => a.cfg.margin = v, "text_frac" => a.cfg.text_frac = v, _ => {}
                    }
                }
            }
            p => a.add_path(p),
        }
        i += 1;
    }
    if pdf.is_some() || png.is_some() {
        a.relayout();
        if let Some(p) = pdf { a.export_pdf(&p); println!("{}", a.status); }
        if let Some(p) = png {
            let mut f = render::Fonts::load().expect("no font found");
            std::fs::write(&p, a.page_png(0, &mut f)).expect("cannot write PNG");
        }
        println!("{}", a.stats);
        return;
    }
    wl::run(a);
}
