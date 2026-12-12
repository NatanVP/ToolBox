//! Controle (gamepad): segurar um botão abre o menu radial; o analógico (ou o D-pad) aponta,
//! soltar ativa, `A` confirma e `B` volta ou cancela (Leva 4, Task 8).
//!
//! O controle é lido pelo evdev. O modo mouse, ou o menu com `block_game` ligado, usa
//! `EVIOCGRAB` e, ao soltar, devolve o estado real ao jogo (`crate::pad_grab`). A análise (mapas do xpad, hid-playstation, hid-nintendo e
//! hid-generic, o Steam Input e o gatilho padrão) está em `docs/research/2026-12-09-controle.md`;
//! a do grab, em `docs/research/2026-12-09-grab-controle.md`.
//!
//! O arquivo tem duas partes: a lógica pura (detecção por capacidades, normalização dos eixos e
//! a máquina do gesto, [`PadGesture`]), toda testada sem hardware, e a thread de leitura
//! ([`GamepadHandle`]), que liga a máquina aos dispositivos reais e ao hotplug.

use std::collections::{BTreeSet, HashMap};
use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub use toolbox_core::pad_mouse::{Axis, BTN_EAST, BTN_SOUTH, PadInput};
use toolbox_core::pad_mouse::{
    BTN_TL2, BTN_TR2, MouseOut, PadMouse, PadMouseConfig, TRIGGER_DOWN, TRIGGER_UP,
};
use toolbox_core::{AimSource, DaemonEvent, PadEvent};

use crate::pad_grab::{Echo, GrabAction, PadGrab, PadWatchdog, pad_grab_action};
use crate::pad_mouse::PadMouseOut;
use crate::sys::{self, DirWatch, EV_ABS, EV_KEY, EV_REL, EV_SYN, EventFd, SYN_DROPPED, test_bit};

// ======================================================================== códigos evdev

/// `BTN_MODE` (Guide/Home): do Steam, nunca gatilho.
pub const BTN_MODE: u16 = 0x13c;
/// `BTN_NORTH` (X): no seletor de janelas, fecha a janela em foco ([`PadSettings::close_button`]).
#[cfg(test)]
const BTN_NORTH: u16 = 0x133;
/// `BTN_TL` (LB) e `BTN_TR` (RB): trocam a página das miniaturas no seletor.
const BTN_TL: u16 = 0x136;
const BTN_TR: u16 = 0x137;
/// `BTN_SELECT` (View/Back/Create/Menos): o gatilho padrão.
pub const BTN_SELECT: u16 = 0x13a;
/// Primeiro e último botão da faixa de joystick (`BTN_JOYSTICK`…`BTN_DEAD`).
const JOYSTICK_BTNS: std::ops::RangeInclusive<u16> = 0x120..=0x12f;
/// Faixa de gamepad (`BTN_GAMEPAD`…`BTN_THUMBR`).
const GAMEPAD_BTNS: std::ops::RangeInclusive<u16> = 0x130..=0x13e;
/// Botões extras dos controles genéricos (`BTN_TRIGGER_HAPPY1`…`BTN_TRIGGER_HAPPY40`).
const HAPPY_BTNS: std::ops::RangeInclusive<u16> = 0x2c0..=0x2e7;
const REL_X: u16 = 0x00;
const REL_Y: u16 = 0x01;
const ABS_X: u16 = 0x00;
const ABS_Y: u16 = 0x01;
const ABS_Z: u16 = 0x02;
const ABS_RX: u16 = 0x03;
const ABS_RY: u16 = 0x04;
const ABS_RZ: u16 = 0x05;
const ABS_HAT0X: u16 = 0x10;
const ABS_HAT0Y: u16 = 0x11;

/// Módulo que o D-pad reporta: mais curto que o analógico todo empurrado, para ele escolher
/// itens sem abrir gavetas sozinho (a gaveta abre com `A`).
const HAT_MAGNITUDE: f32 = 0.6;
/// Variação mínima da direção para valer um novo [`PadEvent::Aim`] (o ruído do analógico não
/// vira rajada de eventos).
const AIM_STEP: f32 = 0.03;
/// Prazo máximo com o menu do controle aberto: passado, cancela e libera o gesto (rede de
/// segurança caso o fim do menu nunca chegue).
const MAX_OPEN: Duration = Duration::from_secs(120);

// ============================================================================== detecção

fn parse_caps(s: &str) -> Vec<u64> {
    let mut words: Vec<u64> = s
        .split_whitespace()
        .map(|w| u64::from_str_radix(w, 16).unwrap_or(0))
        .collect();
    words.reverse();
    words
}

fn has(words: &[u64], bit: u16) -> bool {
    let (w, b) = (usize::from(bit) / 64, u32::from(bit) % 64);
    words.get(w).is_some_and(|x| x & (1u64 << b) != 0)
}

/// O dispositivo é um controle? Decide pelas capacidades (bitmaps do sysfs: `key`, `rel`, `abs`),
/// nunca pelo nome: tem botões de gamepad ou de joystick **e** um par de eixos (X/Y ou RX/RY);
/// não tem `REL_X/REL_Y` (mouse) nem tecla de digitação (teclado). Aceita o mapa do `xpad` e o
/// genérico do `hid-generic`.
pub fn is_gamepad(key: &str, rel: &str, abs: &str) -> bool {
    looks_like_pad(&parse_caps(key), &parse_caps(rel), &parse_caps(abs))
}

/// A mesma regra de [`is_gamepad`] sobre os bitmaps do `ioctl` (`EVIOCGBIT`), lidos pelo próprio
/// descritor aberto: o nó pode ter sido reaproveitado depois de o sysfs ser consultado.
pub(crate) fn is_gamepad_bits(key: &[u8], rel: &[u8], abs: &[u8]) -> bool {
    looks_like_pad(
        &words_from_bytes(key),
        &words_from_bytes(rel),
        &words_from_bytes(abs),
    )
}

/// Bytes do `ioctl` (bit 0 = primeiro bit do primeiro byte) → palavras de 64 bits, como
/// [`parse_caps`] devolve.
pub(crate) fn words_from_bytes(bytes: &[u8]) -> Vec<u64> {
    bytes
        .chunks(8)
        .map(|c| {
            let mut w = [0u8; 8];
            w[..c.len()].copy_from_slice(c);
            u64::from_le_bytes(w)
        })
        .collect()
}

fn looks_like_pad(key: &[u64], rel: &[u64], abs: &[u64]) -> bool {
    let buttons = JOYSTICK_BTNS
        .chain(GAMEPAD_BTNS)
        .chain(HAPPY_BTNS)
        .any(|b| has(key, b));
    let stick = (has(abs, ABS_X) && has(abs, ABS_Y)) || (has(abs, ABS_RX) && has(abs, ABS_RY));
    let mouse = has(rel, REL_X) && has(rel, REL_Y);
    // Teclas de digitação (letras, dígitos, Enter, espaço): é teclado, nunca aberto por aqui.
    let typing = (2..=11)
        .chain(14..=25)
        .chain(28..=28)
        .chain(30..=38)
        .chain(44..=50)
        .chain(57..=57)
        .any(|k| has(key, k));
    buttons && stick && !mouse && !typing
}

/// Faixa de um eixo (`input_absinfo`): `flat` é a zona morta do próprio hardware.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AbsRange {
    pub min: i32,
    pub max: i32,
    pub flat: i32,
}

impl AbsRange {
    /// Valor bruto → `-1.0..=1.0`, centrado no meio da faixa (serve a eixos com sinal, como o
    /// Xbox, e sem sinal, como o genérico `0..255`). Dentro de `flat` vira 0.
    pub fn normalize(&self, raw: i32) -> f32 {
        let (min, max) = (f64::from(self.min), f64::from(self.max));
        let half = (max - min) / 2.0;
        if half <= 0.0 {
            return 0.0;
        }
        let delta = f64::from(raw) - (min + max) / 2.0;
        if delta.abs() <= f64::from(self.flat.max(0)) {
            return 0.0;
        }
        (delta / half).clamp(-1.0, 1.0) as f32
    }
}

// ================================================================================ gesto

/// Ajustes do gesto (vêm de `[gamepad]`; o tempo de segurar herda `input.long_press_ms` sem `[gamepad] long_press_ms`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PadSettings {
    /// Código evdev do botão-gatilho.
    pub trigger: u16,
    /// Quanto tempo segurar até abrir o menu.
    pub hold: Duration,
    /// Zona morta do analógico (fração do curso).
    pub deadzone: f32,
    /// Botão que, segurado pelo mesmo tempo, abre o seletor de janelas (`[gamepad] switcher`).
    pub switcher: Option<u16>,
}

impl PadSettings {
    /// O botão abre (ou guia a soltura de) algum gesto longo: o do menu ou o do Alt+Tab.
    pub fn is_gesture_button(&self, code: u16) -> bool {
        code == self.trigger || Some(code) == self.switcher
    }

    /// Botão que fecha a janela em foco no seletor: o X, ou o Y se o X abre um gesto
    /// ([`toolbox_core::window_switcher::pad_close_button`]).
    pub fn close_button(&self) -> Option<u16> {
        toolbox_core::window_switcher::pad_close_button(self.trigger, self.switcher)
    }

    /// Os botões que iniciam um gesto longo.
    fn gesture_buttons(&self) -> impl Iterator<Item = u16> {
        std::iter::once(self.trigger).chain(self.switcher)
    }
}

/// Esses eventos tomam o controle (menu ou seletor de janelas): o mouse virtual precisa soltar
/// tudo antes de enviá-los, para nenhum clique, tecla ou movimento ficar preso.
fn takes_control(events: &[PadEvent]) -> bool {
    events
        .iter()
        .any(|e| matches!(e, PadEvent::Open | PadEvent::SwitcherOpen))
}

/// Botões de gesto que o kernel diz soltos: a soltura deles pode ter sido perdida num
/// `SYN_DROPPED` e precisa ser sintetizada.
fn lost_gesture_releases(settings: &PadSettings, is_held: impl Fn(u16) -> bool) -> Vec<u16> {
    settings
        .gesture_buttons()
        .filter(|&c| !is_held(c))
        .collect()
}

/// Qual botão abriu o gesto em andamento.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Menu,
    Switcher,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum State {
    Idle,
    /// Gatilho apertado por `dev`, ainda esperando o tempo de segurar.
    Pressing {
        dev: u32,
        since: Instant,
    },
    /// Menu aberto por `dev`. `trigger_down = false` depois de soltar o gatilho num item que
    /// deixou o menu aberto (uma gaveta): o analógico, `A` e `B` seguem valendo até o fim.
    Active {
        dev: u32,
        since: Instant,
        trigger_down: bool,
    },
}

/// Máquina do gesto do controle, pura e sem relógio próprio: quem a usa passa o instante.
///
/// Vários dispositivos podem mandar o mesmo botão (o controle físico e o virtual do Steam
/// Input): o primeiro que aperta o gatilho vira o dono do gesto até o menu fechar, e o que os
/// outros mandam nesse intervalo é ignorado.
///
/// A máquina só traduz o controle em [`PadEvent`]s. Quem sabe o que cada direção significa (a
/// fatia do nível atual do menu, a estabilização do analógico direito, o que soltar o gatilho
/// faz) é o overlay.
#[derive(Debug)]
pub struct PadGesture {
    settings: PadSettings,
    state: State,
    /// Dono do gesto atual (vale com `state` fora de `Idle`).
    /// O botão do Alt+Tab só vale com o modo mouse ligado; desligado, o botão é do jogo.
    switcher_allowed: bool,
    kind: Kind,
    axes: HashMap<u32, [f32; 8]>,
    last_aim: (f32, f32),
    /// Última direção do analógico **direito** (zona morta própria, sem depender de qual
    /// analógico venceu a mira).
    last_right: (f32, f32),
    /// Origem da última direção fora da zona morta (vale também para o `(0, 0)` que a segue).
    last_source: AimSource,
    /// Gatilhos LT e RT de cada dispositivo já apertados: o aperto digital (`BTN_TL2`/`BTN_TR2`)
    /// e o analógico (`ABS_Z`/`ABS_RZ`) do mesmo gatilho são uma só borda.
    trigger_down: HashMap<u32, [bool; 2]>,
    /// Botões `BTN_DPAD_UP/DOWN/LEFT/RIGHT` de cada dispositivo (controles que não usam o hat).
    dpad_buttons: HashMap<u32, [bool; 4]>,
}

impl PadGesture {
    pub fn new(settings: PadSettings) -> Self {
        Self {
            settings,
            state: State::Idle,
            kind: Kind::Menu,
            switcher_allowed: false,
            axes: HashMap::new(),
            last_aim: (0.0, 0.0),
            last_right: (0.0, 0.0),
            last_source: AimSource::Left,
            trigger_down: HashMap::new(),
            dpad_buttons: HashMap::new(),
        }
    }

    pub fn set_settings(&mut self, settings: PadSettings) {
        self.settings = settings;
    }

    /// Liga o botão do Alt+Tab (com o modo mouse ligado) ou o devolve ao jogo. Desligar no
    /// meio do aperto descarta o gesto; um seletor já aberto segue até fechar.
    pub fn set_switcher_allowed(&mut self, allowed: bool) {
        self.switcher_allowed = allowed;
        if !allowed && self.kind == Kind::Switcher && matches!(self.state, State::Pressing { .. }) {
            self.state = State::Idle;
        }
    }

    /// O menu do controle está aberto (ou a ponto de abrir)?
    pub fn is_active(&self) -> bool {
        matches!(self.state, State::Active { .. })
    }

    /// O menu (não o seletor de janelas) está aberto pelo controle.
    pub fn menu_is_active(&self) -> bool {
        self.is_active() && self.kind == Kind::Menu
    }

    /// Instante em que a máquina precisa ser acordada de novo; `None` = nada pendente (a thread
    /// dorme em `poll(2)` sem prazo).
    pub fn deadline(&self) -> Option<Instant> {
        match self.state {
            State::Idle => None,
            State::Pressing { since, .. } => Some(since + self.settings.hold),
            State::Active { since, .. } => Some(since + MAX_OPEN),
        }
    }

    /// Avança o relógio: abre o menu quando o gatilho foi segurado pelo tempo certo.
    pub fn tick(&mut self, now: Instant) -> Vec<PadEvent> {
        match self.state {
            State::Pressing { dev, since } if now >= since + self.settings.hold => {
                self.state = State::Active {
                    dev,
                    since: now,
                    trigger_down: true,
                };
                self.last_aim = (0.0, 0.0);
                self.last_right = (0.0, 0.0);
                self.last_source = AimSource::Left;
                let mut out = vec![match self.kind {
                    Kind::Menu => PadEvent::Open,
                    Kind::Switcher => PadEvent::SwitcherOpen,
                }];
                // O primeiro `Right` sai sempre: sem ele o overlay não sabe se o analógico já
                // estava empurrado ao abrir (e então precisa recentrar antes de ativar).
                self.push_aim(dev, true, &mut out);
                out
            }
            State::Active { since, .. } if now >= since + MAX_OPEN => {
                self.state = State::Idle;
                vec![PadEvent::Abort]
            }
            _ => Vec::new(),
        }
    }

    /// Um evento do dispositivo `dev`.
    pub fn feed(&mut self, dev: u32, input: PadInput, now: Instant) -> Vec<PadEvent> {
        match input {
            PadInput::Axis { axis, value } => {
                self.axes.entry(dev).or_default()[axis.slot()] = value;
                let mut out = Vec::new();
                let owner = matches!(self.state, State::Active { dev: d, .. } if d == dev);
                match axis {
                    Axis::TriggerL | Axis::TriggerR => {
                        let index = usize::from(axis == Axis::TriggerR);
                        let rising = if value > TRIGGER_DOWN {
                            self.trigger_edge(dev, index, true)
                        } else {
                            if value < TRIGGER_UP {
                                self.trigger_edge(dev, index, false);
                            }
                            false
                        };
                        if rising && owner {
                            self.shortcut([BTN_TL2, BTN_TR2][index], &mut out);
                        }
                    }
                    _ if owner => self.push_aim(dev, false, &mut out),
                    _ => {}
                }
                out
            }
            PadInput::Key { code, down } => {
                if let Some(index) = dpad_button(code) {
                    return self.dpad_button(dev, index, down);
                }
                let fresh = match code {
                    BTN_TL2 => self.trigger_edge(dev, 0, down),
                    BTN_TR2 => self.trigger_edge(dev, 1, down),
                    _ => true,
                };
                self.key(dev, code, down, fresh, now)
            }
        }
    }

    /// Marca o gatilho `index` (0 = LT, 1 = RT) como apertado ou solto e diz se acabou de
    /// apertar (borda de subida). Digital e analógico do mesmo gatilho dão uma borda só.
    fn trigger_edge(&mut self, dev: u32, index: usize, down: bool) -> bool {
        let state = &mut self.trigger_down.entry(dev).or_default()[index];
        let rising = down && !*state;
        *state = down;
        rising
    }

    /// `BTN_DPAD_*` apertado ou solto: vira o mesmo aperto do hat (`ABS_HAT0X/Y`).
    fn dpad_button(&mut self, dev: u32, index: usize, down: bool) -> Vec<PadEvent> {
        let buttons = self.dpad_buttons.entry(dev).or_default();
        buttons[index] = down;
        let (up, down_b, left, right) = (buttons[0], buttons[1], buttons[2], buttons[3]);
        let hat_y = f32::from(i8::from(down_b) - i8::from(up));
        let hat_x = f32::from(i8::from(right) - i8::from(left));
        let axes = self.axes.entry(dev).or_default();
        axes[Axis::HatX.slot()] = hat_x;
        axes[Axis::HatY.slot()] = hat_y;
        let mut out = Vec::new();
        if matches!(self.state, State::Active { dev: d, .. } if d == dev) {
            self.push_aim(dev, false, &mut out);
        }
        out
    }

    /// Botão que abriu (ou abre) o gesto de `kind`.
    fn button_of(&self, kind: Kind) -> Option<u16> {
        match kind {
            Kind::Menu => Some(self.settings.trigger),
            Kind::Switcher => self.settings.switcher,
        }
    }

    fn key(&mut self, dev: u32, code: u16, down: bool, fresh: bool, now: Instant) -> Vec<PadEvent> {
        let trigger = self.settings.trigger;
        let own = self.button_of(self.kind);
        match self.state {
            State::Idle
                if down
                    && (code == trigger
                        || (self.switcher_allowed && Some(code) == self.settings.switcher)) =>
            {
                self.kind = if code == trigger {
                    Kind::Menu
                } else {
                    Kind::Switcher
                };
                self.state = State::Pressing { dev, since: now };
                Vec::new()
            }
            // Toque curto: o jogo já recebeu o botão (sem grab), então não há o que desfazer.
            State::Pressing { dev: d, .. } if d == dev && Some(code) == own && !down => {
                self.state = State::Idle;
                Vec::new()
            }
            State::Active {
                dev: d,
                since,
                trigger_down,
            } if d == dev => {
                if Some(code) == own && !down && trigger_down {
                    self.state = State::Active {
                        dev,
                        since,
                        trigger_down: false,
                    };
                    // O que a soltura faz depende da seleção real do menu: decide o overlay.
                    vec![PadEvent::Release]
                } else if down && code == BTN_SOUTH {
                    vec![PadEvent::Confirm]
                } else if down && code == BTN_EAST {
                    vec![PadEvent::Cancel]
                } else if down && fresh && self.kind == Kind::Menu && code != trigger {
                    let mut out = Vec::new();
                    self.shortcut(code, &mut out);
                    out
                } else if down
                    && self.kind == Kind::Switcher
                    && (matches!(code, BTN_TL | BTN_TR)
                        || Some(code) == self.settings.close_button())
                {
                    // No seletor, LB e RB trocam a página das miniaturas e o botão de fechar (X,
                    // ou Y se o X abre um gesto) fecha a janela em foco (quem decide é o overlay).
                    let mut out = Vec::new();
                    self.shortcut(code, &mut out);
                    out
                } else {
                    Vec::new()
                }
            }
            _ => Vec::new(),
        }
    }

    /// Botão de atalho apertado com o menu aberto: só os permitidos
    /// ([`toolbox_core::menu::pad_button_allowed`]) viram [`PadEvent::Shortcut`].
    fn shortcut(&self, code: u16, out: &mut Vec<PadEvent>) {
        if code != self.settings.trigger
            && Some(code) != self.settings.switcher
            && toolbox_core::menu::pad_button_allowed(code)
        {
            out.push(PadEvent::Shortcut { code });
        }
    }

    /// O menu fechou (qualquer desfecho): a máquina volta ao início. Com o gatilho ainda
    /// segurado, só um novo aperto abre de novo.
    pub fn menu_closed(&mut self) {
        if matches!(self.state, State::Active { .. } | State::Pressing { .. }) {
            self.state = State::Idle;
        }
    }

    /// O botão do modo mouse apertado com o menu aberto: fecha o menu à força, sem ativar nada.
    pub fn close_for_toggle(&mut self) -> Vec<PadEvent> {
        if self.is_active() {
            self.state = State::Idle;
            vec![PadEvent::Abort]
        } else {
            Vec::new()
        }
    }

    /// O dispositivo sumiu (desconectado) ou o recurso foi desligado: cancela o que dependia
    /// dele.
    pub fn device_removed(&mut self, dev: u32) -> Vec<PadEvent> {
        self.axes.remove(&dev);
        self.trigger_down.remove(&dev);
        self.dpad_buttons.remove(&dev);
        match self.state {
            State::Pressing { dev: d, .. } if d == dev => {
                self.state = State::Idle;
                Vec::new()
            }
            State::Active { dev: d, .. } if d == dev => {
                self.state = State::Idle;
                vec![PadEvent::Abort]
            }
            _ => Vec::new(),
        }
    }

    /// Calcula a direção do dono do gesto e acrescenta o [`PadEvent::Aim`] (se mudou) e o
    /// [`PadEvent::Right`] (o analógico direito sozinho, com a zona morta dele; `force` o manda
    /// mesmo sem mudança).
    fn push_aim(&mut self, dev: u32, force_right: bool, out: &mut Vec<PadEvent>) {
        let axes = self.axes.get(&dev).copied().unwrap_or_default();
        let aim = aim_of(&axes, self.settings.deadzone);
        let (x, y) = aim.map_or((0.0, 0.0), |a| (a.x, a.y));
        if let Some(a) = aim {
            self.last_source = a.source;
        }
        let (lx, ly) = self.last_aim;
        let moved = (x == 0.0 && y == 0.0) != (lx == 0.0 && ly == 0.0)
            || (x - lx).hypot(y - ly) >= AIM_STEP;
        if moved {
            self.last_aim = (x, y);
            out.push(PadEvent::Aim {
                x,
                y,
                source: self.last_source,
            });
        }
        let (rx, ry) = right_of(&axes, self.settings.deadzone);
        let (px, py) = self.last_right;
        let right_moved = (rx == 0.0 && ry == 0.0) != (px == 0.0 && py == 0.0)
            || (rx - px).hypot(ry - py) >= AIM_STEP;
        if force_right || right_moved {
            self.last_right = (rx, ry);
            out.push(PadEvent::Right { x: rx, y: ry });
        }
    }
}

/// Analógico direito sozinho, depois da zona morta: `(0, 0)` = dentro dela.
fn right_of(axes: &[f32; 8], deadzone: f32) -> (f32, f32) {
    let (x, y) = (axes[Axis::RightX.slot()], axes[Axis::RightY.slot()]);
    let mag = x.hypot(y);
    if mag < deadzone {
        return (0.0, 0.0);
    }
    let scale = mag.min(1.0) / mag;
    (x * scale, y * scale)
}

/// `BTN_DPAD_UP/DOWN/LEFT/RIGHT` (`0x220..=0x223`) → índice 0..=3.
fn dpad_button(code: u16) -> Option<usize> {
    (0x220..=0x223)
        .contains(&code)
        .then(|| usize::from(code - 0x220))
}

/// Direção apontada e de onde ela vem.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Aimed {
    x: f32,
    y: f32,
    source: AimSource,
}

/// Direção apontada: o D-pad (se apertado) vence; senão o analógico mais empurrado, depois da
/// zona morta. `None` = centro.
fn aim_of(axes: &[f32; 8], deadzone: f32) -> Option<Aimed> {
    let (hx, hy) = (axes[Axis::HatX.slot()], axes[Axis::HatY.slot()]);
    if hx != 0.0 || hy != 0.0 {
        let len = hx.hypot(hy);
        return Some(Aimed {
            x: hx / len * HAT_MAGNITUDE,
            y: hy / len * HAT_MAGNITUDE,
            source: AimSource::Dpad,
        });
    }
    let left = (axes[Axis::LeftX.slot()], axes[Axis::LeftY.slot()]);
    let right = (axes[Axis::RightX.slot()], axes[Axis::RightY.slot()]);
    let (stick, source) = if right.0.hypot(right.1) > left.0.hypot(left.1) {
        (right, AimSource::Right)
    } else {
        (left, AimSource::Left)
    };
    let mag = stick.0.hypot(stick.1);
    if mag < deadzone {
        return None;
    }
    let scale = mag.min(1.0) / mag;
    Some(Aimed {
        x: stick.0 * scale,
        y: stick.1 * scale,
        source,
    })
}

// ================================================================== dispositivos reais

const SOURCE: &str = "gamepad";
/// Quantos eventos de uma leitura.
const BATCH: usize = 64;
/// Espera antes de valer a soltura do gatilho com o menu aberto. Ao desconectar um controle, o
/// kernel entrega a soltura geral dos botões um instante **antes** de o nó sumir; com esta
/// espera, a desconexão chega primeiro e cancela o menu em vez de ativar o item apontado. O
/// prazo só existe entre a soltura e o fim da espera (o laço dorme sem prazo no resto).
const RELEASE_GRACE: Duration = Duration::from_millis(40);

/// Um controle aberto para leitura. O laço sincroniza o grab com o menu e o modo mouse.
struct Pad {
    id: u32,
    name: String,
    file: Arc<File>,
    node: PathBuf,
    ranges: HashMap<u16, AbsRange>,
    /// Posição dos eixos na hora em que o controle foi aberto.
    initial: Vec<(Axis, f32)>,
    /// O que o jogo viu até o grab (`Some` = este nó está agarrado agora).
    grab: Option<Arc<PadGrab>>,
    grab_attempted: bool,
    mouse: Option<PadMouse>,
    dropped_frame: bool,
    /// O que o ToolBox injetou ao soltar o grab, para não tratar o eco como entrada.
    echo: Arc<Mutex<Echo>>,
}

fn sysfs_caps(node: &Path) -> Option<(String, String, String)> {
    let dir = Path::new("/sys/class/input")
        .join(node.file_name()?)
        .join("device/capabilities");
    let read = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap_or_default();
    Some((read("key"), read("rel"), read("abs")))
}

/// Prefixo reservado aos dispositivos virtuais do ToolBox e dos seus testes.
pub const FIXTURE_PREFIX: &str = "ToolBox ";

/// Trava das fixtures: o Steam lê todos os controles do sistema, inclusive os virtuais de teste,
/// e o Guide (`BTN_MODE`) abre o Big Picture na tela do usuário. Nenhuma fixture cria nem emite
/// esse botão. Aborta o roteiro (nada foi enviado ainda) em vez de seguir.
pub fn guard_fixture_event(kind: u16, code: u16) {
    assert!(
        !(kind == EV_KEY && code == BTN_MODE),
        "fixture recusada: BTN_MODE (Guide) abre o Big Picture do Steam; use outro botão"
    );
}

/// Como [`guard_fixture_event`], para a lista de botões que a fixture declara ao uinput.
pub fn guard_fixture_keys(keys: &[u16]) {
    for &code in keys {
        guard_fixture_event(EV_KEY, code);
    }
}

/// Pré-verificação dos exemplos ao vivo. O PID só é necessário quando o roteiro
/// lança um processo toolboxd separado da fixture.
pub fn check_fixture_guard(test_daemon: Option<u32>) -> io::Result<()> {
    let mut command = std::process::Command::new("bash");
    command.arg(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../scripts/check-input-fixture-guard.sh"
    ));
    if let Some(pid) = test_daemon {
        command.args(["--test-daemon", &pid.to_string()]);
    }
    let output = command.output()?;
    if output.status.success() {
        return Ok(());
    }
    let message = String::from_utf8_lossy(&output.stderr);
    Err(io::Error::other(message.trim().to_owned()))
}

/// Com o filtro, só o nome exato entra. Fora dos testes, as fixtures ficam de fora.
const ONLY_NAME_ENV: &str = "TOOLBOX_PAD_ONLY_NAME";

pub(crate) fn name_allowed(only: Option<&str>, name: &str) -> bool {
    match only {
        Some(expected) => expected == name,
        None => !name.starts_with(FIXTURE_PREFIX),
    }
}

pub(crate) fn accepts_input_name(only: Option<&str>, name: &str) -> bool {
    let allowed = name_allowed(only, name);
    if !allowed && name.starts_with(FIXTURE_PREFIX) {
        tracing::debug!("fixture ignorado");
    }
    allowed
}

fn only_name() -> Option<String> {
    std::env::var(ONLY_NAME_ENV).ok().filter(|n| !n.is_empty())
}

/// Nome do dispositivo no sysfs (sem abrir o nó).
fn sysfs_name(node: &Path) -> Option<String> {
    let path = Path::new("/sys/class/input")
        .join(node.file_name()?)
        .join("device/name");
    Some(std::fs::read_to_string(path).ok()?.trim().to_owned())
}

/// Nós `/dev/input/eventN` que são controles, pelas capacidades do sysfs (o hardware, o
/// controle virtual do Steam Input e os de teste passam; mouse e teclado nunca).
fn pad_nodes() -> Vec<PathBuf> {
    let Ok(dir) = std::fs::read_dir("/sys/class/input") else {
        return Vec::new();
    };
    let mut names: Vec<String> = dir
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("event"))
        .collect();
    names.sort_by_key(|n| n[5..].parse::<u32>().unwrap_or(u32::MAX));
    let only = only_name();
    names
        .into_iter()
        .map(|n| PathBuf::from("/dev/input").join(n))
        // Confere o nome antes de abrir, inclusive na sessão normal.
        .filter(|node| sysfs_name(node).is_some_and(|n| accepts_input_name(only.as_deref(), &n)))
        .filter(|node| sysfs_caps(node).is_some_and(|(k, r, a)| is_gamepad(&k, &r, &a)))
        .collect()
}

/// Abre o controle em `node`, só para leitura. Não faz grab: quem agarra é `Loop::pad_grab_sync`.
fn open_pad(id: u32, node: &Path) -> io::Result<Pad> {
    let file = sys::open_evdev(node, false)?;
    let fd = file.as_raw_fd();
    let name = sys::name(fd)?;
    // O nó pode ter sido reaproveitado entre a seleção e a abertura.
    if !accepts_input_name(only_name().as_deref(), &name) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "controle filtrado pelo nome",
        ));
    }
    // Confere pelo próprio descritor, com a mesma regra do sysfs: o nó pode ter sido
    // reaproveitado (por um mouse ou teclado) depois que o sysfs foi consultado.
    let mut key = [0u8; sys::KEY_BYTES];
    sys::bits(fd, EV_KEY, &mut key)?;
    let mut rel = [0u8; 8];
    sys::bits(fd, EV_REL, &mut rel)?;
    let mut abs = [0u8; 8];
    sys::bits(fd, EV_ABS, &mut abs)?;
    if !is_gamepad_bits(&key, &rel, &abs) {
        return Err(io::Error::other("não é um controle"));
    }
    let mut ranges = HashMap::new();
    let mut initial = Vec::new();
    for code in [
        ABS_X, ABS_Y, ABS_Z, ABS_RX, ABS_RY, ABS_RZ, ABS_HAT0X, ABS_HAT0Y,
    ] {
        if test_bit(&abs, usize::from(code))
            && let Ok(info) = sys::abs_info(fd, code)
        {
            let range = AbsRange {
                min: info.minimum,
                max: info.maximum,
                flat: info.flat,
            };
            // Analógico já empurrado ao conectar: o valor atual vale desde o início.
            if let Some(axis) = Axis::from_code(code) {
                initial.push((axis, range.normalize(info.value)));
            }
            ranges.insert(code, range);
        }
    }
    Ok(Pad {
        id,
        name,
        file: Arc::new(file),
        node: node.to_owned(),
        ranges,
        initial,
        grab: None,
        grab_attempted: false,
        mouse: None,
        dropped_frame: false,
        echo: Arc::default(),
    })
}

impl Pad {
    /// Traduz um evento cru do kernel.
    fn input(&self, ev: &sys::Ev) -> Option<PadInput> {
        match ev.kind {
            // `value == 2` é a repetição automática: não é um aperto novo.
            EV_KEY if ev.value == 0 || ev.value == 1 => Some(PadInput::Key {
                code: ev.code,
                down: ev.value == 1,
            }),
            EV_ABS => {
                let axis = Axis::from_code(ev.code)?;
                let range = self.ranges.get(&ev.code)?;
                Some(PadInput::Axis {
                    axis,
                    value: range.normalize(ev.value),
                })
            }
            _ => None,
        }
    }
}

/// Fonte de um pedido para manter o modo mouse ligado.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum MouseSource {
    Manual,
    Tool(u32),
}

/// Fontes do pedido do modo mouse, com o "silêncio" do botão liga/desliga.
///
/// O modo está ligado quando há o pedido manual ou alguma ferramenta que não foi silenciada.
/// Com uma ferramenta mantendo o modo, o liga/desliga o SILENCIA: desliga já, e o silêncio dura
/// até todas as ferramentas que estavam abertas serem soltas (uma ferramenta nova depois volta
/// a ligar) ou até o próximo liga/desliga.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct MouseSources {
    set: BTreeSet<MouseSource>,
    /// Ferramentas silenciadas (as que estavam abertas quando o botão foi apertado).
    silenced: BTreeSet<u32>,
}

impl MouseSources {
    fn on(&self) -> bool {
        self.set.iter().any(|source| match source {
            MouseSource::Manual => true,
            MouseSource::Tool(id) => !self.silenced.contains(id),
        })
    }

    fn set(&mut self, source: MouseSource, on: bool) {
        if on {
            self.set.insert(source);
        } else {
            self.set.remove(&source);
            if let MouseSource::Tool(id) = source {
                self.silenced.remove(&id);
            }
        }
    }

    /// O botão liga/desliga (ou o item de menu).
    fn toggle(&mut self) {
        let tools: BTreeSet<u32> = self
            .set
            .iter()
            .filter_map(|s| match s {
                MouseSource::Tool(id) => Some(*id),
                MouseSource::Manual => None,
            })
            .collect();
        if self.on() && !tools.is_empty() {
            // Silencia: o modo desliga já, mesmo com ferramenta aberta.
            self.set.remove(&MouseSource::Manual);
            self.silenced = tools;
        } else if self.on() {
            self.set.remove(&MouseSource::Manual);
        } else {
            self.silenced.clear();
            self.set.insert(MouseSource::Manual);
        }
    }

    /// Desconexão ou desativação: o pedido manual e o silêncio acabam (desligar é o estado
    /// seguro), mas as ferramentas abertas continuam precisando do mouse quando o controle voltar.
    fn keep_tools(&mut self) {
        self.set.retain(|s| matches!(s, MouseSource::Tool(_)));
        self.silenced.clear();
    }

    fn clear(&mut self) {
        self.set.clear();
        self.silenced.clear();
    }
}

/// O que o aperto do botão de liga/desliga faz. O modo mouse só liga por dentro do menu do
/// controle: fora dele, com o modo desligado, o botão pertence ao jogo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TogglePress {
    /// Não é do ToolBox: o jogo recebe o botão (o controle nem está agarrado).
    PassThrough,
    /// Modo ligado: desliga.
    Toggle,
    /// Menu aberto: fecha o menu sem ativar item e alterna o modo.
    CloseMenuAndToggle,
}

fn toggle_press_action(menu_active: bool, mode_on: bool) -> TogglePress {
    if menu_active {
        TogglePress::CloseMenuAndToggle
    } else if mode_on {
        TogglePress::Toggle
    } else {
        TogglePress::PassThrough
    }
}

/// O modo só falha se nenhum dos controles abertos aceitou o grab. Um controle extra recusado
/// (outro leitor exclusivo) fica de fora, sem derrubar o modo dos demais.
fn mouse_capture_failed(pads: usize, grabbed: usize) -> bool {
    pads > 0 && grabbed == 0
}

/// Quanto o passo de criar a saída uinput pode passar do prazo normal do watchdog.
const CREATE_GRACE: Duration = Duration::from_secs(1);

/// Comandos para a thread do controle.
enum Cmd {
    Config {
        enabled: bool,
        settings: PadSettings,
    },
    MenuClosed,
    /// `[gamepad] block_game`: fazer grab com o menu aberto.
    BlockGame(bool),
    MouseConfig(PadMouseConfig),
    MouseMode {
        source: MouseSource,
        on: bool,
    },
    ToggleMouse,
}

#[derive(Debug, Default)]
struct Inbox {
    cmds: Mutex<Vec<Cmd>>,
}

impl std::fmt::Debug for Cmd {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Cmd::Config { enabled, .. } => write!(f, "Config({enabled})"),
            Cmd::MenuClosed => f.write_str("MenuClosed"),
            Cmd::BlockGame(on) => write!(f, "BlockGame({on})"),
            Cmd::MouseConfig(_) => f.write_str("MouseConfig"),
            Cmd::MouseMode { source, on } => write!(f, "MouseMode({source:?}, {on})"),
            Cmd::ToggleMouse => f.write_str("ToggleMouse"),
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Dono da thread de leitura dos controles. O `Drop` encerra e recolhe a thread.
#[derive(Debug)]
pub struct GamepadHandle {
    inbox: Arc<Inbox>,
    wake: Arc<EventFd>,
    stop: Arc<std::sync::atomic::AtomicBool>,
    thread: Option<JoinHandle<()>>,
    /// Solta o grab à força se o laço travar (só acorda por prazo enquanto há grab).
    watchdog: Arc<PadWatchdog>,
    watchdog_thread: Option<JoinHandle<()>>,
    connected: Arc<AtomicBool>,
}

/// Cópia barata e clonável do canal do modo mouse, para as ferramentas pedirem o modo sem
/// ser donas do [`GamepadHandle`]. Depois que o handle cai, os pedidos não fazem nada.
#[derive(Clone)]
pub struct MouseModePort {
    inbox: Arc<Inbox>,
    wake: Arc<EventFd>,
    connected: Arc<AtomicBool>,
}

impl std::fmt::Debug for MouseModePort {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MouseModePort").finish_non_exhaustive()
    }
}

impl MouseModePort {
    /// Há um controle conectado agora?
    pub fn connected(&self) -> bool {
        self.connected.load(Ordering::Acquire)
    }

    /// Mesmo efeito de [`GamepadHandle::set_mouse_mode`].
    pub fn set_mouse_mode(&self, source: MouseSource, on: bool) {
        lock(&self.inbox.cmds).push(Cmd::MouseMode { source, on });
        self.wake.wake();
    }
}

impl GamepadHandle {
    /// Canal do modo mouse para as ferramentas do daemon.
    pub fn mouse_port(&self) -> MouseModePort {
        MouseModePort {
            inbox: self.inbox.clone(),
            wake: self.wake.clone(),
            connected: self.connected.clone(),
        }
    }

    /// Começa a vigiar os controles (inotify em `/dev/input`) e a lê-los enquanto `enabled`.
    /// Sem controle conectado, a thread dorme em `poll(2)` sem prazo.
    pub fn spawn(
        enabled: bool,
        settings: PadSettings,
        tx: Sender<DaemonEvent>,
    ) -> io::Result<Self> {
        Self::spawn_with_mouse(enabled, settings, PadMouseConfig::default(), tx)
    }

    /// Começa a leitura já com o mapa do modo mouse configurado.
    pub fn spawn_with_mouse(
        enabled: bool,
        settings: PadSettings,
        mouse_config: PadMouseConfig,
        tx: Sender<DaemonEvent>,
    ) -> io::Result<Self> {
        let watch = DirWatch::new(Path::new("/dev/input"))?;
        let wake = Arc::new(EventFd::new()?);
        let inbox = Arc::new(Inbox::default());
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let connected = Arc::new(AtomicBool::new(false));
        let watchdog = Arc::new(PadWatchdog::new(wake.clone()));
        let watchdog_thread = {
            let (wd, tx) = (watchdog.clone(), tx.clone());
            std::thread::Builder::new()
                .name("toolbox-gamepad-wd".into())
                .spawn(move || wd.run(&tx))?
        };
        let thread = {
            let (wake, inbox, stop) = (wake.clone(), inbox.clone(), stop.clone());
            let wd = watchdog.clone();
            let loop_state = Loop {
                gesture: PadGesture::new(settings),
                release: None,
                enabled,
                pads: Vec::new(),
                next_id: 0,
                tx,
                block_game: true,
                wd,
                mouse_config,
                mouse_sources: MouseSources::default(),
                connected: connected.clone(),
            };
            match std::thread::Builder::new()
                .name("toolbox-gamepad".into())
                .spawn(move || run(loop_state, &watch, &wake, &inbox, &stop))
            {
                Ok(thread) => thread,
                Err(error) => {
                    watchdog.stop();
                    let _ = watchdog_thread.join();
                    return Err(error);
                }
            }
        };
        Ok(Self {
            inbox,
            wake,
            stop,
            thread: Some(thread),
            watchdog,
            watchdog_thread: Some(watchdog_thread),
            connected,
        })
    }

    /// Recarga da configuração: liga ou desliga a leitura e troca gatilho, tempo e zona morta.
    pub fn set_config(&self, enabled: bool, settings: PadSettings) {
        lock(&self.inbox.cmds).push(Cmd::Config { enabled, settings });
        self.wake.wake();
    }

    /// Liga ou desliga o grab do controle com o menu aberto (`[gamepad] block_game`).
    pub fn set_block_game(&self, on: bool) {
        lock(&self.inbox.cmds).push(Cmd::BlockGame(on));
        self.wake.wake();
    }

    pub fn set_mouse_config(&self, config: PadMouseConfig) {
        lock(&self.inbox.cmds).push(Cmd::MouseConfig(config));
        self.wake.wake();
    }

    /// Cada fonte pode manter o modo ligado, independentemente das outras.
    pub fn set_mouse_mode(&self, source: MouseSource, on: bool) {
        lock(&self.inbox.cmds).push(Cmd::MouseMode { source, on });
        self.wake.wake();
    }

    /// Alterna só o pedido manual, mesmo se alguma ferramenta também estiver usando o modo.
    pub fn toggle_mouse_mode(&self) {
        lock(&self.inbox.cmds).push(Cmd::ToggleMouse);
        self.wake.wake();
    }

    /// O menu aberto pelo controle fechou (qualquer desfecho).
    pub fn menu_closed(&self) {
        lock(&self.inbox.cmds).push(Cmd::MenuClosed);
        self.wake.wake();
    }
}

impl Drop for GamepadHandle {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        self.wake.wake();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        // Só depois da thread do controle: ela solta o grab e o watchdog não pode mais mexer.
        self.watchdog.stop();
        if let Some(t) = self.watchdog_thread.take() {
            let _ = t.join();
        }
    }
}

/// Soltura do gatilho aguardando [`RELEASE_GRACE`]: dispositivo, evento e instante de valer.
struct HeldRelease {
    dev: u32,
    input: PadInput,
    at: Instant,
}

struct Loop {
    gesture: PadGesture,
    release: Option<HeldRelease>,
    enabled: bool,
    pads: Vec<Pad>,
    next_id: u32,
    tx: Sender<DaemonEvent>,
    /// `[gamepad] block_game`: fazer grab com o menu do controle aberto.
    block_game: bool,
    wd: Arc<PadWatchdog>,
    mouse_config: PadMouseConfig,
    mouse_sources: MouseSources,
    /// Há ao menos um controle conectado (lido pelas ferramentas, de fora da thread).
    connected: Arc<AtomicBool>,
}

impl Drop for Loop {
    fn drop(&mut self) {
        self.connected.store(false, Ordering::Release);
        self.stop_mouse();
        self.release_grabs();
    }
}

impl Loop {
    fn stop_mouse(&mut self) {
        self.pause_mouse();
        self.wd.destroy_mouse();
    }

    /// O menu usa o controle exclusivamente. O grab segue, mas nem botões nem eixos continuam
    /// acionando o mouse. Um botão solto no menu não volta a apertar quando ele fecha.
    fn pause_mouse(&mut self) {
        let mut failure = None;
        for pad in &mut self.pads {
            if let Some(mouse) = &mut pad.mouse {
                for out in mouse.release_all() {
                    if let Err(error) = self.wd.emit_mouse(out) {
                        self.wd.destroy_mouse();
                        failure = Some(error);
                    }
                }
            }
        }
        if let Some(error) = failure {
            self.report_mouse_error(&error);
        }
    }

    fn release_grabs(&mut self) {
        let failed = self.wd.release_grabs();
        if !failed.is_empty() {
            self.pads
                .retain(|pad| !failed.contains(&pad.file.as_raw_fd()));
        }
        for pad in &mut self.pads {
            pad.grab = None;
            pad.grab_attempted = false;
        }
    }

    fn grab_snapshot(&self) -> Vec<Arc<PadGrab>> {
        self.pads
            .iter()
            .filter_map(|pad| pad.grab.clone())
            .collect()
    }

    fn report_mouse_error(&mut self, error: &io::Error) {
        tracing::warn!(source = SOURCE, kind = ?error.kind(), "modo mouse do controle desligado");
        let _ = self.tx.send(DaemonEvent::IntegrationError {
            source: SOURCE,
            message: format!("modo mouse do controle desligado: {error}"),
        });
        self.mouse_sources.clear();
    }

    fn watchdog_fired(&mut self) -> bool {
        if !self.wd.take_fired() {
            return true;
        }
        self.mouse_sources.clear();
        self.stop_mouse();
        self.release_grabs();
        self.release = None;
        let was_open = self.gesture.is_active();
        self.gesture.menu_closed();
        !was_open || self.send(vec![PadEvent::Abort])
    }

    fn pad_grab_sync(&mut self) -> bool {
        if !self.watchdog_fired() {
            return false;
        }
        let mouse = self.mouse_sources.on();
        let block_menu = self.block_game && self.gesture.is_active();
        if !mouse && self.wd.has_mouse() {
            self.stop_mouse();
        }
        if !mouse && !block_menu {
            if self.pads.iter().any(|pad| pad.grab_attempted) {
                self.release_grabs();
            }
            return true;
        }

        for index in 0..self.pads.len() {
            let pad = &mut self.pads[index];
            if pad_grab_action(true, pad.grab.is_some(), pad.grab_attempted) != GrabAction::Acquire
            {
                continue;
            }
            pad.grab_attempted = true;
            match PadGrab::acquire(Arc::clone(&pad.file), Arc::clone(&pad.echo)) {
                Ok(grab) => {
                    pad.grab = Some(grab.clone());
                    if !self.wd.set_grabbed(self.grab_snapshot(), mouse) {
                        let _ = grab.release();
                        return self.watchdog_fired();
                    }
                }
                Err(error) => tracing::debug!(erro = %error, "grab do controle recusado"),
            }
        }
        if !self.wd.set_grabbed(self.grab_snapshot(), mouse) {
            return self.watchdog_fired();
        }
        if mouse && !self.pads.is_empty() {
            let grabbed = self.pads.iter().filter(|pad| pad.grab.is_some()).count();
            let result = if mouse_capture_failed(self.pads.len(), grabbed) {
                Err(io::Error::other("não foi possível capturar o controle"))
            } else if !self.wd.has_mouse() {
                self.wd.allow_slow(CREATE_GRACE);
                PadMouseOut::create(&self.mouse_config).map(|out| {
                    self.wd.install_mouse(out);
                })
            } else {
                Ok(())
            };
            if let Err(error) = result {
                self.report_mouse_error(&error);
                self.stop_mouse();
                if !block_menu {
                    self.release_grabs();
                }
            }
        }
        true
    }

    fn toggle_mouse(&mut self) {
        self.mouse_sources.toggle();
    }

    fn emit_mouse(&mut self, out: Vec<MouseOut>) -> bool {
        for event in out {
            match event {
                MouseOut::Toggle => {
                    self.toggle_mouse();
                    if !self.pad_grab_sync() {
                        return false;
                    }
                }
                MouseOut::Action(action) => {
                    if self.wd.has_mouse() && !self.send(vec![PadEvent::MouseAction(action)]) {
                        return false;
                    }
                }
                event => {
                    if let Err(error) = self.wd.emit_mouse(event) {
                        self.report_mouse_error(&error);
                        self.wd.destroy_mouse();
                        self.pause_mouse();
                        return self.pad_grab_sync();
                    }
                }
            }
        }
        true
    }

    fn feed(&mut self, index: usize, input: PadInput, now: Instant) -> bool {
        let is_toggle = matches!(input, PadInput::Key { code, .. }
            if Some(code) == self.mouse_config.toggle);
        let id = self.pads[index].id;
        if is_toggle && matches!(input, PadInput::Key { down: true, .. }) {
            match toggle_press_action(self.gesture.menu_is_active(), self.mouse_sources.on()) {
                TogglePress::PassThrough => return true,
                TogglePress::Toggle => {}
                TogglePress::CloseMenuAndToggle => {
                    let closed = self.gesture.close_for_toggle();
                    // A soltura do gatilho do menu que vier depois não vale mais nada.
                    self.release = None;
                    if !self.send(closed) {
                        return false;
                    }
                }
            }
        }
        if !is_toggle {
            // O Alt+Tab do controle só existe no modo mouse: fora dele, num jogo, o botão é
            // do jogo, como um toque curto.
            self.gesture.set_switcher_allowed(self.mouse_sources.on());
            let events = self.gesture.feed(id, input, now);
            if !self.send(events) {
                return false;
            }
        }
        // O gatilho do menu e o botão do Alt+Tab são do gesto: nunca viram clique do mouse.
        let is_menu_trigger = matches!(input, PadInput::Key { code, .. }
            if code == self.gesture.settings.trigger
                || Some(code) == self.gesture.settings.switcher);
        let mouse_enabled = !is_menu_trigger
            && !self.gesture.is_active()
            && self.pads[index].grab.is_some()
            && self.wd.has_mouse();
        if (is_toggle || mouse_enabled)
            && let Some(mouse) = &mut self.pads[index].mouse
        {
            let out = mouse.feed(input, now);
            return self.emit_mouse(out);
        }
        true
    }

    fn mouse_tick(&mut self, now: Instant) -> bool {
        let out: Vec<_> = self
            .pads
            .iter_mut()
            .filter_map(|pad| pad.mouse.as_mut())
            .flat_map(|mouse| mouse.tick(now))
            .collect();
        self.emit_mouse(out)
    }

    fn configure_mice(&mut self) {
        self.stop_mouse();
        for pad in &mut self.pads {
            pad.mouse = Some(PadMouse::new(
                self.mouse_config.clone(),
                self.gesture.settings.deadzone,
            ));
        }
    }

    /// Manda os eventos ao laço do daemon; `false` = o daemon não escuta mais.
    fn send(&self, events: Vec<PadEvent>) -> bool {
        events
            .into_iter()
            .all(|e| self.tx.send(DaemonEvent::Pad(e)).is_ok())
    }

    /// Abre os controles novos e, com o modo mouse pedido, já os captura (sem esperar o primeiro
    /// evento do controle novo).
    fn rescan_and_sync(&mut self) -> bool {
        let before = self.pads.len();
        self.rescan();
        self.pads.len() == before || self.pad_grab_sync()
    }

    /// Abre os controles novos (e esquece os desligados).
    fn rescan(&mut self) {
        if !self.enabled {
            return;
        }
        for node in pad_nodes() {
            if self.pads.iter().any(|p| p.node == node) {
                continue;
            }
            self.next_id += 1;
            match open_pad(self.next_id, &node) {
                Ok(mut pad) => {
                    tracing::info!(dispositivo = %pad.name, "controle conectado");
                    for &(axis, value) in &pad.initial {
                        let _ = self.gesture.feed(
                            pad.id,
                            PadInput::Axis { axis, value },
                            Instant::now(),
                        );
                    }
                    pad.mouse = Some(PadMouse::new(
                        self.mouse_config.clone(),
                        self.gesture.settings.deadzone,
                    ));
                    self.pads.push(pad);
                }
                // Sem permissão ainda (o udev aplica a ACL logo depois de criar o nó): o
                // `IN_ATTRIB` seguinte tenta de novo.
                Err(e) => tracing::debug!(erro = %e, "controle não aberto"),
            }
        }
    }

    /// Entrega a soltura guardada à máquina (o prazo venceu, ou outro evento chegou depois).
    fn flush_release(&mut self) -> bool {
        match self.release.take() {
            Some(held) => {
                let events = self.gesture.feed(held.dev, held.input, Instant::now());
                self.send(events)
            }
            None => true,
        }
    }

    fn drop_pad(&mut self, id: u32) -> bool {
        // A soltura que o kernel mandou ao desconectar não vale: o gesto é cancelado.
        if self.release.as_ref().is_some_and(|r| r.dev == id) {
            self.release = None;
        }
        if self
            .pads
            .iter()
            .any(|pad| pad.id == id && pad.grab.is_some())
        {
            if self.pads.len() == 1 {
                self.mouse_sources.keep_tools();
            }
            self.stop_mouse();
            self.release_grabs();
        }
        self.pads.retain(|p| p.id != id);
        tracing::info!("controle desconectado");
        let events = self.gesture.device_removed(id);
        self.send(events)
    }

    fn close_all(&mut self) -> bool {
        self.mouse_sources.keep_tools();
        self.stop_mouse();
        self.release_grabs();
        let ids: Vec<u32> = self.pads.iter().map(|p| p.id).collect();
        self.pads.clear();
        ids.into_iter().all(|id| {
            let events = self.gesture.device_removed(id);
            self.send(events)
        })
    }

    /// Lê o que há no controle `index` e alimenta a máquina. `false` = parar a thread.
    ///
    /// Lê tudo o que está pendente antes de agir: ao desconectar um controle, o kernel solta
    /// todos os botões apertados (`input_dev_release_keys`) um instante antes de o nó sumir. Se
    /// a leitura termina em erro (`ENODEV`), esses eventos são descartados e o gesto é
    /// cancelado, em vez de soltar o gatilho e ativar o item que estava apontado.
    fn read(&mut self, index: usize) -> bool {
        let mut buf = [sys::Ev::default(); BATCH];
        let id = self.pads[index].id;
        let mut pending: Vec<sys::Ev> = Vec::new();
        for _ in 0..8 {
            match sys::read_events(self.pads[index].file.as_raw_fd(), &mut buf) {
                Ok(0) => break,
                Ok(n) => pending.extend_from_slice(&buf[..n]),
                // ENODEV: o controle foi desligado.
                Err(_) => return self.drop_pad(id),
            }
        }
        for ev in &pending {
            if ev.kind == EV_SYN && ev.code == SYN_DROPPED {
                self.pads[index].dropped_frame = true;
                if !self.resync(index) {
                    return false;
                }
                continue;
            }
            if self.pads[index].dropped_frame {
                if ev.kind == EV_SYN && ev.code == sys::SYN_REPORT {
                    self.pads[index].dropped_frame = false;
                }
                continue;
            }
            // O eco da nossa própria injeção (ver `pad_grab`) não é entrada do usuário.
            if lock(&self.pads[index].echo).swallow(ev, Instant::now()) {
                continue;
            }
            if let Some(input) = self.pads[index].input(ev) {
                // Soltar o gatilho com o menu aberto espera um instante (ver `RELEASE_GRACE`).
                let trigger_up = matches!(input, PadInput::Key { code, down: false }
                    if self.gesture.settings.is_gesture_button(code));
                if trigger_up && self.gesture.is_active() {
                    if !self.flush_release() {
                        return false;
                    }
                    self.release = Some(HeldRelease {
                        dev: id,
                        input,
                        at: Instant::now() + RELEASE_GRACE,
                    });
                    continue;
                }
                if !self.flush_release() {
                    return false;
                }
                if !self.feed(index, input, Instant::now()) {
                    return false;
                }
                if self.pads.get(index).is_none_or(|pad| pad.id != id) {
                    return true;
                }
            }
        }
        true
    }

    /// O kernel descartou eventos (`SYN_DROPPED`): se o gatilho já foi solto e perdemos a
    /// soltura, sintetiza-a para a máquina não ficar presa.
    fn resync(&mut self, index: usize) -> bool {
        self.pause_mouse();
        let id = self.pads[index].id;
        let Ok(held) = sys::keys_held(self.pads[index].file.as_raw_fd()) else {
            return true;
        };
        if let Some(code) = self.mouse_config.toggle
            && !test_bit(&held, usize::from(code))
            && let Some(mouse) = &mut self.pads[index].mouse
        {
            let _ = mouse.feed(PadInput::Key { code, down: false }, Instant::now());
        }
        // A soltura perdida pode ser a do gatilho do menu ou a do botão do Alt+Tab.
        let lost = lost_gesture_releases(&self.gesture.settings, |code| {
            test_bit(&held, usize::from(code))
        });
        let mut events = Vec::new();
        for code in lost {
            events.extend(self.gesture.feed(
                id,
                PadInput::Key { code, down: false },
                Instant::now(),
            ));
        }
        self.send(events)
    }

    /// Aplica os comandos pendentes. `false` = parar a thread.
    fn commands(&mut self, inbox: &Inbox) -> bool {
        let cmds = std::mem::take(&mut *lock(&inbox.cmds));
        for cmd in cmds {
            match cmd {
                Cmd::Config { enabled, settings } => {
                    let changed = self.gesture.settings.deadzone != settings.deadzone;
                    self.gesture.set_settings(settings);
                    if changed {
                        self.configure_mice();
                    }
                    if enabled != self.enabled {
                        self.enabled = enabled;
                        tracing::info!(ligado = enabled, "controle (gamepad) reconfigurado");
                        if enabled {
                            self.rescan();
                        } else if !self.close_all() {
                            return false;
                        }
                    }
                }
                Cmd::MenuClosed => self.gesture.menu_closed(),
                Cmd::BlockGame(on) => self.block_game = on,
                Cmd::MouseConfig(config) if self.mouse_config != config => {
                    self.mouse_config = config;
                    self.configure_mice();
                }
                Cmd::MouseConfig(_) => {}
                // O pedido de uma ferramenta vale mesmo com o controle desativado: fica
                // registrado e age quando o controle for ligado e aparecer.
                Cmd::MouseMode { source, on } => {
                    self.mouse_sources.set(source, on);
                }
                Cmd::ToggleMouse if self.enabled => self.toggle_mouse(),
                Cmd::ToggleMouse => {}
            }
        }
        true
    }
}

fn run(
    mut lp: Loop,
    watch: &DirWatch,
    wake: &EventFd,
    inbox: &Inbox,
    stop: &std::sync::atomic::AtomicBool,
) {
    lp.rescan();
    while !stop.load(std::sync::atomic::Ordering::Acquire) {
        lp.connected.store(!lp.pads.is_empty(), Ordering::Release);
        let mut fds = vec![
            libc::pollfd {
                fd: wake.fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: watch.fd(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        let ids: Vec<_> = lp.pads.iter().map(|pad| pad.id).collect();
        fds.extend(lp.pads.iter().map(|p| libc::pollfd {
            fd: p.file.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        }));
        // Prazo só enquanto há gesto pendente (o tempo de segurar); sem ele, dorme sem prazo.
        let timeout = [lp.gesture.deadline(), lp.release.as_ref().map(|r| r.at)]
            .into_iter()
            .flatten()
            .chain(
                lp.pads
                    .iter()
                    .filter_map(|pad| pad.mouse.as_ref()?.deadline()),
            )
            .min()
            .map(|d| d.saturating_duration_since(Instant::now()));
        lp.wd.idle();
        let polled = sys::poll(&mut fds, timeout);
        lp.wd.busy();
        if let Err(e) = polled {
            tracing::warn!(source = SOURCE, erro = %e, "poll do controle falhou");
            return;
        }
        if stop.load(std::sync::atomic::Ordering::Acquire) || !lp.watchdog_fired() {
            return;
        }
        if lp.release.as_ref().is_some_and(|r| Instant::now() >= r.at) && !lp.flush_release() {
            return;
        }
        if fds[0].revents != 0 {
            wake.drain();
        }
        if !lp.commands(inbox) || !lp.pad_grab_sync() {
            return;
        }
        if fds[1].revents != 0 {
            let relevant = watch
                .take_events()
                .iter()
                .any(|(_, name)| name.starts_with("event"));
            if relevant && !lp.rescan_and_sync() {
                return;
            }
        }
        // Só os controles que estavam registrados ao entrar no poll têm resultado agora.
        let hung: Vec<u32> = fds[2..]
            .iter()
            .zip(ids.iter().copied())
            .filter(|(f, _)| f.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0)
            .map(|(_, id)| id)
            .collect();
        let readable: Vec<u32> = fds[2..]
            .iter()
            .zip(ids.iter().copied())
            // Com `POLLHUP`/`POLLERR` junto, o controle já foi desligado: o que sobrou na fila é
            // a soltura geral de botões do kernel, que não vale (ver `Loop::read`).
            .filter(|(f, _)| {
                f.revents & libc::POLLIN != 0
                    && f.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) == 0
            })
            .map(|(_, id)| id)
            .collect();
        for id in hung {
            if lp.pads.iter().any(|p| p.id == id) && !lp.drop_pad(id) {
                return;
            }
        }
        for id in readable {
            if let Some(index) = lp.pads.iter().position(|p| p.id == id)
                && !lp.read(index)
            {
                return;
            }
        }
        // O relógio só avança depois de ler o que chegou: um toque que solta no mesmo despertar
        // em que vence o prazo não abre (e já cancela) o menu.
        let now = Instant::now();
        let events = lp.gesture.tick(now);
        if takes_control(&events) {
            lp.pause_mouse();
        }
        if !lp.send(events) || !lp.pad_grab_sync() || !lp.mouse_tick(now) {
            return;
        }
    }
}

/// "Gravar o botão" das configurações: abre os controles só para leitura e devolve o código do
/// primeiro botão apertado, ou `None` se `timeout` passar sem nenhum. Nunca registra o botão.
pub fn capture_button(timeout: Duration) -> io::Result<Option<u16>> {
    capture(timeout, &is_recordable, false)
}

/// Como [`capture_button`], mas para o botão do Alt+Tab: aceita o Guide e recusa o que o gesto
/// não consegue interpretar como pressionamento longo (A, B, o gatilho do menu e o D-pad).
pub fn capture_switcher_button(timeout: Duration, trigger: u16) -> io::Result<Option<u16>> {
    capture(timeout, &|code| switcher_recordable(code, trigger), false)
}

/// Botão que serve de Alt+Tab: qualquer botão do controle menos A, B, o gatilho do menu e as
/// direções digitais (`BTN_DPAD_*`, que o gesto trata como D-pad).
fn switcher_recordable(code: u16, trigger: u16) -> bool {
    code >= 0x100
        && code != trigger
        && !matches!(code, BTN_SOUTH | BTN_EAST)
        && dpad_button(code).is_none()
}

/// Como [`capture_button`], mas para o botão de atalho de um item do menu: só aceita os
/// permitidos ([`toolbox_core::menu::pad_button_allowed`]) e conta o gatilho analógico (LT/RT)
/// passado da metade do curso como `BTN_TL2`/`BTN_TR2`.
pub fn capture_shortcut_button(timeout: Duration, trigger: u16) -> io::Result<Option<u16>> {
    capture(timeout, &|code| shortcut_recordable(code, trigger), true)
}

/// Botão que serve de atalho de item: permitido e que não seja o gatilho que abre o menu (o
/// gesto o descartaria).
fn shortcut_recordable(code: u16, trigger: u16) -> bool {
    code != trigger && toolbox_core::menu::pad_button_allowed(code)
}

fn capture(
    timeout: Duration,
    accept: &dyn Fn(u16) -> bool,
    analog_triggers: bool,
) -> io::Result<Option<u16>> {
    let deadline = Instant::now() + timeout;
    let mut pads: Vec<Pad> = pad_nodes()
        .iter()
        .zip(1u32..)
        .filter_map(|(node, id)| open_pad(id, node).ok())
        .collect();
    if pads.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "nenhum controle encontrado",
        ));
    }
    let mut buf = [sys::Ev::default(); BATCH];
    while !pads.is_empty() {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(None);
        }
        let mut fds: Vec<libc::pollfd> = pads
            .iter()
            .map(|p| libc::pollfd {
                fd: p.file.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            })
            .collect();
        sys::poll(&mut fds, Some(left))?;
        let mut gone = Vec::new();
        for (fd, pad) in fds.iter().zip(&pads) {
            if fd.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 {
                gone.push(pad.id);
                continue;
            }
            if fd.revents & libc::POLLIN == 0 {
                continue;
            }
            match sys::read_events(pad.file.as_raw_fd(), &mut buf) {
                Ok(n) => {
                    if let Some(code) = first_recordable(&buf[..n], accept) {
                        return Ok(Some(code));
                    }
                    if analog_triggers
                        && let Some(code) = first_analog_trigger(pad, &buf[..n], accept)
                    {
                        return Ok(Some(code));
                    }
                }
                // ENODEV: este controle foi desligado; os outros seguem valendo.
                Err(_) => gone.push(pad.id),
            }
        }
        pads.retain(|p| !gone.contains(&p.id));
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "o controle foi desconectado",
    ))
}

/// Botões que não servem de gatilho: `A` e `B` confirmam e cancelam dentro do menu, e o Guide
/// (`BTN_MODE`) abre o overlay do Steam.
fn is_recordable(code: u16) -> bool {
    code >= 0x100 && !matches!(code, BTN_SOUTH | BTN_EAST | BTN_MODE)
}

/// O primeiro botão apertado (não solto) que pode ser gatilho.
fn first_recordable(events: &[sys::Ev], accept: &dyn Fn(u16) -> bool) -> Option<u16> {
    events
        .iter()
        .find(|e| e.kind == EV_KEY && e.value == 1 && accept(e.code))
        .map(|e| e.code)
}

/// O primeiro gatilho analógico (LT/RT) que passou da metade do curso, como o botão `BTN_TL2` ou
/// `BTN_TR2` que ele representa no menu.
fn first_analog_trigger(
    pad: &Pad,
    events: &[sys::Ev],
    accept: &dyn Fn(u16) -> bool,
) -> Option<u16> {
    events.iter().find_map(|e| {
        if e.kind != EV_ABS {
            return None;
        }
        let code = match e.code {
            ABS_Z => BTN_TL2,
            ABS_RZ => BTN_TR2,
            _ => return None,
        };
        let range = pad.ranges.get(&e.code)?;
        (range.normalize(e.value) > TRIGGER_DOWN && accept(code)).then_some(code)
    })
}

// ================================================================================ testes

#[cfg(test)]
mod tests {
    use super::*;

    const HOLD: Duration = Duration::from_millis(250);
    const SETTINGS: PadSettings = PadSettings {
        trigger: BTN_SELECT,
        hold: HOLD,
        deadzone: 0.35,
        switcher: None,
    };

    /// Bitmap do sysfs com os bits `bits` ligados (palavras de 64 bits, a mais alta primeiro).
    fn caps(bits: &[u16]) -> String {
        let top = bits
            .iter()
            .copied()
            .max()
            .map_or(0, |b| usize::from(b) / 64);
        let mut words = vec![0u64; top + 1];
        for &b in bits {
            words[usize::from(b) / 64] |= 1u64 << (b % 64);
        }
        words
            .iter()
            .rev()
            .map(|w| format!("{w:x}"))
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn key(code: u16, down: bool) -> PadInput {
        PadInput::Key { code, down }
    }

    fn sources(items: &[MouseSource]) -> MouseSources {
        MouseSources {
            set: items.iter().copied().collect(),
            silenced: BTreeSet::new(),
        }
    }

    #[test]
    fn reconnecting_keeps_tool_requests_but_drops_the_manual_one() {
        let mut s = sources(&[
            MouseSource::Manual,
            MouseSource::Tool(3),
            MouseSource::Tool(9),
        ]);
        s.keep_tools();
        assert_eq!(
            s.set,
            BTreeSet::from([MouseSource::Tool(3), MouseSource::Tool(9)])
        );
    }

    #[test]
    fn toggle_without_tools_flips_the_manual_request() {
        let mut s = MouseSources::default();
        s.toggle();
        assert!(s.on());
        s.toggle();
        assert!(!s.on());
    }

    #[test]
    fn toggle_silences_a_tool_that_keeps_the_mode_on() {
        let mut s = MouseSources::default();
        s.set(MouseSource::Tool(11), true); // imagem fixada
        assert!(s.on());
        s.toggle();
        assert!(!s.on(), "o botão desliga já, com a ferramenta aberta");
        // Outra ferramenta, aberta depois, volta a ligar.
        s.set(MouseSource::Tool(13), true);
        assert!(s.on());
        // Fechar a nova não religa a antiga.
        s.set(MouseSource::Tool(13), false);
        assert!(!s.on());
    }

    #[test]
    fn silence_ends_when_all_silenced_tools_are_released() {
        let mut s = MouseSources::default();
        s.set(MouseSource::Tool(11), true);
        s.set(MouseSource::Tool(12), true);
        s.toggle();
        assert!(!s.on());
        s.set(MouseSource::Tool(11), false);
        assert!(!s.on(), "ainda há uma silenciada aberta");
        s.set(MouseSource::Tool(12), false);
        assert!(s.silenced.is_empty());
        // Reabrir a mesma ferramenta agora liga.
        s.set(MouseSource::Tool(11), true);
        assert!(s.on());
    }

    #[test]
    fn next_toggle_ends_the_silence_and_turns_the_mode_on() {
        let mut s = MouseSources::default();
        s.set(MouseSource::Tool(11), true);
        s.toggle();
        assert!(!s.on());
        s.toggle();
        assert!(s.on());
        // Ligado à mão com ferramenta aberta: desliga (silencia) de novo.
        s.toggle();
        assert!(!s.on());
    }

    #[test]
    fn toggle_with_manual_and_tool_silences_both() {
        let mut s = sources(&[MouseSource::Manual, MouseSource::Tool(11)]);
        s.toggle();
        assert!(!s.on());
        s.set(MouseSource::Tool(11), false);
        assert!(!s.on(), "o manual também foi desligado");
    }

    #[test]
    fn reconnecting_ends_the_silence() {
        let mut s = MouseSources::default();
        s.set(MouseSource::Tool(11), true);
        s.toggle();
        s.keep_tools();
        assert!(s.on(), "a ferramenta ainda aberta volta a valer");
    }

    #[test]
    fn the_toggle_press_only_acts_inside_the_menu_or_with_the_mode_on() {
        // Menu aberto: liga (ou desliga) o modo e fecha o menu.
        assert_eq!(
            toggle_press_action(true, false),
            TogglePress::CloseMenuAndToggle
        );
        assert_eq!(
            toggle_press_action(true, true),
            TogglePress::CloseMenuAndToggle
        );
        // Modo ligado, menu fechado: desliga.
        assert_eq!(toggle_press_action(false, true), TogglePress::Toggle);
        // Modo desligado e menu fechado: o botão é do jogo.
        assert_eq!(toggle_press_action(false, false), TogglePress::PassThrough);
    }

    const SWITCHER: u16 = 0x13c;

    #[test]
    fn opening_the_menu_or_the_switcher_takes_the_pad_from_the_virtual_mouse() {
        assert!(takes_control(&[PadEvent::Open]));
        assert!(takes_control(&[
            PadEvent::SwitcherOpen,
            PadEvent::Aim {
                x: 0.0,
                y: 0.0,
                source: AimSource::Left
            }
        ]));
        assert!(!takes_control(&[PadEvent::Release, PadEvent::Cancel]));
        assert!(!takes_control(&[]));
    }

    #[test]
    fn the_virtual_mouse_lets_go_of_everything_when_the_switcher_opens() {
        // RT arrastando + analógico empurrado: o que `pause_mouse` faz ao `takes_control`.
        let now = Instant::now();
        let mut mouse = PadMouse::new(PadMouseConfig::default(), 0.35);
        let key = |code, down| PadInput::Key { code, down };
        mouse.feed(key(BTN_SOUTH, true), now);
        mouse.feed(
            PadInput::Axis {
                axis: Axis::LeftX,
                value: 1.0,
            },
            now,
        );
        let out = mouse.release_all();
        assert!(!out.is_empty(), "a tecla apertada é solta");
        assert!(
            mouse.tick(now + Duration::from_millis(100)).is_empty(),
            "sem movimento"
        );
    }

    #[test]
    fn a_lost_release_of_either_gesture_button_is_resynthesized() {
        let s = PadSettings {
            switcher: Some(SWITCHER),
            ..SETTINGS
        };
        // Nada apertado: as duas soltas.
        assert_eq!(
            lost_gesture_releases(&s, |_| false),
            vec![SETTINGS.trigger, SWITCHER]
        );
        // O Guide ainda apertado: só a do gatilho.
        assert_eq!(
            lost_gesture_releases(&s, |c| c == SWITCHER),
            vec![SETTINGS.trigger]
        );
        // Sem Alt+Tab configurado só existe o gatilho.
        assert_eq!(
            lost_gesture_releases(&SETTINGS, |_| false),
            vec![SETTINGS.trigger]
        );
        assert!(s.is_gesture_button(SWITCHER) && s.is_gesture_button(SETTINGS.trigger));
        assert!(!s.is_gesture_button(BTN_SOUTH));
    }

    #[test]
    fn a_resynthesized_switcher_release_ends_pressing_and_active() {
        let t = Instant::now();
        // Perdida na espera: o toque já solto não abre.
        let mut g = switcher_gesture();
        g.feed(1, key(SWITCHER, true), t);
        g.feed(1, key(SWITCHER, false), t + HOLD / 2);
        assert!(g.tick(t + HOLD).is_empty());
        // Perdida com o seletor aberto: vira Release.
        let mut g = switcher_gesture();
        g.feed(1, key(SWITCHER, true), t);
        g.tick(t + HOLD);
        assert_eq!(
            g.feed(1, key(SWITCHER, false), t + HOLD),
            vec![PadEvent::Release]
        );
        // E a desconexão do dono com o seletor aberto cancela.
        let mut g = switcher_gesture();
        g.feed(1, key(SWITCHER, true), t);
        g.tick(t + HOLD);
        assert_eq!(g.device_removed(1), vec![PadEvent::Abort]);
    }

    #[test]
    fn only_the_menu_can_turn_the_mouse_mode_on_not_the_switcher() {
        let t = Instant::now();
        let mut g = switcher_gesture();
        assert!(!g.menu_is_active(), "descanso");
        g.feed(1, key(SETTINGS.trigger, true), t);
        g.tick(t + HOLD);
        assert!(g.menu_is_active(), "menu");
        g.menu_closed();
        g.feed(1, key(SWITCHER, true), t);
        g.tick(t + HOLD);
        assert!(g.is_active() && !g.menu_is_active(), "seletor");
        // Menu ativo liga; seletor ativo com o modo desligado deixa o botão para o jogo.
        assert_eq!(
            toggle_press_action(g.menu_is_active(), false),
            TogglePress::PassThrough
        );
        // Com o modo ligado o botão continua desligando, mesmo no seletor.
        assert_eq!(
            toggle_press_action(g.menu_is_active(), true),
            TogglePress::Toggle
        );
    }

    #[test]
    #[should_panic(expected = "BTN_MODE")]
    fn fixtures_refuse_to_emit_the_guide_button() {
        guard_fixture_event(EV_KEY, BTN_MODE);
    }

    #[test]
    #[should_panic(expected = "BTN_MODE")]
    fn fixtures_refuse_to_declare_the_guide_button() {
        guard_fixture_keys(&[BTN_SOUTH, BTN_MODE]);
    }

    #[test]
    fn fixtures_may_emit_every_other_button_and_axis() {
        guard_fixture_event(EV_KEY, 0x13e); // R3
        guard_fixture_event(EV_KEY, 0x2c0);
        guard_fixture_event(EV_ABS, BTN_MODE); // eixo com o mesmo número não é o botão
        guard_fixture_keys(&[BTN_SOUTH, BTN_EAST, 0x133, 0x13e]);
    }

    #[test]
    fn the_switcher_recorder_takes_guide_but_not_the_reserved_buttons() {
        let trigger = SETTINGS.trigger;
        assert!(switcher_recordable(0x13c, trigger), "Guide");
        assert!(switcher_recordable(0x133, trigger));
        assert!(!switcher_recordable(trigger, trigger));
        assert!(!switcher_recordable(BTN_SOUTH, trigger));
        assert!(!switcher_recordable(BTN_EAST, trigger));
        for dpad in 0x220..=0x223 {
            assert!(!switcher_recordable(dpad, trigger), "{dpad}");
        }
        // O gravador do gatilho do menu continua recusando o Guide.
        assert!(!is_recordable(0x13c));
        // Um `EV_KEY` de Guide passa pelo filtro do gravador do Alt+Tab.
        let ev = sys::Ev {
            kind: EV_KEY,
            code: 0x13c,
            value: 1,
            ..Default::default()
        };
        assert_eq!(
            first_recordable(&[ev], &|c| switcher_recordable(c, trigger)),
            Some(0x13c)
        );
        assert_eq!(first_recordable(&[ev], &is_recordable), None);
    }

    fn switcher_gesture() -> PadGesture {
        let mut g = PadGesture::new(PadSettings {
            switcher: Some(SWITCHER),
            ..SETTINGS
        });
        g.set_switcher_allowed(true);
        g
    }

    #[test]
    fn the_switcher_button_belongs_to_the_game_outside_the_mouse_mode() {
        let t = Instant::now();
        let mut g = switcher_gesture();
        g.set_switcher_allowed(false);
        assert!(g.feed(1, key(SWITCHER, true), t).is_empty());
        assert_eq!(g.deadline(), None, "sem modo mouse, nem começa a contar");
        assert!(g.tick(t + HOLD).is_empty());
        assert!(!g.is_active());
        g.feed(1, key(SWITCHER, false), t + HOLD);
        // O gatilho do menu continua abrindo o menu.
        g.feed(1, key(SETTINGS.trigger, true), t);
        assert_eq!(g.tick(t + HOLD).first(), Some(&PadEvent::Open));
        // Desligar o modo mouse no meio do aperto descarta o Alt+Tab.
        let mut g = switcher_gesture();
        g.feed(1, key(SWITCHER, true), t);
        g.set_switcher_allowed(false);
        assert!(g.tick(t + HOLD).is_empty());
        assert!(!g.is_active());
    }

    #[test]
    fn holding_the_switcher_button_opens_the_switcher_and_a_short_tap_does_not() {
        let t = Instant::now();
        let mut g = switcher_gesture();
        assert!(g.feed(1, key(SWITCHER, true), t).is_empty());
        assert_eq!(g.deadline(), Some(t + HOLD));
        assert!(g.feed(1, key(SWITCHER, false), t + HOLD / 2).is_empty());
        assert_eq!(g.deadline(), None, "toque curto passa ao jogo");
        assert!(g.tick(t + HOLD).is_empty());
        g.feed(1, key(SWITCHER, true), t);
        let out = g.tick(t + HOLD);
        assert_eq!(out.first(), Some(&PadEvent::SwitcherOpen));
        assert!(g.is_active());
        // Soltar o botão, A e B guiam o seletor como no menu.
        assert_eq!(
            g.feed(1, key(SWITCHER, false), t + HOLD),
            vec![PadEvent::Release]
        );
        assert_eq!(
            g.feed(1, key(BTN_SOUTH, true), t + HOLD),
            vec![PadEvent::Confirm]
        );
        assert_eq!(
            g.feed(1, key(BTN_EAST, true), t + HOLD),
            vec![PadEvent::Cancel]
        );
    }

    #[test]
    fn lb_and_rb_turn_the_thumbnail_pages_only_inside_the_switcher() {
        let t = Instant::now();
        let mut g = switcher_gesture();
        g.feed(1, key(SWITCHER, true), t);
        g.tick(t + HOLD);
        assert_eq!(
            g.feed(1, key(BTN_TL, true), t + HOLD),
            vec![PadEvent::Shortcut { code: BTN_TL }]
        );
        assert_eq!(
            g.feed(1, key(BTN_TR, true), t + HOLD),
            vec![PadEvent::Shortcut { code: BTN_TR }]
        );
        // Os outros botões continuam sem atalho no seletor (X fecha a janela, ver abaixo).
        assert!(g.feed(1, key(0x134, true), t + HOLD).is_empty());
    }

    #[test]
    fn x_asks_to_close_the_focused_window_only_inside_the_switcher() {
        let t = Instant::now();
        let mut g = switcher_gesture();
        g.feed(1, key(SWITCHER, true), t);
        g.tick(t + HOLD);
        // X manda o atalho dele ao overlay, que fecha a janela em foco; A e B seguem iguais.
        assert_eq!(
            g.feed(1, key(BTN_NORTH, true), t + HOLD),
            vec![PadEvent::Shortcut { code: BTN_NORTH }]
        );
        assert!(g.feed(1, key(BTN_NORTH, false), t + HOLD).is_empty());
        assert_eq!(
            g.feed(1, key(BTN_SOUTH, true), t + HOLD),
            vec![PadEvent::Confirm]
        );
        assert_eq!(
            g.feed(1, key(BTN_EAST, true), t + HOLD),
            vec![PadEvent::Cancel]
        );
        // Fora do seletor (sem gesto ativo), X não manda nada.
        g.menu_closed();
        assert!(g.feed(1, key(BTN_NORTH, true), t + HOLD).is_empty());
    }

    #[test]
    fn with_x_as_the_switcher_button_y_closes_the_window() {
        const BTN_WEST: u16 = 0x134;
        let t = Instant::now();
        let settings = PadSettings {
            switcher: Some(BTN_NORTH),
            ..SETTINGS
        };
        assert_eq!(settings.close_button(), Some(BTN_WEST));
        let mut g = PadGesture::new(settings);
        g.set_switcher_allowed(true);
        g.feed(1, key(BTN_NORTH, true), t);
        g.tick(t + HOLD);
        // O Y manda o atalho de fechar; o X (o botão do seletor) não vira atalho.
        assert_eq!(
            g.feed(1, key(BTN_WEST, true), t + HOLD),
            vec![PadEvent::Shortcut { code: BTN_WEST }]
        );
        assert!(
            g.feed(1, key(BTN_NORTH, false), t + HOLD)
                .iter()
                .all(|e| *e == PadEvent::Release)
        );
        // Com o padrão, o X fecha e o Y não faz nada no seletor.
        assert_eq!(SETTINGS.close_button(), Some(BTN_NORTH));
        let mut g = switcher_gesture();
        g.feed(1, key(SWITCHER, true), t);
        g.tick(t + HOLD);
        assert!(g.feed(1, key(BTN_WEST, true), t + HOLD).is_empty());
    }

    #[test]
    fn the_menu_trigger_still_opens_the_menu_and_shortcuts_are_off_in_the_switcher() {
        let t = Instant::now();
        let mut g = switcher_gesture();
        g.feed(1, key(SETTINGS.trigger, true), t);
        assert_eq!(g.tick(t + HOLD).first(), Some(&PadEvent::Open));
        // O botão do Alt+Tab nunca é atalho de item.
        assert!(g.feed(1, key(SWITCHER, true), t + HOLD).is_empty());
        g.menu_closed();
        g.feed(1, key(SWITCHER, true), t);
        g.tick(t + HOLD);
        // No seletor, nenhum botão é atalho de item (nem o gatilho do menu, nem Y); X fecha.
        assert!(g.feed(1, key(0x134, true), t + HOLD).is_empty());
        assert!(g.feed(1, key(SETTINGS.trigger, true), t + HOLD).is_empty());
    }

    #[test]
    fn the_menu_toggle_closes_the_menu_without_firing_an_item() {
        let mut g = PadGesture::new(SETTINGS);
        let t = Instant::now();
        assert!(g.feed(1, key(SETTINGS.trigger, true), t).is_empty());
        assert!(g.tick(t + HOLD).contains(&PadEvent::Open));
        assert!(g.is_active());
        assert_eq!(g.close_for_toggle(), vec![PadEvent::Abort]);
        assert!(!g.is_active());
        // Sem menu aberto não há o que fechar.
        assert!(g.close_for_toggle().is_empty());
    }

    #[test]
    fn one_refused_extra_pad_does_not_turn_the_mouse_mode_off() {
        assert!(
            !mouse_capture_failed(0, 0),
            "sem controle não há o que capturar"
        );
        assert!(!mouse_capture_failed(2, 1));
        assert!(!mouse_capture_failed(1, 1));
        assert!(mouse_capture_failed(2, 0));
    }

    fn axis(axis: Axis, value: f32) -> PadInput {
        PadInput::Axis { axis, value }
    }

    /// Máquina com o gatilho segurado e o menu já aberto pelo dispositivo 1.
    fn opened() -> (PadGesture, Instant) {
        let t0 = Instant::now();
        let mut g = PadGesture::new(SETTINGS);
        assert!(g.feed(1, key(BTN_SELECT, true), t0).is_empty());
        let t1 = t0 + HOLD;
        assert_eq!(
            g.tick(t1),
            vec![PadEvent::Open, PadEvent::Right { x: 0.0, y: 0.0 }]
        );
        (g, t1)
    }

    // ------------------------------------------------------------------------- detecção

    #[test]
    fn xbox_map_is_a_gamepad() {
        let key = caps(&[
            0x130, 0x131, 0x133, 0x134, 0x136, 0x137, 0x13a, 0x13b, 0x13c,
        ]);
        let abs = caps(&[0, 1, 2, 3, 4, 5, 0x10, 0x11]);
        assert!(is_gamepad(&key, "0", &abs));
    }

    #[test]
    fn generic_hid_map_is_a_gamepad() {
        // hid-generic: botões da faixa de joystick e BTN_TRIGGER_HAPPY, sem BTN_SOUTH.
        let key = caps(&[0x120, 0x121, 0x122, 0x2c0, 0x2c1]);
        let abs = caps(&[0, 1, 5, 0x10, 0x11]);
        assert!(is_gamepad(&key, "0", &abs));
        // Só o par direito também vale.
        assert!(is_gamepad(&key, "0", &caps(&[3, 4])));
    }

    #[test]
    fn mice_keyboards_and_touchpads_are_refused() {
        // Mouse com botões laterais.
        let mouse = caps(&[0x110, 0x111, 0x112, 0x113, 0x114]);
        assert!(!is_gamepad(&mouse, &caps(&[0, 1, 8]), "0"));
        // Mouse que também anuncia eixos absolutos e um botão da faixa de joystick.
        let odd = caps(&[0x110, 0x120]);
        assert!(!is_gamepad(&odd, &caps(&[0, 1]), &caps(&[0, 1])));
        // Teclado com eixos (alguns expõem ABS para teclas multimídia).
        let kbd = caps(&[30, 31, 32, 0x130]);
        assert!(!is_gamepad(&kbd, "0", &caps(&[0, 1])));
        // Touchpad: BTN_TOUCH e eixos absolutos, sem botão de gamepad.
        let pad = caps(&[0x110, 0x14a, 0x145]);
        assert!(!is_gamepad(&pad, "0", &caps(&[0, 1, 0x35, 0x36])));
        // Botões de gamepad sem nenhum eixo (um controle de mídia).
        assert!(!is_gamepad(&caps(&[0x130]), "0", "0"));
    }

    #[test]
    fn abs_range_centers_signed_and_unsigned_axes() {
        let xbox = AbsRange {
            min: -32768,
            max: 32767,
            flat: 128,
        };
        assert_eq!(xbox.normalize(0), 0.0);
        assert_eq!(xbox.normalize(100), 0.0, "dentro do flat");
        assert!(xbox.normalize(32767) > 0.999);
        assert!(xbox.normalize(-32768) <= -0.999);
        let generic = AbsRange {
            min: 0,
            max: 255,
            flat: 0,
        };
        assert!(generic.normalize(127).abs() < 0.02);
        assert!(generic.normalize(255) > 0.98);
        assert!(generic.normalize(0) < -0.98);
        let hat = AbsRange {
            min: -1,
            max: 1,
            flat: 0,
        };
        assert_eq!(
            [hat.normalize(-1), hat.normalize(0), hat.normalize(1)],
            [-1.0, 0.0, 1.0]
        );
        let broken = AbsRange {
            min: 5,
            max: 5,
            flat: 0,
        };
        assert_eq!(broken.normalize(5), 0.0);
    }

    // --------------------------------------------------------------------------- gesto

    #[test]
    fn short_tap_does_nothing() {
        let t0 = Instant::now();
        let mut g = PadGesture::new(SETTINGS);
        assert!(g.feed(1, key(BTN_SELECT, true), t0).is_empty());
        assert_eq!(g.deadline(), Some(t0 + HOLD));
        // Soltou antes do tempo: nenhum evento, e nada mais pendente.
        assert!(g.feed(1, key(BTN_SELECT, false), t0 + HOLD / 2).is_empty());
        assert_eq!(g.deadline(), None);
        assert!(g.tick(t0 + HOLD * 2).is_empty());
    }

    #[test]
    fn holding_opens_only_after_the_hold_time() {
        let t0 = Instant::now();
        let mut g = PadGesture::new(SETTINGS);
        g.feed(1, key(BTN_SELECT, true), t0);
        assert!(g.tick(t0 + HOLD - Duration::from_millis(1)).is_empty());
        assert_eq!(
            g.tick(t0 + HOLD),
            vec![PadEvent::Open, PadEvent::Right { x: 0.0, y: 0.0 }]
        );
        assert!(g.is_active());
    }

    #[test]
    fn other_buttons_never_open() {
        let t0 = Instant::now();
        let mut g = PadGesture::new(SETTINGS);
        for code in [BTN_SOUTH, BTN_EAST, 0x136, 0x13c] {
            assert!(g.feed(1, key(code, true), t0).is_empty());
        }
        assert_eq!(g.deadline(), None);
    }

    #[test]
    fn release_after_open_activates() {
        let (mut g, t) = opened();
        assert_eq!(
            g.feed(1, key(BTN_SELECT, false), t),
            vec![PadEvent::Release]
        );
        // O menu ainda decide o que fazer: a máquina só volta ao início quando ele fecha.
        assert!(g.is_active());
        g.menu_closed();
        assert!(!g.is_active());
        assert_eq!(g.deadline(), None);
    }

    #[test]
    fn deadzone_hides_small_movements_and_direction_follows_the_stick() {
        let (mut g, t) = opened();
        // Dentro da zona morta: nada (o centro já era (0, 0)).
        assert!(g.feed(1, axis(Axis::LeftX, 0.2), t).is_empty());
        assert!(g.feed(1, axis(Axis::LeftY, 0.2), t).is_empty());
        // Para a direita, empurrando bastante.
        let out = g.feed(1, axis(Axis::LeftX, 0.9), t);
        let [PadEvent::Aim { x, y, source }] = out.as_slice() else {
            panic!("esperava um Aim, veio {out:?}");
        };
        assert!(*x > 0.8 && *y > 0.0, "x={x} y={y}");
        assert_eq!(*source, AimSource::Left);
        // De volta ao centro: um Aim (0, 0) avisa o menu.
        g.feed(1, axis(Axis::LeftY, 0.0), t);
        let out = g.feed(1, axis(Axis::LeftX, 0.0), t);
        assert_eq!(
            out,
            vec![PadEvent::Aim {
                x: 0.0,
                y: 0.0,
                source: AimSource::Left
            }]
        );
    }

    #[test]
    fn tiny_jitter_is_not_reported() {
        let (mut g, t) = opened();
        g.feed(1, axis(Axis::LeftX, 0.8), t);
        assert!(g.feed(1, axis(Axis::LeftX, 0.81), t).is_empty());
        assert!(!g.feed(1, axis(Axis::LeftX, 0.9), t).is_empty());
    }

    #[test]
    fn the_stick_that_moves_the_most_wins() {
        let (mut g, t) = opened();
        g.feed(1, axis(Axis::LeftX, 0.5), t);
        let out = g.feed(1, axis(Axis::RightY, -0.95), t);
        let aims = aims(&out);
        let [(x, y, source)] = aims.as_slice() else {
            panic!("esperava um Aim, veio {out:?}");
        };
        assert!(*y < -0.9 && x.abs() < 0.01, "x={x} y={y}");
        assert_eq!(*source, AimSource::Right);
    }

    #[test]
    fn dpad_points_with_fixed_magnitude() {
        let (mut g, t) = opened();
        let out = g.feed(1, axis(Axis::HatY, -1.0), t);
        assert_eq!(out.len(), 1);
        let PadEvent::Aim { x, y, source } = out[0] else {
            panic!("esperava um Aim");
        };
        assert_eq!(x, 0.0);
        assert_eq!(source, AimSource::Dpad);
        assert!(
            y < 0.0 && y.abs() < 1.0,
            "o D-pad nunca vai até o fim do curso"
        );
        // Diagonal: módulo igual ao dos eixos retos.
        g.feed(1, axis(Axis::HatX, 1.0), t);
        let (x, y) = g.last_aim;
        assert!((x.hypot(y) - HAT_MAGNITUDE).abs() < 1e-5);
        assert!(x > 0.0 && y < 0.0);
    }

    #[test]
    fn stick_already_pushed_at_open_aims_immediately() {
        let t0 = Instant::now();
        let mut g = PadGesture::new(SETTINGS);
        g.feed(1, axis(Axis::LeftY, 1.0), t0);
        g.feed(1, key(BTN_SELECT, true), t0);
        let out = g.tick(t0 + HOLD);
        assert_eq!(out[0], PadEvent::Open);
        assert!(matches!(out[1], PadEvent::Aim { y, .. } if y > 0.9));
    }

    #[test]
    fn confirm_and_cancel_only_while_open() {
        let t0 = Instant::now();
        let mut g = PadGesture::new(SETTINGS);
        // Fechado: A e B passam para o jogo e a máquina não faz nada.
        assert!(g.feed(1, key(BTN_SOUTH, true), t0).is_empty());
        assert!(g.feed(1, key(BTN_EAST, true), t0).is_empty());
        let (mut g, t) = opened();
        assert_eq!(g.feed(1, key(BTN_SOUTH, true), t), vec![PadEvent::Confirm]);
        assert_eq!(g.feed(1, key(BTN_EAST, true), t), vec![PadEvent::Cancel]);
        // Soltar A/B não faz nada.
        assert!(g.feed(1, key(BTN_SOUTH, false), t).is_empty());
    }

    #[test]
    fn keys_keep_working_after_the_trigger_is_released() {
        let (mut g, t) = opened();
        g.feed(1, key(BTN_SELECT, false), t);
        assert_eq!(g.feed(1, key(BTN_SOUTH, true), t), vec![PadEvent::Confirm]);
        // O gatilho solto de novo não duplica o Release.
        assert!(g.feed(1, key(BTN_SELECT, false), t).is_empty());
    }

    #[test]
    fn closing_with_the_trigger_held_needs_a_new_press() {
        let (mut g, t) = opened();
        assert_eq!(g.feed(1, key(BTN_SOUTH, true), t), vec![PadEvent::Confirm]);
        g.menu_closed();
        // Soltar o gatilho depois do menu fechado não faz nada; um aperto novo recomeça.
        assert!(g.feed(1, key(BTN_SELECT, false), t).is_empty());
        assert_eq!(g.deadline(), None);
        g.feed(1, key(BTN_SELECT, true), t);
        assert_eq!(g.deadline(), Some(t + HOLD));
    }

    #[test]
    fn the_first_device_owns_the_gesture() {
        let t0 = Instant::now();
        let mut g = PadGesture::new(SETTINGS);
        // O físico aperta; o virtual do Steam espelha logo depois.
        g.feed(1, key(BTN_SELECT, true), t0);
        g.feed(2, key(BTN_SELECT, true), t0);
        assert_eq!(
            g.tick(t0 + HOLD),
            vec![PadEvent::Open, PadEvent::Right { x: 0.0, y: 0.0 }]
        );
        // O espelho não aponta, não confirma e não solta pelo dono.
        assert!(g.feed(2, axis(Axis::LeftX, 1.0), t0).is_empty());
        assert!(g.feed(2, key(BTN_SOUTH, true), t0).is_empty());
        assert!(g.feed(2, key(BTN_SELECT, false), t0).is_empty());
        assert!(g.is_active());
        // O dono continua mandando.
        assert_eq!(
            g.feed(1, key(BTN_SELECT, false), t0),
            vec![PadEvent::Release]
        );
    }

    #[test]
    fn unplugging_the_owner_cancels() {
        let (mut g, _) = opened();
        assert!(g.device_removed(2).is_empty());
        assert!(g.is_active());
        assert_eq!(g.device_removed(1), vec![PadEvent::Abort]);
        assert!(!g.is_active());
        // Em espera (ainda sem menu), só esquece.
        let t0 = Instant::now();
        let mut g = PadGesture::new(SETTINGS);
        g.feed(1, key(BTN_SELECT, true), t0);
        assert!(g.device_removed(1).is_empty());
        assert_eq!(g.deadline(), None);
    }

    #[test]
    fn a_menu_that_never_closes_is_cancelled_by_the_safety_deadline() {
        let (mut g, t) = opened();
        assert_eq!(g.deadline(), Some(t + MAX_OPEN));
        assert!(g.tick(t + MAX_OPEN - Duration::from_secs(1)).is_empty());
        assert_eq!(g.tick(t + MAX_OPEN), vec![PadEvent::Abort]);
        assert!(!g.is_active());
    }

    #[test]
    fn bitmaps_from_the_fd_follow_the_same_rule_as_sysfs() {
        // Mesmo mapa nos dois formatos: o do ioctl (bytes, little-endian) e o do sysfs (texto).
        let bits = [0x120u16, 0x2c0, 0x130];
        let mut bytes = [0u8; 96];
        for &b in &bits {
            bytes[usize::from(b) / 8] |= 1 << (b % 8);
        }
        assert_eq!(words_from_bytes(&bytes)[..6], parse_caps(&caps(&bits))[..6]);
        let to_bytes = |b: &[u16]| {
            let mut v = [0u8; 96];
            for &x in b {
                v[usize::from(x) / 8] |= 1 << (x % 8);
            }
            v
        };
        let pad = to_bytes(&[0x130, 0x131]);
        let axes = to_bytes(&[0, 1]);
        assert!(is_gamepad_bits(&pad, &[0; 8], &axes));
        // Nó reaproveitado por um mouse gamer com botão extra: REL_X/REL_Y recusam.
        let rel = to_bytes(&[0, 1]);
        assert!(!is_gamepad_bits(&to_bytes(&[0x2c0]), &rel, &axes));
        // Teclado com botão de gamepad: tecla de digitação recusa.
        assert!(!is_gamepad_bits(&to_bytes(&[30, 0x130]), &[0; 8], &axes));
    }

    #[test]
    fn recording_ignores_reserved_buttons() {
        assert!(!is_recordable(BTN_SOUTH));
        assert!(!is_recordable(BTN_EAST));
        assert!(!is_recordable(0x13c), "Guide é do Steam");
        assert!(is_recordable(BTN_SELECT));
        assert!(is_recordable(0x13b));
        let ev = |code, value| sys::Ev {
            kind: EV_KEY,
            code,
            value,
            ..sys::Ev::default()
        };
        let evs = [
            ev(BTN_SOUTH, 1),
            ev(0x13c, 1),
            ev(0x136, 0),
            ev(0x13b, 1),
            ev(BTN_SELECT, 1),
        ];
        assert_eq!(first_recordable(&evs, &is_recordable), Some(0x13b));
        assert_eq!(first_recordable(&evs[..3], &is_recordable), None);
        // Atalho de item: só os permitidos; Select (o gatilho) fica de fora, Start vale.
        let shortcut = |code| shortcut_recordable(code, BTN_SELECT);
        assert_eq!(first_recordable(&evs, &shortcut), Some(0x13b));
        assert_eq!(first_recordable(&evs[4..], &shortcut), None);
        // Start como gatilho: não pode ser gravado como atalho.
        let start_is_trigger = |code| shortcut_recordable(code, 0x13b);
        assert_eq!(first_recordable(&evs, &start_is_trigger), None);
        assert!(!start_is_trigger(0x13b) && start_is_trigger(0x133));
    }

    #[test]
    fn the_isolated_test_only_accepts_its_own_virtual_pad() {
        let mine = "ToolBox Test Pad (virtual) 4242";
        assert!(
            name_allowed(None, "Xbox Wireless Controller"),
            "sem filtro, um controle comum é elegível"
        );
        assert!(
            !name_allowed(None, mine),
            "o daemon da sessão ignora a fixture"
        );
        assert!(name_allowed(Some(mine), mine));
        assert!(!name_allowed(Some(mine), "Xbox Wireless Controller"));
        assert!(!name_allowed(Some(mine), "ToolBox Test Pad (virtual)"));
        assert!(!name_allowed(Some(mine), ""));
    }

    #[test]
    fn a_custom_trigger_replaces_the_default() {
        let t0 = Instant::now();
        let mut g = PadGesture::new(PadSettings {
            trigger: 0x2c0,
            ..SETTINGS
        });
        g.feed(1, key(BTN_SELECT, true), t0);
        assert_eq!(g.deadline(), None, "o padrão não vale mais");
        g.feed(1, key(0x2c0, true), t0);
        assert_eq!(
            g.tick(t0 + HOLD),
            vec![PadEvent::Open, PadEvent::Right { x: 0.0, y: 0.0 }]
        );
    }

    // ------------------------------------------------------------- leva 5: gesto novo

    fn aims(events: &[PadEvent]) -> Vec<(f32, f32, AimSource)> {
        events
            .iter()
            .filter_map(|e| match *e {
                PadEvent::Aim { x, y, source } => Some((x, y, source)),
                _ => None,
            })
            .collect()
    }

    fn rights(events: &[PadEvent]) -> Vec<(f32, f32)> {
        events
            .iter()
            .filter_map(|e| match *e {
                PadEvent::Right { x, y } => Some((x, y)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn aim_carries_its_source() {
        let (mut g, t) = opened();
        let out = g.feed(1, axis(Axis::LeftX, 0.9), t);
        assert!(matches!(
            out[..],
            [PadEvent::Aim {
                source: AimSource::Left,
                ..
            }]
        ));
        g.feed(1, axis(Axis::LeftX, 0.0), t);
        let out = g.feed(1, axis(Axis::HatX, 1.0), t);
        assert!(matches!(
            out[..],
            [PadEvent::Aim {
                source: AimSource::Dpad,
                ..
            }]
        ));
    }

    #[test]
    fn opening_always_reports_the_right_stick_even_when_centered() {
        let t0 = Instant::now();
        let mut g = PadGesture::new(SETTINGS);
        g.feed(1, key(BTN_SELECT, true), t0);
        let out = g.tick(t0 + HOLD);
        assert_eq!(
            out,
            vec![PadEvent::Open, PadEvent::Right { x: 0.0, y: 0.0 }]
        );
        // Empurrado ao abrir: o `Right` já traz a direção.
        let mut g = PadGesture::new(SETTINGS);
        g.feed(1, axis(Axis::RightY, -1.0), t0);
        g.feed(1, key(BTN_SELECT, true), t0);
        let out = g.tick(t0 + HOLD);
        assert_eq!(rights(&out).len(), 1);
        assert!(rights(&out)[0].1 < -0.9);
    }

    #[test]
    fn right_events_use_their_own_dead_zone_whoever_wins_the_aim() {
        let (mut g, t) = opened();
        g.feed(1, axis(Axis::RightY, -0.9), t);
        // O esquerdo passa a ganhar a mira, mas o direito segue empurrado.
        let out = g.feed(1, axis(Axis::LeftX, 1.0), t);
        assert_eq!(aims(&out)[0].2, AimSource::Left);
        // Recentrar o direito é avisado mesmo com o esquerdo ainda apontando.
        let out = g.feed(1, axis(Axis::RightY, 0.0), t);
        assert_eq!(rights(&out), vec![(0.0, 0.0)]);
        // O D-pad apertado também não esconde o direito.
        g.feed(1, axis(Axis::HatX, 1.0), t);
        let out = g.feed(1, axis(Axis::RightX, 0.95), t);
        assert_eq!(rights(&out).len(), 1);
        assert!(rights(&out)[0].0 > 0.9);
    }

    #[test]
    fn releasing_the_trigger_always_reports_release_and_the_overlay_decides() {
        for pad_axis in [Axis::LeftY, Axis::HatY, Axis::RightY] {
            let (mut g, t) = opened();
            g.feed(1, axis(pad_axis, -0.9), t);
            assert_eq!(
                g.feed(1, key(BTN_SELECT, false), t),
                vec![PadEvent::Release],
                "{pad_axis:?}"
            );
            assert!(g.is_active());
            assert_eq!(g.feed(1, key(BTN_SOUTH, true), t), vec![PadEvent::Confirm]);
        }
        let (mut g, t) = opened();
        assert_eq!(
            g.feed(1, key(BTN_SELECT, false), t),
            vec![PadEvent::Release]
        );
    }

    #[test]
    fn shortcut_buttons_work_only_while_open_and_only_the_allowed_ones() {
        let t0 = Instant::now();
        let mut g = PadGesture::new(SETTINGS);
        assert!(
            g.feed(1, key(0x133, true), t0).is_empty(),
            "fechado: passa ao jogo"
        );
        let (mut g, t) = opened();
        for code in [
            0x133, 0x134, 0x136, 0x137, 0x138, 0x139, 0x13b, 0x13d, 0x13e,
        ] {
            assert_eq!(
                g.feed(1, key(code, true), t),
                vec![PadEvent::Shortcut { code }],
                "{code:#x}"
            );
            assert!(
                g.feed(1, key(code, false), t).is_empty(),
                "soltar não faz nada"
            );
        }
        for code in [BTN_MODE, BTN_SELECT, 0x220, 0x221] {
            assert!(
                g.feed(1, key(code, true), t)
                    .iter()
                    .all(|e| !matches!(e, PadEvent::Shortcut { .. })),
                "{code:#x}"
            );
        }
        g.feed(1, key(BTN_SELECT, false), t);
        assert_eq!(
            g.feed(1, key(0x133, true), t),
            vec![PadEvent::Shortcut { code: 0x133 }]
        );
        assert!(g.feed(2, key(0x134, true), t).is_empty());
    }

    #[test]
    fn analog_triggers_count_as_buttons_past_half_travel_once_per_press() {
        let (mut g, t) = opened();
        assert!(g.feed(1, axis(Axis::TriggerL, -1.0), t).is_empty());
        assert!(
            g.feed(1, axis(Axis::TriggerL, -0.4), t).is_empty(),
            "menos da metade"
        );
        assert_eq!(
            g.feed(1, axis(Axis::TriggerL, 0.2), t),
            vec![PadEvent::Shortcut { code: BTN_TL2 }]
        );
        assert!(g.feed(1, axis(Axis::TriggerL, 0.9), t).is_empty());
        assert!(g.feed(1, axis(Axis::TriggerL, -0.1), t).is_empty());
        assert!(g.feed(1, axis(Axis::TriggerL, 0.3), t).is_empty());
        g.feed(1, axis(Axis::TriggerL, -1.0), t);
        assert_eq!(
            g.feed(1, axis(Axis::TriggerR, 1.0), t),
            vec![PadEvent::Shortcut { code: BTN_TR2 }]
        );
        assert_eq!(
            g.feed(1, axis(Axis::TriggerL, 1.0), t),
            vec![PadEvent::Shortcut { code: BTN_TL2 }]
        );
    }

    #[test]
    fn a_press_that_reports_digital_and_analog_fires_one_shortcut() {
        for digital_first in [true, false] {
            let (mut g, t) = opened();
            let mut out = Vec::new();
            if digital_first {
                out.extend(g.feed(1, key(BTN_TL2, true), t));
                out.extend(g.feed(1, axis(Axis::TriggerL, 1.0), t));
            } else {
                out.extend(g.feed(1, axis(Axis::TriggerL, 1.0), t));
                out.extend(g.feed(1, key(BTN_TL2, true), t));
            }
            assert_eq!(
                out,
                vec![PadEvent::Shortcut { code: BTN_TL2 }],
                "{digital_first}"
            );
            // Soltar (os dois) e apertar de novo vale outra vez.
            g.feed(1, key(BTN_TL2, false), t);
            g.feed(1, axis(Axis::TriggerL, -1.0), t);
            assert_eq!(
                g.feed(1, key(BTN_TL2, true), t),
                vec![PadEvent::Shortcut { code: BTN_TL2 }]
            );
        }
    }

    #[test]
    fn a_trigger_held_before_opening_does_not_fire_a_shortcut() {
        let t0 = Instant::now();
        let mut g = PadGesture::new(SETTINGS);
        g.feed(1, axis(Axis::TriggerR, 1.0), t0);
        g.feed(1, key(BTN_SELECT, true), t0);
        assert_eq!(g.tick(t0 + HOLD)[0], PadEvent::Open);
        assert!(g.feed(1, axis(Axis::TriggerR, 1.0), t0 + HOLD).is_empty());
        assert!(g.feed(1, key(BTN_TR2, true), t0 + HOLD).is_empty());
    }

    #[test]
    fn the_configured_trigger_is_never_a_shortcut() {
        let t0 = Instant::now();
        let mut g = PadGesture::new(PadSettings {
            trigger: 0x13b,
            ..SETTINGS
        });
        g.feed(1, key(0x13b, true), t0);
        g.tick(t0 + HOLD);
        assert!(g.feed(1, key(0x13b, true), t0).is_empty());
        assert_eq!(
            g.feed(1, key(0x133, true), t0),
            vec![PadEvent::Shortcut { code: 0x133 }]
        );
    }

    #[test]
    fn dpad_buttons_aim_like_the_hat_and_never_become_shortcuts() {
        let (mut g, t) = opened();
        let up = 0x220;
        let out = g.feed(1, key(up, true), t);
        assert_eq!(aims(&out).len(), 1);
        let (x, y, source) = aims(&out)[0];
        assert!(x == 0.0 && y < 0.0 && source == AimSource::Dpad, "{out:?}");
        assert!(!out.iter().any(|e| matches!(e, PadEvent::Shortcut { .. })));
        // Diagonal e soltura.
        let out = g.feed(1, key(0x223, true), t);
        let (x, y, _) = aims(&out)[0];
        assert!(x > 0.0 && y < 0.0);
        g.feed(1, key(up, false), t);
        let out = g.feed(1, key(0x223, false), t);
        assert_eq!(aims(&out), vec![(0.0, 0.0, AimSource::Dpad)]);
        // Com o menu fechado, o D-pad só atualiza o estado: ao abrir, já está apontando.
        let t0 = Instant::now();
        let mut g = PadGesture::new(SETTINGS);
        g.feed(1, key(0x222, true), t0);
        g.feed(1, key(BTN_SELECT, true), t0);
        let out = g.tick(t0 + HOLD);
        assert!(aims(&out)[0].0 < 0.0);
        // Soltar o gatilho com o D-pad apontado vale como qualquer outro destaque.
        assert_eq!(
            g.feed(1, key(BTN_SELECT, false), t0 + HOLD),
            vec![PadEvent::Release]
        );
    }
}
