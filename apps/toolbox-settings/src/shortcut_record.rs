//! Gravação de atalho e de tecla de item. Lê só os eventos de teclado da própria janela egui
//! (nunca um dispositivo) e os consome, para não acionarem nada mais enquanto grava.

use eframe::egui::{self, Event, Key, Modifiers};

/// O que se está gravando.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Combinação para o modo Atalho do botão (`Ctrl+Shift+P`).
    Combo,
    /// Tecla ou combinação para um item do menu (ex.: `d`, `Ctrl+Shift+D`, `Alt+Up`).
    ItemKey,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Capture {
    Cancel,
    Done(String),
    /// Apertou algo que não serve; continua gravando.
    Refused,
}

#[derive(Debug, Default)]
pub struct Recorder {
    /// O egui não põe o Meta em [`Modifiers`] no Linux: ele chega como tecla própria.
    meta: bool,
}

impl Recorder {
    /// Consome os eventos de teclado do quadro e diz o que foi apertado.
    pub fn capture(&mut self, ctx: &egui::Context, kind: Kind) -> Option<Capture> {
        let mut result = None;
        ctx.input_mut(|input| {
            let mut modifiers = input.modifiers;
            input.events.retain(|event| {
                let pressed = match event {
                    Event::ModifiersChanged(now) => {
                        modifiers = *now;
                        return true;
                    }
                    Event::WindowFocused(false) => {
                        self.meta = false;
                        return true;
                    }
                    Event::Key {
                        key: Key::SuperLeft | Key::SuperRight,
                        pressed,
                        ..
                    } => {
                        self.meta = *pressed;
                        return false;
                    }
                    Event::Key {
                        key,
                        physical_key,
                        pressed: true,
                        repeat: false,
                        modifiers,
                    } => {
                        // O atalho é enviado por posição física; a tecla do item é a do layout.
                        let key = match kind {
                            Kind::Combo if *key != Key::Escape => physical_key.unwrap_or(*key),
                            _ => *key,
                        };
                        Some((key, *modifiers))
                    }
                    // O egui troca Ctrl+C, Ctrl+X e Ctrl+V por eventos próprios.
                    Event::Copy => Some((Key::C, modifiers)),
                    Event::Cut => Some((Key::X, modifiers)),
                    Event::Paste(_) | Event::PasteImage(_) => Some((Key::V, modifiers)),
                    Event::Key { .. } | Event::Text(_) => None,
                    _ => return true,
                };
                if result.is_none()
                    && let Some((key, modifiers)) = pressed
                {
                    result = read(kind, key, modifiers, self.meta);
                }
                false
            });
        });
        result
    }
}

fn read(kind: Kind, key: Key, modifiers: Modifiers, meta: bool) -> Option<Capture> {
    if key == Key::Escape {
        return Some(Capture::Cancel);
    }
    if matches!(
        key,
        Key::ShiftLeft
            | Key::ShiftRight
            | Key::ControlLeft
            | Key::ControlRight
            | Key::AltLeft
            | Key::AltRight
    ) {
        return None;
    }
    let held = [
        (meta, "Meta"),
        (modifiers.ctrl, "Ctrl"),
        (modifiers.alt, "Alt"),
        (modifiers.shift, "Shift"),
    ];
    Some(match kind {
        Kind::Combo => match combo_name(key) {
            Some(name) => Capture::Done(
                held.iter()
                    .filter(|(on, _)| *on)
                    .map(|(_, modifier)| *modifier)
                    .chain([name])
                    .collect::<Vec<_>>()
                    .join("+"),
            ),
            None => Capture::Refused,
        },
        Kind::ItemKey => match item_key_base(key) {
            Some(base) => {
                let raw = [
                    (modifiers.ctrl, "Ctrl"),
                    (modifiers.alt, "Alt"),
                    (modifiers.shift, "Shift"),
                    (meta, "Meta"),
                ]
                .into_iter()
                .filter(|(on, _)| *on)
                .map(|(_, modifier)| modifier)
                .chain([base.as_str()])
                .collect::<Vec<_>>()
                .join("+");
                match toolbox_core::menu::parse_item_key(&raw) {
                    Some(canonical) => Capture::Done(canonical),
                    None => Capture::Refused,
                }
            }
            None => Capture::Refused,
        },
    })
}

/// `a`–`z`, `0`–`9`, `F1`–`F12`, setas, `Space` ou `Enter` (nunca `Esc` nem `Tab`).
fn item_key_base(key: Key) -> Option<String> {
    match key {
        Key::ArrowUp => return Some("Up".into()),
        Key::ArrowDown => return Some("Down".into()),
        Key::ArrowLeft => return Some("Left".into()),
        Key::ArrowRight => return Some("Right".into()),
        Key::Space => return Some("Space".into()),
        Key::Enter => return Some("Enter".into()),
        _ => {}
    }
    let name = key.name();
    match name.as_bytes() {
        [c] if c.is_ascii_alphanumeric() => Some(name.to_ascii_lowercase()),
        [b'F', rest @ ..] if !rest.is_empty() => {
            let number: u8 = name[1..].parse().ok()?;
            (1..=12).contains(&number).then(|| name.to_owned())
        }
        _ => None,
    }
}

/// Nome da tecla na gramática do teclado virtual (`toolbox_linux::keyboard::parse_combo`).
fn combo_name(key: Key) -> Option<&'static str> {
    Some(match key {
        Key::ArrowUp => "Up",
        Key::ArrowDown => "Down",
        Key::ArrowLeft => "Left",
        Key::ArrowRight => "Right",
        Key::Tab => "Tab",
        Key::Backspace => "Backspace",
        Key::Enter => "Enter",
        Key::Space => "Space",
        Key::Insert => "Insert",
        Key::Delete => "Delete",
        Key::Home => "Home",
        Key::End => "End",
        Key::PageUp => "PageUp",
        Key::PageDown => "PageDown",
        Key::PrintScreen => "Print",
        Key::Pause => "Pause",
        Key::Comma => "Comma",
        Key::Period => "Period",
        Key::Slash => "Slash",
        Key::Backslash => "Backslash",
        Key::Semicolon => "Semicolon",
        Key::Quote => "Apostrophe",
        Key::Backtick => "Grave",
        Key::Minus => "Minus",
        Key::Equals => "Equal",
        Key::OpenBracket => "LeftBrace",
        Key::CloseBracket => "RightBrace",
        _ => {
            let name = key.name();
            let function = name
                .strip_prefix('F')
                .and_then(|n| n.parse::<u8>().ok())
                .is_some_and(|n| (1..=24).contains(&n));
            let plain = name.len() == 1 && name.as_bytes()[0].is_ascii_alphanumeric();
            return (function || plain).then_some(name);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tudo o que a gravação produz tem de ser aceito pelo teclado virtual.
    #[test]
    fn every_recordable_key_is_a_valid_combo() {
        let mut recorded = 0;
        for &key in Key::ALL {
            if let Some(name) = combo_name(key) {
                let combo = format!("Meta+Ctrl+Alt+Shift+{name}");
                assert!(
                    toolbox_linux::keyboard::parse_combo(&combo).is_ok(),
                    "{key:?} gravou {combo}"
                );
                recorded += 1;
            }
        }
        assert!(recorded > 70, "{recorded}");
    }

    /// Tudo o que a gravação de tecla de item produz tem de ser aceito em forma canônica por
    /// `toolbox_core::menu::parse_item_key`; Tab é recusado e Esc cancela.
    #[test]
    fn every_recordable_item_key_is_valid_in_core() {
        let all_mods = Modifiers::CTRL | Modifiers::ALT | Modifiers::SHIFT;
        let mut recorded = 0;
        for &key in Key::ALL {
            if let Some(Capture::Done(single)) = read(Kind::ItemKey, key, Modifiers::NONE, false) {
                assert_eq!(
                    toolbox_core::menu::parse_item_key(&single).as_deref(),
                    Some(single.as_str()),
                    "{key:?} gravou {single}"
                );
                let Some(Capture::Done(combo)) = read(Kind::ItemKey, key, all_mods, true) else {
                    panic!("{key:?} deveria gravar combinação com modificadores");
                };
                assert!(combo.starts_with("Ctrl+Alt+Shift+Meta+"), "{combo}");
                assert_eq!(
                    toolbox_core::menu::parse_item_key(&combo).as_deref(),
                    Some(combo.as_str()),
                    "{key:?} gravou {combo}"
                );
                recorded += 1;
            }
        }
        // 26 letras + 10 dígitos + 12 teclas F + 4 setas + Space + Enter = 54.
        assert_eq!(recorded, 54);
        assert_eq!(
            read(Kind::ItemKey, Key::Tab, Modifiers::NONE, false),
            Some(Capture::Refused)
        );
        assert_eq!(
            read(Kind::ItemKey, Key::Tab, Modifiers::CTRL, false),
            Some(Capture::Refused)
        );
        assert_eq!(
            read(Kind::ItemKey, Key::Escape, Modifiers::NONE, false),
            Some(Capture::Cancel)
        );
        assert_eq!(
            read(Kind::ItemKey, Key::Escape, Modifiers::CTRL, false),
            Some(Capture::Cancel)
        );
    }
}
