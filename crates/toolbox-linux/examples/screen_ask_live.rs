//! Autoteste do cartão "Perguntar sobre a tela": SÓ em KWin isolado. O provedor é o `ChatGpt`
//! de verdade apontado para um servidor falso em loopback, com sessão em memória; a imagem é
//! sintética e o "copiar" só guarda o texto neste processo (nada de clipboard).
//!
//! ```text
//! cargo build -p toolbox-linux --example screen_ask_live
//! KWIN_WAYLAND_NO_PERMISSION_CHECKS=1 timeout 90 dbus-run-session -- sh -c '
//!   kwin_wayland --virtual --socket tbx-tela --no-lockscreen >/dev/null 2>&1 &
//!   sleep 2; WAYLAND_DISPLAY=tbx-tela TOOLBOX_ISOLATED=1 \
//!     target/debug/examples/screen_ask_live; r=$?; kill %1; exit $r'
//! ```

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use toolbox_core::theme::Theme;
use toolbox_linux::rewrite::ChatGpt;
use toolbox_linux::rewrite::chatgpt::oauth::Endpoints;
use toolbox_linux::rewrite::chatgpt::store::{self, MemoryStore, Session, Slot};
use toolbox_linux::rewrite::secrets::Secret;
use toolbox_linux::screen_ask::{self, ScreenAskHandle, consent_block};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_registry;
use wayland_client::{Connection, Dispatch, QueueHandle};
use wayland_protocols_plasma::fake_input::client::org_kde_kwin_fake_input::OrgKdeKwinFakeInput;

const ANSWER: &str = "resposta fixa do provedor falso";
const KEY_ESC: u32 = 1;
const KEY_1: u32 = 2;
const KEY_ENTER: u32 = 28;
const KEY_LEFTCTRL: u32 = 29;
const KEY_O: u32 = 24;
const KEY_I: u32 = 23;
const KEY_C: u32 = 46;
const BTN_LEFT: u32 = 0x110;

struct Input;
impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Input {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
wayland_client::delegate_noop!(Input: ignore OrgKdeKwinFakeInput);

/// Status e atraso da próxima resposta de `/responses`.
#[derive(Clone, Copy)]
struct Behaviour {
    status: u16,
    delay: Duration,
}

/// Servidor HTTP falso: guarda o corpo de cada `/responses`.
fn server(behaviour: Arc<Mutex<Behaviour>>) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("loopback");
    let base = format!("http://{}", listener.local_addr().expect("porta"));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream);
            let (mut line, mut length, mut path) = (String::new(), 0usize, String::new());
            while reader.read_line(&mut line).is_ok_and(|n| n > 0) && line != "\r\n" {
                if path.is_empty() {
                    path = line.split_whitespace().nth(1).unwrap_or("").to_owned();
                }
                if let Some((name, value)) = line.split_once(':')
                    && name.eq_ignore_ascii_case("content-length")
                {
                    length = value.trim().parse().unwrap_or(0);
                }
                line.clear();
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).expect("corpo");
            let (status, kind, reply) = if path.ends_with("/models") {
                let models =
                    r#"{"models":[{"slug":"falso-mini","display_name":"F","visibility":"list"}]}"#;
                (200, "application/json", models.to_owned())
            } else {
                log.lock()
                    .expect("log")
                    .push(String::from_utf8_lossy(&body).into_owned());
                let now = *behaviour.lock().expect("modo");
                std::thread::sleep(now.delay);
                let events = format!(
                    "data: {{\"type\":\"response.output_text.delta\",\"delta\":\"{ANSWER}\"}}\n\n\
                     data: {{\"type\":\"response.completed\"}}\n\n"
                );
                (now.status, "text/event-stream", events)
            };
            let _ = write!(
                reader.get_mut(),
                "HTTP/1.1 {status} X\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\
                 Connection: close\r\n\r\n{reply}",
                reply.len()
            );
        }
    });
    (base, seen)
}

fn memory_store() -> MemoryStore {
    let store = MemoryStore::default();
    let session = Session {
        client_id: "cliente-falso".into(),
        subject: "usuario-falso".into(),
        id_token: Secret::new("falso".into()),
        access_token: Secret::new("falso".into()),
        refresh_token: None,
        expires_at: u64::MAX / 2,
        scopes: ["openid", "chatgpt.tokens.use.direct", "resource.invoke"]
            .map(String::from)
            .to_vec(),
    };
    store::save(&store, Slot::Session, &session).expect("sessão falsa");
    store
}

/// PNG sintético 400×200: no cartão vira 320×160, o que fixa a posição dos botões.
fn png() -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, 400, 200);
    encoder.set_color(png::ColorType::Rgb);
    let mut writer = encoder.write_header().expect("png");
    let pixels: Vec<u8> = (0..400 * 200 * 3)
        .map(|i| if (i / 2400) % 2 == 0 { 200 } else { 90 })
        .collect();
    writer.write_image_data(&pixels).expect("png");
    drop(writer);
    out
}

struct Rig {
    base: String,
    copied: Arc<Mutex<Vec<String>>>,
    errors: Arc<Mutex<Vec<String>>>,
}

impl Rig {
    fn card(&self, blocked: Option<String>) -> ScreenAskHandle {
        let base = self.base.clone();
        let errors = Arc::clone(&self.errors);
        let ask: screen_ask::Ask = Arc::new(move |png, ask, cancel| {
            let endpoints = Endpoints {
                api: format!("{base}/v1"),
                local: true,
                ..Endpoints::openai()
            };
            let provider = ChatGpt::new(
                "tela".into(),
                None,
                Some(true),
                endpoints,
                Box::new(memory_store()),
            );
            provider
                .ask_png(png, ask, Instant::now() + Duration::from_secs(10), cancel)
                .map_err(|e| {
                    errors.lock().expect("erros").push(e.to_string());
                    e.to_string()
                })
        });
        let copied = Arc::clone(&self.copied);
        let copy: screen_ask::CopyText = Arc::new(move |text| {
            copied.lock().expect("copiados").push(text.to_owned());
            Ok(())
        });
        screen_ask::open(png(), &Theme::toolbox(), blocked, ask, copy).expect("cartão")
    }
}

fn pause() {
    std::thread::sleep(Duration::from_millis(500));
}

fn check(name: &str, ok: bool, failed: &AtomicBool) {
    println!("{} {name}", if ok { "ok   " } else { "FALHA" });
    if !ok {
        failed.store(true, Ordering::Relaxed);
    }
}

fn main() -> std::process::ExitCode {
    // Trava contra rodar no desktop de verdade: o teste injeta teclas e cliques.
    if std::env::var_os("TOOLBOX_ISOLATED").is_none() {
        eprintln!("rode só em KWin isolado (ver o comentário no topo do arquivo)");
        return std::process::ExitCode::FAILURE;
    }
    let connection = Connection::connect_to_env().expect("Wayland virtual");
    let (globals, mut queue) = registry_queue_init::<Input>(&connection).expect("globais");
    let input: OrgKdeKwinFakeInput = globals
        .bind(&queue.handle(), 4..=4, ())
        .expect("fake_input");
    input.authenticate("ToolBox".into(), "Autoteste no KWin virtual".into());
    let mut sync = || {
        queue.roundtrip(&mut Input).expect("entrada");
    };
    let mut tap = |code: u32| {
        input.keyboard_key(code, 1);
        input.keyboard_key(code, 0);
        sync();
        pause();
    };
    let click_sync = {
        let connection = connection.clone();
        let input = input.clone();
        move |x: f64, y: f64| {
            input.pointer_motion_absolute(x, y);
            connection.roundtrip().expect("ponteiro");
            pause();
            input.button(BTN_LEFT, 1);
            input.button(BTN_LEFT, 0);
            connection.roundtrip().expect("clique");
            pause();
        }
    };
    let point = |x: f64, y: f64| {
        input.pointer_motion_absolute(x, y);
        connection.roundtrip().expect("ponteiro");
    };

    let behaviour = Arc::new(Mutex::new(Behaviour {
        status: 200,
        delay: Duration::ZERO,
    }));
    let (base, seen) = server(Arc::clone(&behaviour));
    let rig = Rig {
        base,
        copied: Arc::default(),
        errors: Arc::default(),
    };
    let sent = || seen.lock().expect("pedidos").len();
    let failed = AtomicBool::new(false);

    // O cartão abre junto do cursor: com o ponteiro em (200,100), o canto fica em (212,112).
    let open = |blocked| {
        // O `enter` sai assim que a surface é mapeada sob o ponteiro: posicione antes.
        point(200.0, 100.0);
        let card = rig.card(blocked);
        pause();
        card
    };

    // 1. Tecla 1: um pedido, resposta, Ctrl+C copia, Esc fecha.
    let card = open(None);
    check("nada enviado antes da escolha", sent() == 0, &failed);
    tap(KEY_1);
    check("tecla 1 envia um pedido", sent() == 1, &failed);
    {
        let body = seen.lock().expect("pedidos");
        let first = body.first().map(String::as_str).unwrap_or("");
        check(
            "corpo com imagem, store=false e a ordem de explicar",
            first.contains("data:image/png;base64,")
                && first.contains("\"store\":false")
                && first.contains("Explique o que aparece"),
            &failed,
        );
    }
    input.keyboard_key(KEY_LEFTCTRL, 1);
    tap(KEY_C);
    input.keyboard_key(KEY_LEFTCTRL, 0);
    check(
        "Ctrl+C copia a resposta",
        rig.copied.lock().expect("copiados").as_slice() == [ANSWER],
        &failed,
    );
    tap(KEY_ESC);
    check("Esc fecha o cartão", !card.is_open(), &failed);
    drop(card);

    // 2. Clique em "2 Traduzir" (coluna direita da primeira linha de botões).
    let card = open(None);
    click_sync(212.0 + 385.0, 112.0 + 246.0);
    check("clique em Traduzir envia", sent() == 2, &failed);
    check(
        "o pedido é o de tradução",
        seen.lock()
            .expect("pedidos")
            .last()
            .is_some_and(|b| b.contains("Traduza para o português")),
        &failed,
    );
    // Clique fora do cartão passa para o que está atrás e não o fecha.
    click_sync(900.0, 700.0);
    check(
        "clique fora não fecha nem reenvia",
        card.is_open() && sent() == 2,
        &failed,
    );
    drop(card);

    // 3. Pergunta livre: digita "oi" e Enter (o foco volta ao passar o clique no cartão).
    let card = open(None);
    tap(KEY_O);
    tap(KEY_I);
    tap(KEY_ENTER);
    check(
        "texto livre + Enter envia a pergunta",
        sent() == 3
            && seen
                .lock()
                .expect("pedidos")
                .last()
                .is_some_and(|b| b.contains("\"text\":\"oi\"")),
        &failed,
    );
    drop(card);

    // 4. Esc enquanto espera cancela.
    behaviour.lock().expect("modo").delay = Duration::from_secs(3);
    let card = open(None);
    tap(KEY_1);
    tap(KEY_ESC);
    check("Esc cancela durante a espera", !card.is_open(), &failed);
    drop(card);
    std::thread::sleep(Duration::from_secs(4));

    // 5. Cota esgotada.
    *behaviour.lock().expect("modo") = Behaviour {
        status: 429,
        delay: Duration::ZERO,
    };
    rig.errors.lock().expect("erros").clear();
    let card = open(None);
    tap(KEY_1);
    check(
        "cota esgotada chega ao cartão como cota",
        rig.errors.lock().expect("erros").as_slice() == ["limite de uso do provedor"]
            && card.is_open(),
        &failed,
    );
    drop(card);

    // 6. Sem consentimento: o cartão abre, mas nada sai.
    let before = sent();
    let card = open(consent_block(Some(false)));
    tap(KEY_1);
    tap(KEY_O);
    tap(KEY_ENTER);
    check(
        "sem consentimento nada é enviado",
        sent() == before,
        &failed,
    );
    tap(KEY_ESC);
    check("Esc fecha o aviso", !card.is_open(), &failed);

    println!("pedidos ao provedor falso: {}", sent());
    if failed.load(Ordering::Relaxed) {
        std::process::ExitCode::FAILURE
    } else {
        std::process::ExitCode::SUCCESS
    }
}
