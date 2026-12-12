//! Do fluxo do mouse físico para o fluxo do clone, puro (sem E/S).
//!
//! Trabalha por quadro (eventos até `SYN_REPORT`): eventos de `BTN_SIDE`/`BTN_EXTRA` vão para a
//! máquina de estados e são engolidos; todo o resto (movimento, rodas, outros botões, `MSC_SCAN`)
//! sai no mesmo quadro, sem atraso. Um quadro que fica só com `MSC_SCAN` não é emitido. Um clique
//! curto vira um quadro de press e um de release do mesmo botão. `SYN_DROPPED`: descarta até o
//! próximo `SYN_REPORT` e pede resync (`EVIOCGKEY`).

use crate::sm::{Button, Input, Machine, Output};
use crate::sys::{
    BTN_EXTRA, BTN_SIDE, EV_KEY, EV_MSC, EV_SYN, Ev, KEY_BYTES, KEY_CNT, SYN_DROPPED, SYN_REPORT,
    test_bit,
};

fn side(code: u16) -> Option<Button> {
    match code {
        BTN_SIDE => Some(Button::Back),
        BTN_EXTRA => Some(Button::Forward),
        _ => None,
    }
}

fn code(b: Button) -> u16 {
    match b {
        Button::Back => BTN_SIDE,
        Button::Forward => BTN_EXTRA,
    }
}

pub struct Translator {
    pub sm: Machine,
    frame: Vec<Ev>,
    dropping: bool,
    /// Botões/teclas cujo press foi repassado ao clone e ainda não soltos.
    down: [u8; KEY_BYTES],
}

impl Translator {
    pub fn new(threshold_us: u64) -> Self {
        Translator {
            sm: Machine::new(threshold_us),
            frame: Vec::with_capacity(16),
            dropping: false,
            down: [0; KEY_BYTES],
        }
    }

    /// Um evento lido do mouse físico. Devolve `true` quando o loop deve fazer resync agora.
    pub fn feed(&mut self, ev: Ev, out: &mut Vec<Ev>, notes: &mut Vec<Output>) -> bool {
        if ev.kind == EV_SYN && ev.code == SYN_DROPPED {
            self.frame.clear();
            self.dropping = true;
            return false;
        }
        if ev.kind == EV_SYN && ev.code == SYN_REPORT {
            if self.dropping {
                self.dropping = false;
                self.frame.clear();
                return true;
            }
            self.flush(ev, out, notes);
            return false;
        }
        if !self.dropping {
            self.frame.push(ev);
        }
        false
    }

    fn flush(&mut self, syn: Ev, out: &mut Vec<Ev>, notes: &mut Vec<Output>) {
        let first_note = notes.len();
        let start = out.len();
        let mut useful = false;
        for ev in self.frame.drain(..) {
            if ev.kind == EV_KEY {
                if let Some(b) = side(ev.code) {
                    let input = match ev.value {
                        1 => Input::Press(b, ev.time_us()),
                        0 => Input::Release(b, ev.time_us()),
                        _ => continue, // autorepeat: engolido
                    };
                    let mut o = Vec::new();
                    self.sm.step(input, &mut o);
                    notes.extend(o);
                    continue;
                }
                set_bit(&mut self.down, ev.code, ev.value != 0);
            }
            useful |= ev.kind != EV_MSC;
            out.push(ev);
        }
        if useful {
            out.push(syn);
        } else {
            out.truncate(start); // só MSC_SCAN (do botão engolido): não emite
        }
        emit_clicks(&notes[first_note..], syn.time_us(), out);
    }

    /// Sem eventos novos: deixa o timer do longo andar.
    pub fn tick(&mut self, now: u64, notes: &mut Vec<Output>) {
        self.sm.step(Input::Tick(now), notes);
    }

    /// Depois de `SYN_DROPPED`: `held` é o `EVIOCGKEY` do mouse físico.
    pub fn resync(
        &mut self,
        held: &[u8; KEY_BYTES],
        now: u64,
        out: &mut Vec<Ev>,
        notes: &mut Vec<Output>,
    ) {
        let first_note = notes.len();
        let mut changed = false;
        for c in 0..KEY_CNT {
            let c16 = c as u16;
            if side(c16).is_some() {
                continue;
            }
            let (was, is) = (test_bit(&self.down, c), test_bit(held, c));
            if was != is {
                out.push(Ev::new(EV_KEY, c16, is as i32).at(now));
                set_bit(&mut self.down, c16, is);
                changed = true;
            }
        }
        if changed {
            out.push(Ev::syn().at(now));
        }
        self.sm.step(
            Input::Resync {
                held: [
                    test_bit(held, BTN_SIDE as usize),
                    test_bit(held, BTN_EXTRA as usize),
                ],
                now,
            },
            notes,
        );
        emit_clicks(&notes[first_note..], now, out);
    }

    pub fn shutdown(&mut self, now: u64, notes: &mut Vec<Output>) {
        self.sm.step(Input::Shutdown(now), notes);
    }
}

fn emit_clicks(notes: &[Output], t: u64, out: &mut Vec<Ev>) {
    for n in notes {
        if let Output::Click { button, .. } = n {
            let c = code(*button);
            out.extend([
                Ev::new(EV_KEY, c, 1).at(t),
                Ev::syn().at(t),
                Ev::new(EV_KEY, c, 0).at(t),
                Ev::syn().at(t),
            ]);
        }
    }
}

fn set_bit(bits: &mut [u8; KEY_BYTES], code: u16, on: bool) {
    let (i, m) = (code as usize / 8, 1u8 << (code % 8));
    if let Some(b) = bits.get_mut(i) {
        if on {
            *b |= m;
        } else {
            *b &= !m;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::{BTN_LEFT, EV_REL, MSC_SCAN, REL_WHEEL, REL_WHEEL_HI_RES, REL_X, REL_Y};

    const MS: u64 = 1000;

    fn feed_all(t: &mut Translator, evs: &[Ev]) -> (Vec<Ev>, Vec<Output>, bool) {
        let (mut out, mut notes, mut rs) = (Vec::new(), Vec::new(), false);
        for e in evs {
            rs |= t.feed(*e, &mut out, &mut notes);
        }
        (out, notes, rs)
    }

    fn kinds(evs: &[Ev]) -> Vec<(u16, u16, i32)> {
        evs.iter().map(|e| (e.kind, e.code, e.value)).collect()
    }

    #[test]
    fn motion_and_hires_wheel_pass_unchanged() {
        let mut t = Translator::new(250 * MS);
        let frame = [
            Ev::new(EV_REL, REL_X, 3).at(10),
            Ev::new(EV_REL, REL_Y, -2).at(10),
            Ev::new(EV_REL, REL_WHEEL, 1).at(10),
            Ev::new(EV_REL, REL_WHEEL_HI_RES, 120).at(10),
            Ev::syn().at(10),
        ];
        let (out, notes, _) = feed_all(&mut t, &frame);
        assert_eq!(out, frame.to_vec());
        assert!(notes.is_empty());
    }

    #[test]
    fn side_press_frame_is_swallowed_whole() {
        let mut t = Translator::new(250 * MS);
        let (out, _, _) = feed_all(
            &mut t,
            &[
                Ev::new(EV_MSC, MSC_SCAN, 0x90004),
                Ev::new(EV_KEY, BTN_SIDE, 1),
                Ev::syn(),
            ],
        );
        assert!(out.is_empty(), "nem o MSC_SCAN sozinho sai");
    }

    #[test]
    fn short_side_click_is_replayed_and_motion_in_same_frame_kept() {
        let mut t = Translator::new(250 * MS);
        let (out, notes, _) = feed_all(
            &mut t,
            &[
                Ev::new(EV_KEY, BTN_SIDE, 1).at(0),
                Ev::syn().at(0),
                Ev::new(EV_REL, REL_X, 1).at(100 * MS),
                Ev::new(EV_KEY, BTN_SIDE, 0).at(100 * MS),
                Ev::syn().at(100 * MS),
            ],
        );
        assert_eq!(
            kinds(&out),
            vec![
                (EV_REL, REL_X, 1),
                (EV_SYN, SYN_REPORT, 0),
                (EV_KEY, BTN_SIDE, 1),
                (EV_SYN, SYN_REPORT, 0),
                (EV_KEY, BTN_SIDE, 0),
                (EV_SYN, SYN_REPORT, 0),
            ]
        );
        assert!(matches!(notes[..], [Output::Click { .. }]));
    }

    #[test]
    fn long_side_never_reaches_clone() {
        let mut t = Translator::new(250 * MS);
        let (mut out, mut notes, _) = feed_all(
            &mut t,
            &[Ev::new(EV_KEY, BTN_EXTRA, 1).at(0), Ev::syn().at(0)],
        );
        t.tick(260 * MS, &mut notes);
        for e in [
            Ev::new(EV_KEY, BTN_EXTRA, 0).at(400 * MS),
            Ev::syn().at(400 * MS),
        ] {
            t.feed(e, &mut out, &mut notes);
        }
        assert!(out.is_empty());
        assert!(matches!(
            notes[..],
            [Output::LongStart { .. }, Output::LongEnd { .. }]
        ));
    }

    #[test]
    fn syn_dropped_discards_until_report_then_resync_fixes_stuck_left() {
        let mut t = Translator::new(250 * MS);
        let (out, _, rs) = feed_all(&mut t, &[Ev::new(EV_KEY, BTN_LEFT, 1), Ev::syn()]);
        assert_eq!(out.len(), 2);
        assert!(!rs);
        let (out, _, rs) = feed_all(
            &mut t,
            &[
                Ev::new(EV_SYN, SYN_DROPPED, 0),
                Ev::new(EV_REL, REL_X, 5),
                Ev::syn(),
            ],
        );
        assert!(
            out.is_empty(),
            "o quadro depois do SYN_DROPPED é descartado"
        );
        assert!(rs, "pede resync");
        let (mut out, mut notes) = (Vec::new(), Vec::new());
        t.resync(&[0; KEY_BYTES], 5, &mut out, &mut notes);
        assert_eq!(
            kinds(&out),
            vec![(EV_KEY, BTN_LEFT, 0), (EV_SYN, SYN_REPORT, 0)]
        );
    }

    #[test]
    fn resync_turns_lost_side_release_into_click() {
        let mut t = Translator::new(250 * MS);
        let (_, _, _) = feed_all(
            &mut t,
            &[Ev::new(EV_KEY, BTN_SIDE, 1).at(0), Ev::syn().at(0)],
        );
        let (mut out, mut notes) = (Vec::new(), Vec::new());
        t.resync(&[0; KEY_BYTES], 90 * MS, &mut out, &mut notes);
        assert_eq!(
            kinds(&out),
            vec![
                (EV_KEY, BTN_SIDE, 1),
                (EV_SYN, SYN_REPORT, 0),
                (EV_KEY, BTN_SIDE, 0),
                (EV_SYN, SYN_REPORT, 0)
            ]
        );
    }
}
