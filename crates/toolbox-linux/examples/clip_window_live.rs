//! Janela do histórico de clipboard com entradas SINTÉTICAS (nada do histórico real).
//!
//! Imprime só eventos, ids, tempos e tamanhos; nunca conteúdo de clipboard.
//!
//! ```text
//! timeout 20 cargo run -p toolbox-linux --example clip_window_live -- [opções]
//!   (sem opções)          abre e espera o usuário: Enter/Shift+Enter/F/Esc/clique fora (15 s)
//!   --seconds N           espera máxima (padrão 15)
//!   --close-after-ms M    fecha sozinha depois de M ms (mede o 1º quadro sem interação)
//!   --repeat R            repete a abertura R vezes (com --close-after-ms)
//!   --keys                autoteste: depois do foco, manda ↓, F, ↓, Shift+Enter pelo teclado
//!                         virtual (só se a janela recebeu o foco; não cola nada)
//!   --paste               cola de verdade no app em foco quando houver escolha e, 1,5 s depois,
//!                         devolve ao clipboard o texto/imagem que havia antes
//!   --selection-roundtrip oferece um texto sintético pelo `set_selection`, confere a leitura
//!                         pelo monitor e restaura o conteúdo anterior com todos os MIME (menos
//!                         a marca `application/x-kde-onlyReplaceEmpty` do Klipper, que faria o
//!                         KWin ignorar a restauração)
//!   --peek                só lê o clipboard atual: MIME, tamanhos e se é o texto sintético
//! ```
//!
//! Atenção: o conteúdo restaurado é servido por este processo. Ao sair, a seleção fica vazia e
//! o Klipper pode ou não repor o último item dele (medido: às vezes repõe, às vezes não). Por
//! isso `--paste` e `--selection-roundtrip` são para o teste acompanhado pelo usuário.

use std::io::{Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use toolbox_core::clip_history::{Content, Entry};
use toolbox_linux::clip_window::{self, ClipWindowEvent, ClipWindowHandle};
use toolbox_linux::clipboard::{ClipEvent, ClipboardMonitor, SelectionContent};
use toolbox_linux::keyboard::{KeySink, VirtualKeyboard};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_registry::WlRegistry, wl_seat::WlSeat};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols::ext::data_control::v1::client::{
    ext_data_control_device_v1::{self, ExtDataControlDeviceV1},
    ext_data_control_manager_v1::ExtDataControlManagerV1,
    ext_data_control_offer_v1::{self, ExtDataControlOfferV1},
    ext_data_control_source_v1::{self, ExtDataControlSourceV1},
};

/// MIME com que o Klipper marca as próprias restaurações.
const KLIPPER_ONLY_IF_EMPTY: &str = "application/x-kde-onlyReplaceEmpty";

const TERMINALS: [&str; 4] = ["org.kde.konsole", "kitty", "Alacritty", "foot"];

fn png(w: u32, h: u32, rgb: [u8; 3]) -> Arc<[u8]> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, w, h);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("png");
    // Faixas horizontais para a miniatura mostrar alguma coisa.
    let pixels: Vec<u8> = (0..h)
        .flat_map(|y| {
            let k = if (y * 8 / h).is_multiple_of(2) {
                1.0
            } else {
                0.6
            };
            (0..w).flat_map(move |_| rgb.map(|c| (f32::from(c) * k) as u8))
        })
        .collect();
    writer.write_image_data(&pixels).expect("png");
    drop(writer);
    Arc::from(out)
}

fn synthetic_entries() -> Vec<Entry> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    let min = 60_000;
    let text = |id: u64, s: &str, app: Option<&str>, ago: u64, fav: bool| {
        Entry::restore(
            id,
            Content::Text(s.into()),
            app.map(str::to_owned),
            now - ago,
            now - ago,
            fav,
        )
    };
    let image = |id: u64, data: Arc<[u8]>, ago: u64| {
        Entry::restore(
            id,
            Content::Image {
                mime: "image/png".into(),
                data,
            },
            Some("org.kde.spectacle".into()),
            now - ago,
            now - ago,
            false,
        )
    };
    let mut entries = vec![
        text(
            1,
            "Texto sintético do ToolBox: olá, histórico!",
            Some("org.kde.kate"),
            0,
            false,
        ),
        text(
            2,
            "cargo test --workspace",
            Some("org.kde.konsole"),
            2 * min,
            true,
        ),
        image(3, png(1600, 900, [61, 174, 233]), 5 * min),
        text(
            4,
            "Parágrafo longo de exemplo com acentuação — ação, coração, pão — para ver o corte \
             com reticências quando a linha passa da largura do painel.\nSegunda linha.",
            Some("firefox"),
            40 * min,
            false,
        ),
        text(
            5,
            "https://example.org/toolbox",
            Some("firefox"),
            3 * 60 * min,
            false,
        ),
        image(6, png(256, 256, [246, 190, 0]), 26 * 60 * min),
    ];
    for i in 0..14u64 {
        entries.push(text(
            10 + i,
            &format!("Entrada sintética número {}", i + 1),
            None,
            (i + 4) * 24 * 60 * min,
            false,
        ));
    }
    entries
}

struct Args {
    seconds: u64,
    close_after: Option<Duration>,
    repeat: u32,
    keys: bool,
    paste: bool,
    roundtrip: bool,
    peek: bool,
}

fn parse_args() -> Args {
    let mut args = Args {
        seconds: 15,
        close_after: None,
        repeat: 1,
        keys: false,
        paste: false,
        roundtrip: false,
        peek: false,
    };
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        let mut num = || it.next().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        match a.as_str() {
            "--seconds" => args.seconds = num().clamp(1, 60),
            "--close-after-ms" => args.close_after = Some(Duration::from_millis(num())),
            "--repeat" => args.repeat = num().clamp(1, 20) as u32,
            "--keys" => args.keys = true,
            "--paste" => args.paste = true,
            "--selection-roundtrip" => args.roundtrip = true,
            "--peek" => args.peek = true,
            other => {
                eprintln!("opção desconhecida: {other}");
                std::process::exit(2);
            }
        }
    }
    args
}

/// RSS em KiB dos buffers shm (memfd) e da memória anônima, por `/proc/self/smaps`.
fn mem_split() -> (u64, u64) {
    let smaps = std::fs::read_to_string("/proc/self/smaps").unwrap_or_default();
    let (mut memfd, mut anon, mut current) = (0, 0, "");
    for line in smaps.lines() {
        if let Some(rest) = line.strip_prefix("Rss:") {
            let kib: u64 = rest
                .trim()
                .trim_end_matches("kB")
                .trim()
                .parse()
                .unwrap_or(0);
            if current.starts_with("/memfd:") {
                memfd += kib;
            } else if current.is_empty() || current == "[heap]" {
                anon += kib;
            }
        } else if line
            .split_whitespace()
            .next()
            .is_some_and(|f| f.contains('-') && !f.ends_with(':'))
        {
            current = line.split_whitespace().nth(5).unwrap_or("");
        }
    }
    (memfd, anon)
}

fn rss_kib() -> u64 {
    std::fs::read_to_string("/proc/self/statm")
        .ok()
        .and_then(|s| s.split_whitespace().nth(1)?.parse::<u64>().ok())
        .map_or(0, |pages| pages * 4)
}

fn main() {
    let args = parse_args();
    // Logs do ToolBox (nunca conteúdo) com `RUST_LOG=toolbox_linux=debug`.
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    if args.roundtrip || args.peek {
        selection_roundtrip(args.peek);
        return;
    }
    // Antes da medição ociosa: o RSS medido depois é só da janela.
    let entries = synthetic_entries();
    let (tx, rx) = mpsc::channel();
    let window = match ClipWindowHandle::spawn(tx) {
        Ok(w) => w,
        Err(e) => {
            println!("janela indisponível: {e}");
            std::process::exit(1);
        }
    };
    let (memfd, anon) = mem_split();
    println!(
        "rss_kib_ocioso={} memfd_kib={memfd} anon_kib={anon}",
        rss_kib()
    );
    let keyboard = (args.keys || args.paste).then(|| VirtualKeyboard::new().expect("uinput"));
    let (monitor, before) = if args.paste {
        let (ctx, crx) = mpsc::channel();
        let monitor = ClipboardMonitor::spawn(ctx).expect("monitor de clipboard");
        // O roundtrip do `spawn` já entregou a seleção atual (se havia).
        let before = crx.recv_timeout(Duration::from_millis(500)).ok();
        (Some(monitor), before)
    } else {
        (None, None)
    };
    for round in 0..args.repeat {
        window.open(entries.clone(), Some("org.kde.kate".into()));
        let opened = Instant::now();
        let deadline = opened + Duration::from_secs(args.seconds);
        let mut closing_sent = false;
        loop {
            let now = Instant::now();
            if now >= deadline {
                println!("prazo de {} s esgotado; fechando", args.seconds);
                window.close();
                wait_closed(&rx);
                break;
            }
            let mut wait = deadline - now;
            if let Some(after) = args.close_after
                && !closing_sent
            {
                let at = opened + after;
                if now >= at {
                    window.close();
                    closing_sent = true;
                    continue;
                }
                wait = wait.min(at - now);
            }
            let Ok(event) = rx.recv_timeout(wait) else {
                continue;
            };
            println!(
                "[{round}] +{:>4} ms {event:?}",
                opened.elapsed().as_millis()
            );
            match event {
                ClipWindowEvent::Focused if args.keys => {
                    let k = keyboard.as_ref().expect("teclado");
                    for combo in ["down", "f", "down", "shift+enter"] {
                        std::thread::sleep(Duration::from_millis(150));
                        k.send_combo(combo).expect("tecla");
                    }
                }
                ClipWindowEvent::Paste {
                    id,
                    plain,
                    app_hint,
                    ..
                } => {
                    if let (Some(monitor), Some(k)) = (&monitor, &keyboard) {
                        let entry = entries.iter().find(|e| e.id == id).expect("entrada");
                        let terminals: Vec<String> =
                            TERMINALS.iter().map(|t| (*t).to_owned()).collect();
                        let started = Instant::now();
                        // O app real é o que está em foco; o hint sintético não decide o atalho.
                        let _ = app_hint;
                        match clip_window::paste(
                            monitor,
                            k,
                            &entry.content,
                            plain,
                            None,
                            &terminals,
                        ) {
                            Ok(()) => println!(
                                "colado (set_selection + atalho) em {} ms",
                                started.elapsed().as_millis()
                            ),
                            Err(e) => println!("falha ao colar: {e}"),
                        }
                        std::thread::sleep(Duration::from_millis(1500));
                        restore_simple(monitor, before.as_ref());
                    }
                    break;
                }
                ClipWindowEvent::Closed | ClipWindowEvent::Error(_) => break,
                _ => {}
            }
        }
        std::thread::sleep(Duration::from_millis(200));
        let (memfd, anon) = mem_split();
        println!(
            "rss_kib_fechado={} memfd_kib={memfd} anon_kib={anon}",
            rss_kib()
        );
    }
}

fn wait_closed(rx: &Receiver<ClipWindowEvent>) {
    while let Ok(event) = rx.recv_timeout(Duration::from_millis(500)) {
        println!("{event:?}");
        if matches!(event, ClipWindowEvent::Closed) {
            break;
        }
    }
}

/// Devolve o texto/imagem de antes (o que o monitor leu). Segredos nunca foram lidos.
fn restore_simple(monitor: &ClipboardMonitor, before: Option<&ClipEvent>) {
    let content = match before {
        Some(ClipEvent {
            text: Some(text), ..
        }) => Some(SelectionContent::text(text)),
        Some(ClipEvent {
            image: Some((mime, data)),
            ..
        }) => Some(SelectionContent::image(mime, Arc::from(data.as_slice()))),
        _ => None,
    };
    match content {
        Some(c) => match monitor.set_selection(c, Duration::from_millis(500)) {
            Ok(()) => println!("clipboard anterior restaurado"),
            Err(e) => println!("falha ao restaurar o clipboard: {e}"),
        },
        None => println!("não havia texto/imagem legível antes; nada a restaurar"),
    }
}

// ------------------------------------------------------------------------------ roundtrip

/// Cliente data-control cru: lê a seleção atual com todos os MIME e a reoferece igual.
struct Raw {
    offer: Option<(ExtDataControlOfferV1, Vec<String>)>,
    payloads: Vec<(String, Vec<u8>)>,
}

/// MIME de uma oferta, acumulados pelos eventos `offer`.
type Mimes = std::sync::Mutex<Vec<String>>;

macro_rules! noop {
    ($t:ty, $d:ty) => {
        impl Dispatch<$t, $d> for Raw {
            fn event(
                _: &mut Self,
                _: &$t,
                _: <$t as Proxy>::Event,
                _: &$d,
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
            }
        }
    };
}
noop!(WlRegistry, GlobalListContents);
noop!(WlSeat, ());
noop!(ExtDataControlManagerV1, ());

impl Dispatch<ExtDataControlOfferV1, Mimes> for Raw {
    fn event(
        _: &mut Self,
        _: &ExtDataControlOfferV1,
        event: ext_data_control_offer_v1::Event,
        mimes: &Mimes,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let ext_data_control_offer_v1::Event::Offer { mime_type } = event
            && let Ok(mut list) = mimes.lock()
        {
            list.push(mime_type);
        }
    }
}

impl Dispatch<ExtDataControlDeviceV1, ()> for Raw {
    fn event(
        state: &mut Self,
        _: &ExtDataControlDeviceV1,
        event: ext_data_control_device_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_data_control_device_v1::Event::Selection { id: Some(offer) } => {
                let mimes = offer
                    .data::<Mimes>()
                    .and_then(|m| m.lock().ok().map(|m| m.clone()))
                    .unwrap_or_default();
                if let Some((old, _)) = state.offer.replace((offer, mimes)) {
                    old.destroy();
                }
            }
            ext_data_control_device_v1::Event::Selection { id: None } => {
                if let Some((old, _)) = state.offer.take() {
                    old.destroy();
                }
            }
            ext_data_control_device_v1::Event::PrimarySelection { id: Some(offer) } => {
                offer.destroy();
            }
            _ => {}
        }
    }

    wayland_client::event_created_child!(Raw, ExtDataControlDeviceV1, [
        ext_data_control_device_v1::EVT_DATA_OFFER_OPCODE => (ExtDataControlOfferV1, Mimes::default()),
    ]);
}

impl Dispatch<ExtDataControlSourceV1, ()> for Raw {
    fn event(
        state: &mut Self,
        _: &ExtDataControlSourceV1,
        event: ext_data_control_source_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let ext_data_control_source_v1::Event::Send { mime_type, fd } = event
            && let Some((_, data)) = state.payloads.iter().find(|(m, _)| *m == mime_type)
        {
            let mut file = std::fs::File::from(fd);
            let _ = file.write_all(data);
        }
    }
}

fn read_mime(
    conn: &Connection,
    offer: &ExtDataControlOfferV1,
    mime: &str,
) -> std::io::Result<Vec<u8>> {
    let mut fds = [-1; 2];
    // SAFETY: array com duas posições graváveis; os fds viram OwnedFd logo abaixo.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: descritores novos e exclusivos.
    let (rx, tx) = unsafe {
        use std::os::fd::FromRawFd;
        (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1]))
    };
    offer.receive(mime.to_owned(), tx.as_fd());
    conn.flush().map_err(std::io::Error::other)?;
    drop(tx);
    let mut data = Vec::new();
    std::fs::File::from(rx)
        .take(16 * 1024 * 1024)
        .read_to_end(&mut data)?;
    Ok(data)
}

fn digest(payloads: &[(String, Vec<u8>)]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut sorted: Vec<_> = payloads.iter().collect();
    sorted.sort();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    sorted.hash(&mut h);
    h.finish()
}

fn snapshot(
    conn: &Connection,
    queue: &mut wayland_client::EventQueue<Raw>,
    raw: &mut Raw,
) -> Option<Vec<(String, Vec<u8>)>> {
    queue.roundtrip(raw).expect("roundtrip");
    let (offer, mimes) = raw.offer.as_ref()?;
    if mimes.iter().any(|m| m == "x-kde-passwordManagerHint") {
        return None;
    }
    let mut out = Vec::new();
    for mime in mimes {
        match read_mime(conn, offer, mime) {
            Ok(data) => out.push((mime.clone(), data)),
            Err(e) => println!("MIME ilegível ({e}); ignorado"),
        }
    }
    Some(out)
}

fn selection_roundtrip(peek_only: bool) {
    let conn = Connection::connect_to_env().expect("wayland");
    let (globals, mut queue) = registry_queue_init::<Raw>(&conn).expect("registry");
    let qh = queue.handle();
    let manager: ExtDataControlManagerV1 = globals.bind(&qh, 1..=1, ()).expect("manager");
    let seat: WlSeat = globals.bind(&qh, 1..=1, ()).expect("seat");
    let _device = manager.get_data_device(&seat, &qh, ());
    let mut raw = Raw {
        offer: None,
        payloads: Vec::new(),
    };
    queue.roundtrip(&mut raw).expect("roundtrip");
    let Some(before) = snapshot(&conn, &mut queue, &mut raw) else {
        println!("clipboard vazio ou marcado como segredo: roundtrip não executado");
        return;
    };
    let before_digest = digest(&before);
    println!(
        "antes: {} MIME, {} bytes no total, digest {before_digest:x}",
        before.len(),
        before.iter().map(|(_, d)| d.len()).sum::<usize>()
    );
    if peek_only {
        let synthetic = "ToolBox: texto sintético do roundtrip".as_bytes();
        let mimes: Vec<(&str, usize, bool)> = before
            .iter()
            .map(|(m, d)| (m.as_str(), d.len(), d == synthetic))
            .collect();
        println!("MIME (nome, bytes, é o texto sintético): {mimes:?}");
        return;
    }

    let (tx, rx) = mpsc::channel();
    let monitor = ClipboardMonitor::spawn(tx).expect("monitor");
    let _ = rx.recv_timeout(Duration::from_millis(300));
    let synthetic = "ToolBox: texto sintético do roundtrip";
    let started = Instant::now();
    monitor
        .set_selection(
            SelectionContent::plain_text(synthetic),
            Duration::from_millis(500),
        )
        .expect("set_selection");
    println!(
        "set_selection confirmado em {} µs",
        started.elapsed().as_micros()
    );
    let got = rx
        .recv_timeout(Duration::from_secs(2))
        .expect("leitura pelo monitor");
    println!(
        "monitor leu a nossa oferta: mimes={:?} texto_igual={}",
        got.mimes,
        got.text.as_deref() == Some(synthetic)
    );
    let other = snapshot(&conn, &mut queue, &mut raw).unwrap_or_default();
    println!(
        "outro cliente leu: {} MIME, texto_igual={}",
        other.len(),
        other.iter().any(|(_, d)| d == synthetic.as_bytes())
    );

    // Restaura com todos os MIME e os mesmos bytes, menos a marca do Klipper: com ela o KWin
    // só aceita a seleção se o clipboard estiver vazio (e não está: é o texto sintético).
    let before: Vec<(String, Vec<u8>)> = before
        .into_iter()
        .filter(|(m, _)| m != KLIPPER_ONLY_IF_EMPTY)
        .collect();
    let source = manager.create_data_source(&qh, ());
    for (mime, _) in &before {
        source.offer(mime.clone());
    }
    raw.payloads = before;
    let device = manager.get_data_device(&seat, &qh, ());
    device.set_selection(Some(&source));
    queue.roundtrip(&mut raw).expect("roundtrip");
    // O monitor (outra thread) lê a restauração, atendida por este processo; ler aqui
    // mesmo travaria, porque esta thread é quem responde aos `send`.
    let mut restored = None;
    for _ in 0..20 {
        queue.roundtrip(&mut raw).expect("roundtrip");
        if let Ok(ev) = rx.recv_timeout(Duration::from_millis(100)) {
            restored = Some(ev);
            break;
        }
    }
    let original_text = raw
        .payloads
        .iter()
        .find(|(m, _)| m == "text/plain;charset=utf-8" || m == "text/plain")
        .map(|(_, d)| d.clone());
    match restored {
        Some(ev) => {
            let mut a: Vec<&String> = ev.mimes.iter().collect();
            let mut b: Vec<&String> = raw.payloads.iter().map(|(m, _)| m).collect();
            a.sort();
            b.sort();
            println!(
                "restaurado: mesmos_mime={} texto_igual={} (digest antes {:x})",
                a == b,
                ev.text.map(String::into_bytes) == original_text,
                before_digest
            );
        }
        None => println!("restauração não observada pelo monitor"),
    }
    drop(monitor);
    // Ao sair, este processo deixa de ser dono; o Klipper (padrão: não deixar o clipboard
    // vazio) devolve a cópia que já leu.
}
