//! Quem está com o teclado: o menu radial pede foco exclusivo enquanto aberto, e um atalho
//! enviado antes de o foco voltar ao app cai no menu e se perde.

use std::io;
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::Duration;

use crate::keyboard::KeySink;

/// Quanto esperar o menu radial devolver o teclado (cobre a animação de fechar).
pub const FOCUS_TIMEOUT: Duration = Duration::from_secs(2);

/// O teclado do menu radial do daemon.
pub static MENU_KEYBOARD: FocusGate = FocusGate::new();

/// "O menu está com o teclado": marcado e solto pela thread do overlay, esperado por quem vai
/// mandar um atalho. Sem polling: quem espera dorme num `Condvar`.
#[derive(Debug, Default)]
pub struct FocusGate {
    held: Mutex<bool>,
    freed: Condvar,
}

impl FocusGate {
    pub const fn new() -> Self {
        Self {
            held: Mutex::new(false),
            freed: Condvar::new(),
        }
    }

    pub fn hold(&self) {
        *self.held.lock().unwrap_or_else(PoisonError::into_inner) = true;
    }

    pub fn release(&self) {
        *self.held.lock().unwrap_or_else(PoisonError::into_inner) = false;
        self.freed.notify_all();
    }

    pub fn is_held(&self) -> bool {
        *self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `true` assim que o teclado estiver livre; `false` se `timeout` passar antes.
    pub fn wait_released(&self, timeout: Duration) -> bool {
        let held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        let (held, _) = self
            .freed
            .wait_timeout_while(held, timeout, |held| *held)
            .unwrap_or_else(PoisonError::into_inner);
        !*held
    }
}

/// Teclado que só envia depois de o menu devolver o foco; sem foco a tempo, nada sai e o erro é
/// `TimedOut`.
pub struct FocusedKeys<'a> {
    pub keys: &'a (dyn KeySink + Sync),
    pub gate: &'a FocusGate,
    pub timeout: Duration,
}

impl std::fmt::Debug for FocusedKeys<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FocusedKeys")
            .field("gate", &self.gate)
            .finish_non_exhaustive()
    }
}

impl KeySink for FocusedKeys<'_> {
    fn send_combo(&self, combo: &str) -> io::Result<()> {
        if !self.gate.wait_released(self.timeout) {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.keys.send_combo(combo)
    }
}
