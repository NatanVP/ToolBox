// Standalone disposable ToolBox spike. Handler scaffolding adapted from SCTK MIT example.
// See handlers.rs and SCTK-LICENSE.txt. No CursorPie code copied.
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState},
    delegate_compositor, delegate_layer, delegate_output, delegate_pointer, delegate_registry,
    delegate_seat, delegate_shm,
    output::{OutputHandler, OutputState},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        pointer::{PointerEvent, PointerEventKind, PointerHandler},
        Capability, SeatHandler, SeatState,
    },
    shell::{
        wlr_layer::{
            Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
            LayerSurfaceConfigure,
        },
        WaylandSurface,
    },
    shm::{slot::SlotPool, Shm, ShmHandler},
};
use wayland_client::{
    globals::registry_queue_init,
    protocol::{wl_output, wl_pointer, wl_seat, wl_shm, wl_surface},
    Connection, QueueHandle,
};

use std::{
    f64::consts::TAU,
    os::fd::{AsFd, AsRawFd},
    time::{Duration, Instant},
};
use wayland_client::Dispatch;
use wayland_protocols::wp::{
    fractional_scale::v1::client::{
        wp_fractional_scale_manager_v1 as fmanager, wp_fractional_scale_v1 as fscale,
    },
    presentation_time::client::{wp_presentation, wp_presentation_feedback as feedback},
    viewporter::client::{wp_viewport, wp_viewporter},
};
mod handlers;

#[derive(Clone)]
struct Options {
    cursor_file: String,
    full: bool,
    destroy: bool,
    animate: bool,
    output: String,
    cycles: u32,
    open_ms: u64,
    closed_ms: u64,
    delay_ms: u64,
}
impl Options {
    fn parse() -> Self {
        let a: Vec<String> = std::env::args().collect();
        let get = |key: &str, default: &str| {
            a.windows(2)
                .rev()
                .find(|x| x[0] == key)
                .map(|x| x[1].clone())
                .unwrap_or(default.into())
        };
        Self {
            cursor_file: get("--cursor-file", ""),
            full: get("--input", "full") == "full",
            destroy: get("--hide", "destroy") == "destroy",
            animate: a.iter().any(|x| x == "--animate"),
            output: get("--output", "auto"),
            cycles: get("--cycles", "4").parse().unwrap(),
            open_ms: get("--open-ms", "900").parse().unwrap(),
            closed_ms: get("--closed-ms", "900").parse().unwrap(),
            delay_ms: get("--delay-ms", "600").parse().unwrap(),
        }
    }
}
struct App {
    registry_state: RegistryState,
    seat_state: SeatState,
    output_state: OutputState,
    shm: Shm,
    compositor: CompositorState,
    shell: LayerShell,
    pool: SlotPool,
    layer: Option<LayerSurface>,
    pointer: Option<wl_pointer::WlPointer>,
    keyboard: Option<wayland_client::protocol::wl_keyboard::WlKeyboard>,
    fm: Option<fmanager::WpFractionalScaleManagerV1>,
    fs: Option<fscale::WpFractionalScaleV1>,
    vm: Option<wp_viewporter::WpViewporter>,
    viewport: Option<wp_viewport::WpViewport>,
    presentation: Option<wp_presentation::WpPresentation>,
    clock: u32,
    options: Options,
    output: Option<wl_output::WlOutput>,
    width: u32,
    height: u32,
    scale120: u32,
    visible: bool,
    configured: bool,
    exit: bool,
    cycle: u32,
    open_at: Instant,
    center: Option<(f64, f64)>,
    cursor: Option<(f64, f64)>,
    first_draw: bool,
    ring_sent: bool,
    request_ns: u64,
    frame_pending: bool,
    dirty: bool,
    frames: u64,
    enters: u64,
    keys: u64,
    frame_times: Vec<u32>,
    draw_us: Vec<f64>,
    latencies: Vec<f64>,
}
fn sector(dx: f64, dy: f64) -> Option<usize> {
    let r = dx.hypot(dy);
    if !(40.0..=150.0).contains(&r) {
        return None;
    }
    Some(((dy.atan2(dx).rem_euclid(TAU) + TAU / 16.0) / (TAU / 8.0)).floor() as usize % 8)
}
fn monotonic_ns(clock: u32) -> u64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: valid writable timespec, compositor-advertised POSIX clock id.
    if unsafe { libc::clock_gettime(clock as libc::clockid_t, &mut ts) } != 0 {
        return 0;
    }
    ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64
}
impl App {
    fn surface(&self) -> Option<&wl_surface::WlSurface> {
        self.layer.as_ref().map(|l| l.wl_surface())
    }
    fn open(&mut self, qh: &QueueHandle<Self>) {
        self.cycle += 1;
        self.open_at = Instant::now();
        self.request_ns = monotonic_ns(self.clock);
        self.ring_sent = false;
        self.center = None;
        self.cursor = None;
        if !self.options.cursor_file.is_empty() {
            if let Ok(raw) = std::fs::read_to_string(&self.options.cursor_file) {
                let v: Vec<f64> = raw
                    .split_whitespace()
                    .filter_map(|s| s.parse().ok())
                    .collect();
                if v.len() == 3 {
                    for o in self.output_state.outputs() {
                        if let Some(i) = self.output_state.info(&o) {
                            if let (Some((x, y)), Some((w, h))) =
                                (i.logical_position, i.logical_size)
                            {
                                let inside = v[0] >= x as f64
                                    && v[0] < (x + w) as f64
                                    && v[1] >= y as f64
                                    && v[1] < (y + h) as f64;
                                if (self.options.output == "auto" && inside)
                                    || i.name.as_deref() == Some(&self.options.output)
                                {
                                    self.output = Some(o);
                                    self.center = Some((v[0] - x as f64, v[1] - y as f64));
                                    println!(
                                        "SCRIPT_CURSOR center={:?} age_ms={:.3}",
                                        self.center,
                                        (self.request_ns as f64 - v[2]) / 1e6
                                    );
                                    break;
                                }
                            }
                        }
                    }
                }
            }
        }
        self.first_draw = true;
        self.visible = true;
        self.configured = false;
        self.frame_pending = false;
        self.dirty = true;
        if self.layer.is_none() {
            let s = self.compositor.create_surface(qh);
            self.fs = self.fm.as_ref().map(|m| m.get_fractional_scale(&s, qh, ()));
            self.viewport = self.vm.as_ref().map(|m| m.get_viewport(&s, qh, ()));
            self.layer = Some(self.shell.create_layer_surface(
                qh,
                s,
                Layer::Overlay,
                Some("toolbox-overlay-spike"),
                self.output.as_ref(),
            ));
        }
        let l = self.layer.as_ref().unwrap();
        l.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
        l.set_size(0, 0);
        l.set_exclusive_zone(-1);
        l.set_keyboard_interactivity(KeyboardInteractivity::None);
        if self.options.full {
            l.wl_surface().set_input_region(None);
        } else {
            let r = self.compositor.wl_compositor().create_region(qh, ());
            l.wl_surface().set_input_region(Some(&r));
            r.destroy();
        }
        println!(
            "OPEN cycle={} input={} output={} hide={} request_clock_ns={}",
            self.cycle,
            if self.options.full { "full" } else { "empty" },
            self.options.output,
            if self.options.destroy {
                "destroy"
            } else {
                "unmap"
            },
            monotonic_ns(self.clock)
        );
        l.commit();
    }
    fn hide(&mut self, reason: &str) {
        if !self.visible {
            return;
        }
        self.visible = false;
        self.frame_pending = false;
        if self.options.destroy {
            if let Some(v) = self.viewport.take() {
                v.destroy();
            }
            if let Some(f) = self.fs.take() {
                f.destroy();
            }
            self.layer.take();
            self.pool = SlotPool::new(4, &self.shm).unwrap();
        } else if let Some(s) = self.surface() {
            s.attach(None, 0, 0);
            s.commit();
        }
        println!(
            "HIDE cycle={} reason={} frames={} enters={}",
            self.cycle, reason, self.frames, self.enters
        );
    }
    fn draw(&mut self, qh: &QueueHandle<Self>) {
        if !self.visible || !self.configured {
            return;
        }
        let started = Instant::now();
        let scale = if self.viewport.is_some() {
            self.scale120 as f32 / 120.0
        } else {
            1.0
        };
        let w = (self.width as f32 * scale).ceil() as i32;
        let h = (self.height as f32 * scale).ceil() as i32;
        let c = self
            .center
            .unwrap_or((self.width as f64 / 2.0, self.height as f64 / 2.0));
        let selected = self.cursor.and_then(|p| sector(p.0 - c.0, p.1 - c.1));
        let side = (320.0 * scale).ceil() as u32;
        let mut pix = tiny_skia::Pixmap::new(side, side).unwrap();
        for i in 0..if self.center.is_some() { 8 } else { 0 } {
            let angle = i as f32 * std::f32::consts::TAU / 8.0;
            let mut path = tiny_skia::PathBuilder::new();
            for j in 0..=32 {
                let a = angle - std::f32::consts::TAU / 16.0
                    + 0.025
                    + j as f32 * (std::f32::consts::TAU / 8.0 - 0.05) / 32.0;
                let x = (160.0 + 150.0 * a.cos()) * scale;
                let y = (160.0 + 150.0 * a.sin()) * scale;
                if j == 0 {
                    path.move_to(x, y)
                } else {
                    path.line_to(x, y)
                }
            }
            for j in (0..=32).rev() {
                let a = angle - std::f32::consts::TAU / 16.0
                    + 0.025
                    + j as f32 * (std::f32::consts::TAU / 8.0 - 0.05) / 32.0;
                path.line_to(
                    (160.0 + 40.0 * a.cos()) * scale,
                    (160.0 + 40.0 * a.sin()) * scale,
                );
            }
            path.close();
            let mut paint = tiny_skia::Paint::default();
            let highlight =
                selected == Some(i) || (self.options.animate && (self.frames / 8) % 8 == i as u64);
            paint.set_color_rgba8(
                if highlight { 80 } else { 25 },
                if highlight { 180 } else { 35 },
                if highlight { 250 } else { 55 },
                220,
            );
            pix.fill_path(
                &path.finish().unwrap(),
                &paint,
                tiny_skia::FillRule::Winding,
                tiny_skia::Transform::identity(),
                None,
            );
        }
        let (buffer, canvas) = self
            .pool
            .create_buffer(w, h, w * 4, wl_shm::Format::Argb8888)
            .unwrap();
        canvas.fill(0);
        let ox = (c.0 as f32 * scale) as i32 - side as i32 / 2;
        let oy = (c.1 as f32 * scale) as i32 - side as i32 / 2;
        for y in 0..side as i32 {
            let ty = oy + y;
            if ty < 0 || ty >= h {
                continue;
            }
            for x in 0..side as i32 {
                let tx = ox + x;
                if tx < 0 || tx >= w {
                    continue;
                }
                let si = ((y * side as i32 + x) * 4) as usize;
                let di = ((ty * w + tx) * 4) as usize;
                let p = &pix.data()[si..si + 4];
                canvas[di..di + 4].copy_from_slice(&[p[2], p[1], p[0], p[3]]);
            }
        }
        let s = self.layer.as_ref().unwrap().wl_surface();
        s.set_buffer_scale(1);
        if let Some(v) = &self.viewport {
            v.set_destination(self.width as i32, self.height as i32);
        }
        s.damage_buffer(0, 0, w, h);
        if !self.frame_pending {
            s.frame(qh, s.clone());
            self.frame_pending = true;
        }
        if self.first_draw || (self.center.is_some() && !self.ring_sent) {
            if let Some(p) = &self.presentation {
                p.feedback(
                    s,
                    qh,
                    (
                        self.cycle,
                        monotonic_ns(self.clock),
                        self.request_ns,
                        self.center.is_some(),
                    ),
                );
            }
            println!(
                "FIRST_COMMIT cycle={} elapsed_ms={:.3} size={}x{} buffer={}x{} center_known={}",
                self.cycle,
                self.open_at.elapsed().as_secs_f64() * 1000.0,
                self.width,
                self.height,
                w,
                h,
                self.center.is_some()
            );
            self.first_draw = false;
            if self.center.is_some() {
                self.ring_sent = true;
            }
        }
        buffer.attach_to(s).unwrap();
        s.commit();
        self.frames += 1;
        self.dirty = false;
        self.draw_us.push(started.elapsed().as_secs_f64() * 1e6);
    }
}
impl CompositorHandler for App {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        n: i32,
    ) {
        println!("INTEGER_SCALE {n}");
    }
    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }
    fn frame(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        s: &wl_surface::WlSurface,
        time: u32,
    ) {
        if self.surface() != Some(s) {
            return;
        }
        self.frame_pending = false;
        if self.visible {
            self.frame_times.push(time);
            if self.options.animate || self.dirty {
                self.draw(qh);
            }
        } else {
            println!("LATE_HIDDEN_CALLBACK {time}");
        }
    }
    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        o: &wl_output::WlOutput,
    ) {
        println!(
            "SURFACE_OUTPUT cycle={} name={}",
            self.cycle,
            self.output_state
                .info(o)
                .and_then(|i| i.name)
                .unwrap_or_default()
        );
    }
    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}
impl LayerShellHandler for App {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &LayerSurface) {
        self.hide("compositor_closed");
    }
    fn configure(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        _: &LayerSurface,
        c: LayerSurfaceConfigure,
        _: u32,
    ) {
        self.width = c.new_size.0;
        self.height = c.new_size.1;
        self.configured = true;
        println!(
            "CONFIGURE cycle={} size={}x{} elapsed_ms={:.3}",
            self.cycle,
            self.width,
            self.height,
            self.open_at.elapsed().as_secs_f64() * 1000.0
        );
        if self.visible {
            self.draw(qh);
        }
    }
}
impl PointerHandler for App {
    fn pointer_frame(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        _: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        for e in events {
            if self.surface() != Some(&e.surface) || !self.visible {
                continue;
            }
            match e.kind {
                PointerEventKind::Enter { .. } => {
                    self.enters += 1;
                    if self.center.is_none() {
                        self.center = Some(e.position);
                    }
                    self.cursor = Some(e.position);
                    self.dirty = true;
                    println!(
                        "POINTER_ENTER cycle={} pos={:?} elapsed_ms={:.3}",
                        self.cycle,
                        e.position,
                        self.open_at.elapsed().as_secs_f64() * 1000.0
                    );
                }
                PointerEventKind::Motion { .. } => {
                    self.cursor = Some(e.position);
                    self.dirty = true;
                }
                PointerEventKind::Press { button, .. } => {
                    let c = self.center.unwrap_or(e.position);
                    let hit = sector(e.position.0 - c.0, e.position.1 - c.1);
                    println!("CLICK button={button} pos={:?} sector={hit:?}", e.position);
                    self.hide(if hit.is_none() {
                        "outside_click"
                    } else {
                        "selection"
                    });
                }
                _ => {}
            }
        }
        if self.dirty && !self.frame_pending {
            self.draw(qh);
        }
    }
}
impl ShmHandler for App {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}
impl Dispatch<fmanager::WpFractionalScaleManagerV1, ()> for App {
    fn event(
        _: &mut Self,
        _: &fmanager::WpFractionalScaleManagerV1,
        _: fmanager::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
impl Dispatch<fscale::WpFractionalScaleV1, ()> for App {
    fn event(
        s: &mut Self,
        _: &fscale::WpFractionalScaleV1,
        e: fscale::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let fscale::Event::PreferredScale { scale } = e {
            s.scale120 = scale;
            s.dirty = true;
            println!("FRACTIONAL_SCALE scale120={scale}");
            if s.configured && !s.frame_pending {
                s.draw(qh);
            }
        }
    }
}
impl Dispatch<wp_viewporter::WpViewporter, ()> for App {
    fn event(
        _: &mut Self,
        _: &wp_viewporter::WpViewporter,
        _: wp_viewporter::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
impl Dispatch<wp_viewport::WpViewport, ()> for App {
    fn event(
        _: &mut Self,
        _: &wp_viewport::WpViewport,
        _: wp_viewport::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
impl Dispatch<wp_presentation::WpPresentation, ()> for App {
    fn event(
        s: &mut Self,
        _: &wp_presentation::WpPresentation,
        e: wp_presentation::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wp_presentation::Event::ClockId { clk_id } = e {
            s.clock = clk_id;
            println!("PRESENTATION_CLOCK {clk_id}");
        }
    }
}
impl Dispatch<feedback::WpPresentationFeedback, (u32, u64, u64, bool)> for App {
    fn event(
        s: &mut Self,
        _: &feedback::WpPresentationFeedback,
        e: feedback::Event,
        data: &(u32, u64, u64, bool),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match e {
            feedback::Event::Presented {
                tv_sec_hi,
                tv_sec_lo,
                tv_nsec,
                refresh,
                ..
            } => {
                let ts = (((tv_sec_hi as u64) << 32) | tv_sec_lo as u64) * 1_000_000_000
                    + tv_nsec as u64;
                let commit = (ts.saturating_sub(data.1)) as f64 / 1e6;
                println!(
                    "PRESENTED cycle={} ring={} commit_to_present_ms={commit:.3} request_to_present_ms={:.3} refresh_ns={refresh}",
                    data.0, data.3, (ts.saturating_sub(data.2)) as f64 / 1e6
                );
                s.latencies.push(commit);
            }
            feedback::Event::Discarded => println!("PRESENTATION_DISCARDED cycle={}", data.0),
            _ => {}
        }
    }
}
impl Dispatch<wayland_client::protocol::wl_keyboard::WlKeyboard, ()> for App {
    fn event(
        s: &mut Self,
        _: &wayland_client::protocol::wl_keyboard::WlKeyboard,
        e: wayland_client::protocol::wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use wayland_client::protocol::wl_keyboard::Event;
        match e {
            Event::Enter { .. } => {
                println!("KEYBOARD_ENTER");
                s.keys += 1;
            }
            Event::Key { .. } => {
                println!("KEYBOARD_KEY");
                s.keys += 1;
            }
            _ => {}
        }
    }
}
wayland_client::delegate_noop!(App: ignore wayland_client::protocol::wl_region::WlRegion);
delegate_compositor!(App);
delegate_output!(App);
delegate_shm!(App);
delegate_seat!(App);
delegate_pointer!(App);
delegate_layer!(App);
delegate_registry!(App);
impl ProvidesRegistryState for App {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }
    registry_handlers![OutputState, SeatState];
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let options = Options::parse();
    let conn = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init::<App>(&conn)?;
    let qh = queue.handle();
    let shm = Shm::bind(&globals, &qh)?;
    let pool = SlotPool::new(4, &shm)?;
    let mut app = App {
        registry_state: RegistryState::new(&globals),
        seat_state: SeatState::new(&globals, &qh),
        output_state: OutputState::new(&globals, &qh),
        compositor: CompositorState::bind(&globals, &qh)?,
        shell: LayerShell::bind(&globals, &qh)?,
        shm,
        pool,
        layer: None,
        pointer: None,
        keyboard: None,
        fm: globals.bind(&qh, 1..=1, ()).ok(),
        fs: None,
        vm: globals.bind(&qh, 1..=1, ()).ok(),
        viewport: None,
        presentation: globals.bind(&qh, 1..=2, ()).ok(),
        clock: 1,
        options,
        output: None,
        width: 1,
        height: 1,
        scale120: 120,
        visible: false,
        configured: false,
        exit: false,
        cycle: 0,
        open_at: Instant::now(),
        center: None,
        cursor: None,
        first_draw: true,
        ring_sent: false,
        request_ns: 0,
        frame_pending: false,
        dirty: false,
        frames: 0,
        enters: 0,
        keys: 0,
        frame_times: vec![],
        draw_us: vec![],
        latencies: vec![],
    };
    queue.roundtrip(&mut app)?;
    for o in app.output_state.outputs() {
        if let Some(i) = app.output_state.info(&o) {
            println!(
                "OUTPUT name={:?} logical={:?} pos={:?} scale={}",
                i.name, i.logical_size, i.logical_position, i.scale_factor
            );
            if i.name.as_deref() == Some(&app.options.output) {
                app.output = Some(o);
            }
        }
    }
    if app.options.output != "auto" && app.output.is_none() {
        return Err("requested output absent".into());
    }
    println!(
        "READY pid={} fractional={} viewport={} presentation={}",
        std::process::id(),
        app.fm.is_some(),
        app.vm.is_some(),
        app.presentation.is_some()
    );
    let mut next = Instant::now() + Duration::from_millis(app.options.delay_ms);
    while !app.exit {
        queue.dispatch_pending(&mut app)?;
        if Instant::now() >= next {
            if app.visible {
                app.hide("timer");
                next = Instant::now() + Duration::from_millis(app.options.closed_ms);
            } else if app.cycle < app.options.cycles {
                app.open(&qh);
                next = Instant::now() + Duration::from_millis(app.options.open_ms);
            } else {
                break;
            }
        }
        conn.flush()?;
        if let Some(guard) = queue.prepare_read() {
            let ms = next
                .saturating_duration_since(Instant::now())
                .as_millis()
                .min(i32::MAX as u128) as i32;
            let mut pfd = libc::pollfd {
                fd: conn.as_fd().as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: pfd is initialized and valid for exactly one entry; bounded timeout.
            let n = unsafe { libc::poll(&mut pfd, 1, ms) };
            if n > 0 {
                guard.read()?;
            } else {
                drop(guard);
            }
        }
    }
    app.hide("exit");
    conn.flush()?;
    let mut intervals: Vec<f64> = app
        .frame_times
        .windows(2)
        .map(|p| p[1].wrapping_sub(p[0]) as f64)
        .filter(|x| *x < 100.0)
        .collect();
    intervals.sort_by(f64::total_cmp);
    app.draw_us.sort_by(f64::total_cmp);
    println!("SUMMARY frames={} callbacks={} pointer_enters={} keyboard_events={} draw_us_median={:.3} draw_us_p95={:.3} frame_ms_median={:.3} frame_ms_p95={:.3}",app.frames,app.frame_times.len(),app.enters,app.keys,quantile(&app.draw_us,0.5),quantile(&app.draw_us,0.95),quantile(&intervals,0.5),quantile(&intervals,0.95));
    Ok(())
}
fn quantile(v: &[f64], q: f64) -> f64 {
    if v.is_empty() {
        0.0
    } else {
        v[((v.len() - 1) as f64 * q).round() as usize]
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cardinal_sectors() {
        assert_eq!(sector(100.0, 0.0), Some(0));
        assert_eq!(sector(0.0, 100.0), Some(2));
        assert_eq!(sector(-100.0, 0.0), Some(4));
        assert_eq!(sector(0.0, -100.0), Some(6));
    }
    #[test]
    fn deadzone_and_outside() {
        assert_eq!(sector(0.0, 0.0), None);
        assert_eq!(sector(151.0, 0.0), None);
        assert_eq!(sector(40.0, 0.0), Some(0));
    }
    #[test]
    fn wrap_and_diagonal() {
        assert_eq!(sector(100.0, -0.01), Some(0));
        assert_eq!(sector(70.0, 70.0), Some(1));
    }
    #[test]
    fn percentile() {
        assert_eq!(quantile(&[], 0.5), 0.0);
        assert_eq!(quantile(&[1.0, 2.0, 3.0], 0.5), 2.0);
    }
}
