//! Teclado virtual (uinput) para enviar atalhos. Só escreve: o ToolBox nunca
//! lê teclados reais.
//!
//! As teclas são códigos físicos do Linux (posição no teclado US); o KWin aplica o layout do
//! usuário por cima, como faz com um teclado de verdade. Gramática do combo: nomes separados por
//! `+`, sem diferenciar maiúsculas (`ctrl+shift+t`, `super`, `alt+f4`). Os modificadores são
//! pressionados na ordem escrita e soltos na ordem inversa.

use std::io;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::focus::{FOCUS_TIMEOUT, FocusGate, MENU_KEYBOARD};
use crate::sys::{self, Caps, EV_KEY, Ev, InputId, Uinput};

/// Destino de combinações de teclas, como `ctrl+v` ou `ctrl+shift+t`.
pub trait KeySink: Send {
    fn send_combo(&self, combo: &str) -> io::Result<()>;
}

/// Tempo para o compositor abrir um dispositivo recém-criado; eventos antes disso se perdem.
const SETTLE: Duration = Duration::from_millis(300);

const MODIFIERS: &[(&str, u16)] = &[
    ("ctrl", 29),
    ("control", 29),
    ("shift", 42),
    ("alt", 56),
    ("altgr", 100),
    ("super", 125),
    ("meta", 125),
    ("logo", 125),
    ("win", 125),
];

const NAMED: &[(&str, u16)] = &[
    ("esc", 1),
    ("escape", 1),
    ("minus", 12),
    ("equal", 13),
    ("backspace", 14),
    ("tab", 15),
    ("leftbrace", 26),
    ("rightbrace", 27),
    ("enter", 28),
    ("return", 28),
    ("semicolon", 39),
    ("apostrophe", 40),
    ("grave", 41),
    ("backslash", 43),
    ("comma", 51),
    ("dot", 52),
    ("period", 52),
    ("slash", 53),
    ("space", 57),
    ("capslock", 58),
    ("print", 99),
    ("home", 102),
    ("up", 103),
    ("pageup", 104),
    ("left", 105),
    ("right", 106),
    ("end", 107),
    ("down", 108),
    ("pagedown", 109),
    ("insert", 110),
    ("delete", 111),
    ("mute", 113),
    ("volumedown", 114),
    ("volumeup", 115),
    ("pause", 119),
    ("menu", 127),
    ("nextsong", 163),
    ("playpause", 164),
    ("previoussong", 165),
];

const LETTERS: [u16; 26] = [
    30, 48, 46, 32, 18, 33, 34, 35, 23, 36, 37, 38, 50, 49, 24, 25, 16, 19, 31, 20, 22, 47, 17, 45,
    21, 44,
];

fn key_code(name: &str) -> Option<u16> {
    let n = name.trim().to_ascii_lowercase();
    if let Some(&(_, c)) = MODIFIERS.iter().chain(NAMED).find(|(k, _)| *k == n) {
        return Some(c);
    }
    let mut chars = n.chars();
    if let (Some(ch), None) = (chars.next(), chars.next()) {
        return match ch {
            'a'..='z' => Some(LETTERS[(ch as u8 - b'a') as usize]),
            '1'..='9' => Some(2 + u16::from(ch as u8 - b'1')),
            '0' => Some(11),
            '-' => Some(12),
            '=' => Some(13),
            ',' => Some(51),
            '.' => Some(52),
            '/' => Some(53),
            ';' => Some(39),
            _ => None,
        };
    }
    let f: u16 = n.strip_prefix('f')?.parse().ok()?;
    match f {
        1..=10 => Some(58 + f),
        11 | 12 => Some(76 + f),
        13..=24 => Some(170 + f),
        _ => None,
    }
}

/// Converte `ctrl+shift+t` em códigos de tecla, na ordem de pressionar.
pub fn parse_combo(combo: &str) -> io::Result<Vec<u16>> {
    let mut codes = Vec::new();
    for part in combo.split('+') {
        let code = key_code(part).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("tecla desconhecida no combo: {:?}", part.trim()),
            )
        })?;
        if codes.contains(&code) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "tecla repetida no combo",
            ));
        }
        codes.push(code);
    }
    Ok(codes)
}

/// Eventos de um combo: press de cada tecla na ordem, release na ordem inversa, `SYN` após cada um.
pub fn combo_events(codes: &[u16]) -> Vec<Ev> {
    let mut v = Vec::with_capacity(codes.len() * 4);
    for &c in codes {
        v.push(Ev::new(EV_KEY, c, 1));
        v.push(Ev::syn());
    }
    for &c in codes.iter().rev() {
        v.push(Ev::new(EV_KEY, c, 0));
        v.push(Ev::syn());
    }
    v
}

fn all_codes() -> Vec<u16> {
    let mut v: Vec<u16> = MODIFIERS
        .iter()
        .chain(NAMED)
        .map(|&(_, c)| c)
        .chain(LETTERS)
        .chain(2..=11) // dígitos
        .chain((1..=24).filter_map(|f| key_code(&format!("f{f}"))))
        .collect();
    v.sort_unstable();
    v.dedup();
    v
}

/// Para onde vão os eventos do teclado virtual (o uinput; nos testes, um gravador).
pub trait EvSink: Send + 'static {
    fn write(&self, events: &[Ev]) -> io::Result<()>;
}

impl EvSink for Uinput {
    fn write(&self, events: &[Ev]) -> io::Result<()> {
        sys::write_events(self.fd(), events)
    }
}

/// Teto de um atalho segurado sem nenhuma atividade: depois disso o guardião solta sozinho.
pub(crate) const HOLD_LIMIT: Duration = Duration::from_secs(30);

const SHIFT: u16 = 42;

fn key_event(code: u16, value: i32) -> [Ev; 2] {
    [Ev::new(EV_KEY, code, value), Ev::syn()]
}

/// Atalho segurado: modificadores embaixo e a tecla que a roda repete.
#[derive(Debug)]
struct Held {
    modifiers: Vec<u16>,
    key: u16,
    deadline: Instant,
}

#[derive(Debug)]
struct Device<S> {
    sink: S,
    held: Option<Held>,
    stop: bool,
}

impl<S: EvSink> Device<S> {
    /// Sobe os modificadores segurados, na ordem inversa.
    fn release(&mut self) -> io::Result<()> {
        let Some(held) = self.held.take() else {
            return Ok(());
        };
        let events: Vec<Ev> = held
            .modifiers
            .iter()
            .rev()
            .flat_map(|&c| key_event(c, 0))
            .collect();
        self.sink.write(&events)
    }
}

#[derive(Debug)]
struct Shared<S> {
    device: Mutex<Device<S>>,
    changed: Condvar,
}

impl<S: EvSink> Shared<S> {
    /// Um panic com o lock na mão não pode impedir de soltar as teclas.
    fn lock(&self) -> MutexGuard<'_, Device<S>> {
        self.device.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Guardião: solta o atalho cujo prazo venceu (laço do daemon travado, soltura perdida).
    /// Sem atalho segurado, dorme sem prazo.
    fn guard(&self) {
        let mut device = self.lock();
        while !device.stop {
            let left = device
                .held
                .as_ref()
                .map(|h| h.deadline.saturating_duration_since(Instant::now()));
            device = match left {
                None => self
                    .changed
                    .wait(device)
                    .unwrap_or_else(PoisonError::into_inner),
                Some(left) if left.is_zero() => {
                    tracing::warn!("atalho segurado além do prazo: teclas soltas pelo guardião");
                    if let Err(e) = device.release() {
                        tracing::error!(kind = ?e.kind(), "guardião não conseguiu soltar");
                    }
                    device
                }
                Some(left) => {
                    self.changed
                        .wait_timeout(device, left)
                        .unwrap_or_else(PoisonError::into_inner)
                        .0
                }
            };
        }
    }
}

/// Teclado virtual uinput. Criado uma vez (o KWin vê um teclado novo) e reutilizado.
///
/// Nenhuma tecla fica presa: o atalho segurado sobe em [`VirtualKeyboard::release_all`], no
/// `Drop` (inclusive no unwind de um panic), antes de qualquer outro combo e pelo guardião
/// depois de `HOLD_LIMIT`. Se o processo morrer, o kernel solta as teclas ao destruir o
/// dispositivo.
#[derive(Debug)]
pub struct VirtualKeyboard<S: EvSink = Uinput> {
    shared: Arc<Shared<S>>,
    guard: Option<JoinHandle<()>>,
    created: Instant,
    settle: Duration,
    hold_limit: Duration,
}

impl VirtualKeyboard {
    pub fn new() -> io::Result<Self> {
        let caps = Caps {
            name: "ToolBox virtual keyboard".into(),
            id: InputId {
                bustype: 0x06, // BUS_VIRTUAL
                vendor: 0x1209,
                product: 0x7b0c,
                version: 1,
            },
            keys: all_codes(),
            rels: Vec::new(),
            msc_scan: false,
            abs: Vec::new(),
        };
        Self::with_sink(Uinput::create(&caps)?, SETTLE, HOLD_LIMIT)
    }
}

impl<S: EvSink> VirtualKeyboard<S> {
    fn with_sink(sink: S, settle: Duration, hold_limit: Duration) -> io::Result<Self> {
        let shared = Arc::new(Shared {
            device: Mutex::new(Device {
                sink,
                held: None,
                stop: false,
            }),
            changed: Condvar::new(),
        });
        let guard = {
            let shared = Arc::clone(&shared);
            std::thread::Builder::new()
                .name("toolbox-keys-guard".into())
                .spawn(move || shared.guard())?
        };
        Ok(VirtualKeyboard {
            shared,
            guard: Some(guard),
            created: Instant::now(),
            settle,
            hold_limit,
        })
    }

    fn settle(&self) {
        let age = self.created.elapsed();
        if age < self.settle {
            std::thread::sleep(self.settle - age);
        }
    }

    /// Espera o foco voltar, desce os modificadores e toca a última tecla uma vez.
    /// Se o prazo de foco vencer, retorna `TimedOut` antes de emitir ou segurar qualquer tecla.
    pub fn hold(&self, combo: &str) -> io::Result<()> {
        self.hold_after_focus(combo, &MENU_KEYBOARD, FOCUS_TIMEOUT)
    }

    fn hold_after_focus(&self, combo: &str, gate: &FocusGate, timeout: Duration) -> io::Result<()> {
        let mut modifiers = parse_combo(combo)?;
        let Some(key) = modifiers.pop() else {
            return Ok(()); // `parse_combo` nunca devolve vazio
        };
        self.settle();
        if !gate.wait_released(timeout) {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let mut events: Vec<Ev> = modifiers.iter().flat_map(|&c| key_event(c, 1)).collect();
        events.extend(combo_events(&[key]));
        let mut device = self.shared.lock();
        device.release()?;
        device.held = Some(Held {
            modifiers,
            key,
            deadline: Instant::now() + self.hold_limit,
        });
        self.shared.changed.notify_one();
        let written = device.sink.write(&events);
        if written.is_err() {
            // Escrita pela metade: tenta subir o que desceu; o erro a relatar é o primeiro.
            let _ = device.release();
        }
        written
    }

    /// Toca de novo a tecla do atalho segurado (`reverse`: com Shift; se o Shift já é um dos
    /// segurados, sem ele). Sem atalho, nada.
    pub fn tap_held(&self, reverse: bool) -> io::Result<()> {
        let mut device = self.shared.lock();
        let Some(held) = device.held.as_mut() else {
            return Ok(());
        };
        held.deadline = Instant::now() + self.hold_limit;
        let (key, shift_held) = (held.key, held.modifiers.contains(&SHIFT));
        let mut events = combo_events(&[key]);
        if reverse {
            let (before, after) = if shift_held { (0, 1) } else { (1, 0) };
            events.splice(0..0, key_event(SHIFT, before));
            events.extend(key_event(SHIFT, after));
        }
        device.sink.write(&events)
    }

    /// Sobe tudo o que estiver segurado. Sem atalho, nada.
    pub fn release_all(&self) -> io::Result<()> {
        self.shared.lock().release()
    }
}

impl<S: EvSink> Drop for VirtualKeyboard<S> {
    fn drop(&mut self) {
        {
            let mut device = self.shared.lock();
            let _ = device.release(); // sem para onde relatar; o dispositivo vai ser destruído
            device.stop = true;
        }
        self.shared.changed.notify_one();
        if let Some(t) = self.guard.take() {
            let _ = t.join();
        }
    }
}

impl<S: EvSink> KeySink for VirtualKeyboard<S> {
    fn send_combo(&self, combo: &str) -> io::Result<()> {
        let events = combo_events(&parse_combo(combo)?);
        self.settle();
        // Um combo por vez: dois combos intercalados misturariam modificadores. Pelo mesmo
        // motivo, o atalho segurado sobe antes.
        let mut device = self.shared.lock();
        device.release()?;
        device.sink.write(&events)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::{EV_SYN, SYN_REPORT};

    #[test]
    fn parses_common_combos_with_linux_codes() {
        assert_eq!(parse_combo("ctrl+v").unwrap(), vec![29, 47]);
        assert_eq!(parse_combo("Ctrl + Shift + T").unwrap(), vec![29, 42, 20]);
        assert_eq!(parse_combo("alt+f4").unwrap(), vec![56, 62]);
        assert_eq!(parse_combo("super").unwrap(), vec![125]);
        assert_eq!(parse_combo("f11").unwrap(), vec![87]);
        assert_eq!(parse_combo("f24").unwrap(), vec![194]);
        assert_eq!(parse_combo("ctrl+0").unwrap(), vec![29, 11]);
        assert_eq!(parse_combo("ctrl+1").unwrap(), vec![29, 2]);
        assert_eq!(parse_combo("a").unwrap(), vec![30]);
        assert_eq!(parse_combo("z").unwrap(), vec![44]);
    }

    #[test]
    fn rejects_unknown_empty_and_repeated() {
        assert!(parse_combo("ctrl+banana").is_err());
        assert!(parse_combo("").is_err());
        assert!(parse_combo("ctrl+").is_err());
        assert!(parse_combo("ctrl+control+c").is_err());
        assert!(parse_combo("f25").is_err());
    }

    #[test]
    fn events_press_in_order_release_in_reverse() {
        let ev = combo_events(&[29, 42, 20]);
        let keys: Vec<(u16, i32)> = ev
            .iter()
            .filter(|e| e.kind == EV_KEY)
            .map(|e| (e.code, e.value))
            .collect();
        assert_eq!(
            keys,
            vec![(29, 1), (42, 1), (20, 1), (20, 0), (42, 0), (29, 0)]
        );
        assert_eq!(
            ev.iter()
                .filter(|e| e.kind == EV_SYN && e.code == SYN_REPORT)
                .count(),
            6
        );
    }

    #[test]
    fn every_parseable_key_is_announced_by_the_device() {
        let all = all_codes();
        for name in ["ctrl", "altgr", "enter", "print", "f13", "9", "playpause"] {
            let c = parse_combo(name).unwrap()[0];
            assert!(all.contains(&c), "{name} ({c}) fora das capacidades");
        }
    }

    /// Guarda as transições de tecla escritas, para conferir o que o compositor veria.
    #[derive(Debug, Clone, Default)]
    struct Recorder(std::sync::Arc<Mutex<Vec<(u16, i32)>>>);

    impl EvSink for Recorder {
        fn write(&self, events: &[Ev]) -> io::Result<()> {
            self.0.lock().unwrap().extend(
                events
                    .iter()
                    .filter(|e| e.kind == EV_KEY)
                    .map(|e| (e.code, e.value)),
            );
            Ok(())
        }
    }

    impl Recorder {
        fn take(&self) -> Vec<(u16, i32)> {
            std::mem::take(&mut *self.0.lock().unwrap())
        }
    }

    const CTRL: u16 = 29;
    const SHIFT: u16 = 42;
    const ALT: u16 = 56;
    const META: u16 = 125;
    const TAB: u16 = 15;
    const V: u16 = 47;

    fn board(limit: Duration) -> (VirtualKeyboard<Recorder>, Recorder) {
        let rec = Recorder::default();
        let kb = VirtualKeyboard::with_sink(rec.clone(), Duration::ZERO, limit).unwrap();
        (kb, rec)
    }

    const LONG: Duration = Duration::from_secs(60);

    #[test]
    fn held_shortcut_injects_keys_after_focus_returns() {
        let (kb, rec) = board(LONG);
        let gate = FocusGate::new();
        gate.hold();

        let before_release = std::thread::scope(|scope| {
            let waiter = scope.spawn(|| kb.hold_after_focus("Meta+Tab", &gate, FOCUS_TIMEOUT));
            std::thread::sleep(Duration::from_millis(50));
            let before_release = rec.take();
            gate.release();
            waiter.join().unwrap().unwrap();
            before_release
        });

        assert!(before_release.is_empty(), "nenhuma tecla sai sem foco");
        assert_eq!(rec.take(), vec![(META, 1), (TAB, 1), (TAB, 0)]);
        kb.release_all().unwrap();
        assert_eq!(rec.take(), vec![(META, 0)]);
    }

    #[test]
    fn held_shortcut_focus_timeout_injects_no_keys() {
        let (kb, rec) = board(LONG);
        let gate = FocusGate::new();
        gate.hold();
        let result = kb.hold_after_focus("alt+tab", &gate, Duration::from_millis(20));
        gate.release();

        assert!(rec.take().is_empty(), "nenhuma tecla sai sem foco");
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
        kb.tap_held(true).unwrap();
        kb.release_all().unwrap();
        assert!(rec.take().is_empty(), "não ficou atalho ativo");
    }

    #[test]
    fn hold_keeps_modifier_down_taps_and_releases() {
        let (kb, rec) = board(LONG);
        kb.hold("Alt+Tab").unwrap();
        assert_eq!(rec.take(), vec![(ALT, 1), (TAB, 1), (TAB, 0)]);
        kb.tap_held(false).unwrap();
        assert_eq!(rec.take(), vec![(TAB, 1), (TAB, 0)]);
        kb.tap_held(true).unwrap();
        assert_eq!(rec.take(), vec![(SHIFT, 1), (TAB, 1), (TAB, 0), (SHIFT, 0)]);
        kb.release_all().unwrap();
        assert_eq!(rec.take(), vec![(ALT, 0)]);
        kb.release_all().unwrap();
        kb.tap_held(false).unwrap();
        assert_eq!(rec.take(), vec![], "nada segurado: nada sai");
    }

    #[test]
    fn reverse_with_shift_already_held_lifts_it() {
        let (kb, rec) = board(LONG);
        kb.hold("alt+shift+tab").unwrap();
        rec.take();
        kb.tap_held(true).unwrap();
        assert_eq!(rec.take(), vec![(SHIFT, 0), (TAB, 1), (TAB, 0), (SHIFT, 1)]);
        kb.release_all().unwrap();
        assert_eq!(rec.take(), vec![(SHIFT, 0), (ALT, 0)]);
    }

    #[test]
    fn modifiers_released_on_panic_pause_and_watchdog() {
        // Pausa: o `release_all` que o laço chama.
        let (kb, rec) = board(LONG);
        kb.hold("meta+tab").unwrap();
        rec.take();
        kb.release_all().unwrap();
        assert_eq!(rec.take(), vec![(META, 0)]);
        // Panic: o teclado cai no unwind e solta antes.
        let rec = Recorder::default();
        let sink = rec.clone();
        let died = std::thread::spawn(move || {
            let kb = VirtualKeyboard::with_sink(sink, Duration::ZERO, LONG).unwrap();
            kb.hold("alt+tab").unwrap();
            panic!("panic de teste com o Alt segurado");
        })
        .join();
        assert!(died.is_err());
        assert_eq!(rec.take().last(), Some(&(ALT, 0)));
        // Guardião: ninguém chama nada (laço travado) e o prazo vence.
        let (kb, rec) = board(Duration::from_millis(60));
        kb.hold("alt+tab").unwrap();
        rec.take();
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(rec.take(), vec![(ALT, 0)]);
        kb.release_all().unwrap();
        assert_eq!(rec.take(), vec![], "não solta duas vezes");
    }

    #[test]
    fn taps_renew_the_guard_deadline() {
        let (kb, rec) = board(Duration::from_millis(300));
        kb.hold("alt+tab").unwrap();
        for _ in 0..3 {
            std::thread::sleep(Duration::from_millis(150));
            kb.tap_held(false).unwrap();
        }
        assert!(!rec.take().contains(&(ALT, 0)), "em uso, não solta");
    }

    #[test]
    fn another_combo_releases_the_held_one_first() {
        let (kb, rec) = board(LONG);
        kb.hold("alt+tab").unwrap();
        rec.take();
        kb.send_combo("ctrl+v").unwrap();
        assert_eq!(
            rec.take(),
            vec![(ALT, 0), (CTRL, 1), (V, 1), (V, 0), (CTRL, 0)]
        );
    }
}
