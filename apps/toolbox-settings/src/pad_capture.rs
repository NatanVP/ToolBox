//! Gravação de botões do controle: uma por vez na janela inteira.
//!
//! Cada gravação (gatilho do menu, Alt+Tab, liga/desliga do modo mouse, botão da tabela do
//! modo mouse e botão de um item do menu) lê o controle numa thread, só para leitura e só
//! enquanto espera. Duas gravações esperando ao mesmo tempo leriam o mesmo aperto e gravariam
//! o botão em dois campos; por isso começar uma cancela a que esperava: o `cancel` dela roda
//! e o resultado que a thread dela trouxer depois é descartado.

use eframe::egui;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

/// Quanto tempo uma gravação espera o botão ser apertado.
pub const RECORD_TIMEOUT: Duration = Duration::from_secs(10);

/// Que botões a gravação aceita (ver `toolbox_linux::gamepad`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureKind {
    /// Qualquer botão (gatilho do menu, liga/desliga do modo mouse).
    Any,
    /// Botão do Alt+Tab, sem o gatilho do menu.
    Switcher { trigger: u16 },
    /// Atalho (item do menu, tabela do modo mouse), sem o gatilho do menu.
    Shortcut { trigger: u16 },
}

/// Resultado de uma leitura: o botão, nenhum (tempo esgotado) ou o erro de abrir o controle.
pub type CaptureResult = std::io::Result<Option<u16>>;

type Backend = Arc<dyn Fn(CaptureKind) -> CaptureResult + Send + Sync>;
type Cancel = Box<dyn FnOnce() + Send>;

/// A gravação que espera agora: a geração dela e como cancelá-la.
#[derive(Default)]
struct Slot {
    generation: u64,
    cancel: Option<Cancel>,
}

#[derive(Clone)]
struct Shared {
    slot: Arc<Mutex<Slot>>,
    backend: Backend,
}

fn real_backend() -> Backend {
    Arc::new(|kind| match kind {
        CaptureKind::Any => toolbox_linux::gamepad::capture_button(RECORD_TIMEOUT),
        CaptureKind::Switcher { trigger } => {
            toolbox_linux::gamepad::capture_switcher_button(RECORD_TIMEOUT, trigger)
        }
        CaptureKind::Shortcut { trigger } => {
            toolbox_linux::gamepad::capture_shortcut_button(RECORD_TIMEOUT, trigger)
        }
    })
}

/// Nos testes, nada abre o controle de verdade: sem leitor próprio, "nenhum botão".
fn default_backend() -> Backend {
    if cfg!(test) {
        Arc::new(|_| Ok(None))
    } else {
        real_backend()
    }
}

fn shared(ctx: &egui::Context) -> Shared {
    ctx.data_mut(|d| {
        d.get_temp_mut_or_insert_with(egui::Id::unique("toolbox-pad-capture"), || Shared {
            slot: Arc::default(),
            backend: default_backend(),
        })
        .clone()
    })
}

/// Começa uma gravação: cancela a que esperava (roda o `cancel` dela) e espera, numa thread,
/// o botão. `deliver` recebe o resultado só se nenhuma outra gravação começou depois; o
/// `cancel` desta roda se outra começar antes do aperto.
pub fn start(
    ctx: &egui::Context,
    kind: CaptureKind,
    cancel: impl FnOnce() + Send + 'static,
    deliver: impl FnOnce(CaptureResult) + Send + 'static,
) {
    let shared = shared(ctx);
    let generation = {
        let mut slot = shared.slot.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(previous) = slot.cancel.take() {
            previous();
        }
        slot.generation += 1;
        slot.cancel = Some(Box::new(cancel));
        slot.generation
    };
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let result = (shared.backend)(kind);
        {
            let mut slot = shared.slot.lock().unwrap_or_else(PoisonError::into_inner);
            if slot.generation != generation {
                return;
            }
            slot.cancel = None;
            deliver(result);
        }
        ctx.request_repaint();
    });
}

/// O botão lido, ou o aviso que a tela mostra quando nada foi lido.
pub fn outcome(result: CaptureResult) -> Result<u16, String> {
    match result {
        Ok(Some(code)) => Ok(code),
        Ok(None) => Err("Nenhum botão foi apertado.".into()),
        Err(e) => Err(format!("Controle não encontrado: {e}")),
    }
}

/// Nos testes: troca o leitor do controle desta janela.
#[cfg(test)]
pub fn set_backend(
    ctx: &egui::Context,
    backend: impl Fn(CaptureKind) -> CaptureResult + Send + Sync + 'static,
) {
    let mut shared = shared(ctx);
    shared.backend = Arc::new(backend);
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique("toolbox-pad-capture"), shared));
}

/// Nos testes: um leitor que devolve o botão mandado pelo canal (cada gravação espera um).
#[cfg(test)]
pub fn channel_backend(ctx: &egui::Context) -> std::sync::mpsc::Sender<CaptureResult> {
    let (tx, rx) = std::sync::mpsc::channel::<CaptureResult>();
    let rx = Mutex::new(rx);
    set_backend(ctx, move |_| {
        rx.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .recv()
            .unwrap_or(Ok(None))
    });
    tx
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn wait_for(rx: &mpsc::Receiver<&'static str>) -> &'static str {
        rx.recv_timeout(Duration::from_secs(5)).expect("evento")
    }

    #[test]
    fn starting_a_capture_cancels_the_waiting_one_and_drops_its_result() {
        let ctx = egui::Context::default();
        let press = channel_backend(&ctx);
        let (tx, rx) = mpsc::channel();
        let (a_cancel, a_got) = (tx.clone(), tx.clone());
        start(
            &ctx,
            CaptureKind::Any,
            move || a_cancel.send("a cancelada").unwrap(),
            move |_| a_got.send("a gravou").unwrap(),
        );
        let (b_cancel, b_got) = (tx.clone(), tx.clone());
        start(
            &ctx,
            CaptureKind::Shortcut { trigger: 0x13a },
            move || b_cancel.send("b cancelada").unwrap(),
            move |r| {
                assert_eq!(r.unwrap(), Some(0x133));
                b_got.send("b gravou").unwrap()
            },
        );
        assert_eq!(wait_for(&rx), "a cancelada");
        // Um aperto só: as duas threads leem, mas só a gravação atual recebe.
        press.send(Ok(Some(0x133))).unwrap();
        press.send(Ok(Some(0x133))).unwrap();
        assert_eq!(wait_for(&rx), "b gravou");
        assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());
    }

    #[test]
    fn a_finished_capture_is_not_cancelled_by_the_next() {
        let ctx = egui::Context::default();
        let press = channel_backend(&ctx);
        let (tx, rx) = mpsc::channel();
        let (a_cancel, a_got) = (tx.clone(), tx.clone());
        start(
            &ctx,
            CaptureKind::Any,
            move || a_cancel.send("a cancelada").unwrap(),
            move |_| a_got.send("a gravou").unwrap(),
        );
        press.send(Ok(Some(0x133))).unwrap();
        assert_eq!(wait_for(&rx), "a gravou");
        start(&ctx, CaptureKind::Any, || {}, |_| {});
        assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());
    }
}
