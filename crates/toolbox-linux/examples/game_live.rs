//! "Jogo" falso em tela cheia + roteiro do menu radial por cima dele (Leva 4, Task 7).
//!
//! **Só roda num KWin isolado** (`TOOLBOX_ISOLATED_KWIN=1`): move o ponteiro pelo `fake_input`.
//! Não lê nem escreve configuração, clipboard ou uinput.
//!
//! Três casos: `lock` (Wayland, `pointer_constraints` + `relative_pointer`, cursor escondido),
//! `free` (Wayland em tela cheia sem trava) e `x11` (XWayland em tela cheia, grab com
//! confinamento, cursor invisível e recentralização a cada movimento).
//!
//! ```text
//! cargo build -p toolbox-linux --example game_live
//! D=$(mktemp -d); mkdir -m700 "$D/run" "$D/config"
//! env -u WAYLAND_DISPLAY -u DISPLAY HOME="$D" XDG_CONFIG_HOME="$D/config" \
//!   XDG_DATA_HOME="$D/data" XDG_CACHE_HOME="$D/cache" XDG_RUNTIME_DIR="$D/run" \
//!   TOOLBOX_ISOLATED_KWIN=1 KWIN_WAYLAND_NO_PERMISSION_CHECKS=1 \
//!   timeout 90 dbus-run-session -- kwin_wayland --virtual --output-count 2 --xwayland --no-lockscreen \
//!   --socket tbx-jogo --exit-with-session target/debug/examples/game_live
//! ```

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::process::{Child, Command, ExitCode, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use toolbox_core::{Action, Config, DaemonEvent, Menu, MenuItem, MenuOutcome, profile};
use toolbox_linux::kwin::KwinHandle;
use toolbox_linux::overlay::{OpenMode, OverlayHandle};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_registry;
use wayland_client::{Connection, Dispatch, QueueHandle};
use wayland_protocols_plasma::fake_input::client::org_kde_kwin_fake_input::OrgKdeKwinFakeInput;

use zbus::zvariant::{Fd, OwnedValue, Value};

#[path = "game_live/wayland.rs"]
mod wayland;
#[path = "game_live/x11.rs"]
mod x11;

/// Uma linha por evento no stdout do "jogo"; o roteiro lê e confere.
pub fn report(line: std::fmt::Arguments<'_>) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

struct Driver;
impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Driver {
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
wayland_client::delegate_noop!(Driver: ignore OrgKdeKwinFakeInput);

struct Game {
    child: Child,
    lines: Receiver<String>,
}

impl Game {
    fn spawn(mode: &str) -> std::io::Result<Self> {
        let mut child = Command::new(std::env::current_exe()?)
            .args(["client", mode])
            .stdout(Stdio::piped())
            .spawn()?;
        let Some(stdout) = child.stdout.take() else {
            return Err(std::io::Error::other("sem stdout do jogo"));
        };
        let (tx, lines) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Ok(Self { child, lines })
    }

    /// Tudo o que o jogo relatou nos próximos `wait`, com os movimentos resumidos.
    fn drain(&self, wait: Duration) -> Vec<String> {
        let end = Instant::now() + wait;
        let mut all: Vec<String> = Vec::new();
        while let Ok(line) = self
            .lines
            .recv_timeout(end.saturating_duration_since(Instant::now()))
        {
            let kind = line.split(' ').next().unwrap_or("").to_owned();
            if matches!(kind.as_str(), "rel" | "motion")
                && all.last().is_some_and(|l| l.starts_with(&kind))
            {
                all.pop();
            }
            all.push(line);
        }
        all
    }
}

impl Drop for Game {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Pixels que mudam em volta do ponteiro quando a captura inclui o cursor: 0 = invisível.
fn cursor_pixels(x: i32, y: i32) -> std::io::Result<usize> {
    const SIDE: u32 = 48;
    let bus = zbus::blocking::Connection::session().map_err(std::io::Error::other)?;
    let shot = |include: bool| -> std::io::Result<Vec<u8>> {
        let (mut read, write) = UnixStream::pair()?;
        read.set_read_timeout(Some(Duration::from_secs(2)))?;
        let options = HashMap::from([("include-cursor", Value::Bool(include))]);
        let reply = bus
            .call_method(
                Some("org.kde.KWin.ScreenShot2"),
                "/org/kde/KWin/ScreenShot2",
                Some("org.kde.KWin.ScreenShot2"),
                "CaptureArea",
                &(x - 8, y - 8, SIDE, SIDE, options, Fd::from(write.as_fd())),
            )
            .map_err(std::io::Error::other)?;
        drop(write);
        let meta: HashMap<String, OwnedValue> =
            reply.body().deserialize().map_err(std::io::Error::other)?;
        let stride = meta
            .get("stride")
            .and_then(|v| u32::try_from(v).ok())
            .ok_or_else(|| std::io::Error::other("captura sem stride"))?;
        let mut data = vec![0; (stride * SIDE) as usize];
        read.read_exact(&mut data)?;
        Ok(data)
    };
    Ok(shot(false)?
        .chunks(4)
        .zip(shot(true)?.chunks(4))
        .filter(|(a, b)| a != b)
        .count())
}

/// Quatro folhas: a de cima (índice 0) é a escolhida pelo roteiro. Nada é executado.
fn leaf_menu() -> Menu {
    let item = |label: &str| MenuItem {
        label: label.into(),
        icon: None,
        action: Some(Action::Keys {
            combo: "Alt+Tab".into(),
        }),
        items: Vec::new(),
        description: None,
        theme: None,
        highlight: None,
        key: None,
        pad_button: None,
    };
    Menu {
        items: vec![
            item("Cima"),
            item("Direita"),
            item("Baixo"),
            item("Esquerda"),
        ],
    }
}

fn drive(
    mode: &str,
    events: &Receiver<DaemonEvent>,
    overlay: &OverlayHandle,
) -> std::io::Result<bool> {
    let connection = Connection::connect_to_env().map_err(std::io::Error::other)?;
    let (globals, mut queue) =
        registry_queue_init::<Driver>(&connection).map_err(std::io::Error::other)?;
    let input: OrgKdeKwinFakeInput = globals
        .bind(&queue.handle(), 4..=4, ())
        .map_err(std::io::Error::other)?;
    input.authenticate("ToolBox".into(), "Autoteste no KWin virtual".into());
    let mut sync = || queue.roundtrip(&mut Driver).map(drop);
    // O ponteiro começa no meio do primeiro monitor, onde o jogo vai abrir.
    input.pointer_motion_absolute(512.0, 384.0);
    sync().map_err(std::io::Error::other)?;
    let mut relative = |dx: f64, dy: f64, steps: u32| -> std::io::Result<()> {
        for _ in 0..steps {
            input.pointer_motion(dx, dy);
            sync().map_err(std::io::Error::other)?;
            thread::sleep(Duration::from_millis(8));
        }
        Ok(())
    };

    println!("\n== caso {mode} ==");
    while events.try_recv().is_ok() {}
    let game = Game::spawn(mode)?;
    println!("jogo pronto: {:?}", game.drain(Duration::from_millis(1500)));
    for event in events.try_iter() {
        if let DaemonEvent::ActiveWindow(window) = event
            && !window.app_id.is_empty()
        {
            // Como o daemon: o overlay sabe se a janela ativa está em tela cheia.
            overlay.set_fullscreen(window.fullscreen);
            let effective = profile::resolve(&Config::default(), &window);
            println!(
                "janela ativa: app_id={} fullscreen={} -> gestos={} bloqueio={:?}",
                window.app_id, window.fullscreen, effective.gestures_enabled, effective.block
            );
        }
    }
    relative(3.0, 0.0, 5)?;
    println!(
        "antes do menu: {:?}",
        game.drain(Duration::from_millis(300))
    );

    overlay.open(leaf_menu(), OpenMode::HeldButton, None, 1);
    let opened = game.drain(Duration::from_millis(600));
    println!("menu aberto: {opened:?}");
    let mut kept_focus = !opened
        .iter()
        .any(|l| l.starts_with("kbd-leave") || l == "focus-is-game false");
    relative(0.0, -10.0, 15)?;
    thread::sleep(Duration::from_millis(600));
    // O ponteiro partiu de (512, 384) mais os poucos pixels de cada caso, e subiu 150.
    let x = match mode {
        "free" => 527,
        "x11" => 515,
        _ => 512,
    };
    let cursor = cursor_pixels(x, 234)?;
    println!("pixels do cursor sobre o menu: {cursor}");
    let moving = game.drain(Duration::from_millis(200));
    kept_focus &= !moving
        .iter()
        .any(|l| l.starts_with("kbd-leave") || l == "focus-is-game false");
    println!("movendo para cima: {moving:?}");
    println!("jogo manteve o foco do teclado: {kept_focus}");
    overlay.release_held();
    let mut outcome = None;
    let end = Instant::now() + Duration::from_secs(2);
    while let Ok(event) = events.recv_timeout(end.saturating_duration_since(Instant::now())) {
        match event {
            DaemonEvent::Menu { outcome: o, .. } => {
                outcome = Some(o);
                break;
            }
            DaemonEvent::IntegrationError { source, message } => {
                println!("erro de integração ({source}): {message}");
            }
            _ => {}
        }
    }
    println!("desfecho do menu: {outcome:?}");
    println!("menu fechado: {:?}", game.drain(Duration::from_millis(800)));
    relative(5.0, 0.0, 5)?;
    input.button(0x110, 1);
    input.button(0x110, 0);
    relative(0.0, 0.0, 1)?;
    println!(
        "jogando depois: {:?}",
        game.drain(Duration::from_millis(400))
    );
    Ok(cursor > 0
        && kept_focus
        && matches!(outcome, Some(MenuOutcome::Selected(ref path)) if path.first() == Some(&0)))
}

fn run() -> std::io::Result<bool> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_ansi(false)
        .init();
    let (tx, events) = mpsc::channel();
    let _kwin = KwinHandle::spawn(tx.clone())?;
    let overlay = OverlayHandle::spawn(tx)?;
    thread::sleep(Duration::from_millis(500));
    let mut ok = true;
    let cases: Vec<String> = std::env::args().skip(1).collect();
    for mode in ["lock", "free", "x11"] {
        if cases.is_empty() || cases.iter().any(|c| c == mode) {
            let passed = drive(mode, &events, &overlay)?;
            println!(
                "caso {mode}: foco mantido, cursor visível e item do topo escolhido = {passed}"
            );
            ok &= passed;
            overlay.close();
            thread::sleep(Duration::from_millis(500));
        }
    }
    Ok(ok)
}

fn main() -> ExitCode {
    if std::env::var_os("TOOLBOX_ISOLATED_KWIN").is_none() {
        eprintln!("recusado fora do KWin isolado (TOOLBOX_ISOLATED_KWIN=1): move o ponteiro");
        return ExitCode::FAILURE;
    }
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("client") {
        let result = match args.get(2).map(String::as_str) {
            Some("x11") => x11::run(),
            mode => wayland::run(mode == Some("lock")),
        };
        return match result {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                report(format_args!("erro {error}"));
                ExitCode::FAILURE
            }
        };
    }
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("roteiro falhou: {error}");
            ExitCode::FAILURE
        }
    }
}
