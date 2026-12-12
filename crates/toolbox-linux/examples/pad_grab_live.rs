//! Teste ao vivo do grab do controle (Leva 5, Task 2): um controle virtual pelo uinput, um
//! "jogo" (segundo leitor do mesmo nó) e a thread real do `GamepadHandle`. Não precisa de KWin.
//!
//! Confere, com o menu aberto, que o jogo não recebe nada; depois do fechamento, que recebe o
//! estado certo (sem botão preso nem analógico preso); que `block_game = false` não faz grab;
//! e que largar o `GamepadHandle` com o menu aberto também solta o grab. Termina em 30 s no
//! máximo. O daemon só abre o controle virtual do roteiro (`TOOLBOX_PAD_ONLY_NAME`): o grab vale
//! para todos os controles abertos e o do usuário nunca pode entrar no teste. Nunca cria mouse
//! nem teclado.

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::mpsc::{Receiver, channel};
use std::thread::sleep;
use std::time::{Duration, Instant};

use toolbox_core::{DaemonEvent, PadEvent};
use toolbox_linux::gamepad::{FIXTURE_PREFIX, GamepadHandle, PadSettings, check_fixture_guard};

const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_ABS: u16 = 3;
const BTN_SOUTH: u16 = 0x130;
const BTN_SELECT: u16 = 0x13a;
const ABS_X: u16 = 0;
const ABS_Y: u16 = 1;
const NAME: &str = "ToolBox Grab Test Pad (virtual)";

const UI_DEV_CREATE: u64 = 0x5501;
const UI_DEV_DESTROY: u64 = 0x5502;
const UI_SET_EVBIT: u64 = 0x4004_5564;
const UI_SET_KEYBIT: u64 = 0x4004_5565;
const UI_SET_ABSBIT: u64 = 0x4004_5567;
const UI_GET_SYSNAME: u64 = 0x8040_552c;
const EVIOCGRAB: u64 = 0x4004_4590;

struct Pad {
    file: File,
}

impl Pad {
    fn create() -> std::io::Result<Pad> {
        if !NAME.starts_with(FIXTURE_PREFIX) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "o nome da fixture precisa começar com o prefixo reservado",
            ));
        }
        let file = OpenOptions::new().write(true).open("/dev/uinput")?;
        let fd = file.as_raw_fd();
        let ioctl = |req: u64, v: libc::c_ulong| {
            // SAFETY: pedido uinput que recebe um inteiro por valor; o fd é nosso.
            if unsafe { libc::ioctl(fd, req as _, v) } < 0 {
                Err(std::io::Error::last_os_error())
            } else {
                Ok(())
            }
        };
        ioctl(UI_SET_EVBIT, libc::c_ulong::from(EV_KEY))?;
        ioctl(UI_SET_EVBIT, libc::c_ulong::from(EV_ABS))?;
        let keys = [BTN_SOUTH, 0x131, BTN_SELECT];
        toolbox_linux::gamepad::guard_fixture_keys(&keys);
        for k in keys {
            ioctl(UI_SET_KEYBIT, libc::c_ulong::from(k))?;
        }
        let mut dev = vec![0u8; 80 + 8 + 4 + 4 * 64 * 4];
        dev[..NAME.len()].copy_from_slice(NAME.as_bytes());
        dev[80..82].copy_from_slice(&3u16.to_ne_bytes());
        dev[82..84].copy_from_slice(&0x045eu16.to_ne_bytes());
        dev[84..86].copy_from_slice(&0x028eu16.to_ne_bytes());
        let abs_at = |kind: usize, code: u16| 92 + kind * 256 + usize::from(code) * 4;
        for code in [ABS_X, ABS_Y] {
            ioctl(UI_SET_ABSBIT, libc::c_ulong::from(code))?;
            // máximo, mínimo, fuzz (16, como o xpad), flat
            for (kind, v) in [(0, 32767i32), (1, -32768), (2, 16), (3, 128)] {
                dev[abs_at(kind, code)..abs_at(kind, code) + 4].copy_from_slice(&v.to_ne_bytes());
            }
        }
        (&file).write_all(&dev)?;
        ioctl(UI_DEV_CREATE, 0)?;
        Ok(Pad { file })
    }

    fn node(&self) -> std::io::Result<PathBuf> {
        let mut buf = [0u8; 64];
        // SAFETY: `UI_GET_SYSNAME` grava no máximo 64 bytes em `buf`, que tem 64.
        if unsafe { libc::ioctl(self.file.as_raw_fd(), UI_GET_SYSNAME as _, buf.as_mut_ptr()) } < 0
        {
            return Err(std::io::Error::last_os_error());
        }
        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        let sys = String::from_utf8_lossy(&buf[..end]).into_owned();
        for e in std::fs::read_dir(format!("/sys/devices/virtual/input/{sys}"))? {
            let name = e?.file_name().to_string_lossy().into_owned();
            if name.starts_with("event") {
                return Ok(PathBuf::from("/dev/input").join(name));
            }
        }
        Err(std::io::Error::other("nó evdev não encontrado"))
    }

    fn emit(&self, evs: &[(u16, u16, i32)]) {
        for &(kind, code, _) in evs {
            toolbox_linux::gamepad::guard_fixture_event(kind, code);
        }
        let mut bytes = Vec::new();
        for &(kind, code, value) in evs.iter().chain([&(EV_SYN, 0, 0)]) {
            let mut ev = [0u8; 24];
            ev[16..18].copy_from_slice(&kind.to_ne_bytes());
            ev[18..20].copy_from_slice(&code.to_ne_bytes());
            ev[20..24].copy_from_slice(&value.to_ne_bytes());
            bytes.extend_from_slice(&ev);
        }
        let _ = (&self.file).write_all(&bytes);
    }
}

impl Drop for Pad {
    fn drop(&mut self) {
        // SAFETY: pedido sem argumento ao uinput que criamos.
        unsafe { libc::ioctl(self.file.as_raw_fd(), UI_DEV_DESTROY as _, 0) };
    }
}

/// O "jogo": lê o mesmo nó e mantém o estado que enxerga (botões e eixo X).
struct Game {
    file: File,
    select: bool,
    south: bool,
    x: i32,
    events: usize,
}

impl Game {
    fn open(node: &PathBuf) -> std::io::Result<Game> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(node)?;
        Ok(Game {
            file,
            select: false,
            south: false,
            x: 0,
            events: 0,
        })
    }

    /// Lê o que chegou e atualiza o estado. Devolve quantos eventos de botão ou eixo vieram.
    fn pump(&mut self) -> usize {
        sleep(Duration::from_millis(150));
        let mut n = 0;
        let mut buf = [0u8; 24 * 64];
        while let Ok(len) = (&self.file).read(&mut buf) {
            if len == 0 {
                break;
            }
            for c in buf[..len].as_chunks::<24>().0 {
                let kind = u16::from_ne_bytes([c[16], c[17]]);
                let code = u16::from_ne_bytes([c[18], c[19]]);
                let value = i32::from_ne_bytes([c[20], c[21], c[22], c[23]]);
                match (kind, code) {
                    (EV_KEY, BTN_SELECT) => self.select = value != 0,
                    (EV_KEY, BTN_SOUTH) => self.south = value != 0,
                    (EV_ABS, ABS_X) => self.x = value,
                    _ => continue,
                }
                n += 1;
                self.events += 1;
            }
        }
        n
    }
}

fn drain(rx: &Receiver<DaemonEvent>) -> Vec<PadEvent> {
    sleep(Duration::from_millis(100));
    let mut out = Vec::new();
    while let Ok(e) = rx.try_recv() {
        if let DaemonEvent::Pad(p) = e {
            out.push(p);
        }
    }
    out
}

/// `true` se o nó aceita um grab nosso agora (ou seja, ninguém o tem).
fn is_free(node: &PathBuf) -> bool {
    let Ok(f) = OpenOptions::new().read(true).open(node) else {
        return false;
    };
    // SAFETY: `EVIOCGRAB` recebe um inteiro por valor; o fd é nosso.
    let ok = unsafe { libc::ioctl(f.as_raw_fd(), EVIOCGRAB as _, 1 as libc::c_ulong) } == 0;
    // SAFETY: idem, soltando o grab que acabamos de fazer.
    unsafe { libc::ioctl(f.as_raw_fd(), EVIOCGRAB as _, 0 as libc::c_ulong) };
    ok
}

fn main() -> ExitCode {
    let started = Instant::now();
    // O daemon só abre o controle virtual deste roteiro (filtro por nome exato): o controle real
    // do usuário nunca entra no teste, mesmo conectado. Sem o filtro, o programa se relança com ele.
    if std::env::var("TOOLBOX_PAD_ONLY_NAME").ok().as_deref() != Some(NAME) {
        let exe = std::env::current_exe().unwrap_or_default();
        return match std::process::Command::new(exe)
            .env("TOOLBOX_PAD_ONLY_NAME", NAME)
            .status()
        {
            Ok(st) if st.success() => ExitCode::SUCCESS,
            _ => ExitCode::FAILURE,
        };
    }
    if let Err(error) = check_fixture_guard(None) {
        eprintln!("{error}");
        return ExitCode::FAILURE;
    }
    let pad = match Pad::create() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("uinput indisponível: {e}");
            return ExitCode::FAILURE;
        }
    };
    sleep(Duration::from_millis(500));
    let node = match pad.node() {
        Ok(n) => n,
        Err(e) => {
            eprintln!("nó do controle virtual: {e}");
            return ExitCode::FAILURE;
        }
    };
    let mut game = match Game::open(&node) {
        Ok(g) => g,
        Err(e) => {
            eprintln!("não abriu o nó do controle virtual: {e}");
            return ExitCode::FAILURE;
        }
    };
    let mut failures = 0;
    let mut check = |name: &str, ok: bool, detail: String| {
        println!("{} {name}: {detail}", if ok { "PASS" } else { "FAIL" });
        if !ok {
            failures += 1;
        }
    };
    let settings = PadSettings {
        trigger: BTN_SELECT,
        hold: Duration::from_millis(250),
        deadzone: 0.35,
        switcher: None,
    };
    let (tx, rx) = channel();
    let handle = match GamepadHandle::spawn(true, settings, tx) {
        Ok(h) => h,
        Err(e) => {
            eprintln!("GamepadHandle: {e}");
            return ExitCode::FAILURE;
        }
    };
    sleep(Duration::from_millis(500));

    // Rodada 1: com block_game ligado.
    pad.emit(&[(EV_KEY, BTN_SELECT, 1)]);
    sleep(Duration::from_millis(450));
    let opened = drain(&rx).contains(&PadEvent::Open);
    check(
        "o menu abre",
        opened,
        format!("select visto pelo jogo = {}", {
            game.pump();
            game.select
        }),
    );
    check(
        "o jogo viu o gatilho apertar (antes do grab)",
        game.select,
        String::new(),
    );
    check(
        "o nó está agarrado com o menu aberto",
        !is_free(&node),
        String::new(),
    );

    // Com o menu aberto: analógico, A e a soltura do gatilho não chegam ao jogo.
    pad.emit(&[(EV_ABS, ABS_X, 20000)]);
    pad.emit(&[(EV_KEY, BTN_SOUTH, 1)]);
    pad.emit(&[(EV_KEY, BTN_SELECT, 0)]);
    let seen = game.pump();
    check(
        "o jogo não recebe nada com o menu aberto",
        seen == 0,
        format!("{seen} eventos"),
    );
    check(
        "o jogo ainda acha o gatilho apertado (é o que a soltura corrige)",
        game.select,
        String::new(),
    );
    let events = drain(&rx);
    check(
        "o ToolBox recebeu a soltura e o A",
        events.contains(&PadEvent::Release) && events.contains(&PadEvent::Confirm),
        format!("{events:?}"),
    );

    // Fecha o menu: o grab sai e o jogo recebe o estado real.
    pad.emit(&[(EV_KEY, BTN_SOUTH, 0)]);
    handle.menu_closed();
    game.pump();
    check(
        "depois de fechar: gatilho solto no jogo (sem botão preso)",
        !game.select,
        format!("select={}", game.select),
    );
    check(
        "depois de fechar: analógico no valor real (sem analógico preso)",
        game.x == 20000,
        format!("x={}", game.x),
    );
    check(
        "depois de fechar: o A do menu não vazou",
        !game.south,
        String::new(),
    );
    check("o nó foi solto", is_free(&node), String::new());
    let echo = drain(&rx);
    check(
        "o eco da injeção não reabre o menu nem vira entrada",
        !echo.contains(&PadEvent::Open),
        format!("{echo:?}"),
    );
    sleep(Duration::from_millis(500));
    check(
        "e o menu segue fechado depois do eco",
        !drain(&rx).contains(&PadEvent::Open),
        String::new(),
    );

    // Um evento real depois da soltura chega normal.
    pad.emit(&[(EV_ABS, ABS_X, -15000)]);
    game.pump();
    check(
        "evento real depois da soltura chega ao jogo",
        game.x == -15000,
        format!("x={}", game.x),
    );

    // Rodada 2: block_game desligado nunca faz grab.
    handle.set_block_game(false);
    sleep(Duration::from_millis(100));
    pad.emit(&[(EV_KEY, BTN_SELECT, 1)]);
    sleep(Duration::from_millis(450));
    let opened = drain(&rx).contains(&PadEvent::Open);
    game.pump();
    check("block_game=false: o menu abre", opened, String::new());
    check(
        "block_game=false: o nó não é agarrado",
        is_free(&node),
        String::new(),
    );
    pad.emit(&[(EV_ABS, ABS_X, 9000)]);
    check(
        "block_game=false: o jogo segue recebendo",
        game.pump() == 1 && game.x == 9000,
        String::new(),
    );
    pad.emit(&[(EV_KEY, BTN_SELECT, 0)]);
    game.pump();
    handle.menu_closed();
    sleep(Duration::from_millis(200));
    handle.set_block_game(true);

    // Rodada 3: largar o handle com o menu aberto também solta (Drop / encerramento).
    pad.emit(&[(EV_KEY, BTN_SELECT, 1)]);
    sleep(Duration::from_millis(450));
    drain(&rx);
    game.pump();
    check(
        "rodada 3: agarrado com o menu aberto",
        !is_free(&node),
        String::new(),
    );
    pad.emit(&[(EV_KEY, BTN_SELECT, 0)]);
    pad.emit(&[(EV_ABS, ABS_X, 0)]);
    game.pump();
    drop(handle);
    game.pump();
    check(
        "encerrar o daemon solta o grab",
        is_free(&node),
        String::new(),
    );
    check(
        "e devolve o estado real",
        !game.select && game.x == 0,
        format!("select={} x={}", game.select, game.x),
    );
    check(
        "o teste respeitou o prazo",
        started.elapsed() < Duration::from_secs(30),
        String::new(),
    );
    println!("{} verificações com falha", failures);
    if failures == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
