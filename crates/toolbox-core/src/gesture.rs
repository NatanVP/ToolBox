//! Máquina de estados pura de clique curto/longo dos botões laterais.
//!
//! Portada de `research/spikes/input-grab/src/sm.rs` (spike 07, validado com o mouse real:
//! `docs/research/07-spike-input.md` e D2/D3 em `docs/research/00-decisoes.md`).
//!
//! Sem relógio e sem E/S: o tempo entra sempre como argumento, em microssegundos de um relógio
//! monotônico qualquer (no Linux, o mesmo dos timestamps evdev). Regras:
//!
//! - **Gesto ligado** (padrão):
//!   - Press: o botão fica *pendente*; nada sai.
//!   - Tick com `agora - press >= limiar`: vira *longo* e sai [`GestureOutput::LongStart`], sem
//!     esperar o release.
//!   - Release de pendente: `segurado < limiar` sai [`GestureOutput::Click`] (a plataforma reenvia
//!     press+release do botão original); `segurado >= limiar` (o tick atrasou) sai `LongStart` e
//!     `LongEnd` juntos.
//!   - Release de longo: [`GestureOutput::LongEnd`]. O botão original nunca sai num longo.
//! - **Gesto desligado** (botão com [`ButtonRole::Disabled`](crate::ButtonRole::Disabled) ou pausa
//!   global): o press sai na hora como [`GestureOutput::Press`] e o release como
//!   [`GestureOutput::Release`], sem atraso.
//! - Mudar o modo não afeta um botão já pressionado: cada press termina no modo em que começou.
//! - Release perdido (press de novo sem release): um longo recebe `LongEnd`; um pendente é
//!   descartado; um repassado recebe `Release` antes do novo press.
//! - Resync (depois de perda de eventos): o estado físico manda. Solto → como release agora;
//!   segurado e ocioso → começa como um press agora.
//! - Shutdown: longo → `LongEnd`; repassado → `Release`; pendente → descartado.
//! - **Clique retido** ([`GestureMachine::set_click_capture`]): enquanto o daemon pede (ditado em
//!   modo alternância gravando), o clique curto de um botão com gesto ligado sai como
//!   [`GestureOutput::CapturedClick`] em vez de `Click`: a plataforma não reenvia o botão original
//!   e avisa o daemon. A retenção tem prazo máximo ([`CLICK_CAPTURE_MAX_US`]) contado do pedido,
//!   checado no próprio release, sem timer: um estado preso no daemon nunca sequestra os botões
//!   para sempre. Botão com gesto desligado (pausa, `Disabled`) continua passando direto.

use crate::event::SideButton;

/// Teto da retenção do clique curto, em µs (15 min): depois disso os cliques voltam a passar,
/// mesmo que o daemon ainda ache que há ditado gravando (Handy morto, parada perdida).
pub const CLICK_CAPTURE_MAX_US: u64 = 15 * 60 * 1_000_000;

/// Entradas da máquina. Tempos em µs de um relógio monotônico.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GestureInput {
    Press(SideButton, u64),
    Release(SideButton, u64),
    /// Sem eventos novos; deixa o timer do longo andar.
    Tick(u64),
    /// Estado físico lido da plataforma depois de perda de eventos.
    Resync {
        back_held: bool,
        forward_held: bool,
        now: u64,
    },
    Shutdown(u64),
}

/// O que a plataforma deve fazer. `held_us` = tempo pressionado até o evento.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GestureOutput {
    /// Clique curto: reenviar press+release do botão original.
    Click {
        button: SideButton,
        held_us: u64,
    },
    /// Clique curto retido ([`GestureMachine::set_click_capture`]): o botão original **não**
    /// sai; a plataforma só avisa o daemon.
    CapturedClick {
        button: SideButton,
        held_us: u64,
    },
    /// Gesto desligado: repassar o press do botão original agora.
    Press(SideButton),
    /// Gesto desligado: repassar o release do botão original agora.
    Release(SideButton),
    LongStart {
        button: SideButton,
        held_us: u64,
    },
    LongEnd {
        button: SideButton,
        held_us: u64,
    },
    /// Roda engolida enquanto `button` segura um atalho. A máquina não a emite: é a plataforma
    /// que a produz, depois de perguntar a [`GestureMachine::wheel_owner`].
    Wheel {
        button: SideButton,
        steps: i32,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Slot {
    Idle,
    Pending {
        since: u64,
    },
    Long {
        since: u64,
    },
    /// Pressionado com o gesto desligado: o press já foi repassado.
    Passing,
}

const BUTTONS: [SideButton; 2] = [SideButton::Back, SideButton::Forward];

fn idx(b: SideButton) -> usize {
    match b {
        SideButton::Back => 0,
        SideButton::Forward => 1,
    }
}

/// Máquina de gestos dos dois botões laterais.
#[derive(Debug)]
pub struct GestureMachine {
    threshold_us: u64,
    /// Gestos ligados no geral (`false` = pausa: tudo passa direto).
    enabled: bool,
    /// Pressionamento longo ligado por botão (`false` = `ButtonRole::Disabled`).
    long_press: [bool; 2],
    slots: [Slot; 2],
    /// Botões que seguram um atalho (a roda é deles durante o gesto longo).
    wheel_hold: [bool; 2],
    /// `wheel_hold` na hora do press: o pressionamento termina no modo em que começou.
    wheel_on: [bool; 2],
    /// Clique curto retido até este instante (exclusivo); `None` = cliques normais.
    capture_until: Option<u64>,
}

impl GestureMachine {
    pub fn new(threshold_ms: u32) -> Self {
        GestureMachine {
            threshold_us: u64::from(threshold_ms) * 1000,
            enabled: true,
            long_press: [true; 2],
            slots: [Slot::Idle; 2],
            wheel_hold: [false; 2],
            wheel_on: [false; 2],
            capture_until: None,
        }
    }

    pub fn threshold_ms(&self) -> u32 {
        u32::try_from(self.threshold_us / 1000).unwrap_or(u32::MAX)
    }

    /// Troca o limiar. Vale também para um botão já pendente, medido desde o press dele; o próximo
    /// `Tick` decide.
    pub fn set_threshold_ms(&mut self, threshold_ms: u32) {
        self.threshold_us = u64::from(threshold_ms) * 1000;
    }

    /// Liga ou desliga os gestos no geral (pausa, tela cheia, app excluído).
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// Liga ou desliga o pressionamento longo de um botão (`ButtonRole::Disabled` = `false`).
    pub fn set_long_press(&mut self, button: SideButton, enabled: bool) {
        self.long_press[idx(button)] = enabled;
    }

    /// O botão segura um atalho: enquanto o gesto longo dele durar, a roda é dele.
    pub fn set_wheel_hold(&mut self, button: SideButton, on: bool) {
        self.wheel_hold[idx(button)] = on;
    }

    /// Botão que está com a roda agora.
    pub fn wheel_owner(&self) -> Option<SideButton> {
        BUTTONS
            .into_iter()
            .find(|&b| matches!(self.slots[idx(b)], Slot::Long { .. }) && self.wheel_on[idx(b)])
    }

    /// Liga ou desliga a retenção do clique curto dos dois botões. Ligada em `now`, vale até
    /// `now + CLICK_CAPTURE_MAX_US`; desligada, o próximo clique curto volta a sair como `Click`.
    pub fn set_click_capture(&mut self, on: bool, now: u64) {
        self.capture_until = on.then(|| now.saturating_add(CLICK_CAPTURE_MAX_US));
    }

    /// `true` se um clique curto em `now` seria retido.
    pub fn capturing(&self, now: u64) -> bool {
        self.capture_until.is_some_and(|until| now < until)
    }

    /// `true` se um press deste botão agora seria tratado como gesto (e portanto retido).
    pub fn gestures_on(&self, button: SideButton) -> bool {
        self.enabled && self.long_press[idx(button)]
    }

    /// Quando o próximo `Tick` precisa acontecer (press pendente mais antigo + limiar).
    /// `None` = nenhum botão pendente: a plataforma pode dormir sem timeout.
    pub fn next_deadline(&self) -> Option<u64> {
        self.slots
            .iter()
            .filter_map(|s| match s {
                Slot::Pending { since } => Some(since.saturating_add(self.threshold_us)),
                _ => None,
            })
            .min()
    }

    pub fn step(&mut self, input: GestureInput, out: &mut Vec<GestureOutput>) {
        match input {
            GestureInput::Press(b, t) => self.press(b, t, out),
            GestureInput::Release(b, t) => self.release(b, t, out),
            GestureInput::Tick(now) => {
                for b in BUTTONS {
                    if let Slot::Pending { since } = self.slots[idx(b)] {
                        let held = now.saturating_sub(since);
                        if held >= self.threshold_us {
                            self.slots[idx(b)] = Slot::Long { since };
                            out.push(GestureOutput::LongStart {
                                button: b,
                                held_us: held,
                            });
                        }
                    }
                }
            }
            GestureInput::Resync {
                back_held,
                forward_held,
                now,
            } => {
                for (b, down) in [
                    (SideButton::Back, back_held),
                    (SideButton::Forward, forward_held),
                ] {
                    match (self.slots[idx(b)], down) {
                        (Slot::Idle, true) => self.press(b, now, out),
                        (Slot::Idle, false) | (_, true) => {}
                        (_, false) => self.release(b, now, out),
                    }
                }
            }
            GestureInput::Shutdown(now) => {
                for b in BUTTONS {
                    match self.slots[idx(b)] {
                        Slot::Long { since } => out.push(GestureOutput::LongEnd {
                            button: b,
                            held_us: now.saturating_sub(since),
                        }),
                        Slot::Passing => out.push(GestureOutput::Release(b)),
                        Slot::Idle | Slot::Pending { .. } => {}
                    }
                    self.slots[idx(b)] = Slot::Idle;
                }
            }
        }
    }

    fn press(&mut self, b: SideButton, t: u64, out: &mut Vec<GestureOutput>) {
        match self.slots[idx(b)] {
            Slot::Long { since } => out.push(GestureOutput::LongEnd {
                button: b,
                held_us: t.saturating_sub(since),
            }),
            Slot::Passing => out.push(GestureOutput::Release(b)),
            Slot::Idle | Slot::Pending { .. } => {}
        }
        self.wheel_on[idx(b)] = self.wheel_hold[idx(b)];
        if self.gestures_on(b) {
            self.slots[idx(b)] = Slot::Pending { since: t };
        } else {
            self.slots[idx(b)] = Slot::Passing;
            out.push(GestureOutput::Press(b));
        }
    }

    fn release(&mut self, b: SideButton, t: u64, out: &mut Vec<GestureOutput>) {
        match self.slots[idx(b)] {
            Slot::Idle => {}
            Slot::Passing => out.push(GestureOutput::Release(b)),
            Slot::Pending { since } => {
                let held = t.saturating_sub(since);
                if held < self.threshold_us && self.capturing(t) {
                    out.push(GestureOutput::CapturedClick {
                        button: b,
                        held_us: held,
                    });
                } else if held < self.threshold_us {
                    out.push(GestureOutput::Click {
                        button: b,
                        held_us: held,
                    });
                } else {
                    out.push(GestureOutput::LongStart {
                        button: b,
                        held_us: held,
                    });
                    out.push(GestureOutput::LongEnd {
                        button: b,
                        held_us: held,
                    });
                }
            }
            Slot::Long { since } => out.push(GestureOutput::LongEnd {
                button: b,
                held_us: t.saturating_sub(since),
            }),
        }
        self.slots[idx(b)] = Slot::Idle;
    }
}

#[cfg(test)]
mod tests {
    use super::GestureInput as I;
    use super::GestureOutput as O;
    use super::*;
    use SideButton::{Back, Forward};

    const MS: u64 = 1000;

    fn run(m: &mut GestureMachine, inputs: &[GestureInput]) -> Vec<GestureOutput> {
        let mut out = Vec::new();
        for i in inputs {
            m.step(*i, &mut out);
        }
        out
    }

    #[test]
    fn short_click_is_replayed_on_release() {
        let mut m = GestureMachine::new(250);
        let out = run(
            &mut m,
            &[
                I::Press(Back, 0),
                I::Tick(100 * MS),
                I::Release(Back, 120 * MS),
            ],
        );
        assert_eq!(
            out,
            vec![O::Click {
                button: Back,
                held_us: 120 * MS
            }]
        );
        assert_eq!(m.next_deadline(), None);
    }

    #[test]
    fn long_fires_on_timer_before_release() {
        let mut m = GestureMachine::new(250);
        let mut out = Vec::new();
        m.step(I::Press(Forward, 1_000), &mut out);
        assert_eq!(m.next_deadline(), Some(1_000 + 250 * MS));
        m.step(I::Tick(1_000 + 249 * MS), &mut out);
        assert!(out.is_empty(), "antes do limiar nada acontece");
        m.step(I::Tick(1_000 + 250 * MS), &mut out);
        assert_eq!(
            out,
            vec![O::LongStart {
                button: Forward,
                held_us: 250 * MS
            }]
        );
        assert_eq!(m.next_deadline(), None, "longo não precisa de timer");
        out.clear();
        m.step(I::Release(Forward, 1_000 + 700 * MS), &mut out);
        assert_eq!(
            out,
            vec![O::LongEnd {
                button: Forward,
                held_us: 700 * MS
            }]
        );
    }

    #[test]
    fn late_tick_release_at_threshold_is_long_never_click() {
        let mut m = GestureMachine::new(250);
        let out = run(&mut m, &[I::Press(Back, 0), I::Release(Back, 250 * MS)]);
        assert_eq!(
            out,
            vec![
                O::LongStart {
                    button: Back,
                    held_us: 250 * MS
                },
                O::LongEnd {
                    button: Back,
                    held_us: 250 * MS
                }
            ]
        );
    }

    #[test]
    fn two_buttons_are_independent() {
        let mut m = GestureMachine::new(250);
        let mut out = Vec::new();
        m.step(I::Press(Back, 0), &mut out);
        m.step(I::Press(Forward, 50 * MS), &mut out);
        assert_eq!(m.next_deadline(), Some(250 * MS), "o mais antigo manda");
        m.step(I::Release(Back, 120 * MS), &mut out);
        assert_eq!(m.next_deadline(), Some(300 * MS));
        m.step(I::Tick(300 * MS), &mut out);
        m.step(I::Release(Forward, 450 * MS), &mut out);
        assert_eq!(
            out,
            vec![
                O::Click {
                    button: Back,
                    held_us: 120 * MS
                },
                O::LongStart {
                    button: Forward,
                    held_us: 250 * MS
                },
                O::LongEnd {
                    button: Forward,
                    held_us: 400 * MS
                },
            ]
        );
    }

    #[test]
    fn lost_release_of_pending_is_dropped_and_restarts() {
        let mut m = GestureMachine::new(250);
        let out = run(
            &mut m,
            &[
                I::Press(Back, 0),
                I::Press(Back, 100 * MS), // release perdido
                I::Release(Back, 150 * MS),
            ],
        );
        assert_eq!(
            out,
            vec![O::Click {
                button: Back,
                held_us: 50 * MS
            }]
        );
    }

    #[test]
    fn lost_release_of_long_ends_it() {
        let mut m = GestureMachine::new(250);
        let out = run(
            &mut m,
            &[
                I::Press(Back, 0),
                I::Tick(300 * MS),
                I::Press(Back, 900 * MS),
            ],
        );
        assert_eq!(
            out,
            vec![
                O::LongStart {
                    button: Back,
                    held_us: 300 * MS
                },
                O::LongEnd {
                    button: Back,
                    held_us: 900 * MS
                }
            ]
        );
        assert_eq!(m.next_deadline(), Some(900 * MS + 250 * MS));
    }

    #[test]
    fn release_without_press_is_ignored() {
        let mut m = GestureMachine::new(250);
        assert!(run(&mut m, &[I::Release(Forward, 10)]).is_empty());
    }

    #[test]
    fn resync_releases_and_starts() {
        let mut m = GestureMachine::new(250);
        let out = run(
            &mut m,
            &[
                I::Press(Back, 0),
                // eventos perdidos: o release de Back sumiu, Forward foi pressionado no buraco
                I::Resync {
                    back_held: false,
                    forward_held: true,
                    now: 80 * MS,
                },
            ],
        );
        assert_eq!(
            out,
            vec![O::Click {
                button: Back,
                held_us: 80 * MS
            }]
        );
        assert_eq!(m.next_deadline(), Some(80 * MS + 250 * MS));
    }

    #[test]
    fn threshold_change_applies_to_pending() {
        let mut m = GestureMachine::new(250);
        let mut out = Vec::new();
        m.step(I::Press(Back, 0), &mut out);
        m.set_threshold_ms(500);
        assert_eq!(m.threshold_ms(), 500);
        m.step(I::Tick(300 * MS), &mut out);
        assert!(out.is_empty(), "limiar maior adia o longo");
        m.set_threshold_ms(100);
        assert_eq!(m.next_deadline(), Some(100 * MS));
        m.step(I::Tick(310 * MS), &mut out);
        assert_eq!(
            out,
            vec![O::LongStart {
                button: Back,
                held_us: 310 * MS
            }]
        );
    }

    #[test]
    fn disabled_button_passes_straight_through() {
        let mut m = GestureMachine::new(250);
        m.set_long_press(Forward, false); // ButtonRole::Disabled
        let out = run(
            &mut m,
            &[
                I::Press(Forward, 0),
                I::Tick(400 * MS),
                I::Release(Forward, 600 * MS),
                I::Press(Back, 700 * MS),
            ],
        );
        assert_eq!(out, vec![O::Press(Forward), O::Release(Forward)]);
        assert!(m.gestures_on(Back), "o outro botão continua com gesto");
        assert_eq!(m.next_deadline(), Some(700 * MS + 250 * MS));
    }

    #[test]
    fn global_pause_passes_both_and_mode_change_keeps_press_in_flight() {
        let mut m = GestureMachine::new(250);
        let mut out = Vec::new();
        m.step(I::Press(Back, 0), &mut out); // começou com gesto
        m.set_enabled(false);
        m.step(I::Press(Forward, 10 * MS), &mut out); // começou em pausa
        m.set_enabled(true);
        m.step(I::Tick(300 * MS), &mut out);
        m.step(I::Release(Forward, 310 * MS), &mut out);
        m.step(I::Release(Back, 320 * MS), &mut out);
        assert_eq!(
            out,
            vec![
                O::Press(Forward),
                O::LongStart {
                    button: Back,
                    held_us: 300 * MS
                },
                O::Release(Forward),
                O::LongEnd {
                    button: Back,
                    held_us: 320 * MS
                },
            ]
        );
    }

    #[test]
    fn passing_button_resync_and_shutdown_release_it() {
        let mut m = GestureMachine::new(250);
        m.set_enabled(false);
        let mut out = Vec::new();
        m.step(I::Press(Back, 0), &mut out);
        m.step(
            I::Resync {
                back_held: false,
                forward_held: true,
                now: 5 * MS,
            },
            &mut out,
        );
        m.step(I::Shutdown(9 * MS), &mut out);
        assert_eq!(
            out,
            vec![
                O::Press(Back),
                O::Release(Back),
                O::Press(Forward),
                O::Release(Forward)
            ]
        );
    }

    #[test]
    fn shutdown_ends_long_and_drops_pending() {
        let mut m = GestureMachine::new(250);
        let out = run(
            &mut m,
            &[
                I::Press(Back, 0),
                I::Tick(260 * MS),
                I::Press(Forward, 270 * MS),
                I::Shutdown(300 * MS),
            ],
        );
        assert_eq!(
            out,
            vec![
                O::LongStart {
                    button: Back,
                    held_us: 260 * MS
                },
                O::LongEnd {
                    button: Back,
                    held_us: 300 * MS
                }
            ]
        );
        assert_eq!(m.next_deadline(), None);
    }

    #[test]
    fn captured_short_click_is_not_replayed_and_long_is_unchanged() {
        let mut m = GestureMachine::new(250);
        m.set_click_capture(true, 0);
        let out = run(
            &mut m,
            &[I::Press(Back, 10 * MS), I::Release(Back, 90 * MS)],
        );
        assert_eq!(
            out,
            vec![O::CapturedClick {
                button: Back,
                held_us: 80 * MS
            }],
            "clique curto retido: o botão original não sai"
        );
        // O longo continua longo: o daemon decide o que fazer com ele.
        let out = run(
            &mut m,
            &[
                I::Press(Back, 1_000 * MS),
                I::Tick(1_250 * MS),
                I::Release(Back, 1_400 * MS),
            ],
        );
        assert_eq!(
            out,
            vec![
                O::LongStart {
                    button: Back,
                    held_us: 250 * MS
                },
                O::LongEnd {
                    button: Back,
                    held_us: 400 * MS
                }
            ]
        );
        // Desligada, o clique volta a ser o original.
        m.set_click_capture(false, 2_000 * MS);
        let out = run(
            &mut m,
            &[I::Press(Back, 2_000 * MS), I::Release(Back, 2_050 * MS)],
        );
        assert_eq!(
            out,
            vec![O::Click {
                button: Back,
                held_us: 50 * MS
            }]
        );
    }

    #[test]
    fn click_capture_expires_on_its_own() {
        let mut m = GestureMachine::new(250);
        m.set_click_capture(true, 0);
        assert!(m.capturing(CLICK_CAPTURE_MAX_US - 1));
        assert!(!m.capturing(CLICK_CAPTURE_MAX_US));
        assert_eq!(m.next_deadline(), None, "a retenção não acorda ninguém");
        let t = CLICK_CAPTURE_MAX_US;
        let out = run(
            &mut m,
            &[I::Press(Forward, t), I::Release(Forward, t + 30 * MS)],
        );
        assert_eq!(
            out,
            vec![O::Click {
                button: Forward,
                held_us: 30 * MS
            }],
            "passado o teto, o clique volta a passar"
        );
    }

    #[test]
    fn click_capture_never_holds_a_disabled_or_paused_button() {
        let mut m = GestureMachine::new(250);
        m.set_click_capture(true, 0);
        m.set_long_press(Back, false);
        let out = run(&mut m, &[I::Press(Back, MS), I::Release(Back, 2 * MS)]);
        assert_eq!(out, vec![O::Press(Back), O::Release(Back)]);
        m.set_long_press(Back, true);
        m.set_enabled(false);
        let out = run(&mut m, &[I::Press(Back, 3 * MS), I::Release(Back, 4 * MS)]);
        assert_eq!(out, vec![O::Press(Back), O::Release(Back)]);
    }
}
