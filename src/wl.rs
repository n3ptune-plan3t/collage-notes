//! Native Wayland front end: xdg-shell window, wl_shm software buffers,
//! seat input, clipboard and drag-and-drop. No GTK, no Qt, no GPU needed.
use crate::app::*;
use crate::render::Fonts;
use crate::ui;
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState},
    data_device_manager::{
        data_device::{DataDevice, DataDeviceHandler},
        data_offer::{DataOfferHandler, DragOffer, SelectionOffer},
        data_source::{CopyPasteSource, DataSourceHandler},
        DataDeviceManagerState, WritePipe,
    },
    delegate_compositor, delegate_data_device, delegate_keyboard, delegate_output, delegate_pointer,
    delegate_registry, delegate_seat, delegate_shm, delegate_xdg_shell, delegate_xdg_window,
    output::{OutputHandler, OutputState},
    reexports::{
        calloop::{channel, EventLoop, LoopHandle},
        calloop_wayland_source::WaylandSource,
    },
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers},
        pointer::{PointerEvent, PointerEventKind, PointerHandler, ThemeSpec, ThemedPointer},
        Capability, SeatHandler, SeatState,
    },
    shell::{
        xdg::{
            window::{Window, WindowConfigure, WindowDecorations, WindowHandler},
            XdgShell,
        },
        WaylandSurface,
    },
    shm::{slot::SlotPool, Shm, ShmHandler},
};
use std::io::{Read, Write};
use std::time::Duration;
use tiny_skia::Pixmap;
use wayland_client::{
    delegate_noop,
    globals::{registry_queue_init, GlobalList},
    protocol::{wl_data_device::WlDataDevice, wl_data_device_manager::DndAction, wl_keyboard, wl_output,
               wl_pointer, wl_seat, wl_shm, wl_surface},
    Connection, Dispatch, QueueHandle,
};
use wayland_protocols::wp::{
    fractional_scale::v1::client::{
        wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
        wp_fractional_scale_v1::{self, WpFractionalScaleV1},
    },
    viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter},
};

const IMAGE_MIMES: &[&str] = &["image/png", "image/jpeg", "image/webp", "image/bmp", "image/gif", "text/uri-list"];

enum Msg { Data { mime: String, data: Vec<u8>, capture: bool }, DropDone }

struct Wl {
    registry_state: RegistryState,
    seat_state: SeatState,
    output_state: OutputState,
    shm: Shm,
    compositor: CompositorState,
    data_dm: DataDeviceManagerState,
    window: Window,
    pool: SlotPool,
    pm: Option<Pixmap>,
    app: App,
    fonts: Fonts,
    loop_handle: LoopHandle<'static, Wl>,
    tx: channel::Sender<Msg>,
    viewport: Option<WpViewport>,
    frac: Option<u32>, // wp_fractional_scale: scale * 120
    int_scale: i32,
    size: (u32, u32),
    configured: bool,
    frame_pending: bool,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<ThemedPointer>,
    data_device: Option<DataDevice>,
    selection: Option<SelectionOffer>,
    drop_offer: Option<DragOffer>,
    source: Option<CopyPasteSource>,
    source_png: Vec<u8>,
    mods: Modifiers,
    serial: u32,
    cursor: cursor_icon::CursorIcon,
    conn: Connection,
}

pub fn run(mut app: App) {
    let Some(fonts) = Fonts::load() else {
        eprintln!("collage-notes: no usable font found. Install any TTF font (e.g. fonts-dejavu-core).");
        std::process::exit(1);
    };
    let conn = Connection::connect_to_env().unwrap_or_else(|_| {
        eprintln!("collage-notes: cannot connect to a Wayland compositor (WAYLAND_DISPLAY not set?).");
        std::process::exit(1);
    });
    let (globals, queue) = registry_queue_init::<Wl>(&conn).unwrap();
    let qh = queue.handle();
    let mut event_loop: EventLoop<Wl> = EventLoop::try_new().unwrap();
    WaylandSource::new(conn.clone(), queue).insert(event_loop.handle()).unwrap();

    let compositor = CompositorState::bind(&globals, &qh).expect("wl_compositor missing");
    let xdg = XdgShell::bind(&globals, &qh).expect("xdg-shell missing");
    let shm = Shm::bind(&globals, &qh).expect("wl_shm missing");
    let surface = compositor.create_surface(&qh);
    let window = xdg.create_window(surface, WindowDecorations::RequestServer, &qh);
    window.set_title("Collage Notes");
    window.set_app_id("collage-notes");
    window.set_min_size(Some((640, 480)));

    let viewport = bind_scale(&globals, &qh, &window);
    window.commit();

    let (tx, rx) = channel::channel::<Msg>();
    event_loop.handle().insert_source(rx, |ev, _, st: &mut Wl| {
        if let channel::Event::Msg(m) = ev { st.on_msg(m); }
    }).unwrap();

    app.on_resize(1180.0, 860.0);
    let mut wl = Wl {
        registry_state: RegistryState::new(&globals),
        seat_state: SeatState::new(&globals, &qh),
        output_state: OutputState::new(&globals, &qh),
        pool: SlotPool::new(1180 * 860 * 4, &shm).unwrap(),
        shm, compositor,
        data_dm: DataDeviceManagerState::bind(&globals, &qh).expect("wl_data_device_manager missing"),
        window, pm: None, app, fonts, loop_handle: event_loop.handle(), tx, viewport, frac: None, int_scale: 1,
        size: (1180, 860), configured: false, frame_pending: false, keyboard: None, pointer: None,
        data_device: None, selection: None, drop_offer: None, source: None, source_png: vec![],
        mods: Modifiers::default(), serial: 0, cursor: cursor_icon::CursorIcon::Default, conn: conn.clone(),
    };
    loop {
        let wake = wl.app.tick();
        wl.process_effects(&qh);
        if wl.configured && wl.app.dirty && !wl.frame_pending { wl.draw(&qh); }
        if wl.app.quit { break; }
        let _ = event_loop.dispatch(wake.or(Some(Duration::from_secs(5))), &mut wl);
    }
}

/// Fractional scaling (needs wp_viewporter + wp_fractional_scale); optional.
fn bind_scale(globals: &GlobalList, qh: &QueueHandle<Wl>, window: &Window) -> Option<WpViewport> {
    let vp: WpViewporter = globals.bind(qh, 1..=1, ()).ok()?;
    let fm: WpFractionalScaleManagerV1 = globals.bind(qh, 1..=1, ()).ok()?;
    fm.get_fractional_scale(window.wl_surface(), qh, ());
    Some(vp.get_viewport(window.wl_surface(), qh, ()))
}

impl Wl {
    fn scale(&self) -> f32 {
        if self.viewport.is_some() { self.frac.map_or(self.int_scale as f32, |f| f as f32 / 120.0) } else { self.int_scale as f32 }
    }

    fn draw(&mut self, qh: &QueueHandle<Self>) {
        let (lw, lh) = self.size;
        let s = self.scale();
        let (bw, bh) = (((lw as f32 * s).round() as u32).max(1), ((lh as f32 * s).round() as u32).max(1));
        if self.pm.as_ref().map_or(true, |p| p.width() != bw || p.height() != bh) { self.pm = Pixmap::new(bw, bh); }
        let Some(pm) = self.pm.as_mut() else { return };
        ui::draw(&mut self.app, pm, &mut self.fonts, s);
        let Ok((buffer, canvas)) = self.pool.create_buffer(bw as i32, bh as i32, bw as i32 * 4, wl_shm::Format::Argb8888) else { return };
        for (d, p) in canvas.chunks_exact_mut(4).zip(pm.data().chunks_exact(4)) { // RGBA -> BGRA (ARGB8888, little endian)
            d[0] = p[2]; d[1] = p[1]; d[2] = p[0]; d[3] = 255;
        }
        let surf = self.window.wl_surface();
        if let Some(vp) = &self.viewport { vp.set_destination(lw as i32, lh as i32); surf.set_buffer_scale(1); }
        else { surf.set_buffer_scale(self.int_scale); }
        surf.damage_buffer(0, 0, bw as i32, bh as i32);
        surf.frame(qh, surf.clone());
        let _ = buffer.attach_to(surf);
        self.window.commit();
        self.app.dirty = false;
        self.frame_pending = true;
        if self.app.cursor != self.cursor {
            self.cursor = self.app.cursor;
            if let Some(p) = &self.pointer { let _ = p.set_cursor(&self.conn, self.cursor); }
        }
    }

    fn process_effects(&mut self, qh: &QueueHandle<Self>) {
        for e in std::mem::take(&mut self.app.effects) {
            match e {
                Effect::Quit => {}
                Effect::Paste => match self.selection.clone() {
                    Some(o) => self.read_offer(&o, false),
                    None => self.app.say("No image in the clipboard", 3),
                },
                Effect::CopyPng(k) => {
                    self.source_png = self.app.page_png(k[0] as usize, &mut self.fonts);
                    if let Some(dd) = &self.data_device {
                        let src = self.data_dm.create_copy_paste_source(qh, vec!["image/png"]);
                        src.set_selection(dd, self.serial);
                        self.source = Some(src);
                    }
                }
            }
        }
    }

    /// Read the best image flavour of a clipboard offer on a worker thread.
    fn read_offer(&mut self, offer: &SelectionOffer, capture: bool) {
        let mime = offer.with_mime_types(|m| IMAGE_MIMES.iter().find(|w| m.iter().any(|x| x == *w)).map(|s| s.to_string()));
        let Some(mime) = mime else {
            if !capture { self.app.say("No image in the clipboard", 3); }
            return;
        };
        if let Ok(mut pipe) = offer.receive(mime.clone()) {
            let tx = self.tx.clone();
            std::thread::spawn(move || {
                let mut data = vec![];
                if pipe.read_to_end(&mut data).is_ok() && !data.is_empty() { let _ = tx.send(Msg::Data { mime, data, capture }); }
            });
        }
    }

    fn on_msg(&mut self, m: Msg) {
        match m {
            Msg::Data { mime, data, capture } => self.app.clip_data(&mime, &data, capture),
            Msg::DropDone => if let Some(o) = self.drop_offer.take() { o.finish(); o.destroy(); },
        }
    }

    fn handle_key(&mut self, ev: KeyEvent) {
        let key = match ev.keysym {
            Keysym::Delete | Keysym::KP_Delete => Key::Delete,
            Keysym::Left => Key::Left,
            Keysym::Right => Key::Right,
            Keysym::Escape => Key::Escape,
            Keysym::Return | Keysym::KP_Enter => Key::Enter,
            Keysym::BackSpace => Key::Backspace,
            Keysym::Insert => Key::Insert,
            k => k.key_char().map_or(Key::Other, Key::Char),
        };
        let m = Mods { ctrl: self.mods.ctrl, shift: self.mods.shift, alt: self.mods.alt };
        self.app.on_key(key, m, ev.utf8.as_deref());
    }
    fn m(&self) -> Mods { Mods { ctrl: self.mods.ctrl, shift: self.mods.shift, alt: self.mods.alt } }
}

// ---------------------------------------------------------------- handlers
impl CompositorHandler for Wl {
    fn scale_factor_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, f: i32) {
        self.int_scale = f.max(1);
        self.app.dirty = true;
    }
    fn transform_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: wl_output::Transform) {}
    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) { self.frame_pending = false; }
    fn surface_enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
    fn surface_leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
}

impl OutputHandler for Wl {
    fn output_state(&mut self) -> &mut OutputState { &mut self.output_state }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl WindowHandler for Wl {
    fn request_close(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Window) { self.app.quit = true; }
    fn configure(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Window, c: WindowConfigure, _: u32) {
        self.size.0 = c.new_size.0.map_or(self.size.0, |v| v.get());
        self.size.1 = c.new_size.1.map_or(self.size.1, |v| v.get());
        self.app.on_resize(self.size.0 as f32, self.size.1 as f32);
        self.configured = true;
        self.frame_pending = false;
    }
}

impl ShmHandler for Wl { fn shm_state(&mut self) -> &mut Shm { &mut self.shm } }

impl SeatHandler for Wl {
    fn seat_state(&mut self) -> &mut SeatState { &mut self.seat_state }
    fn new_seat(&mut self, _: &Connection, qh: &QueueHandle<Self>, seat: wl_seat::WlSeat) {
        if self.data_device.is_none() { self.data_device = Some(self.data_dm.get_data_device(qh, &seat)); }
    }
    fn new_capability(&mut self, _: &Connection, qh: &QueueHandle<Self>, seat: wl_seat::WlSeat, cap: Capability) {
        if self.data_device.is_none() { self.data_device = Some(self.data_dm.get_data_device(qh, &seat)); }
        if cap == Capability::Keyboard && self.keyboard.is_none() {
            self.keyboard = self.seat_state.get_keyboard_with_repeat(qh, &seat, None, self.loop_handle.clone(),
                Box::new(|st: &mut Wl, _, ev| st.handle_key(ev))).ok();
        }
        if cap == Capability::Pointer && self.pointer.is_none() {
            let surf = self.compositor.create_surface(qh);
            self.pointer = self.seat_state.get_pointer_with_theme(qh, &seat, self.shm.wl_shm(), surf, ThemeSpec::default()).ok();
        }
    }
    fn remove_capability(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat, cap: Capability) {
        if cap == Capability::Keyboard { self.keyboard = None; }
        if cap == Capability::Pointer { self.pointer = None; }
    }
    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl KeyboardHandler for Wl {
    fn enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: &wl_surface::WlSurface, s: u32, _: &[u32], _: &[Keysym]) { self.serial = s; }
    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: &wl_surface::WlSurface, _: u32) {}
    fn press_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, serial: u32, ev: KeyEvent) {
        self.serial = serial;
        self.handle_key(ev);
    }
    fn release_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, _: KeyEvent) {}
    fn update_modifiers(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, m: Modifiers, _: u32) { self.mods = m; }
}

impl PointerHandler for Wl {
    fn pointer_frame(&mut self, conn: &Connection, _: &QueueHandle<Self>, _: &wl_pointer::WlPointer, events: &[PointerEvent]) {
        for e in events {
            let (x, y) = (e.position.0 as f32, e.position.1 as f32);
            let m = self.m();
            match e.kind {
                PointerEventKind::Enter { serial } => {
                    self.serial = serial;
                    if let Some(p) = &self.pointer { let _ = p.set_cursor(conn, self.cursor); }
                    self.app.pointer_move(x, y, m);
                }
                PointerEventKind::Motion { .. } => self.app.pointer_move(x, y, m),
                PointerEventKind::Press { button, serial, .. } => {
                    self.serial = serial;
                    if let Some(b) = btn(button) { self.app.pointer_down(b, x, y, m); }
                }
                PointerEventKind::Release { button, .. } => if let Some(b) = btn(button) { self.app.pointer_up(b, x, y, m); },
                PointerEventKind::Axis { horizontal, vertical, .. } => self.app.scroll(horizontal.absolute as f32, vertical.absolute as f32, m),
                PointerEventKind::Leave { .. } => {}
            }
        }
    }
}

fn btn(code: u32) -> Option<Btn> {
    match code { 0x110 => Some(Btn::Left), 0x111 => Some(Btn::Right), 0x112 => Some(Btn::Middle), _ => None }
}

impl DataDeviceHandler for Wl {
    fn enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice, _: f64, _: f64, _: &wl_surface::WlSurface) {
        let Some(offer) = self.data_device.as_ref().and_then(|d| d.data().drag_offer()) else { return };
        let mime = offer.with_mime_types(|m| IMAGE_MIMES.iter().find(|w| m.iter().any(|x| x == *w)).map(|s| s.to_string()));
        offer.accept_mime_type(0, mime);
        offer.set_actions(DndAction::Copy, DndAction::Copy);
    }
    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice) {}
    fn motion(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice, _: f64, _: f64) {}
    fn selection(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice) {
        self.selection = self.data_device.as_ref().and_then(|d| d.data().selection_offer());
        if self.app.capture_allowed() {
            if let Some(o) = self.selection.clone() { self.read_offer(&o, true); }
        }
    }
    fn drop_performed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice) {
        let Some(offer) = self.data_device.as_ref().and_then(|d| d.data().drag_offer()) else { return };
        let mime = offer.with_mime_types(|m| IMAGE_MIMES.iter().find(|w| m.iter().any(|x| x == *w)).map(|s| s.to_string()));
        let Some(mime) = mime else { offer.finish(); return };
        if let Ok(mut pipe) = offer.receive(mime.clone()) {
            let tx = self.tx.clone();
            std::thread::spawn(move || {
                let mut data = vec![];
                if pipe.read_to_end(&mut data).is_ok() && !data.is_empty() { let _ = tx.send(Msg::Data { mime, data, capture: false }); }
                let _ = tx.send(Msg::DropDone);
            });
            self.drop_offer = Some(offer);
        }
    }
}

impl DataOfferHandler for Wl {
    fn source_actions(&mut self, _: &Connection, _: &QueueHandle<Self>, o: &mut DragOffer, _: DndAction) { o.set_actions(DndAction::Copy, DndAction::Copy); }
    fn selected_action(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &mut DragOffer, _: DndAction) {}
}

impl DataSourceHandler for Wl {
    fn accept_mime(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wayland_client::protocol::wl_data_source::WlDataSource, _: Option<String>) {}
    fn send_request(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wayland_client::protocol::wl_data_source::WlDataSource, mime: String, mut fd: WritePipe) {
        if mime == "image/png" {
            let png = self.source_png.clone();
            std::thread::spawn(move || { let _ = fd.write_all(&png); });
        }
    }
    fn cancelled(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wayland_client::protocol::wl_data_source::WlDataSource) { self.source = None; }
    fn dnd_dropped(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wayland_client::protocol::wl_data_source::WlDataSource) {}
    fn dnd_finished(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wayland_client::protocol::wl_data_source::WlDataSource) {}
    fn action(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wayland_client::protocol::wl_data_source::WlDataSource, _: DndAction) {}
}

impl Dispatch<WpFractionalScaleV1, ()> for Wl {
    fn event(st: &mut Self, _: &WpFractionalScaleV1, ev: wp_fractional_scale_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = ev { st.frac = Some(scale); st.app.dirty = true; }
    }
}
delegate_noop!(Wl: WpFractionalScaleManagerV1);
delegate_noop!(Wl: WpViewporter);
delegate_noop!(Wl: WpViewport);

impl ProvidesRegistryState for Wl {
    fn registry(&mut self) -> &mut RegistryState { &mut self.registry_state }
    registry_handlers![OutputState, SeatState];
}

delegate_compositor!(Wl);
delegate_output!(Wl);
delegate_shm!(Wl);
delegate_seat!(Wl);
delegate_keyboard!(Wl);
delegate_pointer!(Wl);
delegate_xdg_shell!(Wl);
delegate_xdg_window!(Wl);
delegate_data_device!(Wl);
delegate_registry!(Wl);
