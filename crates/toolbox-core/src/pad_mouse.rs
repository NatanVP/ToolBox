//! Tradução portável de controle em movimento, cliques e ações.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::dictation::DEFAULT_MODE_ID;
use crate::{Action, DictationMode};

pub const BTN_SOUTH: u16 = 0x130;
pub const BTN_EAST: u16 = 0x131;
pub const BTN_TL2: u16 = 0x138;
pub const BTN_TR2: u16 = 0x139;
pub const TRIGGER_DOWN: f32 = 0.0;
pub const TRIGGER_UP: f32 = -0.3;
const DPAD_UP: u16 = 0x220;
const DPAD_DOWN: u16 = 0x221;
const DPAD_LEFT: u16 = 0x222;
const DPAD_RIGHT: u16 = 0x223;

const STEP: Duration = Duration::from_millis(8);
const SCROLL_UNITS_PER_SECOND: f64 = 12.0 * 120.0;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum PadMouseBinding {
    Key { combo: String },
    Action { action: Action },
    Nothing,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PadMouseConfig {
    pub toggle: Option<u16>,
    pub pointer_speed: u32,
    pub scroll_speed: f32,
    pub auto: bool,
    /// Substituições por botão. Use `Nothing` para apagar uma ação padrão.
    #[serde(with = "button_map", skip_serializing_if = "BTreeMap::is_empty")]
    pub buttons: BTreeMap<u16, PadMouseBinding>,
}

impl Default for PadMouseConfig {
    fn default() -> Self {
        Self {
            toggle: None,
            pointer_speed: 1200,
            scroll_speed: 1.0,
            auto: true,
            buttons: BTreeMap::new(),
        }
    }
}

mod button_map {
    use super::*;
    use serde::{Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(
        buttons: &BTreeMap<u16, PadMouseBinding>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        buttons
            .iter()
            .map(|(code, binding)| (code.to_string(), binding))
            .collect::<BTreeMap<_, _>>()
            .serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<BTreeMap<u16, PadMouseBinding>, D::Error> {
        let mut buttons = BTreeMap::new();
        for (key, binding) in BTreeMap::<String, PadMouseBinding>::deserialize(deserializer)? {
            let code: u16 = key.parse().map_err(D::Error::custom)?;
            if buttons.insert(code, binding).is_some() {
                return Err(D::Error::custom(format!("botão {code} duplicado")));
            }
        }
        Ok(buttons)
    }
}

impl PadMouseConfig {
    pub fn default_bindings() -> BTreeMap<u16, PadMouseBinding> {
        let key = |combo: &str| PadMouseBinding::Key {
            combo: combo.into(),
        };
        let dictate = |mode| PadMouseBinding::Action {
            action: Action::Dictation { mode },
        };
        // DEFAULT_MODE_ID é um id constante e válido.
        let natural = DictationMode::parse(DEFAULT_MODE_ID).unwrap_or(DictationMode::Plain);
        [
            (BTN_SOUTH, key("enter")),
            (BTN_EAST, key("esc")),
            (DPAD_UP, key("up")),
            (DPAD_DOWN, key("down")),
            (DPAD_LEFT, key("left")),
            (DPAD_RIGHT, key("right")),
            (0x133, dictate(DictationMode::Plain)),
            (0x134, dictate(natural)),
        ]
        .into()
    }

    pub fn bindings(&self) -> BTreeMap<u16, PadMouseBinding> {
        let mut bindings = Self::default_bindings();
        bindings.extend(self.buttons.clone());
        if let Some(code) = self.toggle {
            bindings.remove(&code);
        }
        bindings
    }

    pub(crate) fn validate(&self, trigger: u16, errors: &mut Vec<String>) {
        if self.toggle.is_some_and(|code| {
            matches!(code, BTN_SOUTH | BTN_EAST | BTN_TL2 | BTN_TR2) || code == trigger
        }) {
            errors.push("gamepad.mouse.toggle: botão reservado ao menu ou aos cliques".into());
        }
        if !(200..=4000).contains(&self.pointer_speed) {
            errors.push("gamepad.mouse.pointer_speed fora de 200..=4000".into());
        }
        if !(0.25..=4.0).contains(&self.scroll_speed) {
            errors.push("gamepad.mouse.scroll_speed fora de 0,25..=4".into());
        }
        for (&code, binding) in &self.buttons {
            if code == trigger {
                errors.push(format!(
                    "gamepad.mouse.buttons.{code}: é o gatilho do menu (`gamepad.trigger`) e nunca chega ao modo mouse"
                ));
                continue;
            }
            if Some(code) == self.toggle || matches!(code, BTN_TL2 | BTN_TR2) {
                errors.push(format!("gamepad.mouse.buttons.{code}: botão reservado"));
                continue;
            }
            let result = match binding {
                PadMouseBinding::Key { combo } if combo.trim().is_empty() => {
                    Err("combinação de teclas vazia".into())
                }
                PadMouseBinding::Action { action } => action.validate(),
                _ => Ok(()),
            };
            if let Err(error) = result {
                errors.push(format!("gamepad.mouse.buttons.{code}: {error}"));
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
}

#[derive(Debug, Clone, PartialEq)]
pub enum MouseOut {
    Move {
        dx: i32,
        dy: i32,
    },
    /// Unidades de alta resolução: 120 por passo nas duas direções.
    Scroll {
        v: i32,
        h: i32,
    },
    Button {
        button: MouseButton,
        down: bool,
    },
    Key {
        combo: String,
        down: bool,
    },
    Action(Action),
    Toggle,
}

#[derive(Debug)]
pub struct PadMouse {
    bindings: BTreeMap<u16, PadMouseBinding>,
    toggle: Option<u16>,
    deadzone: f64,
    speeds: [f64; 2],
    sticks: [[f64; 2]; 2],
    velocity: [[f64; 2]; 2],
    fraction: [[f64; 2]; 2],
    last: Option<Instant>,
    axes: [f32; 8],
    digital: BTreeSet<u16>,
    held: BTreeSet<u16>,
    analog_triggers: [bool; 2],
    /// Gatilho analógico que estava apertado quando `release_all` o soltou: não clica de novo
    /// até passar do ponto de soltar (o eixo continua mandando valores).
    suppressed: [bool; 2],
    toggle_down: bool,
}

impl PadMouse {
    pub fn new(config: PadMouseConfig, deadzone: f32) -> Self {
        Self {
            bindings: config.bindings(),
            toggle: config.toggle,
            deadzone: f64::from(deadzone),
            speeds: [
                f64::from(config.pointer_speed),
                f64::from(config.scroll_speed) * SCROLL_UNITS_PER_SECOND,
            ],
            sticks: [[0.0; 2]; 2],
            velocity: [[0.0; 2]; 2],
            fraction: [[0.0; 2]; 2],
            last: None,
            axes: [0.0; 8],
            digital: BTreeSet::new(),
            held: BTreeSet::new(),
            analog_triggers: [false; 2],
            suppressed: [false; 2],
            toggle_down: false,
        }
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.last.map(|last| last + STEP)
    }

    pub fn tick(&mut self, now: Instant) -> Vec<MouseOut> {
        let Some(last) = self.last.filter(|&last| now >= last + STEP) else {
            return Vec::new();
        };
        // Limita o deslocamento após uma suspensão ou um atraso grande do escalonador.
        let seconds = (now - last).min(STEP * 4).as_secs_f64();
        self.last = Some(now);
        let [[dx, dy], [h, v]] = std::array::from_fn(|stick| {
            std::array::from_fn(|axis| {
                let distance = self.velocity[stick][axis] * seconds + self.fraction[stick][axis];
                let whole = distance as i32;
                self.fraction[stick][axis] = distance - f64::from(whole);
                whole
            })
        });
        let mut out = Vec::new();
        if dx != 0 || dy != 0 {
            out.push(MouseOut::Move { dx, dy });
        }
        if v != 0 || h != 0 {
            out.push(MouseOut::Scroll { v: -v, h });
        }
        out
    }

    pub fn feed(&mut self, input: PadInput, now: Instant) -> Vec<MouseOut> {
        match input {
            PadInput::Key { code, down } => {
                if Some(code) == self.toggle {
                    let was = std::mem::replace(&mut self.toggle_down, down);
                    return if down && !was {
                        vec![MouseOut::Toggle]
                    } else {
                        Vec::new()
                    };
                }
                if down {
                    self.digital.insert(code);
                } else {
                    self.digital.remove(&code);
                }
                self.update_button(code).into_iter().collect()
            }
            PadInput::Axis { axis, value } => {
                self.axes[axis.slot()] = value;
                match axis {
                    Axis::LeftX | Axis::LeftY | Axis::RightX | Axis::RightY => {
                        let (stick, component) = match axis {
                            Axis::LeftX => (0, 0),
                            Axis::LeftY => (0, 1),
                            Axis::RightX => (1, 0),
                            _ => (1, 1),
                        };
                        self.move_stick(stick, component, f64::from(value), now);
                        Vec::new()
                    }
                    Axis::HatX => self.update_hat([DPAD_LEFT, DPAD_RIGHT]),
                    Axis::HatY => self.update_hat([DPAD_UP, DPAD_DOWN]),
                    Axis::TriggerL | Axis::TriggerR => {
                        let i = usize::from(axis == Axis::TriggerR);
                        if self.suppressed[i] {
                            if value < TRIGGER_UP {
                                self.suppressed[i] = false;
                            }
                            return Vec::new();
                        }
                        self.analog_triggers[i] = if self.analog_triggers[i] {
                            value >= TRIGGER_UP
                        } else {
                            value > TRIGGER_DOWN
                        };
                        self.update_button([BTN_TL2, BTN_TR2][i])
                            .into_iter()
                            .collect()
                    }
                }
            }
        }
    }

    fn move_stick(&mut self, stick: usize, component: usize, value: f64, now: Instant) {
        self.sticks[stick][component] = value;
        let [x, y] = self.sticks[stick];
        let magnitude = x.hypot(y);
        self.velocity[stick] = if magnitude > self.deadzone {
            let travel = (magnitude.min(1.0) - self.deadzone) / (1.0 - self.deadzone);
            let speed = self.speeds[stick] * travel.powi(2) / magnitude;
            [x * speed, y * speed]
        } else {
            self.fraction[stick] = [0.0; 2];
            [0.0; 2]
        };
        if self.velocity == [[0.0; 2]; 2] {
            self.last = None;
        } else {
            self.last.get_or_insert(now);
        }
    }

    fn update_hat(&mut self, pair: [u16; 2]) -> Vec<MouseOut> {
        let mut out: Vec<_> = pair
            .into_iter()
            .filter_map(|code| self.update_button(code))
            .collect();
        // Numa inversão direta o kernel não passa pelo centro. Solta a seta antiga primeiro.
        out.sort_by_key(|event| !matches!(event, MouseOut::Key { down: false, .. }));
        out
    }

    fn update_button(&mut self, code: u16) -> Option<MouseOut> {
        let analog = match code {
            BTN_TL2 => self.analog_triggers[0],
            BTN_TR2 => self.analog_triggers[1],
            DPAD_UP => self.axes[Axis::HatY.slot()] < -0.5,
            DPAD_DOWN => self.axes[Axis::HatY.slot()] > 0.5,
            DPAD_LEFT => self.axes[Axis::HatX.slot()] < -0.5,
            DPAD_RIGHT => self.axes[Axis::HatX.slot()] > 0.5,
            _ => false,
        };
        let down = analog || self.digital.contains(&code);
        let changed = if down {
            self.held.insert(code)
        } else {
            self.held.remove(&code)
        };
        if !changed {
            return None;
        }
        self.button_out(code, down)
    }

    fn button_out(&self, code: u16, down: bool) -> Option<MouseOut> {
        match code {
            BTN_TR2 => Some(MouseOut::Button {
                button: MouseButton::Left,
                down,
            }),
            BTN_TL2 => Some(MouseOut::Button {
                button: MouseButton::Right,
                down,
            }),
            _ => match self.bindings.get(&code)? {
                PadMouseBinding::Key { combo } => Some(MouseOut::Key {
                    combo: combo.clone(),
                    down,
                }),
                PadMouseBinding::Action { action } if down => {
                    Some(MouseOut::Action(action.clone()))
                }
                _ => None,
            },
        }
    }

    /// Solta a saída e zera eixos/repetições. O botão de alternar precisa de um novo aperto.
    pub fn release_all(&mut self) -> Vec<MouseOut> {
        self.last = None;
        self.axes = [0.0; 8];
        self.sticks = [[0.0; 2]; 2];
        self.velocity = [[0.0; 2]; 2];
        self.fraction = [[0.0; 2]; 2];
        for (flag, down) in self.suppressed.iter_mut().zip(self.analog_triggers) {
            *flag |= down;
        }
        self.analog_triggers = [false; 2];
        self.digital.clear();
        std::mem::take(&mut self.held)
            .into_iter()
            .filter_map(|code| self.button_out(code, false))
            .collect()
    }
}

/// Eixos do controle reconhecidos pelo ToolBox.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    LeftX,
    LeftY,
    RightX,
    RightY,
    HatX,
    HatY,
    /// Gatilho analógico esquerdo (LT): vira o botão `BTN_TL2` além da metade do curso.
    TriggerL,
    /// Gatilho analógico direito (RT): vira `BTN_TR2`.
    TriggerR,
}

impl Axis {
    /// Código `ABS_*` → eixo (os demais não servem).
    pub fn from_code(code: u16) -> Option<Axis> {
        match code {
            0x00 => Some(Axis::LeftX),
            0x01 => Some(Axis::LeftY),
            0x03 => Some(Axis::RightX),
            0x04 => Some(Axis::RightY),
            0x10 => Some(Axis::HatX),
            0x11 => Some(Axis::HatY),
            0x02 => Some(Axis::TriggerL),
            0x05 => Some(Axis::TriggerR),
            _ => None,
        }
    }

    pub fn slot(self) -> usize {
        self as usize
    }
}

/// O que um dispositivo informou.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PadInput {
    /// Botão apertado (`down`) ou solto. A repetição automática (`value == 2`) nunca chega.
    Key { code: u16, down: bool },
    /// Eixo já normalizado para `-1.0..=1.0` ([`AbsRange::normalize`]).
    Axis { axis: Axis, value: f32 },
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: u16, down: bool) -> PadInput {
        PadInput::Key { code, down }
    }

    fn axis(axis: Axis, value: f32) -> PadInput {
        PadInput::Axis { axis, value }
    }

    fn new() -> PadMouse {
        PadMouse::new(PadMouseConfig::default(), 0.35)
    }

    #[test]
    fn only_deflected_sticks_schedule_time_and_slow_motion_accumulates() {
        let now = Instant::now();
        let mut pad = new();
        pad.feed(axis(Axis::LeftX, 0.2), now);
        assert_eq!(pad.deadline(), None);
        pad.feed(axis(Axis::LeftX, 0.50), now);
        let mut moved = 0;
        for step in 1..=10 {
            let at = now + STEP * step;
            assert_eq!(pad.deadline(), Some(at));
            for event in pad.tick(at) {
                let MouseOut::Move { dx, dy: 0 } = event else {
                    panic!("movimento horizontal esperado")
                };
                moved += dx;
            }
        }
        assert_eq!(moved, 5);
        pad.feed(axis(Axis::LeftX, 0.0), now + STEP * 10);
        assert_eq!(pad.deadline(), None);
        assert!(pad.tick(now + Duration::from_secs(2)).is_empty());
    }

    #[test]
    fn motion_and_scroll_use_independent_sticks() {
        let now = Instant::now();
        let mut pad = new();
        pad.feed(axis(Axis::LeftY, 1.0), now);
        pad.feed(axis(Axis::RightY, -1.0), now);
        assert_eq!(
            pad.tick(now + STEP),
            [
                MouseOut::Move { dx: 0, dy: 9 },
                MouseOut::Scroll { v: 11, h: 0 },
            ]
        );
    }

    #[test]
    fn analog_and_digital_trigger_hold_the_same_mouse_button() {
        let now = Instant::now();
        let mut pad = new();
        assert_eq!(
            pad.feed(axis(Axis::TriggerR, 0.5), now),
            [MouseOut::Button {
                button: MouseButton::Left,
                down: true
            }]
        );
        assert!(pad.feed(key(BTN_TR2, true), now).is_empty());
        assert!(pad.feed(axis(Axis::TriggerR, -0.1), now).is_empty());
        assert!(pad.feed(axis(Axis::TriggerR, -0.5), now).is_empty());
        assert_eq!(
            pad.feed(key(BTN_TR2, false), now),
            [MouseOut::Button {
                button: MouseButton::Left,
                down: false
            }]
        );
        assert_eq!(
            pad.feed(key(BTN_TL2, true), now),
            [MouseOut::Button {
                button: MouseButton::Right,
                down: true
            }]
        );
        pad.feed(key(BTN_SOUTH, true), now);
        let releases = pad.release_all();
        assert!(releases.contains(&MouseOut::Button {
            button: MouseButton::Right,
            down: false
        }));
        assert!(releases.contains(&MouseOut::Key {
            combo: "enter".into(),
            down: false
        }));
        assert!(pad.release_all().is_empty());
    }

    #[test]
    fn hat_and_digital_dpad_coalesce_and_hat_reversal_releases_first() {
        let now = Instant::now();
        let mut pad = new();
        let up = |down| MouseOut::Key {
            combo: "up".into(),
            down,
        };
        let down = |down| MouseOut::Key {
            combo: "down".into(),
            down,
        };
        assert_eq!(pad.feed(axis(Axis::HatY, -1.0), now), [up(true)]);
        assert!(pad.feed(key(0x220, true), now).is_empty());
        assert!(pad.feed(key(0x220, false), now).is_empty());
        assert_eq!(
            pad.feed(axis(Axis::HatY, 1.0), now),
            [up(false), down(true)]
        );
        assert_eq!(pad.feed(axis(Axis::HatY, 0.0), now), [down(false)]);
    }

    #[test]
    fn default_actions_custom_bindings_and_toggle_use_fresh_presses() {
        let now = Instant::now();
        let mut pad = PadMouse::new(
            PadMouseConfig {
                toggle: Some(0x13b),
                buttons: [(BTN_EAST, PadMouseBinding::Nothing)].into(),
                ..PadMouseConfig::default()
            },
            0.35,
        );
        assert!(pad.feed(key(BTN_EAST, true), now).is_empty());
        assert_eq!(
            pad.feed(key(0x133, true), now),
            [MouseOut::Action(Action::Dictation {
                mode: DictationMode::Plain
            })]
        );
        assert!(pad.feed(key(0x133, true), now).is_empty());
        assert!(pad.feed(key(0x133, false), now).is_empty());
        let ai = pad.feed(key(0x134, true), now);
        assert!(
            matches!(&ai[..], [MouseOut::Action(Action::Dictation { mode })] if mode.id() == "natural")
        );
        assert_eq!(pad.feed(key(0x13b, true), now), [MouseOut::Toggle]);
        pad.release_all();
        assert!(pad.feed(key(0x13b, true), now).is_empty());
        assert!(pad.feed(key(0x13b, false), now).is_empty());
        assert_eq!(pad.feed(key(0x13b, true), now), [MouseOut::Toggle]);
    }

    #[test]
    fn trigger_held_through_a_pause_does_not_click_again_until_released() {
        let now = Instant::now();
        let mut pad = new();
        assert_eq!(pad.feed(axis(Axis::TriggerR, 1.0), now).len(), 1);
        pad.release_all();
        // O analógico segue mandando valores com o gatilho ainda apertado.
        assert!(pad.feed(axis(Axis::TriggerR, 0.9), now).is_empty());
        assert!(pad.feed(axis(Axis::TriggerR, 1.0), now).is_empty());
        // Soltar e apertar de novo volta a clicar.
        assert!(pad.feed(axis(Axis::TriggerR, -1.0), now).is_empty());
        assert_eq!(
            pad.feed(axis(Axis::TriggerR, 1.0), now),
            [MouseOut::Button {
                button: MouseButton::Left,
                down: true
            }]
        );
    }

    #[test]
    fn a_trigger_released_during_a_pause_clicks_on_the_next_pull() {
        let now = Instant::now();
        let mut pad = new();
        pad.feed(axis(Axis::TriggerL, 1.0), now);
        pad.release_all();
        // A soltura aconteceu com o menu aberto (não chegou); o puxão seguinte passa por baixo.
        pad.feed(axis(Axis::TriggerL, -1.0), now);
        assert_eq!(pad.feed(axis(Axis::TriggerL, 0.5), now).len(), 1);
    }
}
