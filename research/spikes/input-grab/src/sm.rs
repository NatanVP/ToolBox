//! Máquina de estados curto/longo dos botões laterais, pura (sem relógio, sem E/S).
//!
//! O tempo entra sempre como argumento, em microssegundos do relógio monotônico (o mesmo dos
//! timestamps evdev, ver `sys::set_monotonic_clock`). Regras:
//!
//! - Press: o botão fica *pendente*. Nada é emitido.
//! - Tick com `agora - press >= limiar`: vira *longo* e emite `LongStart` (sem esperar o release).
//! - Release de pendente: `held < limiar` emite `Click` (o loop reenvia press+release ao clone);
//!   `held >= limiar` (o tick atrasou) emite `LongStart` e `LongEnd` juntos.
//! - Release de longo: `LongEnd`. O botão original nunca é emitido num longo.
//! - Release perdido (press de novo sem release): um longo recebe `LongEnd`; um pendente é
//!   descartado sem clique (não dá para saber quanto tempo durou). O novo press recomeça.
//! - Resync (depois de `SYN_DROPPED`): o estado físico manda. Solto → como release agora;
//!   segurado e ocioso → pendente a partir de agora.
//! - Shutdown: longo → `LongEnd`; pendente → descartado.

/// Os dois botões laterais tratados pelo spike.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    /// `BTN_SIDE` (voltar).
    Back,
    /// `BTN_EXTRA` (avançar).
    Forward,
}

impl Button {
    pub const ALL: [Button; 2] = [Button::Back, Button::Forward];

    fn idx(self) -> usize {
        match self {
            Button::Back => 0,
            Button::Forward => 1,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Button::Back => "BTN_SIDE",
            Button::Forward => "BTN_EXTRA",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    Press(Button, u64),
    Release(Button, u64),
    Tick(u64),
    /// Estado físico lido do kernel (`EVIOCGKEY`), na ordem de `Button::ALL`.
    Resync {
        held: [bool; 2],
        now: u64,
    },
    Shutdown(u64),
}

/// O que o loop deve fazer. `held_us` é quanto tempo o botão ficou pressionado até o evento.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    /// Clique curto: reenviar press+release do mesmo botão ao clone.
    Click {
        button: Button,
        held_us: u64,
    },
    LongStart {
        button: Button,
        held_us: u64,
    },
    LongEnd {
        button: Button,
        held_us: u64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slot {
    Idle,
    Pending { since: u64 },
    Long { since: u64 },
}

#[derive(Debug)]
pub struct Machine {
    threshold_us: u64,
    slots: [Slot; 2],
}

impl Machine {
    pub fn new(threshold_us: u64) -> Self {
        Machine {
            threshold_us,
            slots: [Slot::Idle; 2],
        }
    }

    /// Troca o limiar. Vale também para um botão já pendente (medido desde o press dele); o
    /// próximo `Tick` decide.
    #[cfg_attr(not(test), allow(dead_code))] // o ToolBox trocará o limiar em tempo de execução
    pub fn set_threshold(&mut self, threshold_us: u64) {
        self.threshold_us = threshold_us;
    }

    /// Quando o próximo `Tick` precisa acontecer (o press pendente mais antigo + limiar).
    /// `None` = nenhum botão lateral pendente: o loop pode dormir sem timeout de gesto.
    pub fn next_deadline(&self) -> Option<u64> {
        self.slots
            .iter()
            .filter_map(|s| match s {
                Slot::Pending { since } => Some(since.saturating_add(self.threshold_us)),
                _ => None,
            })
            .min()
    }

    pub fn step(&mut self, input: Input, out: &mut Vec<Output>) {
        match input {
            Input::Press(b, t) => self.press(b, t, out),
            Input::Release(b, t) => self.release(b, t, out),
            Input::Tick(now) => {
                for b in Button::ALL {
                    if let Slot::Pending { since } = self.slots[b.idx()] {
                        let held = now.saturating_sub(since);
                        if held >= self.threshold_us {
                            self.slots[b.idx()] = Slot::Long { since };
                            out.push(Output::LongStart {
                                button: b,
                                held_us: held,
                            });
                        }
                    }
                }
            }
            Input::Resync { held, now } => {
                for b in Button::ALL {
                    let down = held[b.idx()];
                    match (self.slots[b.idx()], down) {
                        (Slot::Idle, true) => self.slots[b.idx()] = Slot::Pending { since: now },
                        (Slot::Pending { .. } | Slot::Long { .. }, false) => {
                            self.release(b, now, out)
                        }
                        _ => {}
                    }
                }
            }
            Input::Shutdown(now) => {
                for b in Button::ALL {
                    if let Slot::Long { since } = self.slots[b.idx()] {
                        out.push(Output::LongEnd {
                            button: b,
                            held_us: now.saturating_sub(since),
                        });
                    }
                    self.slots[b.idx()] = Slot::Idle;
                }
            }
        }
    }

    fn press(&mut self, b: Button, t: u64, out: &mut Vec<Output>) {
        if let Slot::Long { since } = self.slots[b.idx()] {
            out.push(Output::LongEnd {
                button: b,
                held_us: t.saturating_sub(since),
            });
        }
        self.slots[b.idx()] = Slot::Pending { since: t };
    }

    fn release(&mut self, b: Button, t: u64, out: &mut Vec<Output>) {
        match self.slots[b.idx()] {
            Slot::Idle => {}
            Slot::Pending { since } => {
                let held = t.saturating_sub(since);
                if held < self.threshold_us {
                    out.push(Output::Click {
                        button: b,
                        held_us: held,
                    });
                } else {
                    out.push(Output::LongStart {
                        button: b,
                        held_us: held,
                    });
                    out.push(Output::LongEnd {
                        button: b,
                        held_us: held,
                    });
                }
            }
            Slot::Long { since } => out.push(Output::LongEnd {
                button: b,
                held_us: t.saturating_sub(since),
            }),
        }
        self.slots[b.idx()] = Slot::Idle;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Button::*;

    const MS: u64 = 1000;

    fn run(m: &mut Machine, inputs: &[Input]) -> Vec<Output> {
        let mut out = Vec::new();
        for i in inputs {
            m.step(*i, &mut out);
        }
        out
    }

    #[test]
    fn short_click_is_replayed_on_release() {
        let mut m = Machine::new(250 * MS);
        let out = run(
            &mut m,
            &[
                Input::Press(Back, 0),
                Input::Tick(100 * MS),
                Input::Release(Back, 120 * MS),
            ],
        );
        assert_eq!(
            out,
            vec![Output::Click {
                button: Back,
                held_us: 120 * MS
            }]
        );
        assert_eq!(m.next_deadline(), None);
    }

    #[test]
    fn long_fires_on_timer_before_release() {
        let mut m = Machine::new(250 * MS);
        let mut out = Vec::new();
        m.step(Input::Press(Forward, 1_000), &mut out);
        assert_eq!(m.next_deadline(), Some(1_000 + 250 * MS));
        m.step(Input::Tick(1_000 + 249 * MS), &mut out);
        assert!(out.is_empty(), "antes do limiar nada acontece");
        m.step(Input::Tick(1_000 + 250 * MS), &mut out);
        assert_eq!(
            out,
            vec![Output::LongStart {
                button: Forward,
                held_us: 250 * MS
            }]
        );
        assert_eq!(m.next_deadline(), None, "longo não precisa de timer");
        out.clear();
        m.step(Input::Release(Forward, 1_000 + 700 * MS), &mut out);
        assert_eq!(
            out,
            vec![Output::LongEnd {
                button: Forward,
                held_us: 700 * MS
            }]
        );
    }

    #[test]
    fn late_tick_release_at_threshold_is_long_never_click() {
        let mut m = Machine::new(250 * MS);
        let out = run(
            &mut m,
            &[Input::Press(Back, 0), Input::Release(Back, 250 * MS)],
        );
        assert_eq!(
            out,
            vec![
                Output::LongStart {
                    button: Back,
                    held_us: 250 * MS
                },
                Output::LongEnd {
                    button: Back,
                    held_us: 250 * MS
                }
            ]
        );
    }

    #[test]
    fn two_buttons_are_independent() {
        let mut m = Machine::new(250 * MS);
        let mut out = Vec::new();
        m.step(Input::Press(Back, 0), &mut out);
        m.step(Input::Press(Forward, 50 * MS), &mut out);
        assert_eq!(m.next_deadline(), Some(250 * MS), "o mais antigo manda");
        m.step(Input::Release(Back, 120 * MS), &mut out);
        assert_eq!(m.next_deadline(), Some(300 * MS));
        m.step(Input::Tick(300 * MS), &mut out);
        m.step(Input::Release(Forward, 450 * MS), &mut out);
        assert_eq!(
            out,
            vec![
                Output::Click {
                    button: Back,
                    held_us: 120 * MS
                },
                Output::LongStart {
                    button: Forward,
                    held_us: 250 * MS
                },
                Output::LongEnd {
                    button: Forward,
                    held_us: 400 * MS
                },
            ]
        );
    }

    #[test]
    fn lost_release_of_pending_is_dropped_and_restarts() {
        let mut m = Machine::new(250 * MS);
        let out = run(
            &mut m,
            &[
                Input::Press(Back, 0),
                Input::Press(Back, 100 * MS), // release perdido
                Input::Release(Back, 150 * MS),
            ],
        );
        assert_eq!(
            out,
            vec![Output::Click {
                button: Back,
                held_us: 50 * MS
            }]
        );
    }

    #[test]
    fn lost_release_of_long_ends_it() {
        let mut m = Machine::new(250 * MS);
        let out = run(
            &mut m,
            &[
                Input::Press(Back, 0),
                Input::Tick(300 * MS),
                Input::Press(Back, 900 * MS),
            ],
        );
        assert_eq!(
            out,
            vec![
                Output::LongStart {
                    button: Back,
                    held_us: 300 * MS
                },
                Output::LongEnd {
                    button: Back,
                    held_us: 900 * MS
                }
            ]
        );
        assert_eq!(m.next_deadline(), Some(900 * MS + 250 * MS));
    }

    #[test]
    fn release_without_press_is_ignored() {
        let mut m = Machine::new(250 * MS);
        assert!(run(&mut m, &[Input::Release(Forward, 10)]).is_empty());
    }

    #[test]
    fn resync_releases_and_starts() {
        let mut m = Machine::new(250 * MS);
        let out = run(
            &mut m,
            &[
                Input::Press(Back, 0),
                // SYN_DROPPED: o release de Back se perdeu, Forward foi pressionado no buraco
                Input::Resync {
                    held: [false, true],
                    now: 80 * MS,
                },
            ],
        );
        assert_eq!(
            out,
            vec![Output::Click {
                button: Back,
                held_us: 80 * MS
            }]
        );
        assert_eq!(m.next_deadline(), Some(80 * MS + 250 * MS));
    }

    #[test]
    fn threshold_change_applies_to_pending() {
        let mut m = Machine::new(250 * MS);
        let mut out = Vec::new();
        m.step(Input::Press(Back, 0), &mut out);
        m.set_threshold(500 * MS);
        m.step(Input::Tick(300 * MS), &mut out);
        assert!(out.is_empty(), "limiar maior adia o longo");
        m.set_threshold(100 * MS);
        assert_eq!(m.next_deadline(), Some(100 * MS));
        m.step(Input::Tick(310 * MS), &mut out);
        assert_eq!(
            out,
            vec![Output::LongStart {
                button: Back,
                held_us: 310 * MS
            }]
        );
    }

    #[test]
    fn shutdown_ends_long_and_drops_pending() {
        let mut m = Machine::new(250 * MS);
        let out = run(
            &mut m,
            &[
                Input::Press(Back, 0),
                Input::Tick(260 * MS),
                Input::Press(Forward, 270 * MS),
                Input::Shutdown(300 * MS),
            ],
        );
        assert_eq!(
            out,
            vec![
                Output::LongStart {
                    button: Back,
                    held_us: 260 * MS
                },
                Output::LongEnd {
                    button: Back,
                    held_us: 300 * MS
                }
            ]
        );
        assert_eq!(m.next_deadline(), None);
    }
}
