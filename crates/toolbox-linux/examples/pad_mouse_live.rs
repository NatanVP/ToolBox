//! Teste de evdev/uinput com controle virtual, leitor exclusivo da saída e porta falsa para o ditado.

use std::fs::{self, File};
use std::io;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::thread::sleep;
use std::time::{Duration, Instant};

use toolbox_core::pad_mouse::PadMouseConfig;
use toolbox_core::{Action, DaemonEvent, DictationMode, PadEvent};
use toolbox_linux::gamepad::{
    BTN_EAST, BTN_SELECT, BTN_SOUTH, FIXTURE_PREFIX, GamepadHandle, MouseSource, PadSettings,
    check_fixture_guard,
};
use toolbox_linux::pad_mouse::NAME;
use toolbox_linux::sys::{
    self, BTN_LEFT, Caps, EV_ABS, EV_KEY, EV_REL, Ev, InputId, REL_WHEEL, REL_WHEEL_HI_RES, REL_X,
    Uinput,
};

const TOGGLE: u16 = 0x13b;
const LT: u16 = 0x138;
const X: u16 = 0x133;
const Y: u16 = 0x134;
const ABS_X: u16 = 0;
const ABS_RY: u16 = 4;
const ABS_RZ: u16 = 5;
const HAT_X: u16 = 0x10;
const HAT_Y: u16 = 0x11;
const HOLD: Duration = Duration::from_millis(160);
const WAIT: Duration = Duration::from_secs(2);

fn wait_for<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    let until = Instant::now() + WAIT;
    loop {
        if let Some(result) = f() {
            return result;
        }
        assert!(Instant::now() < until, "tempo esgotado: {what}");
        sleep(Duration::from_millis(5));
    }
}

fn pad(name: &str) -> io::Result<Uinput> {
    Uinput::create_fixture(&Caps {
        name: name.into(),
        id: InputId {
            bustype: 0x06,
            vendor: 0,
            product: 0,
            version: 1,
        },
        keys: {
            let keys = vec![BTN_SELECT, BTN_SOUTH, BTN_EAST, X, Y, LT, TOGGLE];
            toolbox_linux::gamepad::guard_fixture_keys(&keys);
            keys
        },
        rels: Vec::new(),
        msc_scan: false,
        abs: vec![
            (ABS_X, -100, 100, 0),
            (1, -100, 100, 0),
            (3, -100, 100, 0),
            (ABS_RY, -100, 100, 0),
            (ABS_RZ, 0, 100, 0),
            (HAT_X, -1, 1, 0),
            (HAT_Y, -1, 1, 0),
        ],
    })
}

fn emit(pad: &Uinput, events: &[(u16, u16, i32)]) -> io::Result<()> {
    for &(kind, code, _) in events {
        toolbox_linux::gamepad::guard_fixture_event(kind, code);
    }
    let mut frame: Vec<_> = events
        .iter()
        .map(|&(kind, code, value)| Ev::new(kind, code, value))
        .collect();
    frame.push(Ev::syn());
    pad.write(&frame)
}

fn device_nodes(name: &str) -> Vec<PathBuf> {
    fs::read_dir("/sys/devices/virtual/input")
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            fs::read_to_string(entry.path().join("name")).is_ok_and(|value| value.trim() == name)
        })
        .flat_map(|entry| fs::read_dir(entry.path()).into_iter().flatten().flatten())
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("event"))
        .map(|entry| Path::new("/dev/input").join(entry.file_name()))
        .collect()
}

fn opened_input_fds() -> Vec<PathBuf> {
    fs::read_dir("/proc/self/fd")
        .expect("descritores do próprio teste")
        .flatten()
        .filter_map(|entry| fs::read_link(entry.path()).ok())
        .filter(|path| path.starts_with("/dev/input"))
        .collect()
}

fn connect_mouse() -> (PathBuf, File) {
    wait_for("leitor exclusivo do mouse virtual", || {
        let nodes = device_nodes(NAME);
        assert!(nodes.len() <= 1, "mouse virtual duplicado");
        let node = nodes.into_iter().next()?;
        let file = sys::open_evdev(&node, false).ok()?;
        assert_eq!(
            sys::name(file.as_raw_fd()).expect("nome da saída virtual"),
            NAME
        );
        // Obrigatório antes de mandar qualquer entrada que possa gerar saída de mouse ou teclado.
        sys::grab(file.as_raw_fd(), true).ok()?;
        Some((node, file))
    })
}

fn drain(file: &File) -> io::Result<Vec<Ev>> {
    let mut buf = [Ev::default(); 64];
    let mut events = Vec::new();
    loop {
        let n = sys::read_events(file.as_raw_fd(), &mut buf)?;
        if n == 0 {
            return Ok(events);
        }
        events.extend_from_slice(&buf[..n]);
    }
}

fn matches(ev: &Ev, kind: u16, code: u16, value: i32) -> bool {
    (ev.kind, ev.code, ev.value) == (kind, code, value)
}

fn wait_ev(reader: &File, what: &str, mut check: impl FnMut(&Ev) -> bool) {
    wait_for(what, || {
        drain(reader)
            .expect("leitura do dispositivo virtual")
            .iter()
            .any(&mut check)
            .then_some(())
    });
}

fn wait_key(reader: &File, code: u16, value: i32) {
    wait_ev(reader, &format!("tecla {code} = {value}"), |ev| {
        matches(ev, EV_KEY, code, value)
    });
}

fn wait_pad(rx: &Receiver<DaemonEvent>, check: impl Fn(&PadEvent) -> bool) -> PadEvent {
    let until = Instant::now() + WAIT;
    loop {
        match rx
            .recv_timeout(until.saturating_duration_since(Instant::now()))
            .expect("evento do controle")
        {
            DaemonEvent::Pad(event) if check(&event) => return event,
            DaemonEvent::IntegrationError { source, message } => panic!("{source}: {message}"),
            _ => {}
        }
    }
}

fn wait_gone(file: &File) {
    wait_for("saída uinput destruída", || {
        (sys::keys_held(file.as_raw_fd()).is_err() && device_nodes(NAME).is_empty()).then_some(())
    });
}

fn free(file: &File) -> bool {
    if sys::grab(file.as_raw_fd(), true).is_err() {
        return false;
    }
    sys::grab(file.as_raw_fd(), false).expect("soltar grab de prova");
    true
}

fn game_is_blocked(game: &File) {
    assert!(!free(game), "o modo mouse deve manter o grab no controle");
}

fn exercise(name: &str) -> io::Result<()> {
    let (signal_tx, signal_rx) = channel();
    let _signals = toolbox_linux::signals::forward_termination(move |sig| {
        let _ = signal_tx.send(sig);
    })?;
    assert!(
        device_nodes(NAME).is_empty(),
        "já existe um mouse virtual com o nome de teste"
    );
    let pad = pad(name)?;
    let pad_node = pad.event_node()?;
    let game = wait_for("leitor do jogo falso", || {
        sys::open_evdev(&pad_node, false).ok()
    });
    let settings = PadSettings {
        trigger: BTN_SELECT,
        hold: HOLD,
        deadzone: 0.35,
        switcher: None,
    };
    let config = PadMouseConfig {
        toggle: Some(TOGGLE),
        ..PadMouseConfig::default()
    };
    let (tx, rx) = channel();
    let handle = GamepadHandle::spawn(true, settings, tx)?;
    wait_for("controle virtual aberto pelo laço", || {
        let fds = opened_input_fds();
        assert!(
            fds.iter().all(|path| path == &pad_node),
            "abriu um controle fora do teste"
        );
        (fds.len() >= 2).then_some(())
    });
    println!("ok — filtro evdev abriu apenas o controle virtual");

    emit(&pad, &[(EV_KEY, TOGGLE, 1)])?;
    wait_key(&game, TOGGLE, 1);
    emit(&pad, &[(EV_KEY, TOGGLE, 0)])?;
    wait_key(&game, TOGGLE, 0);
    assert!(device_nodes(NAME).is_empty());
    handle.set_mouse_config(config);
    // A configuração de bloqueio do menu não desliga o grab próprio do modo mouse.
    handle.set_block_game(false);

    // O jogo viu B pressionado antes da captura. O modo deve devolver a soltura ao sair.
    emit(&pad, &[(EV_KEY, BTN_EAST, 1)])?;
    wait_key(&game, BTN_EAST, 1);
    handle.set_mouse_mode(MouseSource::Tool(1), true);
    let (mouse_node, mouse) = connect_mouse();
    assert!(
        opened_input_fds()
            .iter()
            .all(|path| path == &pad_node || path == &mouse_node)
    );
    game_is_blocked(&game);
    emit(&pad, &[(EV_KEY, BTN_EAST, 0)])?;
    handle.set_mouse_mode(MouseSource::Manual, true);
    handle.set_mouse_mode(MouseSource::Tool(2), true);
    handle.set_mouse_mode(MouseSource::Manual, false);
    handle.set_mouse_mode(MouseSource::Tool(1), false);

    emit(&pad, &[(EV_ABS, ABS_RZ, 100)])?;
    wait_key(&mouse, BTN_LEFT, 1);
    emit(&pad, &[(EV_ABS, ABS_RZ, 43), (EV_ABS, ABS_X, 100)])?;
    wait_ev(&mouse, "arrasto com RT ainda pressionado", |ev| {
        ev.kind == EV_REL && ev.code == REL_X && ev.value > 0
    });
    assert!(sys::test_bit(
        &sys::keys_held(mouse.as_raw_fd())?,
        usize::from(BTN_LEFT)
    ));
    emit(&pad, &[(EV_ABS, ABS_X, 0), (EV_ABS, ABS_RZ, 0)])?;
    wait_key(&mouse, BTN_LEFT, 0);
    emit(&pad, &[(EV_KEY, LT, 1)])?;
    wait_key(&mouse, 0x111, 1);
    emit(&pad, &[(EV_KEY, LT, 0)])?;
    wait_key(&mouse, 0x111, 0);
    emit(&pad, &[(EV_ABS, ABS_RY, -100)])?;
    let mut wheel = [false; 2];
    wait_for("roda vertical de alta resolução e compatível", || {
        for ev in drain(&mouse).expect("leitura da roda virtual") {
            wheel[0] |= ev.kind == EV_REL && ev.code == REL_WHEEL_HI_RES && ev.value > 0;
            wheel[1] |= matches(&ev, EV_REL, REL_WHEEL, 1);
        }
        wheel.iter().all(|&seen| seen).then_some(())
    });
    emit(&pad, &[(EV_ABS, ABS_RY, 0)])?;
    println!("ok — movimento, arrasto, histerese, clique digital e rolagem");

    for (kind, code, value, key) in [
        (EV_KEY, BTN_SOUTH, 1, 28),
        (EV_KEY, BTN_EAST, 1, 1),
        (EV_ABS, HAT_X, -1, 105),
        (EV_ABS, HAT_X, 1, 106),
        (EV_ABS, HAT_Y, -1, 103),
        (EV_ABS, HAT_Y, 1, 108),
    ] {
        emit(&pad, &[(kind, code, value)])?;
        wait_key(&mouse, key, 1);
        emit(&pad, &[(kind, code, 0)])?;
        wait_key(&mouse, key, 0);
    }
    let mut fake_dictation = Vec::new();
    for code in [X, Y] {
        emit(&pad, &[(EV_KEY, code, 1), (EV_KEY, code, 0)])?;
        if let PadEvent::MouseAction(Action::Dictation { mode }) =
            wait_pad(&rx, |event| matches!(event, PadEvent::MouseAction(_)))
        {
            fake_dictation.push(mode);
        }
    }
    assert_eq!(
        fake_dictation,
        [
            DictationMode::Plain,
            DictationMode::parse("natural").expect("id de modo constante")
        ]
    );
    assert!(
        drain(&game)?.is_empty(),
        "o jogo recebeu entradas durante o modo"
    );
    println!("ok — Enter/Esc/setas e ditado X/Y na porta falsa");

    emit(&pad, &[(EV_KEY, LT, 1)])?;
    wait_key(&mouse, 0x111, 1);
    emit(&pad, &[(EV_KEY, BTN_SELECT, 1)])?;
    wait_pad(&rx, |event| *event == PadEvent::Open);
    wait_key(&mouse, 0x111, 0);
    emit(&pad, &[(EV_ABS, ABS_X, 100), (EV_KEY, BTN_EAST, 1)])?;
    wait_pad(&rx, |event| *event == PadEvent::Cancel);
    assert!(
        !drain(&mouse)?
            .iter()
            .any(|ev| ev.kind == EV_KEY || ev.kind == EV_REL)
    );
    emit(
        &pad,
        &[
            (EV_ABS, ABS_X, 0),
            (EV_KEY, BTN_EAST, 0),
            (EV_KEY, LT, 0),
            (EV_KEY, BTN_SELECT, 0),
        ],
    )?;
    wait_pad(&rx, |event| *event == PadEvent::Release);
    handle.menu_closed();
    emit(&pad, &[(EV_KEY, BTN_SOUTH, 1)])?;
    wait_key(&mouse, 28, 1);
    game_is_blocked(&game);
    handle.set_mouse_mode(MouseSource::Tool(2), false);
    wait_gone(&mouse);
    wait_key(&game, BTN_EAST, 0);
    wait_for("grab solto depois da última fonte", || {
        free(&game).then_some(())
    });
    emit(&pad, &[(EV_KEY, BTN_SOUTH, 0)])?;
    println!("ok — menu pausa e retoma, fontes se sobrepõem e jogo é ressincronizado");

    handle.set_block_game(true);
    // Fora do menu, com o modo desligado, o botão é do jogo: sem grab, sem mouse virtual.
    emit(&pad, &[(EV_KEY, TOGGLE, 1)])?;
    wait_key(&game, TOGGLE, 1);
    emit(&pad, &[(EV_KEY, TOGGLE, 0)])?;
    wait_key(&game, TOGGLE, 0);
    assert!(
        free(&game),
        "o botão fora do menu não pode agarrar o controle"
    );
    // Com o menu aberto, o mesmo botão fecha o menu e liga o modo.
    emit(&pad, &[(EV_KEY, BTN_SELECT, 1)])?;
    wait_pad(&rx, |event| *event == PadEvent::Open);
    // O grab do menu vem logo depois do `Open`: o aperto só é do menu depois dele.
    wait_for("grab do menu aberto", || (!free(&game)).then_some(()));
    emit(&pad, &[(EV_KEY, TOGGLE, 1)])?;
    wait_pad(&rx, |event| *event == PadEvent::Abort);
    let (_, mouse) = connect_mouse();
    game_is_blocked(&game);
    emit(&pad, &[(EV_KEY, TOGGLE, 0), (EV_KEY, BTN_SELECT, 0)])?;
    // Com o modo ligado, o botão desliga; o aperto com grab não chega ao jogo.
    emit(&pad, &[(EV_KEY, TOGGLE, 1)])?;
    wait_gone(&mouse);
    let toggles = drain(&game)?
        .into_iter()
        .filter(|ev| matches(ev, EV_KEY, TOGGLE, 1))
        .count();
    assert_eq!(toggles, 0, "os apertos com grab são consumidos");
    emit(&pad, &[(EV_KEY, TOGGLE, 0)])?;
    println!(
        "ok — toggle fora do menu passa ao jogo, no menu liga e fecha, com o modo ligado desliga"
    );

    handle.set_mouse_mode(MouseSource::Manual, true);
    let (_, mouse) = connect_mouse();
    emit(&pad, &[(EV_KEY, LT, 1), (EV_KEY, BTN_SOUTH, 1)])?;
    wait_for("clique e Enter mantidos", || {
        let held = sys::keys_held(mouse.as_raw_fd()).expect("estado da saída virtual");
        (sys::test_bit(&held, 0x111) && sys::test_bit(&held, 28)).then_some(())
    });
    drop(pad);
    wait_gone(&mouse);
    println!("ok — desconexão destrói saída com clique e tecla pressionados");

    let pad = self::pad(name)?;
    handle.set_mouse_mode(MouseSource::Manual, true);
    let (_, mouse) = connect_mouse();
    emit(&pad, &[(EV_KEY, LT, 1)])?;
    wait_key(&mouse, 0x111, 1);
    let status = std::process::Command::new("kill")
        .args(["-TERM", &std::process::id().to_string()])
        .status()?;
    assert!(status.success());
    assert_eq!(
        signal_rx.recv_timeout(WAIT).expect("SIGTERM encaminhado"),
        libc::SIGTERM
    );
    drop(handle);
    wait_gone(&mouse);
    let node = pad.event_node()?;
    let reader = sys::open_evdev(&node, false)?;
    assert!(free(&reader));
    println!("ok — SIGTERM solta a saída e o grab");

    Ok(())
}

fn main() -> io::Result<()> {
    let name = std::env::var("TOOLBOX_PAD_MOUSE_TEST_NAME")
        .map_err(|_| io::Error::other("use scripts/test-pad-mouse.sh"))?;
    if !name.starts_with(FIXTURE_PREFIX)
        || name.len() >= 80
        || std::env::var("TOOLBOX_PAD_ONLY_NAME").as_deref() != Ok(name.as_str())
    {
        return Err(io::Error::other("filtro do controle virtual ausente"));
    }
    check_fixture_guard(None)?;
    exercise(&name)
}
