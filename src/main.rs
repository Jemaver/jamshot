//! JamShot — швидкий скріншотер для COSMIC у стилі Lightshot.

mod gfx;
mod output;
mod scene;
mod theme;

use output::fail;
use resvg::tiny_skia::{Pixmap, PixmapMut};
use scene::{Action, Cursor, Icons, Painted, Scene, Screen, Tool};
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixListener};
use std::time::{Duration, Instant};

use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState, FrameCallbackData},
    delegate_registry,
    dispatch2::Dispatch2,
    output::{OutputHandler, OutputState},
    reexports::{
        calloop::{
            timer::{TimeoutAction, Timer},
            EventLoop, LoopHandle,
        },
        calloop_wayland_source::WaylandSource,
    },
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers},
        pointer::{cursor_shape::CursorShapeManager, PointerEvent, PointerEventKind, PointerHandler},
        Capability, SeatHandler, SeatState,
    },
    shell::{
        wlr_layer::{Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface, LayerSurfaceConfigure},
        WaylandSurface,
    },
    shm::{
        slot::{Buffer, SlotPool},
        Shm, ShmHandler,
    },
};
use wayland_client::{
    globals::registry_queue_init,
    protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_shm, wl_surface},
    Connection, Proxy, QueueHandle, WEnum,
};
use wayland_protocols::{
    ext::{
        image_capture_source::v1::client::{
            ext_image_capture_source_v1::ExtImageCaptureSourceV1,
            ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1,
        },
        image_copy_capture::v1::client::{
            ext_image_copy_capture_frame_v1::{self, ExtImageCopyCaptureFrameV1},
            ext_image_copy_capture_manager_v1::{ExtImageCopyCaptureManagerV1, Options},
            ext_image_copy_capture_session_v1::{self, ExtImageCopyCaptureSessionV1},
        },
    },
    wp::{
        cursor_shape::v1::client::wp_cursor_shape_device_v1::{Shape as CShape, WpCursorShapeDeviceV1},
        viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter},
    },
};

/// Скільки чекати на знімок монітора: сплячий екран не має блокувати решту.
const CAPTURE_TIMEOUT: Duration = Duration::from_secs(2);
/// Скільки ще чекати на решту моніторів, коли перший уже знято.
const STRAGGLER_TIMEOUT: Duration = Duration::from_millis(300);

/// Літера гарячої клавіші. Латинські розкладки (QWERTZ, AZERTY, Dvorak) працюють за написом на клавіші,
/// решта (кирилиця тощо) — за фізичним місцем літери на QWERTY.
fn shortcut(sym: Keysym, raw: u32) -> Option<char> {
    if let Some(c) = sym.key_char().filter(char::is_ascii_alphabetic) {
        return Some(c.to_ascii_lowercase());
    }
    if sym.key_char().is_some_and(|c| c.is_ascii()) {
        return None;
    }
    // evdev-коди
    Some(match raw {
        46 => 'c',
        31 => 's',
        44 => 'z',
        21 => 'y',
        47 => 'v',
        25 => 'p',
        38 => 'l',
        30 => 'a',
        19 => 'r',
        50 => 'm',
        20 => 't',
        48 => 'b',
        _ => return None,
    })
}

#[derive(Default)]
struct Cap {
    w: u32,
    h: u32,
    formats: Vec<wl_shm::Format>,
    format: Option<wl_shm::Format>,
    transform: Option<wl_output::Transform>,
    done: bool,
    ready: bool,
    failed: bool,
}

struct Out {
    screen: Screen,
    layer: LayerSurface,
    viewport: WpViewport,
    configured: bool,
    icons: Icons,
    /// Буфери разом з описом того, що в кожному намальовано.
    bufs: Vec<(Buffer, Painted)>,
    /// Що зараз на екрані; `None` — ще нічого.
    shown: Option<Painted>,
    frame_pending: bool,
    dirty: bool,
}

struct App {
    registry_state: RegistryState,
    seat_state: SeatState,
    output_state: OutputState,
    shm: Shm,
    pool: Option<SlotPool>,
    caps: Vec<Cap>,
    outs: Vec<Out>,
    scene: Scene,
    theme: theme::Theme,
    fonts: Option<gfx::Fonts>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<wl_pointer::WlPointer>,
    cursor_mgr: Option<CursorShapeManager>,
    cursor_dev: Option<WpCursorShapeDeviceV1>,
    enter_serial: u32,
    pointer_at: Option<(usize, scene::P)>,
    cur_shape: Option<CShape>,
    mods: Modifiers,
    action: Action,
    exit: bool,
    timing: bool,
    hover_gen: u64,
    loop_handle: LoopHandle<'static, App>,
    qh: QueueHandle<App>,
}

struct Noop;
struct SessData(usize);
struct FrameData(usize);

impl<I: Proxy> Dispatch2<I, App> for Noop {
    fn event(&self, _: &mut App, _: &I, _: I::Event, _: &Connection, _: &QueueHandle<App>) {}
}

impl Dispatch2<ExtImageCopyCaptureSessionV1, App> for SessData {
    fn event(
        &self,
        app: &mut App,
        _: &ExtImageCopyCaptureSessionV1,
        ev: ext_image_copy_capture_session_v1::Event,
        _: &Connection,
        _: &QueueHandle<App>,
    ) {
        use ext_image_copy_capture_session_v1::Event as E;
        let c = &mut app.caps[self.0];
        match ev {
            E::BufferSize { width, height } => {
                c.w = width;
                c.h = height;
            }
            E::ShmFormat { format: WEnum::Value(f) } => c.formats.push(f),
            E::Done => c.done = true,
            E::Stopped => c.failed = true,
            _ => {}
        }
    }
}

impl Dispatch2<ExtImageCopyCaptureFrameV1, App> for FrameData {
    fn event(
        &self,
        app: &mut App,
        _: &ExtImageCopyCaptureFrameV1,
        ev: ext_image_copy_capture_frame_v1::Event,
        _: &Connection,
        _: &QueueHandle<App>,
    ) {
        use ext_image_copy_capture_frame_v1::Event as E;
        let c = &mut app.caps[self.0];
        match ev {
            E::Transform { transform: WEnum::Value(t) } => c.transform = Some(t),
            E::Ready => c.ready = true,
            E::Failed { .. } => c.failed = true,
            _ => {}
        }
    }
}

/// Переводить знятий буфер у RGBA й повертає його так, як картинку видно на моніторі.
fn to_pixmap(bytes: &[u8], w: u32, h: u32, f: wl_shm::Format, t: wl_output::Transform) -> Pixmap {
    use wl_output::Transform as T;
    let turned = matches!(t, T::_90 | T::_270 | T::Flipped90 | T::Flipped270);
    let (pw, ph) = if turned { (h, w) } else { (w, h) };
    let mut pm = Pixmap::new(pw, ph).unwrap();
    let bgr = matches!(f, wl_shm::Format::Xrgb8888 | wl_shm::Format::Argb8888);
    let put = |d: &mut [u8], s: &[u8]| {
        if bgr {
            d.copy_from_slice(&[s[2], s[1], s[0], 255]);
        } else {
            d.copy_from_slice(&[s[0], s[1], s[2], 255]);
        }
    };
    let row = pw as usize * 4;
    let (bw, bh) = (w as usize, h as usize);
    gfx::par_rows(pm.data_mut(), row, |y0, rows| {
        for (dy, out) in rows.chunks_exact_mut(row).enumerate() {
            let y = y0 + dy;
            if t == T::Normal {
                for (d, s) in out.chunks_exact_mut(4).zip(bytes[y * bw * 4..].chunks_exact(4)) {
                    put(d, s);
                }
                continue;
            }
            for (x, d) in out.chunks_exact_mut(4).enumerate() {
                let (bx, by) = match t {
                    T::_90 => (y, bh - 1 - x),
                    T::_180 => (bw - 1 - x, bh - 1 - y),
                    T::_270 => (bw - 1 - y, x),
                    T::Flipped => (bw - 1 - x, y),
                    T::Flipped90 => (y, x),
                    T::Flipped180 => (x, bh - 1 - y),
                    T::Flipped270 => (bw - 1 - y, bh - 1 - x),
                    _ => (x, y),
                };
                put(d, &bytes[(by * bw + bx) * 4..][..4]);
            }
        }
    });
    pm
}

/// Тримає абстрактний сокет, поки відкрито оверлей; `None` — JamShot уже працює в цьому сеансі.
/// Ядро звільняє його само, навіть якщо процес аварійно завершився.
fn single_instance() -> Option<UnixListener> {
    let var = |k| std::env::var(k).unwrap_or_default();
    let name = format!("jamshot:{}:{}", var("XDG_RUNTIME_DIR"), var("WAYLAND_DISPLAY"));
    UnixListener::bind_addr(&SocketAddr::from_abstract_name(name).ok()?).ok()
}

const HELP: &str = "\
Usage: jamshot [OPTION]

Freeze the screen, select a region, annotate it, then copy or save.

  -h, --help                          Show this help
  -V, --version                       Show the version
      --test-render <in.png> <dir>    Render a sample scene without a display

Environment:
  JAMSHOT_LANG=en|uk    Interface language
  JAMSHOT_TIMING=1      Print startup and frame timings
";

/// Крутить цикл подій, доки не справдиться `ready` або не мине час.
fn wait(ev: &mut EventLoop<'static, App>, app: &mut App, limit: Duration, ready: impl Fn(&App) -> bool) {
    let end = Instant::now() + limit;
    while !ready(app) {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return;
        }
        dispatch(ev, app, left);
    }
}

fn dispatch(ev: &mut EventLoop<'static, App>, app: &mut App, limit: Duration) {
    if let Err(e) = ev.dispatch(limit, app) {
        eprintln!("jamshot: {e}");
        fail("з'єднання з композитором розірвано", "the connection to the compositor was lost");
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.iter().skip(1).map(String::as_str).collect::<Vec<_>>()[..] {
        [] => {}
        ["-h" | "--help"] => return print!("{HELP}"),
        ["-V" | "--version"] => return println!("jamshot {}", env!("CARGO_PKG_VERSION")),
        ["--test-render", input, dir] => return test_render(input, dir),
        _ => {
            eprint!("{HELP}");
            std::process::exit(2);
        }
    }
    let t0 = Instant::now();
    let timing = std::env::var("JAMSHOT_TIMING").is_ok();

    let conn = Connection::connect_to_env()
        .unwrap_or_else(|_| fail("немає з'єднання з Wayland", "could not connect to a Wayland compositor"));
    let Some(instance) = single_instance() else {
        return eprintln!("jamshot: {}", output::tr("вже запущено", "already running"));
    };
    // шрифти шукає окремий процес fc-match, тож робимо це, поки композитор знімає екран
    let fonts = std::thread::spawn(gfx::Fonts::load);
    let (globals, mut queue) = registry_queue_init::<App>(&conn)
        .unwrap_or_else(|_| fail("композитор не відповідає", "the compositor is not responding"));
    let qh = queue.handle();
    let unsupported = |what: &str| -> ! {
        eprintln!("jamshot: missing protocol: {what}");
        fail(
            "цей композитор не підтримується: бракує потрібних протоколів Wayland",
            "this compositor is not supported: it lacks the required Wayland protocols",
        )
    };

    let compositor = CompositorState::bind(&globals, &qh).unwrap_or_else(|_| unsupported("wl_compositor"));
    let layer_shell = LayerShell::bind(&globals, &qh).unwrap_or_else(|_| unsupported("zwlr_layer_shell_v1"));
    let shm = Shm::bind(&globals, &qh).unwrap_or_else(|_| unsupported("wl_shm"));
    let viewporter: WpViewporter = globals.bind(&qh, 1..=1, Noop).unwrap_or_else(|_| unsupported("wp_viewporter"));
    let src_mgr: ExtOutputImageCaptureSourceManagerV1 =
        globals.bind(&qh, 1..=1, Noop).unwrap_or_else(|_| unsupported("ext_output_image_capture_source_manager_v1"));
    let copy_mgr: ExtImageCopyCaptureManagerV1 =
        globals.bind(&qh, 1..=1, Noop).unwrap_or_else(|_| unsupported("ext_image_copy_capture_manager_v1"));
    let cursor_mgr = CursorShapeManager::bind(&globals, &qh).ok();
    let mut event_loop: EventLoop<App> = EventLoop::try_new().expect("event loop");

    let mut app = App {
        registry_state: RegistryState::new(&globals),
        seat_state: SeatState::new(&globals, &qh),
        output_state: OutputState::new(&globals, &qh),
        shm,
        pool: None,
        caps: vec![],
        outs: vec![],
        scene: Scene::new(),
        theme: theme::Theme::load(),
        fonts: None,
        keyboard: None,
        pointer: None,
        cursor_mgr,
        cursor_dev: None,
        enter_serial: 0,
        pointer_at: None,
        cur_shape: None,
        mods: Modifiers::default(),
        action: Action::None,
        exit: false,
        timing: false,
        hover_gen: 0,
        loop_handle: event_loop.handle(),
        qh: qh.clone(),
    };
    if queue.roundtrip(&mut app).is_err() {
        fail("композитор не відповідає", "the compositor is not responding");
    }
    WaylandSource::new(conn.clone(), queue).insert(event_loop.handle()).expect("event source");

    // ---- 1. знімок кожного монітора ----
    let outputs: Vec<wl_output::WlOutput> = app.output_state.outputs().collect();
    let mut sessions = vec![];
    for (i, o) in outputs.iter().enumerate() {
        app.caps.push(Cap::default());
        let src: ExtImageCaptureSourceV1 = src_mgr.create_source(o, &qh, Noop);
        let sess = copy_mgr.create_session(&src, Options::empty(), &qh, SessData(i));
        sessions.push((src, sess));
    }
    wait(&mut event_loop, &mut app, CAPTURE_TIMEOUT, |a| a.caps.iter().all(|c| c.done || c.failed));
    let mut cap_pool = SlotPool::new(4096, &app.shm).unwrap();
    let mut bufs = vec![];
    let mut frames = vec![];
    for (i, (_, sess)) in sessions.iter().enumerate() {
        let c = &mut app.caps[i];
        let pref = [wl_shm::Format::Abgr8888, wl_shm::Format::Xbgr8888, wl_shm::Format::Xrgb8888, wl_shm::Format::Argb8888];
        let f = pref.iter().find(|f| c.formats.contains(f)).copied();
        if !c.done || c.failed || f.is_none() || c.w == 0 || c.h == 0 {
            c.failed = true;
            bufs.push(None);
            continue;
        }
        c.format = f;
        let (buf, _) = cap_pool.create_buffer(c.w as i32, c.h as i32, c.w as i32 * 4, f.unwrap()).unwrap();
        let frame = sess.create_frame(&qh, FrameData(i));
        frame.attach_buffer(buf.wl_buffer());
        frame.damage_buffer(0, 0, c.w as i32, c.h as i32);
        frame.capture();
        frames.push(frame);
        bufs.push(Some(buf));
    }
    let settled = |a: &App| a.caps.iter().all(|c| c.ready || c.failed);
    wait(&mut event_loop, &mut app, CAPTURE_TIMEOUT, |a| settled(a) || a.caps.iter().any(|c| c.ready));
    wait(&mut event_loop, &mut app, STRAGGLER_TIMEOUT, settled);
    if timing {
        eprintln!("capture: {:?}", t0.elapsed());
    }

    // ---- 2. оверлей на кожен монітор ----
    for (i, o) in outputs.iter().enumerate() {
        let c = &app.caps[i];
        let Some(buf) = bufs[i].as_mut() else { continue };
        if !c.ready {
            continue;
        }
        let pm = to_pixmap(buf.canvas(&mut cap_pool).expect("canvas"), c.w, c.h, c.format.unwrap(), c.transform.unwrap_or(wl_output::Transform::Normal));
        let logical_w = app
            .output_state
            .info(o)
            .and_then(|inf| inf.logical_size.map(|s| s.0))
            .filter(|w| *w > 0)
            .unwrap_or(pm.width() as i32);
        let k = pm.width() as f32 / logical_w as f32;
        let surface = compositor.create_surface(&qh);
        let layer = layer_shell.create_layer_surface(&qh, surface, Layer::Overlay, Some("jamshot"), Some(o));
        layer.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
        layer.set_exclusive_zone(-1);
        layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
        layer.set_size(0, 0);
        layer.commit();
        let viewport = viewporter.get_viewport(layer.wl_surface(), &qh, Noop);
        let icons = Icons::for_scale(&app.theme, k);
        app.outs.push(Out {
            screen: Screen::new(pm, k),
            layer,
            viewport,
            configured: false,
            icons,
            bufs: vec![],
            shown: None,
            frame_pending: false,
            dirty: false,
        });
    }
    for f in frames {
        f.destroy();
    }
    drop(bufs);
    drop(cap_pool);
    for (src, sess) in sessions {
        sess.destroy();
        src.destroy();
    }
    if app.outs.is_empty() {
        fail("не вдалося зняти жоден монітор", "could not capture any monitor");
    }
    app.fonts = Some(fonts.join().unwrap_or_else(|_| std::process::exit(1)));
    let total: usize = app.outs.iter().map(|o| o.screen.orig.data().len()).sum();
    app.pool = Some(SlotPool::new(total * 2, &app.shm).expect("shm pool"));
    if timing {
        eprintln!("overlay ready: {:?}", t0.elapsed());
    }

    // ---- 3. цикл подій ----
    app.timing = timing;
    while !app.exit {
        dispatch(&mut event_loop, &mut app, Duration::from_millis(500));
    }

    // ---- 4. прибрати оверлей і віддати результат ----
    let o = app.scene.sel.map(|_| app.scene.sel_out).unwrap_or(app.scene.cursor_out).min(app.outs.len() - 1);
    let img = match app.action {
        Action::Copy | Action::Save => app.fonts.as_ref().map(|f| app.scene.export(o, &mut app.outs[o].screen, f)),
        _ => None,
    };
    let action = app.action;
    for out in app.outs.drain(..) {
        out.viewport.destroy();
        drop(out.layer);
    }
    let _ = conn.flush();
    // екран уже вільний: наступний знімок можна робити, не чекаючи на кодування цього
    drop(instance);

    if let Some(img) = img {
        let png = gfx::encode_png(&img);
        let ok = if action == Action::Copy { output::copy_png(&png) } else { output::save_png(&png) };
        if !ok {
            std::process::exit(1);
        }
    }
}

impl App {
    fn out_of(&self, s: &wl_surface::WlSurface) -> Option<usize> {
        self.outs.iter().position(|o| o.layer.wl_surface() == s)
    }

    fn redraw_all(&mut self) {
        for i in 0..self.outs.len() {
            self.draw(i);
        }
    }

    fn draw(&mut self, i: usize) {
        let App { outs, scene, theme, fonts, pool, qh, timing, .. } = self;
        let (Some(fonts), Some(pool)) = (fonts.as_ref(), pool.as_mut()) else { return };
        let o = &mut outs[i];
        if !o.configured {
            return;
        }
        if o.frame_pending {
            o.dirty = true;
            return;
        }
        // монітор без виділення не змінюється, тож перемальовувати його немає сенсу
        let has_sel = scene.sel.is_some() && scene.sel_out == i;
        if !has_sel && o.shown.as_ref().is_some_and(Painted::is_blank) {
            o.dirty = false;
            return;
        }
        let t = Instant::now();
        if has_sel {
            o.screen.bake(scene, fonts);
        }
        let (w, h) = (o.screen.orig.width(), o.screen.orig.height());
        let free = o.bufs.iter().position(|(b, _)| b.canvas(pool).is_some());
        let (buffer, prev) = match free {
            Some(n) => {
                let (b, p) = o.bufs.swap_remove(n);
                (b, Some(p))
            }
            None => match pool.create_buffer(w as i32, h as i32, w as i32 * 4, wl_shm::Format::Abgr8888) {
                Ok((b, _)) => (b, None),
                Err(e) => return eprintln!("jamshot: buffer: {e}"),
            },
        };
        let mut frame = PixmapMut::from_bytes(buffer.canvas(pool).expect("free buffer"), w, h).expect("frame size");
        let next = scene.render(i, &o.screen, theme, &o.icons, fonts, &mut frame, prev.as_ref());
        let surf = o.layer.wl_surface();
        match &o.shown {
            Some(old) => {
                for r in old.damage(&next) {
                    surf.damage_buffer(r.x0, r.y0, r.x1 - r.x0, r.y1 - r.y0);
                }
            }
            None => surf.damage_buffer(0, 0, w as i32, h as i32),
        }
        surf.frame(qh, FrameCallbackData(surf.clone()));
        buffer.attach_to(surf).expect("attach");
        o.layer.commit();
        o.bufs.push((buffer, next.clone()));
        o.shown = Some(next);
        o.frame_pending = true;
        o.dirty = false;
        if *timing {
            eprintln!("frame {i}: {:?}", t.elapsed());
        }
    }

    fn apply(&mut self, a: Action) {
        match a {
            Action::None => {}
            Action::Redraw => self.redraw_all(),
            Action::Copy | Action::Save | Action::Exit => {
                // Enter посеред перетягування завершує його так само, як відпускання кнопки
                self.scene.release(self.k(self.scene.sel_out));
                self.scene.commit_text();
                self.action = a;
                self.exit = true;
            }
        }
    }

    fn k(&self, i: usize) -> f32 {
        self.outs.get(i).map_or(1.0, |o| o.screen.k)
    }

    fn update_cursor(&mut self, i: usize, p: scene::P) {
        let o = &self.outs[i];
        let kind = self.scene.cursor_kind(i, p, o.screen.w(), o.screen.h(), o.screen.k);
        let shape = match kind {
            Cursor::Crosshair => CShape::Crosshair,
            Cursor::Default => CShape::Default,
            Cursor::Move => CShape::Move,
            Cursor::Text => CShape::Text,
            Cursor::Resize(h) => [
                CShape::NwResize,
                CShape::NResize,
                CShape::NeResize,
                CShape::EResize,
                CShape::SeResize,
                CShape::SResize,
                CShape::SwResize,
                CShape::WResize,
            ][h],
        };
        if self.cur_shape != Some(shape) {
            if let Some(d) = &self.cursor_dev {
                d.set_shape(self.enter_serial, shape);
            }
            self.cur_shape = Some(shape);
        }
    }

    fn schedule_tooltip(&mut self) {
        self.hover_gen += 1;
        let generation = self.hover_gen;
        if self.scene.hover.is_none() {
            return;
        }
        let _ = self.loop_handle.insert_source(Timer::from_duration(Duration::from_millis(380)), move |_, _, app: &mut App| {
            if app.hover_gen == generation && app.scene.hover.is_some() && !app.exit {
                app.scene.tooltip = true;
                app.redraw_all();
            }
            TimeoutAction::Drop
        });
    }
}

impl CompositorHandler for App {
    fn scale_factor_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: i32) {}
    fn transform_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: wl_output::Transform) {}
    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, s: &wl_surface::WlSurface, _: u32) {
        if let Some(i) = self.out_of(s) {
            self.outs[i].frame_pending = false;
            if self.outs[i].dirty {
                self.draw(i);
            }
        }
    }
    fn surface_enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
    fn surface_leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
}

impl OutputHandler for App {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl LayerShellHandler for App {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &LayerSurface) {
        self.exit = true;
    }
    fn configure(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface, cfg: LayerSurfaceConfigure, _: u32) {
        let Some(i) = self.out_of(layer.wl_surface()) else { return };
        let o = &mut self.outs[i];
        let (lw, lh) = cfg.new_size;
        if lw > 0 && lh > 0 {
            o.viewport.set_destination(lw as i32, lh as i32);
            let k = o.screen.w() / lw as f32;
            if (k - o.screen.k).abs() > 0.001 {
                o.icons = Icons::for_scale(&self.theme, k);
                o.screen.k = k;
            }
        }
        o.shown = None;
        o.configured = true;
        o.frame_pending = false;
        self.draw(i);
    }
}

impl SeatHandler for App {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }
    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
    fn new_capability(&mut self, _: &Connection, qh: &QueueHandle<Self>, seat: wl_seat::WlSeat, cap: Capability) {
        if cap == Capability::Keyboard && self.keyboard.is_none() {
            self.keyboard = self
                .seat_state
                .get_keyboard_with_repeat(
                    qh,
                    &seat,
                    None,
                    self.loop_handle.clone(),
                    Box::new(|app, _, ev| {
                        if app.scene.text_edit.is_some() {
                            app.on_key(ev);
                        }
                    }),
                )
                .ok();
        }
        if cap == Capability::Pointer && self.pointer.is_none() {
            if let Ok(p) = self.seat_state.get_pointer(qh, &seat) {
                self.cursor_dev = self.cursor_mgr.as_ref().map(|m| m.get_shape_device(&p, qh));
                self.pointer = Some(p);
            }
        }
    }
    fn remove_capability(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat, _: Capability) {}
    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl KeyboardHandler for App {
    fn enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: &wl_surface::WlSurface, _: u32, _: &[u32], _: &[Keysym]) {}
    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: &wl_surface::WlSurface, _: u32) {}

    fn press_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, ev: KeyEvent) {
        self.on_key(ev);
    }
    fn repeat_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, ev: KeyEvent) {
        if self.scene.text_edit.is_some() {
            self.on_key(ev);
        }
    }
    fn release_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, _: KeyEvent) {}
    fn update_modifiers(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, m: Modifiers, _: RawModifiers, _: u32) {
        self.mods = m;
        self.scene.shift = m.shift;
    }
}

impl App {
    fn on_key(&mut self, ev: KeyEvent) {
        let ctrl = self.mods.ctrl;
        let sym = ev.keysym;
        let enter = sym == Keysym::Return || sym == Keysym::KP_Enter;
        // набір тексту
        if !ctrl {
            let shift = self.mods.shift;
            if let Some(text) = self.scene.editing() {
                if sym == Keysym::Escape {
                    self.scene.text_edit = None;
                } else if enter && !shift {
                    self.scene.commit_text();
                } else if enter {
                    text.push('\n');
                } else if sym == Keysym::BackSpace {
                    text.pop();
                } else if let Some(s) = ev.utf8.as_deref() {
                    text.extend(s.chars().filter(|c| !c.is_control()));
                }
                return self.redraw_all();
            }
        }
        let a = if sym == Keysym::Escape {
            if self.scene.popover {
                self.scene.popover = false;
                Action::Redraw
            } else {
                Action::Exit
            }
        } else if enter {
            Action::Copy
        } else {
            match shortcut(sym, ev.raw_code) {
                Some(c) => self.on_letter(c, ctrl),
                None => Action::None,
            }
        };
        self.apply(a);
        // інший інструмент — інший курсор, навіть якщо мишу не рухали
        if a == Action::Redraw {
            if let Some((i, p)) = self.pointer_at {
                self.update_cursor(i, p);
            }
        }
    }

    fn on_letter(&mut self, c: char, ctrl: bool) -> Action {
        match (ctrl, c) {
            (true, 'c') => return Action::Copy,
            (true, 's') => return Action::Save,
            _ => {}
        }
        // посеред перетягування інструменти й історію не чіпаємо
        if self.scene.sel.is_none() || !matches!(self.scene.drag, scene::Drag::None) {
            return Action::None;
        }
        let tool = match (ctrl, c) {
            (true, 'y') => {
                self.scene.commit_text();
                self.scene.redo();
                return Action::Redraw;
            }
            (true, 'z') => {
                self.scene.commit_text();
                if self.mods.shift { self.scene.redo() } else { self.scene.undo() }
                return Action::Redraw;
            }
            (true, _) => return Action::None,
            (_, 'c') => {
                self.scene.popover = !self.scene.popover;
                return Action::Redraw;
            }
            (_, 'v') => Tool::Move,
            (_, 'p') => Tool::Pen,
            (_, 'l') => Tool::Line,
            (_, 'a') => Tool::Arrow,
            (_, 'r') => Tool::Rect,
            (_, 'm') => Tool::Marker,
            (_, 't') => Tool::Text,
            (_, 'b') => Tool::Pixel,
            _ => return Action::None,
        };
        self.scene.set_tool(tool);
        Action::Redraw
    }
}

impl PointerHandler for App {
    fn pointer_frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_pointer::WlPointer, events: &[PointerEvent]) {
        for ev in events {
            let Some(i) = self.out_of(&ev.surface) else { continue };
            let o = &self.outs[i];
            let k = o.screen.k;
            let (sw, sh) = (o.screen.w(), o.screen.h());
            let p = (ev.position.0 as f32 * k, ev.position.1 as f32 * k);
            let prev_hover = self.scene.hover;
            self.pointer_at = Some((i, p));
            let a = match ev.kind {
                PointerEventKind::Leave { .. } => {
                    self.pointer_at = None;
                    let a = self.scene.leave();
                    self.apply(a);
                    continue;
                }
                PointerEventKind::Enter { serial } => {
                    self.enter_serial = serial;
                    self.cur_shape = None;
                    self.scene.motion(i, p, sw, sh, k)
                }
                PointerEventKind::Motion { .. } => self.scene.motion(i, p, sw, sh, k),
                PointerEventKind::Press { button: 0x110, .. } => self.scene.press(i, p, sw, sh, k),
                PointerEventKind::Press { button: 0x111, .. } => {
                    if self.scene.text_edit.take().is_some() || self.scene.popover {
                        self.scene.popover = false;
                        Action::Redraw
                    } else {
                        Action::Exit
                    }
                }
                PointerEventKind::Release { button: 0x110, .. } => self.scene.release(k),
                PointerEventKind::Axis { vertical, .. } => {
                    let steps = if vertical.value120 != 0 {
                        vertical.value120 as f64 / 120.0
                    } else if vertical.discrete != 0 {
                        vertical.discrete as f64
                    } else {
                        // тачпад: приблизно стільки пікселів варті одного клацання колеса
                        vertical.absolute / 30.0
                    };
                    self.scene.scroll(steps)
                }
                _ => Action::None,
            };
            if self.scene.hover != prev_hover {
                self.schedule_tooltip();
            }
            self.update_cursor(i, p);
            self.apply(a);
        }
    }
}

impl ShmHandler for App {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

delegate_registry!(App);

impl ProvidesRegistryState for App {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }
    registry_handlers![OutputState, SeatState];
}

smithay_client_toolkit::delegate_dispatch2!(App);

// ---------- офлайн-перевірка рендеру ----------

fn test_render(input: &str, out_dir: &str) {
    use scene::{Shape, R};
    let theme = theme::Theme::load();
    let fonts = gfx::Fonts::load();
    let icons = Icons::for_scale(&theme, 1.0);
    let mut scr = Screen::new(gfx::read_png(input), 1.0);
    let mut s = Scene::new();
    s.sel = Some(R { x0: 560.0, y0: 300.0, x1: 1320.0, y1: 740.0 });
    s.tool = Tool::Arrow;
    s.shapes = vec![
        Shape::Marker { pts: vec![(666.0, 390.0), (902.0, 390.0)], c: scene::PALETTE[2], w: 20.0 },
        Shape::Text { pos: (670.0, 372.0), text: "dunes from orbit".into(), c: scene::PALETTE[6], size: 26.0 },
        Shape::Arrow { a: (880.0, 430.0), b: (1135.0, 520.0), c: scene::PALETTE[0], w: 4.0 },
        Shape::Rect { a: (1150.0, 480.0), b: (1300.0, 610.0), c: scene::PALETTE[0], w: 4.0 },
        Shape::Pixel { a: (1010.0, 655.0), b: (1170.0, 715.0), block: 12.0 },
        Shape::Pen {
            pts: (0..50).map(|i| (640.0 + i as f32 * 4.0, 660.0 + (i as f32 * 0.4).sin() * 14.0)).collect(),
            c: scene::PALETTE[3],
            w: 4.0,
        },
    ];

    let mut frame = Pixmap::new(scr.orig.width(), scr.orig.height()).unwrap();
    let t = Instant::now();
    scr.bake(&s, &fonts);
    let first = s.render(0, &scr, &theme, &icons, &fonts, &mut frame.as_mut(), None);
    eprintln!("render: {:?}", t.elapsed());
    std::fs::write(format!("{out_dir}/frame.png"), gfx::encode_png(&frame)).unwrap();
    s.popover = true;
    s.hover = Some(4);
    s.tooltip = true;
    s.render(0, &scr, &theme, &icons, &fonts, &mut frame.as_mut(), Some(&first));
    std::fs::write(format!("{out_dir}/frame_popover.png"), gfx::encode_png(&frame)).unwrap();
    std::fs::write(format!("{out_dir}/export.png"), gfx::encode_png(&s.export(0, &mut scr, &fonts))).unwrap();
    println!("ok");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_follow_the_layout() {
        assert_eq!(shortcut(Keysym::z, 21), Some('z')); // QWERTZ: Z стоїть на місці Y
        assert_eq!(shortcut(Keysym::A, 16), Some('a')); // AZERTY із Shift або Caps Lock
        assert_eq!(shortcut(Keysym::Cyrillic_ya, 44), Some('z')); // українська розкладка
        assert_eq!(shortcut(Keysym::semicolon, 44), None); // Dvorak: на місці Z крапка з комою
        assert_eq!(shortcut(Keysym::Control_L, 29), None);
    }

    #[test]
    fn captured_buffer_is_turned_upright() {
        use wl_output::Transform as T;
        // буфер 2×1: червоний, синій
        let raw = [255, 0, 0, 0, 0, 0, 255, 0];
        let px = |t| {
            let pm = to_pixmap(&raw, 2, 1, wl_shm::Format::Abgr8888, t);
            (pm.width(), pm.height(), pm.data()[0] == 255)
        };
        assert_eq!(px(T::Normal), (2, 1, true));
        assert_eq!(px(T::_90), (1, 2, true));
        assert_eq!(px(T::_180), (2, 1, false));
        assert_eq!(px(T::_270), (1, 2, false));
        assert_eq!(px(T::Flipped), (2, 1, false));
        let bgr = to_pixmap(&raw, 2, 1, wl_shm::Format::Xrgb8888, T::Normal);
        assert_eq!(bgr.data(), [0, 0, 255, 255, 255, 0, 0, 255]);
    }
}
