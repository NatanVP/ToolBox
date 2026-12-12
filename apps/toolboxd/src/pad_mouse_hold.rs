//! Pedidos do modo mouse do controle feitos pelas ferramentas.
//!
//! Toda ferramenta que precisa do mouse (recortes, imagem fixada, cartões e janelas do
//! ToolBox) pega um [`PadMouseGuard`] ao abrir. O `Drop` do guarda solta o pedido em qualquer
//! desfecho: fechar, Esc, erro, cancelamento, janela morta ou pânico da thread. A contagem é
//! por fonte ([`PadTool`]): duas janelas da mesma fonte só soltam o modo quando a última cai, e
//! o modo só volta ao estado anterior depois que nenhuma fonte (nem o liga/desliga manual)
//! mantém o pedido, regra que o laço do controle aplica em `MouseSource`.
//!
//! O registro só age com `[gamepad.mouse] auto = true` e um controle conectado: fora disso o
//! guarda nasce inerte e não pede nada. Não há polling: quem fecha a ferramenta solta o guarda.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use toolbox_linux::gamepad::{MouseModePort, MouseSource};

/// Quem está pedindo o modo mouse. O número vira `MouseSource::Tool`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PadTool {
    /// Recorte de captura, OCR, fixar, conta-gotas e a seleção de "Perguntar sobre a tela".
    Capture = 10,
    /// Imagem fixada na tela.
    Pin = 11,
    /// Cartão "Perguntar sobre a tela" com a resposta.
    ScreenAsk = 12,
    /// Janela do histórico de clipboard ou das frases.
    ClipWindow = 13,
    /// Cartão de prévia (texto com IA e ditado) e "Pedir à IA".
    Card = 14,
    /// Estúdio aberto pelo daemon.
    Studio = 15,
}

impl PadTool {
    fn source(self) -> MouseSource {
        MouseSource::Tool(self as u32)
    }
}

/// Para onde vão os pedidos (o controle de verdade, ou um falso nos testes).
pub trait ModeSink: Send + Sync {
    /// Há um controle conectado?
    fn connected(&self) -> bool;
    fn set(&self, source: MouseSource, on: bool);
}

impl ModeSink for MouseModePort {
    fn connected(&self) -> bool {
        MouseModePort::connected(self)
    }
    fn set(&self, source: MouseSource, on: bool) {
        self.set_mouse_mode(source, on);
    }
}

struct Inner {
    sink: Arc<dyn ModeSink>,
    /// `[gamepad.mouse] auto`.
    auto: AtomicBool,
    counts: Mutex<BTreeMap<PadTool, u32>>,
}

/// Registro de pedidos. Clonável (um `Arc`).
#[derive(Clone)]
pub struct PadMouseHold(Arc<Inner>);

impl std::fmt::Debug for PadMouseHold {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PadMouseHold").finish_non_exhaustive()
    }
}

impl PadMouseHold {
    pub fn new(sink: Arc<dyn ModeSink>, auto: bool) -> Self {
        Self(Arc::new(Inner {
            sink,
            auto: AtomicBool::new(auto),
            counts: Mutex::new(BTreeMap::new()),
        }))
    }

    /// Recarga do `[gamepad.mouse] auto`. Guardas já emitidos continuam valendo até caírem.
    pub fn set_auto(&self, auto: bool) {
        self.0.auto.store(auto, Ordering::Release);
    }

    /// Pega o pedido de `tool`. `None` quando o modo automático está desligado ou não há
    /// controle conectado.
    pub fn acquire(&self, tool: PadTool) -> Option<PadMouseGuard> {
        if !self.0.auto.load(Ordering::Acquire) || !self.0.sink.connected() {
            return None;
        }
        let mut counts = self.0.counts.lock().unwrap_or_else(PoisonError::into_inner);
        let count = counts.entry(tool).or_insert(0);
        *count += 1;
        if *count == 1 {
            self.0.sink.set(tool.source(), true);
        }
        Some(PadMouseGuard {
            hold: self.clone(),
            tool,
        })
    }

    fn release(&self, tool: PadTool) {
        let mut counts = self.0.counts.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(count) = counts.get_mut(&tool) else {
            return;
        };
        *count -= 1;
        if *count == 0 {
            counts.remove(&tool);
            self.0.sink.set(tool.source(), false);
        }
    }
}

/// O pedido de uma ferramenta; o `Drop` o solta.
#[must_use = "o pedido some assim que o guarda cai"]
pub struct PadMouseGuard {
    hold: PadMouseHold,
    tool: PadTool,
}

impl std::fmt::Debug for PadMouseGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PadMouseGuard")
            .field("tool", &self.tool)
            .finish()
    }
}

impl Drop for PadMouseGuard {
    fn drop(&mut self) {
        self.hold.release(self.tool);
    }
}

static GLOBAL: OnceLock<PadMouseHold> = OnceLock::new();

/// Liga o registro do processo (uma vez, na partida do daemon).
pub fn install(hold: PadMouseHold) {
    let _ = GLOBAL.set(hold);
}

/// Pede o modo mouse para `tool`. Sem registro instalado (testes, daemon sem controle) devolve
/// `None`.
pub fn hold(tool: PadTool) -> Option<PadMouseGuard> {
    GLOBAL.get().and_then(|h| h.acquire(tool))
}

/// Recarga do `[gamepad.mouse] auto` do registro do processo.
pub fn set_auto(auto: bool) {
    if let Some(h) = GLOBAL.get() {
        h.set_auto(auto);
    }
}

/// Fábrica no formato que o `toolbox-linux` aceita (`Progress`): cada chamada pega um guarda
/// que vive no `Box`.
pub fn factory(tool: PadTool) -> Arc<dyn Fn() -> Box<dyn Send> + Send + Sync> {
    Arc::new(move || Box::new(hold(tool)) as Box<dyn Send>)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[derive(Default)]
    struct Fake {
        connected: AtomicBool,
        on: Mutex<BTreeSet<MouseSource>>,
        calls: Mutex<Vec<(MouseSource, bool)>>,
    }

    impl ModeSink for Fake {
        fn connected(&self) -> bool {
            self.connected.load(Ordering::Acquire)
        }
        fn set(&self, source: MouseSource, on: bool) {
            self.calls.lock().unwrap().push((source, on));
            let mut set = self.on.lock().unwrap();
            if on {
                set.insert(source);
            } else {
                set.remove(&source);
            }
        }
    }

    fn rig(auto: bool, connected: bool) -> (PadMouseHold, Arc<Fake>) {
        let fake = Arc::new(Fake::default());
        fake.connected.store(connected, Ordering::Release);
        (PadMouseHold::new(fake.clone(), auto), fake)
    }

    fn active(fake: &Fake) -> usize {
        fake.on.lock().unwrap().len()
    }

    #[test]
    fn guard_asks_on_open_and_releases_on_drop() {
        let (hold, fake) = rig(true, true);
        let guard = hold.acquire(PadTool::Capture).expect("guarda");
        assert_eq!(active(&fake), 1);
        drop(guard);
        assert_eq!(active(&fake), 0);
    }

    #[test]
    fn same_source_is_counted_and_only_last_drop_releases() {
        let (hold, fake) = rig(true, true);
        let a = hold.acquire(PadTool::ClipWindow).unwrap();
        let b = hold.acquire(PadTool::ClipWindow).unwrap();
        assert_eq!(fake.calls.lock().unwrap().len(), 1, "um pedido só");
        drop(a);
        assert_eq!(active(&fake), 1, "a segunda janela ainda segura");
        drop(b);
        assert_eq!(active(&fake), 0);
    }

    #[test]
    fn different_sources_are_independent() {
        let (hold, fake) = rig(true, true);
        let pin = hold.acquire(PadTool::Pin).unwrap();
        let capture = hold.acquire(PadTool::Capture).unwrap();
        assert_eq!(active(&fake), 2);
        drop(capture);
        assert_eq!(
            *fake.on.lock().unwrap(),
            BTreeSet::from([PadTool::Pin.source()])
        );
        drop(pin);
        assert_eq!(active(&fake), 0);
    }

    #[test]
    fn error_and_cancel_paths_release_the_request() {
        let (hold, fake) = rig(true, true);
        // Erro: a ferramenta sai cedo com `?` e o guarda cai com o escopo.
        let failing = |hold: &PadMouseHold| -> Result<(), &'static str> {
            let _guard = hold.acquire(PadTool::Capture);
            Err("portal recusou")
        };
        assert!(failing(&hold).is_err());
        assert_eq!(active(&fake), 0);
        // Pânico da thread da ferramenta.
        let h = hold.clone();
        let joined = std::thread::spawn(move || {
            let _guard = h.acquire(PadTool::Card);
            panic!("thread da janela morreu");
        })
        .join();
        assert!(joined.is_err());
        assert_eq!(active(&fake), 0);
    }

    #[test]
    fn does_nothing_when_auto_is_off_or_no_pad() {
        let (hold, fake) = rig(false, true);
        assert!(hold.acquire(PadTool::Card).is_none());
        assert!(fake.calls.lock().unwrap().is_empty());
        let (hold, fake) = rig(true, false);
        assert!(hold.acquire(PadTool::Card).is_none());
        assert!(fake.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn auto_can_be_toggled_and_live_guards_still_release() {
        let (hold, fake) = rig(true, true);
        let guard = hold.acquire(PadTool::Pin).unwrap();
        hold.set_auto(false);
        assert!(hold.acquire(PadTool::Pin).is_none());
        drop(guard);
        assert_eq!(active(&fake), 0);
        hold.set_auto(true);
        assert!(hold.acquire(PadTool::Pin).is_some());
    }

    #[test]
    fn factory_box_releases_when_dropped() {
        let (hold, fake) = rig(true, true);
        let boxed: Box<dyn Send> = Box::new(hold.acquire(PadTool::Capture));
        assert_eq!(active(&fake), 1);
        drop(boxed);
        assert_eq!(active(&fake), 0);
    }
}
