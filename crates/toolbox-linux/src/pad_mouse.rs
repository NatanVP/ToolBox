//! Saída uinput do modo mouse do controle.

use std::collections::BTreeMap;
use std::io;

use toolbox_core::pad_mouse::{MouseButton, MouseOut, PadMouseBinding, PadMouseConfig};

use crate::keyboard::{EvSink, parse_combo};
use crate::sys::{
    BTN_LEFT, Caps, EV_KEY, EV_REL, Ev, InputId, REL_WHEEL, REL_WHEEL_HI_RES, REL_X, REL_Y, Uinput,
};

pub const NAME: &str = "ToolBox controle-mouse";
const BTN_RIGHT: u16 = 0x111;
const REL_HWHEEL: u16 = 0x06;
const REL_HWHEEL_HI_RES: u16 = 0x0c;

pub(crate) struct PadMouseOut {
    sink: Box<dyn EvSink>,
    combos: BTreeMap<String, Vec<u16>>,
    held: BTreeMap<u16, usize>,
    order: Vec<u16>,
    scroll: [i32; 2],
}

impl PadMouseOut {
    pub(crate) fn create(config: &PadMouseConfig) -> io::Result<Self> {
        let mut combos = BTreeMap::new();
        for binding in config.bindings().into_values() {
            if let PadMouseBinding::Key { combo } = binding {
                let codes = parse_combo(&combo).map_err(|_| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "combinação inválida no modo mouse do controle",
                    )
                })?;
                combos.insert(combo, codes);
            }
        }
        let mut keys: Vec<_> = combos.values().flatten().copied().collect();
        keys.extend([BTN_LEFT, BTN_RIGHT]);
        keys.sort_unstable();
        keys.dedup();
        let sink = Uinput::create(&Caps {
            name: NAME.to_owned(),
            id: InputId {
                bustype: 0x06,
                vendor: 0,
                product: 0,
                version: 1,
            },
            keys,
            rels: vec![
                REL_X,
                REL_Y,
                REL_WHEEL,
                REL_HWHEEL,
                REL_WHEEL_HI_RES,
                REL_HWHEEL_HI_RES,
            ],
            msc_scan: false,
            abs: Vec::new(),
        })?;
        Ok(Self::with_sink(sink, combos))
    }
}

impl PadMouseOut {
    fn with_sink(sink: impl EvSink, combos: BTreeMap<String, Vec<u16>>) -> Self {
        Self {
            sink: Box::new(sink),
            combos,
            held: BTreeMap::new(),
            order: Vec::new(),
            scroll: [0; 2],
        }
    }

    pub(crate) fn emit(&mut self, event: MouseOut) -> io::Result<()> {
        let mut events = Vec::new();
        match event {
            MouseOut::Move { dx, dy } => {
                relative(&mut events, REL_X, dx);
                relative(&mut events, REL_Y, dy);
            }
            MouseOut::Scroll { v, h } => {
                for (i, (value, hi, legacy)) in [
                    (v, REL_WHEEL_HI_RES, REL_WHEEL),
                    (h, REL_HWHEEL_HI_RES, REL_HWHEEL),
                ]
                .into_iter()
                .enumerate()
                {
                    relative(&mut events, hi, value);
                    self.scroll[i] += value;
                    relative(&mut events, legacy, self.scroll[i] / 120);
                    self.scroll[i] %= 120;
                }
            }
            MouseOut::Button { button, down } => {
                let code = if button == MouseButton::Left {
                    BTN_LEFT
                } else {
                    BTN_RIGHT
                };
                self.key(code, down, &mut events);
            }
            MouseOut::Key { combo, down } => {
                if let Some(mut codes) = self.combos.get(&combo).cloned() {
                    if !down {
                        codes.reverse();
                    }
                    for code in codes {
                        self.key(code, down, &mut events);
                    }
                }
            }
            MouseOut::Action(_) | MouseOut::Toggle => {}
        }
        if events.is_empty() {
            return Ok(());
        }
        events.push(Ev::syn());
        if let Err(error) = self.sink.write(&events) {
            // Uma escrita parcial pode ter deixado a soltura sem chegar ao dispositivo.
            for ev in events
                .iter()
                .filter(|ev| ev.kind == EV_KEY && ev.value == 0)
            {
                self.held.insert(ev.code, 1);
                self.order.push(ev.code);
            }
            return Err(error);
        }
        Ok(())
    }

    fn key(&mut self, code: u16, down: bool, events: &mut Vec<Ev>) {
        if down {
            let count = self.held.entry(code).or_default();
            *count += 1;
            if *count == 1 {
                self.order.push(code);
                events.push(Ev::new(EV_KEY, code, 1));
            }
        } else if let Some(count) = self.held.get_mut(&code) {
            *count -= 1;
            if *count == 0 {
                self.held.remove(&code);
                self.order.retain(|&held| held != code);
                events.push(Ev::new(EV_KEY, code, 0));
            }
        }
    }
}

fn relative(events: &mut Vec<Ev>, code: u16, value: i32) {
    if value != 0 {
        events.push(Ev::new(EV_REL, code, value));
    }
}

impl Drop for PadMouseOut {
    fn drop(&mut self) {
        if self.order.is_empty() {
            return;
        }
        let mut events: Vec<_> = self
            .order
            .drain(..)
            .rev()
            .map(|code| Ev::new(EV_KEY, code, 0))
            .collect();
        events.push(Ev::syn());
        // Se a escrita falhar, o kernel solta as teclas ao destruir o uinput.
        let _ = self.sink.write(&events);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    #[derive(Clone, Default)]
    struct Recorder(Arc<Mutex<Vec<Ev>>>);

    impl EvSink for Recorder {
        fn write(&self, events: &[Ev]) -> io::Result<()> {
            self.0.lock().unwrap().extend_from_slice(events);
            Ok(())
        }
    }

    #[test]
    fn watchdog_releases_output_while_the_gamepad_loop_is_stalled() {
        use crate::pad_grab::{PadGrab, PadWatchdog};
        use std::fs::File;
        use std::sync::mpsc;
        use std::time::Duration;

        let sink = Recorder::default();
        let wd = Arc::new(PadWatchdog::default());
        let (tx, rx) = mpsc::channel();
        let thread = {
            let wd = Arc::clone(&wd);
            std::thread::spawn(move || wd.run(&tx))
        };
        let file = Arc::new(File::open("/dev/null").unwrap());
        wd.set_grabbed(vec![PadGrab::test_grab(file)], true);
        assert!(wd.install_mouse(PadMouseOut::with_sink(sink.clone(), BTreeMap::new())));
        wd.emit_mouse(MouseOut::Button {
            button: MouseButton::Left,
            down: true,
        })
        .unwrap();
        let notice = rx.recv_timeout(Duration::from_secs(3));
        wd.stop();
        thread.join().unwrap();
        assert!(notice.is_ok());
        assert!(!wd.has_mouse());
        let keys: Vec<_> = sink
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|ev| ev.kind == EV_KEY)
            .map(|ev| (ev.code, ev.value))
            .collect();
        assert_eq!(keys, [(272, 1), (272, 0)]);
    }

    #[test]
    fn unwinding_releases_pressed_keys_and_buttons() {
        let sink = Recorder::default();
        let saved = sink.clone();
        let result = std::panic::catch_unwind(move || {
            let mut mouse = PadMouseOut::with_sink(sink, [("enter".into(), vec![28])].into());
            mouse
                .emit(MouseOut::Key {
                    combo: "enter".into(),
                    down: true,
                })
                .unwrap();
            mouse
                .emit(MouseOut::Button {
                    button: MouseButton::Right,
                    down: true,
                })
                .unwrap();
            panic!("interromper a thread com saídas pressionadas");
        });
        assert!(result.is_err());
        let keys: Vec<_> = saved
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|ev| ev.kind == EV_KEY)
            .map(|ev| (ev.code, ev.value))
            .collect();
        assert_eq!(keys, [(28, 1), (273, 1), (273, 0), (28, 0)]);
    }

    #[test]
    fn wheel_emits_high_resolution_frames_and_whole_legacy_steps() {
        let sink = Recorder::default();
        let mut mouse = PadMouseOut::with_sink(sink.clone(), BTreeMap::new());
        mouse.emit(MouseOut::Scroll { v: 75, h: -85 }).unwrap();
        mouse.emit(MouseOut::Scroll { v: 65, h: -35 }).unwrap();
        let events: Vec<_> = sink
            .0
            .lock()
            .unwrap()
            .iter()
            .map(|ev| (ev.kind, ev.code, ev.value))
            .collect();
        assert_eq!(
            events,
            [
                (EV_REL, REL_WHEEL_HI_RES, 75),
                (EV_REL, REL_HWHEEL_HI_RES, -85),
                (0, 0, 0),
                (EV_REL, REL_WHEEL_HI_RES, 65),
                (EV_REL, REL_WHEEL, 1),
                (EV_REL, REL_HWHEEL_HI_RES, -35),
                (EV_REL, REL_HWHEEL, -1),
                (0, 0, 0),
            ]
        );
    }

    #[test]
    fn shared_modifiers_stay_held_and_drop_releases_click_and_keys() {
        let sink = Recorder::default();
        let combos = [
            ("ctrl+a".into(), vec![29, 30]),
            ("ctrl+b".into(), vec![29, 48]),
        ]
        .into();
        {
            let mut mouse = PadMouseOut::with_sink(sink.clone(), combos);
            mouse
                .emit(MouseOut::Key {
                    combo: "ctrl+a".into(),
                    down: true,
                })
                .unwrap();
            mouse
                .emit(MouseOut::Key {
                    combo: "ctrl+b".into(),
                    down: true,
                })
                .unwrap();
            mouse
                .emit(MouseOut::Key {
                    combo: "ctrl+a".into(),
                    down: false,
                })
                .unwrap();
            mouse
                .emit(MouseOut::Button {
                    button: MouseButton::Left,
                    down: true,
                })
                .unwrap();
        }
        let keys: Vec<_> = sink
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|ev| ev.kind == EV_KEY)
            .map(|ev| (ev.code, ev.value))
            .collect();
        assert_eq!(&keys[..5], [(29, 1), (30, 1), (48, 1), (30, 0), (272, 1)]);
        assert_eq!(&keys[5..], [(272, 0), (48, 0), (29, 0)]);
    }
}
