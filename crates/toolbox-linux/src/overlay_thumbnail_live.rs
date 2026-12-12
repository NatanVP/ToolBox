//! Autoteste sem evdev: o KWin virtual recebe só ponteiro pelo fake-input e o
//! ScreenShot2 devolve os pixels das janelas sintéticas por socket, em memória.

use super::*;
use std::{path::PathBuf, process::Command as Process, str::FromStr};
use toolbox_core::window_switcher::{AppMeta, build_thumbnail_menu};
use wayland_client::globals::GlobalListContents;
use wayland_protocols_plasma::fake_input::client::org_kde_kwin_fake_input::OrgKdeKwinFakeInput;
use zbus::{
    blocking::Connection as Bus,
    zvariant::{Fd, OwnedValue, Value},
};

struct TestPointer;
wayland_client::delegate_noop!(TestPointer: ignore OrgKdeKwinFakeInput);
// O registry_queue_init usa dados próprios.
impl Dispatch<wayland_client::protocol::wl_registry::WlRegistry, GlobalListContents>
    for TestPointer
{
    fn event(
        _: &mut Self,
        _: &wayland_client::protocol::wl_registry::WlRegistry,
        _: wayland_client::protocol::wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

fn wait_for<T>(message: &str, mut predicate: impl FnMut() -> Option<T>) -> T {
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(result) = predicate() {
            return result;
        }
        assert!(Instant::now() < until, "{message}");
        thread::sleep(Duration::from_millis(40));
    }
}

fn task_threads() -> Vec<String> {
    std::fs::read_dir("/proc/self/task")
        .expect("/proc/self/task")
        .filter_map(|entry| {
            let path = entry.ok()?.path().join("comm");
            std::fs::read_to_string(path)
                .ok()
                .map(|s| s.trim().to_owned())
        })
        .collect()
}

fn pipewire_thread_count() -> usize {
    task_threads()
        .into_iter()
        .filter(|name| name.starts_with("pw-") || name.contains("pipewire"))
        .count()
}

fn nodes() -> usize {
    let out = Process::new("timeout")
        .args(["2", "pw-dump"])
        .output()
        .expect("pw-dump privado");
    assert!(out.status.success());
    let graph: Vec<serde_json::Value> = serde_json::from_slice(&out.stdout).expect("grafo");
    graph
        .iter()
        .filter(|obj| obj["type"] == "PipeWire:Interface:Node")
        .count()
}

struct Graph {
    _listener: pipewire::registry::Listener,
    _registry: pipewire::registry::RegistryRc,
    main_loop: pipewire::main_loop::MainLoopRc,
    live: std::rc::Rc<std::cell::RefCell<HashMap<u32, u64>>>,
}

impl Graph {
    fn connect() -> Self {
        pipewire::init();
        let main_loop = pipewire::main_loop::MainLoopRc::new(None).expect("laço PipeWire privado");
        let context =
            pipewire::context::ContextRc::new(&main_loop, None).expect("contexto PipeWire privado");
        let core = context.connect_rc(None).expect("conexão PipeWire privada");
        let registry = core.get_registry_rc().expect("registro PipeWire privado");
        let live = std::rc::Rc::new(std::cell::RefCell::new(HashMap::new()));
        let added = live.clone();
        let removed = live.clone();
        let listener = registry
            .add_listener_local()
            .global(move |global| {
                if global.type_ == pipewire::types::ObjectType::Node
                    && let Some(serial) = global
                        .props
                        .and_then(|p| p.get("object.serial"))
                        .and_then(|s| s.parse::<u64>().ok())
                {
                    added.borrow_mut().insert(global.id, serial);
                }
            })
            .global_remove(move |id| {
                removed.borrow_mut().remove(&id);
            })
            .register();
        Self {
            _listener: listener,
            _registry: registry,
            main_loop,
            live,
        }
    }

    fn serials(&self) -> HashSet<u64> {
        self.main_loop
            .loop_()
            .iterate(pipewire::loop_::Timeout::None);
        self.live.borrow().values().copied().collect()
    }
}

fn fixture_color(window: usize) -> [u8; 3] {
    [
        (32 + 10 * window) as u8,
        (75 + (window * 37) % 120) as u8,
        (185 - (window * 17) % 100) as u8,
    ]
}

struct Screenshot {
    width: u32,
    height: u32,
    data: Vec<u8>,
    stride: usize,
    format: u32,
}

impl Screenshot {
    fn matches_card(&self, layout: ThumbnailLayout, slot: usize, window: usize) -> bool {
        let rect = layout.card(slot, false);
        let sample = (
            rect.left() + rect.width() * 0.25,
            rect.top() + rect.height() * 0.40,
        );
        self.has_color(sample, fixture_color(window))
    }

    fn has_color(&self, (x, y): (f32, f32), [red, green, blue]: [u8; 3]) -> bool {
        let offset = y as usize * self.stride + x as usize * 4;
        let [b, g, r, _] = self.data[offset..offset + 4]
            .try_into()
            .expect("pixel no cartão");
        let (r, b) = match self.format {
            4..=6 => (r, b),
            16..=18 => (b, r),
            _ => panic!("formato de screenshot inesperado"),
        };
        r.abs_diff(red) <= 5 && g.abs_diff(green) <= 5 && b.abs_diff(blue) <= 5
    }

    /// Salva captura apenas de janelas sintéticas do KWin isolado (para inspeção visual do layout).
    fn save_synthetic_png(&self, path: &std::path::Path) {
        let mut rgba = Vec::with_capacity((self.width * self.height * 4) as usize);
        for y in 0..self.height as usize {
            let row = &self.data[y * self.stride..y * self.stride + self.width as usize * 4];
            for px in row.as_chunks::<4>().0 {
                let (r, g, b) = match self.format {
                    4..=6 => (px[2], px[1], px[0]),
                    16..=18 => (px[0], px[1], px[2]),
                    _ => panic!("formato de screenshot inesperado"),
                };
                rgba.extend_from_slice(&[r, g, b, 255]);
            }
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("pasta de capturas sintéticas");
        }
        let file = std::fs::File::create(path).expect("criar PNG sintético");
        let mut encoder = png::Encoder::new(file, self.width, self.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("cabeçalho PNG");
        writer.write_image_data(&rgba).expect("gravar pixels PNG");
    }
}

fn screenshot(bus: &Bus, w: i32, h: i32) -> Screenshot {
    let (mut read, write) = UnixStream::pair().expect("socket em memória");
    read.set_read_timeout(Some(Duration::from_secs(2)))
        .expect("prazo do screenshot");
    let options = HashMap::from([("hide-caller-windows", Value::Bool(false))]);
    let result = bus
        .call_method(
            Some("org.kde.KWin.ScreenShot2"),
            "/org/kde/KWin/ScreenShot2",
            Some("org.kde.KWin.ScreenShot2"),
            "CaptureArea",
            &(
                0i32,
                0i32,
                w as u32,
                h as u32,
                options,
                Fd::from(write.as_fd()),
            ),
        )
        .expect("screenshot autorizado só no barramento privado");
    drop(write);
    let meta: HashMap<String, OwnedValue> = result.body().deserialize().expect("metadados");
    let value = |key| u32::try_from(meta.get(key).expect("campo")).expect("inteiro");
    let stride = value("stride") as usize;
    assert_eq!(value("width"), w as u32);
    assert_eq!(value("height"), h as u32);
    let mut data = vec![0; stride * h as usize];
    read.read_exact(&mut data).expect("pixels em memória");
    Screenshot {
        width: w as u32,
        height: h as u32,
        stride,
        data,
        format: value("format"),
    }
}

fn focused_edge_probe(layout: ThumbnailLayout, slot: usize) -> (f32, f32) {
    let normal = layout.card(slot, false);
    let focused = layout.card(slot, true);
    let inset = layout.card_inset();
    // Sonda uma faixa expandida fora do cartão normal, longe dos cantos arredondados e do texto.
    let candidates = [
        (
            focused.right() - inset.max(18.0),
            (normal.bottom() + focused.bottom()) / 2.0,
        ),
        (
            (normal.right() + focused.right()) / 2.0,
            focused.bottom() - 6.0,
        ),
        (
            (normal.left() + focused.left()) / 2.0,
            focused.bottom() - 6.0,
        ),
        (
            focused.right() - inset.max(18.0),
            (normal.top() + focused.top()) / 2.0,
        ),
    ];
    candidates
        .into_iter()
        .find(|&(x, y)| {
            !(x >= normal.left()
                && x <= normal.right()
                && y >= normal.top()
                && y <= normal.bottom())
        })
        .unwrap_or((focused.right() - 24.0, focused.bottom() - 6.0))
}

fn fallback_card_probe(layout: ThumbnailLayout, slot: usize) -> (f32, f32) {
    let normal = layout.card(slot, false);
    (normal.right() - 24.0, normal.bottom() - 6.0)
}

fn menu_outcome(events: &Receiver<DaemonEvent>, generation: u64) -> MenuOutcome {
    wait_for("desfecho do overlay", || {
        events.try_iter().find_map(|event| match event {
            DaemonEvent::Menu {
                generation: n,
                outcome,
            } if n == generation => Some(outcome),
            _ => None,
        })
    })
}

struct ResumeWirePlumber(i32);
impl Drop for ResumeWirePlumber {
    fn drop(&mut self) {
        let _ = Process::new("kill")
            .args(["-CONT", &self.0.to_string()])
            .status();
    }
}

#[test]
#[ignore = "rodar pelo spike janela-miniatura com KWin e PipeWire privados"]
fn live_thumbnails_isolated() {
    let tmp = PathBuf::from(std::env::var_os("TOOLBOX_P2_RUNTIME").expect("fixture isolada"));
    assert_eq!(
        std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from),
        Some(tmp.join("r"))
    );
    assert_eq!(
        std::env::var_os("PIPEWIRE_RUNTIME_DIR").map(PathBuf::from),
        Some(tmp.join("r"))
    );
    assert_eq!(
        std::env::var("PIPEWIRE_REMOTE").as_deref(),
        Ok("pipewire-0")
    );
    assert_eq!(std::env::var("WAYLAND_DISPLAY").as_deref(), Ok("spike-wl"));
    assert!(std::env::var_os("WAYLAND_SOCKET").is_none());
    let bus_path = format!("unix:path={}", tmp.join("b").display());
    let address = std::env::var("DBUS_SESSION_BUS_ADDRESS").unwrap();
    assert_eq!(address.split(',').next(), Some(bus_path.as_str()));
    let size = std::env::var("TOOLBOX_P2_SIZE").unwrap();
    let (width, height) = size.split_once('x').unwrap();
    let (width, height) = (
        i32::from_str(width).unwrap(),
        i32::from_str(height).unwrap(),
    );
    let save_dir = std::env::var_os("TOOLBOX_P2_SAVE_DIR").map(PathBuf::from);
    let _ = tracing_subscriber::fmt()
        .without_time()
        .with_ansi(false)
        .with_max_level(tracing::Level::DEBUG)
        .with_test_writer()
        .try_init();

    let bus = zbus::blocking::connection::Builder::address(address.as_str())
        .unwrap()
        .method_timeout(Duration::from_secs(3))
        .build()
        .unwrap();
    let (tx, events) = mpsc::channel();
    let kwin = crate::kwin::KwinHandle::spawn(tx.clone()).expect("ponte KWin");
    let mut windows = kwin.list_windows().expect("janelas sintéticas");
    let fixture_index = |title: &str| {
        title
            .strip_prefix("ToolBox Spike ")
            .and_then(|index| index.parse::<usize>().ok())
    };
    windows.retain(|window| fixture_index(&window.title).is_some());
    windows.sort_by_key(|window| fixture_index(&window.title));
    assert_eq!(windows.len(), 22);

    let make_menu = |slice: &[toolbox_core::window_switcher::OpenWindow]| {
        build_thumbnail_menu(slice, |_| AppMeta {
            name: "Fixture".into(),
            icon: None,
        })
        .expect("cartões")
    };
    let menu_3 = make_menu(&windows[..3]);
    let menu_8 = make_menu(&windows[..8]);
    let menu_22 = make_menu(&windows);

    let overlay = OverlayHandle::spawn(tx).expect("overlay");
    let pointer = Connection::connect_to_env().expect("Wayland virtual");
    let (globals, mut queue) = registry_queue_init::<TestPointer>(&pointer).expect("globais");
    let input: OrgKdeKwinFakeInput = globals.bind(&queue.handle(), 4..=4, ()).unwrap();
    input.authenticate(
        "ToolBox".into(),
        "Autoteste de ponteiro no KWin virtual".into(),
    );
    let mut sync = || queue.roundtrip(&mut TestPointer).expect("ponteiro");
    let mid = (f64::from(width) / 2.0, f64::from(height) / 2.0);
    let three = ThumbnailLayout::new(width as f32, height as f32, 3);
    let eight = ThumbnailLayout::new(width as f32, height as f32, 8);
    let twenty = ThumbnailLayout::new(width as f32, height as f32, 20);
    let two = ThumbnailLayout::new(width as f32, height as f32, 2);
    let baseline = nodes();
    let baseline_threads = task_threads().len();
    assert_eq!(pipewire_thread_count(), 0);

    // Abertura 1: 3 janelas (cartões enormes) + foco + cancelar soltando no centro.
    {
        input.pointer_motion_absolute(mid.0, mid.1);
        sync();
        let requested = Instant::now();
        assert!(overlay.open(menu_3, OpenMode::HeldThumbnails, None, 1));
        wait_for("três miniaturas grandes apresentadas", || {
            let screen = screenshot(&bus, width, height);
            (0..3)
                .all(|i| screen.matches_card(three, i, i))
                .then_some(())
        });
        let visible_ms = requested.elapsed().as_secs_f64() * 1000.0;
        wait_for("nós fechados após o primeiro quadro (3 janelas)", || {
            (nodes() == baseline).then_some(())
        });
        let (x, y) = three.center(0);
        input.pointer_motion_absolute(f64::from(x), f64::from(y));
        sync();
        let focused_probe = focused_edge_probe(three, 0);
        let screen = wait_for("cartão apontado cresceu (3 janelas)", || {
            let screen = screenshot(&bus, width, height);
            screen
                .has_color(focused_probe, [33, 45, 67])
                .then_some(screen)
        });
        if let Some(dir) = &save_dir {
            screen.save_synthetic_png(&dir.join(format!("p2-{size}-03-janelas.png")));
        }
        // Volta ao centro e solta para cancelar.
        input.pointer_motion_absolute(mid.0, mid.1);
        sync();
        overlay.release_held();
        assert_eq!(menu_outcome(&events, 1), MenuOutcome::Cancelled);
        wait_for("nós e threads limpos após 3 janelas", || {
            (nodes() == baseline
                && pipewire_thread_count() == 0
                && task_threads().len() <= baseline_threads)
                .then_some(())
        });
        let (cw, ch) = three.card_size();
        println!(
            "P2 {size} n=3 cartão={cw:.0}x{ch:.0} visível_até_ms={visible_ms:.2} nós_fechado=0 pw_threads=0"
        );
    }

    // Abertura 2: 8 janelas + foco + cancelar com Esc.
    {
        input.pointer_motion_absolute(mid.0, mid.1);
        sync();
        let requested = Instant::now();
        assert!(overlay.open(menu_8, OpenMode::HeldThumbnails, None, 2));
        wait_for("oito miniaturas apresentadas", || {
            let screen = screenshot(&bus, width, height);
            (0..8)
                .all(|i| screen.matches_card(eight, i, i))
                .then_some(())
        });
        let visible_ms = requested.elapsed().as_secs_f64() * 1000.0;
        wait_for("nós fechados após o primeiro quadro (8 janelas)", || {
            (nodes() == baseline).then_some(())
        });
        let (x, y) = eight.center(0);
        input.pointer_motion_absolute(f64::from(x), f64::from(y));
        sync();
        let focused_probe = focused_edge_probe(eight, 0);
        let screen = wait_for("cartão apontado cresceu (8 janelas)", || {
            let screen = screenshot(&bus, width, height);
            screen
                .has_color(focused_probe, [33, 45, 67])
                .then_some(screen)
        });
        if let Some(dir) = &save_dir {
            screen.save_synthetic_png(&dir.join(format!("p2-{size}-08-janelas.png")));
        }
        // Esc pela própria surface cancela o P2.
        input.keyboard_key(1, 1);
        input.keyboard_key(1, 0);
        sync();
        assert_eq!(menu_outcome(&events, 2), MenuOutcome::Cancelled);
        wait_for("nós e threads limpos após 8 janelas", || {
            (nodes() == baseline
                && pipewire_thread_count() == 0
                && task_threads().len() <= baseline_threads)
                .then_some(())
        });
        let (cw, ch) = eight.card_size();
        println!(
            "P2 {size} n=8 cartão={cw:.0}x{ch:.0} visível_até_ms={visible_ms:.2} nós_fechado=0 pw_threads=0"
        );
    }

    // Abertura 3: 22 janelas (20 na página 1 + 2 na página 2) + foco + roda + seleção + ativação.
    {
        input.pointer_motion_absolute(mid.0, mid.1);
        sync();
        let requested = Instant::now();
        assert!(overlay.open(menu_22.clone(), OpenMode::HeldThumbnails, None, 3));
        wait_for("vinte miniaturas apresentadas na página 1", || {
            let screen = screenshot(&bus, width, height);
            (0..20)
                .all(|i| screen.matches_card(twenty, i, i))
                .then_some(())
        });
        let visible_ms = requested.elapsed().as_secs_f64() * 1000.0;
        wait_for("nós fechados após o primeiro quadro (20 janelas)", || {
            (nodes() == baseline).then_some(())
        });
        let (x, y) = twenty.center(0);
        input.pointer_motion_absolute(f64::from(x), f64::from(y));
        sync();
        let focused_probe = focused_edge_probe(twenty, 0);
        let screen = wait_for("cartão apontado cresceu (20 janelas)", || {
            let screen = screenshot(&bus, width, height);
            screen
                .has_color(focused_probe, [33, 45, 67])
                .then_some(screen)
        });
        if let Some(dir) = &save_dir {
            screen.save_synthetic_png(&dir.join(format!("p2-{size}-20-janelas.png")));
        }

        // Roda do mouse vai para a página 2 (2 janelas restantes, em cartões enormes).
        input.axis(0, 18.0);
        sync();
        wait_for("a roda mostrou duas outras janelas", || {
            let screen = screenshot(&bus, width, height);
            (screen.matches_card(two, 0, 20) && screen.matches_card(two, 1, 21)).then_some(())
        });
        let (x, y) = two.center(0);
        input.pointer_motion_absolute(f64::from(x), f64::from(y));
        sync();
        let two_probe = focused_edge_probe(two, 0);
        wait_for("cartão apontado cresceu (página 2)", || {
            let screen = screenshot(&bus, width, height);
            screen.has_color(two_probe, [33, 45, 67]).then_some(())
        });
        input.button(0x110, 1);
        input.button(0x110, 0);
        sync();
        assert_eq!(menu_outcome(&events, 3), MenuOutcome::Selected(vec![20]));
        assert!(kwin.activate_window(&windows[20].id, true).unwrap());
        assert!(
            kwin.list_windows()
                .unwrap()
                .iter()
                .any(|w| w.id == windows[20].id && w.active)
        );
        wait_for("nós e threads limpos após 20 janelas + seleção", || {
            (nodes() == baseline
                && pipewire_thread_count() == 0
                && task_threads().len() <= baseline_threads)
                .then_some(())
        });
        let twenty_panel = fallback_card_probe(twenty, 0);
        let two_panel = fallback_card_probe(two, 0);
        wait_for("cartões desapareceram da tela", || {
            let screen = screenshot(&bus, width, height);
            (!screen.has_color(twenty_panel, [24, 30, 44])
                && !screen.has_color(two_panel, [24, 30, 44])
                && !screen.has_color(two_panel, [33, 45, 67]))
            .then_some(())
        });
        let (cw, ch) = twenty.card_size();
        println!(
            "P2 {size} n=20 cartão={cw:.0}x{ch:.0} visível_até_ms={visible_ms:.2} nós_fechado=0 pw_threads=0"
        );
    }

    // Congela apenas o WirePlumber do runner: os produtores aparecem e aguardam link.
    // Assim o cancelamento realmente fecha streams que ainda esperavam o primeiro quadro.
    let graph = Graph::connect();
    let idle = wait_for("grafo de referência", || {
        let serials = graph.serials();
        (serials.len() == baseline).then_some(serials)
    });
    let pid = std::env::var("TOOLBOX_P2_WIREPLUMBER")
        .unwrap()
        .parse::<i32>()
        .unwrap();
    let command = std::fs::read(format!("/proc/{pid}/comm")).unwrap();
    assert_eq!(command, b"wireplumber\n");
    let environ = std::fs::read(format!("/proc/{pid}/environ")).unwrap();
    let runtime = format!("PIPEWIRE_RUNTIME_DIR={}", tmp.join("r").display());
    assert!(environ.split(|&b| b == 0).any(|v| v == runtime.as_bytes()));
    assert!(
        Process::new("kill")
            .args(["-STOP", &pid.to_string()])
            .status()
            .unwrap()
            .success()
    );
    let resume = ResumeWirePlumber(pid);
    input.pointer_motion_absolute(mid.0, mid.1);
    sync();
    assert!(overlay.open(menu_22.clone(), OpenMode::HeldThumbnails, None, 4));
    // Antes de qualquer quadro chegar, os cartões de reserva já aparecem na hora.
    let fallback_probe = fallback_card_probe(twenty, 0);
    wait_for(
        "cartões de reserva apareceram na hora antes das miniaturas",
        || {
            screenshot(&bus, width, height)
                .has_color(fallback_probe, [24, 30, 44])
                .then_some(())
        },
    );
    let pending = wait_for("produtores pendentes na primeira página", || {
        let active: HashSet<_> = graph.serials().difference(&idle).copied().collect();
        (active.len() >= 20).then_some(active)
    });
    input.axis(0, 18.0);
    sync();
    let second = wait_for("troca removeu os produtores antigos", || {
        let active: HashSet<_> = graph.serials().difference(&idle).copied().collect();
        (active.len() >= 2 && active.len() <= 4 && active.is_disjoint(&pending)).then_some(active)
    });
    overlay.close();
    assert_eq!(menu_outcome(&events, 4), MenuOutcome::Cancelled);
    wait_for("radial fechado com uma captura pendente", || {
        (graph.serials() == idle).then_some(())
    });
    println!(
        "P2 {size} troca_pendente nós_página_1={} nós_página_2={} nós_fechado=0",
        pending.len(),
        second.len()
    );

    // Prazo de captura expira mantendo o cartão de reserva visível e fechando os streams.
    assert!(overlay.open(menu_22, OpenMode::HeldThumbnails, None, 5));
    let observed = wait_for("captura pendente antes do prazo", || {
        let n = graph.serials().difference(&idle).count();
        (n >= 20).then_some(n)
    });
    wait_for("captura expirou com o seletor aberto", || {
        (graph.serials() == idle).then_some(())
    });
    assert!(
        screenshot(&bus, width, height).has_color(fallback_probe, [24, 30, 44]),
        "cartão de reserva ficou visível após expirar"
    );
    overlay.release_held();
    assert_eq!(menu_outcome(&events, 5), MenuOutcome::Cancelled);
    drop(graph);
    drop(resume);
    assert_eq!(nodes(), baseline);
    let after_threads = wait_for("nenhuma thread do PipeWire após encerrar", || {
        let count = task_threads().len();
        (pipewire_thread_count() == 0 && count <= baseline_threads).then_some(count)
    });
    println!(
        "P2 {size} prazo nós_antes={observed} nós_depois=0 threads_antes={baseline_threads} threads_depois={after_threads} pw_threads=0"
    );
}
