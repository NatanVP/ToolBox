//! Monitor de clipboard por `ext_data_control_v1` (somente observação).
//!
//! Thread própria com conexão Wayland própria: `poll(2)` sem prazo enquanto nada é lido; só
//! há prazo enquanto um pipe de transferência está pendente. A PRIMARY é ignorada, valores
//! marcados com `x-kde-passwordManagerHint=secret` nunca são lidos e o conteúdo jamais vai
//! para o log (só contagens e tamanhos).
//!
//! A mesma conexão também **oferece** a seleção ([`ClipboardMonitor::set_selection`]): é o
//! "colar" do histórico. A oferta atende os `send` de outros clientes até ser substituída
//! (`cancelled`), cada escrita numa thread curta com prazo, sem travar o monitor.

use std::collections::VecDeque;
use std::io;
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_display::WlDisplay;
use wayland_client::protocol::{wl_callback::WlCallback, wl_registry::WlRegistry, wl_seat::WlSeat};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, event_created_child};
use wayland_protocols::ext::data_control::v1::client::{
    ext_data_control_device_v1::{self, ExtDataControlDeviceV1},
    ext_data_control_manager_v1::ExtDataControlManagerV1,
    ext_data_control_offer_v1::{self, ExtDataControlOfferV1},
    ext_data_control_source_v1::{self, ExtDataControlSourceV1},
};

use crate::sys::{self, EventFd};

/// Limite de texto (2 MiB, conforme a pesquisa 11 §4).
pub const MAX_TEXT_BYTES: usize = 2 * 1024 * 1024;
/// Limite de imagem (10 MiB).
pub const MAX_IMAGE_BYTES: usize = 10 * 1024 * 1024;
const MAX_HINT_BYTES: usize = 64;
/// Prazo de cada transferência por pipe.
const READ_TIMEOUT: Duration = Duration::from_secs(3);
/// Prazo de cada escrita para quem cola a nossa seleção.
const WRITE_TIMEOUT: Duration = Duration::from_secs(3);

const HINT_MIME: &str = "x-kde-passwordManagerHint";
const TEXT_MIMES: [&str; 2] = ["text/plain;charset=utf-8", "text/plain"];
const IMAGE_MIMES: [&str; 2] = ["image/png", "image/jpeg"];
const URI_LIST_MIME: &str = "text/uri-list";
/// Imagens que as ferramentas de imagem aceitam direto do clipboard, em ordem de preferência.
const TOOL_IMAGE_MIMES: [&str; 3] = ["image/png", "image/jpeg", "image/webp"];
/// Limite da imagem lida do clipboard pelas ferramentas (uma captura 4K em PNG passa de 10 MiB).
pub const MAX_TOOL_IMAGE_BYTES: usize = 32 * 1024 * 1024;

/// Uma mudança da seleção CLIPBOARD.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipEvent {
    /// Todos os MIME oferecidos pela origem.
    pub mimes: Vec<String>,
    /// Texto, se oferecido, UTF-8 válido e dentro do limite.
    pub text: Option<String>,
    /// `(mime, bytes)` de PNG/JPEG dentro do limite.
    pub image: Option<(String, Vec<u8>)>,
    /// Origem marcou o conteúdo como segredo: texto e imagem nunca são lidos.
    pub secret: bool,
}

/// MIME de texto oferecidos ao colar com formatação (os aliases que apps X11/GTK/Qt pedem).
pub const TEXT_OFFER_MIMES: [&str; 5] = [
    "text/plain;charset=utf-8",
    "text/plain",
    "UTF8_STRING",
    "STRING",
    "TEXT",
];
/// MIME oferecidos ao "colar sem formatação": só `text/plain`.
pub const PLAIN_OFFER_MIMES: [&str; 2] = ["text/plain;charset=utf-8", "text/plain"];

/// Conteúdo que o ToolBox oferece como seleção CLIPBOARD: os mesmos bytes em todos os MIME, ou
/// bytes próprios por MIME ([`SelectionContent::from_parts`], a restauração de um clipboard
/// salvo pela seleção de texto).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectionContent {
    mimes: Vec<String>,
    /// Paralelo a `mimes`.
    data: Vec<Arc<[u8]>>,
}

impl SelectionContent {
    /// Texto com todos os aliases de [`TEXT_OFFER_MIMES`].
    pub fn text(text: &str) -> Self {
        Self::with_mimes(&TEXT_OFFER_MIMES, Arc::from(text.as_bytes()))
    }

    /// Texto com a dica `x-kde-passwordManagerHint=secret`: o Klipper e o histórico do ToolBox
    /// não o guardam (resultado de uma prévia de voz, que não deve ir para o histórico nem o disco).
    pub fn private_text(text: &str) -> Self {
        sequence_content(Self::text(text))
    }

    /// Texto só como `text/plain` ([`PLAIN_OFFER_MIMES`]).
    pub fn plain_text(text: &str) -> Self {
        Self::with_mimes(&PLAIN_OFFER_MIMES, Arc::from(text.as_bytes()))
    }

    /// Imagem como foi guardada (`image/png` ou `image/jpeg`).
    pub fn image(mime: &str, data: Arc<[u8]>) -> Self {
        Self {
            mimes: vec![mime.to_owned()],
            data: vec![data],
        }
    }

    /// Cada MIME com os seus bytes (MIME repetido: vale o primeiro).
    pub fn from_parts(parts: Vec<(String, Arc<[u8]>)>) -> Self {
        let mut content = Self {
            mimes: Vec::with_capacity(parts.len()),
            data: Vec::with_capacity(parts.len()),
        };
        for (mime, data) in parts {
            if !content.mimes.contains(&mime) {
                content.mimes.push(mime);
                content.data.push(data);
            }
        }
        content
    }

    fn with_mimes(mimes: &[&str], data: Arc<[u8]>) -> Self {
        Self {
            mimes: mimes.iter().map(|m| (*m).to_owned()).collect(),
            data: vec![data; mimes.len()],
        }
    }

    pub fn mimes(&self) -> &[String] {
        &self.mimes
    }

    /// Bytes da maior parte (os aliases de texto compartilham os mesmos bytes).
    pub fn len(&self) -> usize {
        self.data.iter().map(|d| d.len()).max().unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Bytes oferecidos em `mime`.
    pub fn get(&self, mime: &str) -> Option<&[u8]> {
        let i = self.mimes.iter().position(|m| m == mime)?;
        self.data.get(i).map(|d| &d[..])
    }
}

impl SelectionContent {
    /// Cada MIME com os seus bytes.
    pub(crate) fn into_parts(self) -> Vec<(String, Arc<[u8]>)> {
        self.mimes.into_iter().zip(self.data).collect()
    }
}

/// O que o ToolBox está oferecendo agora, para quem precisa do próprio clipboard sem lê-lo pelo
/// compositor. Cada oferta tem um número: o `cancelled` de uma antiga não apaga a atual.
#[derive(Default)]
pub(crate) struct Owned {
    last: u64,
    current: Option<(u64, SelectionContent)>,
    /// A oferta atual é um item da sequência: o clipboard "de antes" dela.
    before: Option<Option<SelectionContent>>,
}

impl std::fmt::Debug for Owned {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Nunca o conteúdo.
        f.debug_struct("Owned")
            .field("offer", &self.last)
            .finish_non_exhaustive()
    }
}

impl Owned {
    pub(crate) fn set(&mut self, content: SelectionContent) -> u64 {
        self.last += 1;
        self.current = Some((self.last, content));
        self.before = None;
        self.last
    }

    pub(crate) fn set_sequence(
        &mut self,
        content: SelectionContent,
        before: Option<SelectionContent>,
    ) -> u64 {
        let id = self.set(content);
        self.before = Some(before);
        id
    }

    fn cancelled(&mut self, id: u64) {
        if self.current.as_ref().is_some_and(|(now, _)| *now == id) {
            self.current = None;
            self.before = None;
        }
    }

    /// O que está de fato oferecido ao compositor.
    pub(crate) fn offered(&self) -> Option<SelectionContent> {
        self.current.as_ref().map(|(_, c)| c.clone())
    }

    /// O que o ToolBox considera ser o clipboard: quem o usa por um momento (ferramenta de
    /// texto, reserva por Ctrl+C) salva e devolve isto. Durante a sequência é o de antes dela,
    /// ou vazio; nunca o item.
    pub(crate) fn content(&self) -> Option<SelectionContent> {
        match (&self.current, &self.before) {
            (Some(_), Some(before)) => Some(
                before
                    .clone()
                    .unwrap_or_else(|| SelectionContent::from_parts(Vec::new())),
            ),
            _ => self.offered(),
        }
    }
}

fn lock_owned(owned: &Mutex<Owned>) -> std::sync::MutexGuard<'_, Owned> {
    // Um pânico com o lock na mão não deixa o estado inconsistente.
    owned
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

// ------------------------------------------------------------------------------ sequência
//
// "Colar em sequência" sem ler o teclado: cada pedido de conteúdo (`send`) é uma colagem.
//
// Medição no KDE Plasma 6 Wayland com o Klipper ligado (2026-12-08, texto fictício, contando
// só MIME e instante de cada `send`):
// - oferta de texto comum: 2 pedidos de `text/plain;charset=utf-8` sozinhos, até 1 ms depois
//   do `set_selection`, sem ninguém colar;
// - oferta com `x-kde-passwordManagerHint=secret`: 3 pedidos só da dica (um deles do nosso
//   monitor) e nenhum de texto, em 2 s;
// - cada `wl-paste` depois disso: exatamente 1 pedido de texto.
// Daí a regra: a oferta leva a dica (de quebra, os itens não entram em histórico nenhum), o
// pedido da dica não conta, o que chega em até [`SEQ_SETTLE`] depois de oferecer não conta
// (gerenciador que ignore a dica) e os demais viram uma colagem só depois de [`SEQ_QUIET`] sem
// pedido novo (um app que pede vários MIME).
//
// O primeiro item é oferecido desarmado e só arma no instante do atalho (depois da espera pelo
// foco): um app que lê o clipboard ao ganhar foco não conta.
//
// Limites da regra:
// - um Ctrl+V a menos de 150 ms da oferta nova cola o próximo item sem avançar;
// - dois Ctrl+V a menos de 300 ms um do outro colam o mesmo item;
// - durante a sequência, quem lê o clipboard pelo compositor e respeita a dica
//   (`selection::read_clipboard_text`: KRunner, `{clipboard}` das frases, reserva da IA) não vê
//   texto nenhum.

/// Pedidos logo depois de oferecer são leitura automática, não colagem.
pub const SEQ_SETTLE: Duration = Duration::from_millis(150);
/// Silêncio que fecha o grupo de pedidos de uma colagem.
pub const SEQ_QUIET: Duration = Duration::from_millis(300);

/// O que aconteceu com uma oferta da sequência ([`ClipboardMonitor::offer_sequence`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeqEvent {
    /// O item foi colado (`requests` pedidos agrupados nesta colagem).
    Pasted { requests: u32 },
    /// Outra cópia tomou o clipboard antes de o item ser colado.
    Lost,
}

/// Chamado na thread do monitor (não pode bloquear): uma colagem no máximo, e ainda
/// [`SeqEvent::Lost`] se o clipboard for tomado antes da oferta seguinte.
pub type SeqNotify = Box<dyn Fn(SeqEvent) + Send>;

/// Um item a oferecer ([`ClipboardMonitor::offer_sequence`]).
pub struct SeqOffer {
    pub content: SelectionContent,
    /// O clipboard de antes da sequência (`None`: nada a devolver).
    pub before: Option<SelectionContent>,
    /// Quanto ignorar pedidos depois de oferecer ([`SEQ_SETTLE`]). `None`: desarmada, até
    /// [`ClipboardMonitor::arm_sequence`].
    pub settle: Option<Duration>,
    /// Só oferecer se o clipboard ainda é o item anterior da sequência.
    pub follow: bool,
    pub notify: SeqNotify,
}

impl std::fmt::Debug for SeqOffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SeqOffer")
            .field("bytes", &self.content.len())
            .field("follow", &self.follow)
            .finish_non_exhaustive()
    }
}

/// Regra de agrupamento dos pedidos de uma oferta.
#[derive(Debug)]
struct PasteGate {
    armed_at: Option<Instant>,
    last: Option<Instant>,
    requests: u32,
}

impl PasteGate {
    fn new(offered: Instant, settle: Option<Duration>) -> Self {
        Self {
            armed_at: settle.map(|settle| offered + settle),
            last: None,
            requests: 0,
        }
    }

    /// O atalho de colar vai sair agora.
    fn arm(&mut self, now: Instant) {
        self.armed_at = Some(self.armed_at.map_or(now, |at| at.min(now)));
    }

    /// Um pedido de `mime` em `now`; `true` se conta para a colagem.
    fn request(&mut self, mime: &str, now: Instant) -> bool {
        if mime == HINT_MIME || self.armed_at.is_none_or(|at| now < at) {
            return false;
        }
        self.last = Some(now);
        self.requests += 1;
        true
    }

    /// Quando a colagem em curso termina (`None`: ninguém colou ainda).
    fn due(&self) -> Option<Instant> {
        self.last.map(|last| last + SEQ_QUIET)
    }

    fn requests(&self) -> u32 {
        self.requests
    }
}

struct Watch {
    id: u64,
    gate: PasteGate,
    notify: SeqNotify,
    /// A colagem já foi avisada; a vigia fica para ainda perceber a perda do clipboard.
    pasted: bool,
}

/// A vigia do item oferecido. Existe enquanto o clipboard é um item da sequência.
#[derive(Default)]
struct SeqSlot(Option<Watch>);

impl SeqSlot {
    fn arm_offer(&mut self, id: u64, settle: Option<Duration>, now: Instant, notify: SeqNotify) {
        self.0 = Some(Watch {
            id,
            gate: PasteGate::new(now, settle),
            notify,
            pasted: false,
        });
    }

    fn arm_now(&mut self, now: Instant) {
        if let Some(watch) = &mut self.0 {
            watch.gate.arm(now);
        }
    }

    fn request(&mut self, id: u64, mime: &str, now: Instant) {
        if let Some(watch) = self.0.as_mut().filter(|w| w.id == id && !w.pasted) {
            watch.gate.request(mime, now);
        }
    }

    fn due(&self) -> Option<Instant> {
        self.0.as_ref().filter(|w| !w.pasted)?.gate.due()
    }

    fn finish(&mut self, now: Instant) {
        if self.due().is_some_and(|due| now >= due)
            && let Some(watch) = &mut self.0
        {
            watch.pasted = true;
            let requests = watch.gate.requests();
            (watch.notify)(SeqEvent::Pasted { requests });
        }
    }

    /// O clipboard deixou de ser o item: cancelado (`Some(oferta)`) ou trocado por nós (`None`).
    fn lost(&mut self, cancelled: Option<u64>) {
        if self
            .0
            .as_ref()
            .is_some_and(|w| cancelled.is_none_or(|id| id == w.id))
            && let Some(watch) = self.0.take()
        {
            (watch.notify)(SeqEvent::Lost);
        }
    }

    fn owns(&self) -> bool {
        self.0.is_some()
    }
}

/// O que deixar no clipboard quando a sequência acaba: o de antes; sem ele, o item atual sem a
/// dica, para não ficar um "segredo" que ninguém consegue ler.
fn ending_content(item: &SelectionContent, before: Option<&SelectionContent>) -> SelectionContent {
    before.cloned().unwrap_or_else(|| {
        let mut parts = item.clone().into_parts();
        parts.retain(|(mime, _)| mime != HINT_MIME);
        SelectionContent::from_parts(parts)
    })
}

/// O conteúdo com a dica que mantém o Klipper longe do texto.
fn sequence_content(content: SelectionContent) -> SelectionContent {
    let mut parts = content.into_parts();
    parts.push((HINT_MIME.to_owned(), Arc::from(&b"secret"[..])));
    SelectionContent::from_parts(parts)
}

/// Pedido à thread do monitor.
enum Command {
    /// Oferece o conteúdo e responde depois que o compositor processou o `set_selection`.
    SetSelection(SelectionContent, SyncSender<()>),
    /// Como [`Command::SetSelection`], vigiando quem pede o conteúdo.
    /// O `AtomicBool` vira `true` se `follow` recusou a oferta.
    OfferSequence(SeqOffer, Arc<AtomicBool>, SyncSender<()>),
    ArmSequence(SyncSender<()>),
    /// O `AtomicBool` vira `true` se o clipboard ainda era da sequência e foi devolvido.
    EndSequence(Arc<AtomicBool>, SyncSender<()>),
    /// Esvazia a PRIMARY e responde depois que o compositor processou o pedido.
    ClearPrimary(SyncSender<()>),
}

/// Dono da thread do monitor; o `Drop` a encerra.
#[derive(Debug)]
pub struct ClipboardMonitor {
    stop: Arc<EventFd>,
    wake: Arc<EventFd>,
    commands: Sender<Command>,
    thread: Option<JoinHandle<()>>,
    /// Trocas da seleção CLIPBOARD vistas pelo monitor ([`ClipboardMonitor::selection_changes`]).
    changes: Arc<AtomicU64>,
    /// Trocas da PRIMARY vistas pelo monitor ([`ClipboardMonitor::primary_changes`]).
    primary_changes: Arc<AtomicU64>,
    owned: Arc<Mutex<Owned>>,
}

impl std::fmt::Debug for Command {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Nunca o conteúdo: só o tamanho.
        match self {
            Command::OfferSequence(offer, ..) => f
                .debug_struct("OfferSequence")
                .field("bytes", &offer.content.len())
                .field("follow", &offer.follow)
                .finish_non_exhaustive(),
            Command::ArmSequence(_) => f.write_str("ArmSequence"),
            Command::EndSequence(..) => f.write_str("EndSequence"),
            Command::SetSelection(content, _) => f
                .debug_struct("SetSelection")
                .field("mimes", &content.mimes.len())
                .field("bytes", &content.len())
                .finish(),
            Command::ClearPrimary(_) => f.write_str("ClearPrimary"),
        }
    }
}

impl ClipboardMonitor {
    /// Conecta ao compositor e começa a observar. Sem `ext_data_control_manager_v1` (ou sem
    /// seat) devolve `Err`: o chamador registra `DaemonEvent::IntegrationError` e desliga o
    /// histórico.
    pub fn spawn(tx: Sender<ClipEvent>) -> io::Result<Self> {
        Self::spawn_mode(tx, false)
    }

    fn spawn_mode(tx: Sender<ClipEvent>, files_only: bool) -> io::Result<Self> {
        let connection = Connection::connect_to_env().map_err(io_error)?;
        let (globals, mut queue) = registry_queue_init::<State>(&connection).map_err(io_error)?;
        let qh = queue.handle();
        let manager: ExtDataControlManagerV1 = globals.bind(&qh, 1..=1, ()).map_err(|_| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "o compositor não expõe ext_data_control_manager_v1",
            )
        })?;
        let seat: WlSeat = globals.bind(&qh, 1..=1, ()).map_err(io_error)?;
        let device = manager.get_data_device(&seat, &qh, ());
        let changes = Arc::new(AtomicU64::new(0));
        let primary_changes = Arc::new(AtomicU64::new(0));
        let owned = Arc::new(Mutex::new(Owned::default()));
        let mut state = State {
            owned: Arc::clone(&owned),
            seq: SeqSlot::default(),
            tx,
            session: None,
            closing: Vec::new(),
            device,
            manager,
            files_only,
            changes: Arc::clone(&changes),
            primary_changes: Arc::clone(&primary_changes),
        };
        // Um roundtrip garante que o device está ativo (e que a seleção atual chega).
        queue.roundtrip(&mut state).map_err(io_error)?;

        let stop = Arc::new(EventFd::new()?);
        let wake = Arc::new(EventFd::new()?);
        let (commands, command_rx) = mpsc::channel();
        let thread_stop = Arc::clone(&stop);
        let thread_wake = Arc::clone(&wake);
        let thread = std::thread::Builder::new()
            .name("toolbox-clipboard".into())
            .spawn(move || {
                let wakeup = Wakeup {
                    fd: &thread_wake,
                    commands: command_rx,
                };
                if let Err(error) = run(&connection, queue, state, &thread_stop, &wakeup) {
                    tracing::warn!(%error, "monitor de clipboard encerrado");
                }
            })?;
        Ok(Self {
            stop,
            wake,
            commands,
            thread: Some(thread),
            changes,
            primary_changes,
            owned,
        })
    }

    /// O conteúdo que o ToolBox está oferecendo como CLIPBOARD agora (`None`: o dono é outro).
    pub fn own_content(&self) -> Option<SelectionContent> {
        lock_owned(&self.owned).content()
    }

    /// Quantas vezes a seleção CLIPBOARD trocou de oferta desde que o monitor começou (cópias
    /// de qualquer app, as do próprio ToolBox e o esvaziamento). Uma cópia nova com o **mesmo**
    /// texto do clipboard anterior também conta: é assim que a reserva por Ctrl+C da seleção
    /// percebe que o app copiou, quando o texto sozinho não mostra diferença.
    pub fn selection_changes(&self) -> u64 {
        self.changes.load(Ordering::Acquire)
    }

    /// Quantas vezes a PRIMARY trocou de oferta (ou foi esvaziada) desde que o monitor começou.
    /// O ToolBox nunca oferece a PRIMARY, só a esvazia: uma troca depois de ler a seleção
    /// significa que alguém (quase sempre o usuário) selecionou outra coisa.
    pub fn primary_changes(&self) -> u64 {
        self.primary_changes.load(Ordering::Acquire)
    }

    /// Torna o ToolBox dono da seleção CLIPBOARD com `content` e espera, até `timeout`, o
    /// compositor processar o pedido (um `wl_display.sync` depois do `set_selection`). Depois
    /// disso um Ctrl+V já lê o conteúdo novo. A oferta vale até outra cópia a substituir.
    pub fn set_selection(&self, content: SelectionContent, timeout: Duration) -> io::Result<()> {
        let (reply, done) = mpsc::sync_channel(1);
        tracing::debug!(
            mimes = content.mimes.len(),
            bytes = content.len(),
            "oferecendo seleção do clipboard"
        );
        self.send(Command::SetSelection(content, reply), &done, timeout)
    }

    /// Oferece um item da sequência (como [`ClipboardMonitor::set_selection`], com a dica de
    /// segredo) e avisa quando ele for colado ou o clipboard for tomado. `Ok(false)`: com
    /// `follow`, o clipboard já não era da sequência e nada foi feito. Um `set_selection`
    /// também avisa [`SeqEvent::Lost`].
    pub fn offer_sequence(&self, mut offer: SeqOffer, timeout: Duration) -> io::Result<bool> {
        offer.content = sequence_content(offer.content);
        let refused = Arc::new(AtomicBool::new(false));
        let (reply, done) = mpsc::sync_channel(1);
        let command = Command::OfferSequence(offer, Arc::clone(&refused), reply);
        self.send(command, &done, timeout)?;
        Ok(!refused.load(Ordering::Acquire))
    }

    /// Arma a vigia do item atual: o atalho de colar vai sair agora.
    pub fn arm_sequence(&self, timeout: Duration) -> io::Result<()> {
        let (reply, done) = mpsc::sync_channel(1);
        self.send(Command::ArmSequence(reply), &done, timeout)
    }

    /// Encerra a sequência. Se o clipboard ainda é o item dela, devolve o de antes (ou deixa o
    /// item sem a dica) e responde `true`; senão não toca no clipboard. A vigia, se houver,
    /// recebe [`SeqEvent::Lost`].
    pub fn end_sequence(&self, timeout: Duration) -> io::Result<bool> {
        let ended = Arc::new(AtomicBool::new(false));
        let (reply, done) = mpsc::sync_channel(1);
        self.send(
            Command::EndSequence(Arc::clone(&ended), reply),
            &done,
            timeout,
        )?;
        Ok(ended.load(Ordering::Acquire))
    }

    /// Esvazia a seleção primária (PRIMARY) e espera, até `timeout`, o compositor processar o
    /// pedido. Usado depois que uma ferramenta de texto substitui a seleção: o texto colado não
    /// fica selecionado, e a PRIMARY antiga faria a próxima ferramenta agir sobre texto que já
    /// não existe. Uma seleção nova do usuário volta a preencher a PRIMARY.
    pub fn clear_primary(&self, timeout: Duration) -> io::Result<()> {
        let (reply, done) = mpsc::sync_channel(1);
        self.send(Command::ClearPrimary(reply), &done, timeout)
    }

    fn send(&self, command: Command, done: &Receiver<()>, timeout: Duration) -> io::Result<()> {
        self.commands
            .send(command)
            .map_err(|_| io::Error::other("monitor de clipboard encerrado"))?;
        self.wake.wake();
        done.recv_timeout(timeout).map_err(|e| match e {
            mpsc::RecvTimeoutError::Timeout => io::Error::new(
                io::ErrorKind::TimedOut,
                "compositor não confirmou a seleção no prazo",
            ),
            mpsc::RecvTimeoutError::Disconnected => {
                io::Error::other("monitor de clipboard encerrado")
            }
        })
    }
}

/// Fila de pedidos da thread e o fd que a acorda.
struct Wakeup<'a> {
    fd: &'a EventFd,
    commands: Receiver<Command>,
}

impl Drop for ClipboardMonitor {
    fn drop(&mut self) {
        self.stop.wake();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn io_error(e: impl std::fmt::Display) -> io::Error {
    io::Error::other(e.to_string())
}

// ------------------------------------------------------------------------------ planejamento

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Hint,
    Text,
    Image,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Job {
    mime: String,
    kind: Kind,
    limit: usize,
}

/// Quais MIME ler, em ordem: dica de segredo, primeiro texto preferido, primeira imagem.
fn plan(mimes: &[String]) -> VecDeque<Job> {
    let has = |m: &str| mimes.iter().any(|x| x == m);
    let mut jobs = VecDeque::new();
    if has(HINT_MIME) {
        jobs.push_back(Job {
            mime: HINT_MIME.into(),
            kind: Kind::Hint,
            limit: MAX_HINT_BYTES,
        });
    }
    if let Some(m) = TEXT_MIMES.iter().find(|m| has(m)) {
        jobs.push_back(Job {
            mime: (*m).into(),
            kind: Kind::Text,
            limit: MAX_TEXT_BYTES,
        });
    }
    if let Some(m) = IMAGE_MIMES.iter().find(|m| has(m)) {
        jobs.push_back(Job {
            mime: (*m).into(),
            kind: Kind::Image,
            limit: MAX_IMAGE_BYTES,
        });
    }
    jobs
}

/// Leitura sob demanda das ferramentas de arquivos: a lista de arquivos (`text/uri-list`)
/// vence; sem ela, a primeira imagem (PNG, JPEG, WebP), como a que o Spectacle copia. Texto
/// nunca é tentado como substituto.
fn plan_files(mimes: &[String]) -> VecDeque<Job> {
    let mut jobs = plan(mimes);
    jobs.retain(|j| j.kind == Kind::Hint);
    if mimes.iter().any(|m| m == URI_LIST_MIME) {
        jobs.push_back(Job {
            mime: URI_LIST_MIME.into(),
            kind: Kind::Text,
            limit: MAX_TEXT_BYTES,
        });
    } else if let Some(m) = TOOL_IMAGE_MIMES
        .iter()
        .find(|m| mimes.iter().any(|x| x == *m))
    {
        jobs.push_back(Job {
            mime: (*m).into(),
            kind: Kind::Image,
            limit: MAX_TOOL_IMAGE_BYTES,
        });
    }
    jobs
}

fn is_secret_hint(bytes: &[u8]) -> bool {
    bytes.trim_ascii() == b"secret"
}

// ------------------------------------------------------------------------------ estado

struct Active {
    rx: OwnedFd,
    buf: Vec<u8>,
    job: Job,
    deadline: Instant,
}

struct Session {
    offer: ExtDataControlOfferV1,
    mimes: Vec<String>,
    jobs: VecDeque<Job>,
    active: Option<Active>,
    secret: bool,
    text: Option<String>,
    image: Option<(String, Vec<u8>)>,
}

struct State {
    tx: Sender<ClipEvent>,
    session: Option<Session>,
    /// Pontas de escrita já enviadas ao compositor; fechadas depois do próximo flush.
    closing: Vec<OwnedFd>,
    device: ExtDataControlDeviceV1,
    manager: ExtDataControlManagerV1,
    files_only: bool,
    changes: Arc<AtomicU64>,
    primary_changes: Arc<AtomicU64>,
    owned: Arc<Mutex<Owned>>,
    seq: SeqSlot,
}

impl State {
    fn command(&mut self, command: Command, qh: &QueueHandle<Self>, display: &WlDisplay) {
        match command {
            Command::SetSelection(content, reply) => {
                // O item da sequência deixa de ser o clipboard: quem vigia precisa saber.
                self.seq.lost(None);
                lock_owned(&self.owned).set(content.clone());
                self.offer(content, false, qh);
                // O `done` só chega depois de o compositor processar tudo o que veio antes.
                display.sync(qh, reply);
            }
            Command::OfferSequence(offer, refused, reply) => {
                if offer.follow && !self.seq.owns() {
                    refused.store(true, Ordering::Release);
                } else {
                    lock_owned(&self.owned).set_sequence(offer.content.clone(), offer.before);
                    let id = self.offer(offer.content, true, qh);
                    self.seq
                        .arm_offer(id, offer.settle, Instant::now(), offer.notify);
                }
                display.sync(qh, reply);
            }
            Command::ArmSequence(reply) => {
                self.seq.arm_now(Instant::now());
                display.sync(qh, reply);
            }
            Command::EndSequence(ended, reply) => {
                let content = {
                    let owned = lock_owned(&self.owned);
                    let before = owned.before.as_ref().and_then(Option::as_ref);
                    owned
                        .offered()
                        .filter(|_| self.seq.owns())
                        .map(|item| ending_content(&item, before))
                };
                // Quem encerrou pode não ser o dono da sequência (histórico desligado): avisar.
                self.seq.lost(None);
                if let Some(content) = content {
                    lock_owned(&self.owned).set(content.clone());
                    self.offer(content, true, qh);
                    ended.store(true, Ordering::Release);
                }
                display.sync(qh, reply);
            }
            Command::ClearPrimary(reply) => {
                self.device.set_primary_selection(None);
                display.sync(qh, reply);
            }
        }
    }

    /// Torna o ToolBox dono do CLIPBOARD com o que acabou de ser registrado em `owned`;
    /// devolve o número da oferta.
    fn offer(
        &mut self,
        content: SelectionContent,
        no_history: bool,
        qh: &QueueHandle<Self>,
    ) -> u64 {
        let mimes = content.mimes.clone();
        let id = lock_owned(&self.owned).last;
        let source = self.manager.create_data_source(qh, (id, content));
        for mime in mimes {
            source.offer(mime);
        }
        source.offer(OWN_MIME.to_owned());
        if no_history {
            source.offer(NO_HISTORY_MIME.to_owned());
        }
        self.device.set_selection(Some(&source));
        id
    }

    fn begin(&mut self, offer: ExtDataControlOfferV1, mimes: Vec<String>) {
        self.abandon();
        let jobs = if self.files_only {
            plan_files(&mimes)
        } else {
            plan(&mimes)
        };
        self.session = Some(Session {
            offer,
            mimes,
            jobs,
            active: None,
            secret: false,
            text: None,
            image: None,
        });
        self.advance();
    }

    /// Descarta a sessão em andamento (nova seleção, ou desligamento).
    fn abandon(&mut self) {
        if let Some(session) = self.session.take() {
            session.offer.destroy();
        }
    }

    /// Inicia a próxima leitura, ou conclui a sessão quando não resta nenhuma.
    fn advance(&mut self) {
        loop {
            let Some(session) = self.session.as_mut() else {
                return;
            };
            if session.active.is_some() {
                return;
            }
            let Some(job) = session.jobs.pop_front() else {
                self.finish();
                return;
            };
            match open_pipe() {
                Ok((rx, tx)) => {
                    session.offer.receive(job.mime.clone(), tx.as_fd());
                    self.closing.push(tx);
                    session.active = Some(Active {
                        rx,
                        buf: Vec::new(),
                        job,
                        deadline: Instant::now() + READ_TIMEOUT,
                    });
                    return;
                }
                Err(error) => {
                    tracing::warn!(%error, "pipe do clipboard indisponível; item ignorado");
                }
            }
        }
    }

    fn finish(&mut self) {
        let Some(session) = self.session.take() else {
            return;
        };
        session.offer.destroy();
        tracing::debug!(
            mimes = session.mimes.len(),
            secret = session.secret,
            text_bytes = session.text.as_ref().map_or(0, String::len),
            image_bytes = session.image.as_ref().map_or(0, |(_, b)| b.len()),
            "seleção do clipboard lida"
        );
        let event = ClipEvent {
            mimes: session.mimes,
            text: session.text,
            image: session.image,
            secret: session.secret,
        };
        // Receptor fechado: o daemon está encerrando; nada a fazer.
        let _ = self.tx.send(event);
    }

    /// Conclui o trabalho ativo com o conteúdo lido (`None` = descartado).
    fn complete(&mut self, data: Option<Vec<u8>>) {
        if let Some(session) = self.session.as_mut()
            && let Some(active) = session.active.take()
            && let Some(data) = data
        {
            match active.job.kind {
                Kind::Hint => {
                    if is_secret_hint(&data) {
                        session.secret = true;
                        session.jobs.clear();
                    }
                }
                Kind::Text => session.text = String::from_utf8(data).ok(),
                Kind::Image => session.image = Some((active.job.mime, data)),
            }
        }
        self.advance();
    }

    /// Drena o pipe ativo sem bloquear. `readable` indica que o `poll` sinalizou o fd.
    fn service(&mut self, readable: bool) {
        let Some(active) = self.session.as_mut().and_then(|s| s.active.as_mut()) else {
            return;
        };
        if readable {
            loop {
                let mut chunk = [0u8; 16 * 1024];
                // SAFETY: `chunk` é um buffer gravável de `chunk.len()` bytes e o fd é nosso.
                let n = unsafe {
                    libc::read(
                        active.rx.as_raw_fd(),
                        chunk.as_mut_ptr().cast(),
                        chunk.len(),
                    )
                };
                if n > 0 {
                    active.buf.extend_from_slice(&chunk[..n as usize]);
                    if active.buf.len() > active.job.limit {
                        tracing::warn!(
                            limit = active.job.limit,
                            "item do clipboard acima do limite; descartado"
                        );
                        return self.complete(None);
                    }
                } else if n == 0 {
                    let data = std::mem::take(&mut active.buf);
                    return self.complete(Some(data));
                } else {
                    let e = io::Error::last_os_error();
                    match e.kind() {
                        io::ErrorKind::WouldBlock => break,
                        io::ErrorKind::Interrupted => {}
                        _ => return self.complete(None),
                    }
                }
            }
        }
        if let Some(active) = self.session.as_ref().and_then(|s| s.active.as_ref())
            && Instant::now() >= active.deadline
        {
            tracing::warn!("transferência do clipboard sem resposta no prazo; descartada");
            self.complete(None);
        }
    }
}

/// Par de pipes para uma transferência: leitura não bloqueante (nossa), escrita bloqueante (do
/// outro cliente). Também usado pela leitura avulsa de `crate::selection`.
pub(crate) fn open_pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [-1; 2];
    // SAFETY: array com duas posições graváveis; CLOEXEC evita herança por ações lançadas.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: descritores novos, distintos e de posse exclusiva.
    let (rx, tx) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
    // As flags de arquivo são compartilhadas entre as cópias do fd: a ponta de escrita que o
    // outro cliente recebe precisa ser bloqueante, senão ele veria EAGAIN.
    clear_nonblock(&tx)?;
    Ok((rx, tx))
}

fn clear_nonblock(fd: &OwnedFd) -> io::Result<()> {
    // SAFETY: fcntl em fd válido, sem ponteiros.
    unsafe {
        let flags = libc::fcntl(fd.as_raw_fd(), libc::F_GETFL);
        if flags < 0 || libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags & !libc::O_NONBLOCK) < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

fn run(
    connection: &Connection,
    mut queue: wayland_client::EventQueue<State>,
    mut state: State,
    stop: &EventFd,
    wakeup: &Wakeup,
) -> io::Result<()> {
    let qh = queue.handle();
    let display = connection.display();
    loop {
        queue.dispatch_pending(&mut state).map_err(io_error)?;
        for command in wakeup.commands.try_iter() {
            state.command(command, &qh, &display);
        }
        match connection.flush() {
            Ok(()) => state.closing.clear(),
            Err(wayland_client::backend::WaylandError::Io(e))
                if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(io_error(e)),
        }
        let Some(guard) = queue.prepare_read() else {
            continue;
        };
        let mut fds = vec![
            libc::pollfd {
                fd: connection.as_fd().as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: stop.fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: wakeup.fd.fd(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        let mut timeout = None;
        if let Some(active) = state.session.as_ref().and_then(|s| s.active.as_ref()) {
            fds.push(libc::pollfd {
                fd: active.rx.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            });
            timeout = Some(active.deadline.saturating_duration_since(Instant::now()));
        }
        // Prazo só enquanto há uma colagem da sequência por fechar.
        if let Some(due) = state.seq.due() {
            let left = due.saturating_duration_since(Instant::now());
            timeout = Some(timeout.map_or(left, |t: Duration| t.min(left)));
        }
        sys::poll(&mut fds, timeout)?;
        if fds[0].revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
            drop(guard);
            return Err(io::Error::other("conexão Wayland encerrada"));
        }
        if fds[0].revents & libc::POLLIN != 0 {
            guard.read().map_err(io_error)?;
        } else {
            drop(guard);
        }
        if fds[1].revents != 0 {
            state.abandon();
            let _ = connection.flush();
            return Ok(());
        }
        if fds[2].revents != 0 {
            wakeup.fd.drain();
        }
        let readable = fds.get(3).is_some_and(|f| f.revents != 0);
        state.service(readable);
        state.seq.finish(Instant::now());
    }
}

/// Escreve `data` em quem pediu a nossa seleção, numa thread curta com prazo: um leitor
/// lento ou que nunca lê não trava o monitor. (O runtime do Rust ignora SIGPIPE, então um
/// leitor que fecha o pipe só gera EPIPE.)
fn serve(fd: OwnedFd, data: Arc<[u8]>) {
    let spawned = std::thread::Builder::new()
        .name("toolbox-clip-send".into())
        .spawn(move || {
            if let Err(error) = write_with_deadline(&fd, &data, Instant::now() + WRITE_TIMEOUT) {
                tracing::debug!(%error, bytes = data.len(), "colagem da seleção interrompida");
            }
        });
    if let Err(error) = spawned {
        tracing::warn!(%error, "thread de envio do clipboard indisponível");
    }
}

fn write_with_deadline(fd: &OwnedFd, mut data: &[u8], deadline: Instant) -> io::Result<()> {
    // SAFETY: fcntl em fd válido e nosso, sem ponteiros.
    unsafe {
        let flags = libc::fcntl(fd.as_raw_fd(), libc::F_GETFL);
        if flags < 0 || libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    while !data.is_empty() {
        // SAFETY: `data` é legível por `data.len()` bytes; fd nosso.
        let n = unsafe { libc::write(fd.as_raw_fd(), data.as_ptr().cast(), data.len()) };
        if n >= 0 {
            data = &data[n as usize..];
            continue;
        }
        let error = io::Error::last_os_error();
        match error.kind() {
            io::ErrorKind::Interrupted => {}
            io::ErrorKind::WouldBlock => {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Err(io::Error::new(io::ErrorKind::TimedOut, "leitor parado"));
                }
                let mut fds = [libc::pollfd {
                    fd: fd.as_raw_fd(),
                    events: libc::POLLOUT,
                    revents: 0,
                }];
                sys::poll(&mut fds, Some(left))?;
            }
            _ => return Err(error),
        }
    }
    Ok(())
}

// ------------------------------------------------------------------------------ dispatch

impl Dispatch<ExtDataControlSourceV1, (u64, SelectionContent)> for State {
    fn event(
        state: &mut Self,
        source: &ExtDataControlSourceV1,
        event: ext_data_control_source_v1::Event,
        (id, content): &(u64, SelectionContent),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_data_control_source_v1::Event::Send { mime_type, fd } => {
                if let Some(data) = content
                    .mimes
                    .iter()
                    .position(|m| *m == mime_type)
                    .and_then(|i| content.data.get(i))
                {
                    serve(fd, Arc::clone(data));
                    state.seq.request(*id, &mime_type, Instant::now());
                }
                // MIME não oferecido: fechar o fd (drop) entrega um conteúdo vazio.
            }
            // Outra cópia substituiu a nossa: a oferta acabou.
            ext_data_control_source_v1::Event::Cancelled => {
                lock_owned(&state.owned).cancelled(*id);
                source.destroy();
                state.seq.lost(Some(*id));
            }
            _ => {}
        }
    }
}

impl Dispatch<WlCallback, SyncSender<()>> for State {
    fn event(
        _: &mut Self,
        _: &WlCallback,
        _: wayland_client::protocol::wl_callback::Event,
        reply: &SyncSender<()>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // Quem pediu pode ter desistido pelo prazo: nada a fazer.
        let _ = reply.try_send(());
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wayland_client::protocol::wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlSeat, ()> for State {
    fn event(
        _: &mut Self,
        _: &WlSeat,
        _: wayland_client::protocol::wl_seat::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ExtDataControlManagerV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &ExtDataControlManagerV1,
        _: <ExtDataControlManagerV1 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ExtDataControlDeviceV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &ExtDataControlDeviceV1,
        event: ext_data_control_device_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_data_control_device_v1::Event::Selection { id: Some(offer) } => {
                let mut mimes = offer
                    .data::<Mimes>()
                    .and_then(|m| m.lock().ok().map(|m| m.clone()))
                    .unwrap_or_default();
                if app_change(&mimes) {
                    state.changes.fetch_add(1, Ordering::AcqRel);
                }
                if skips_history(&mimes, state.files_only) {
                    // A leitura em curso, de uma seleção anterior, ficou obsoleta.
                    state.abandon();
                    offer.destroy();
                    return;
                }
                // Os marcadores não têm dado: o histórico lê só os MIME de verdade.
                mimes.retain(|m| !is_own_mime(m));
                state.begin(offer, mimes);
            }
            // Seleção vazia: nada a registrar (e a leitura em curso fica obsoleta).
            ext_data_control_device_v1::Event::Selection { id: None } => {
                state.changes.fetch_add(1, Ordering::AcqRel);
                state.abandon();
            }
            // PRIMARY nunca entra no histórico: só contamos a troca e liberamos a oferta.
            ext_data_control_device_v1::Event::PrimarySelection { id: Some(offer) } => {
                state.primary_changes.fetch_add(1, Ordering::AcqRel);
                offer.destroy();
            }
            ext_data_control_device_v1::Event::PrimarySelection { id: None } => {
                state.primary_changes.fetch_add(1, Ordering::AcqRel);
            }
            _ => {}
        }
    }

    event_created_child!(State, ExtDataControlDeviceV1, [
        ext_data_control_device_v1::EVT_DATA_OFFER_OPCODE => (ExtDataControlOfferV1, Mimes::default()),
    ]);
}

/// MIME marcador das ofertas do próprio ToolBox (restauração, colagem, resultado de
/// ferramenta). Não carrega dado: serve para o contador de trocas
/// ([`ClipboardMonitor::selection_changes`]) contar só cópias feitas por apps, e assim a
/// reserva por Ctrl+C nunca aceitar como "copiado agora" uma troca que o próprio ToolBox fez.
const OWN_MIME: &str = "application/x-toolbox-own";

/// MIME marcador das ofertas da sequência (os itens e a devolução no fim): o monitor do
/// histórico nem as lê. Vale para texto e imagem e não depende de janela de tempo, então um
/// "Limpar histórico" no meio da sequência não é desfeito pela devolução.
const NO_HISTORY_MIME: &str = "application/x-toolbox-no-history";

/// `mime` é um marcador das ofertas do ToolBox?
pub(crate) fn is_own_mime(mime: &str) -> bool {
    mime == OWN_MIME || mime == NO_HISTORY_MIME
}

/// O histórico ignora esta oferta? A leitura pedida pelas ferramentas de arquivos
/// (`files_only`) lê assim mesmo: é a pessoa pedindo o clipboard de agora.
fn skips_history(mimes: &[String], files_only: bool) -> bool {
    !files_only && mimes.iter().any(|m| m == NO_HISTORY_MIME)
}

/// A troca de seleção com estes MIME veio de um app (e não do próprio ToolBox)?
fn app_change(mimes: &[String]) -> bool {
    !mimes.iter().any(|m| m == OWN_MIME)
}

/// MIME acumulados de uma oferta (preenchidos pelos eventos `offer`).
type Mimes = Mutex<Vec<String>>;

impl Dispatch<ExtDataControlOfferV1, Mimes> for State {
    fn event(
        _: &mut Self,
        _: &ExtDataControlOfferV1,
        event: ext_data_control_offer_v1::Event,
        mimes: &Mimes,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let ext_data_control_offer_v1::Event::Offer { mime_type } = event
            && let Ok(mut list) = mimes.lock()
        {
            list.push(mime_type);
        }
    }
}

/// O que as ferramentas de arquivos encontraram no clipboard.
#[derive(PartialEq, Eq)]
pub enum FileSource {
    /// Arquivos copiados no gerenciador de arquivos (conteúdo de `text/uri-list`).
    Uris(String),
    /// Uma imagem copiada como imagem (`mime` é `image/png`, `image/jpeg` ou `image/webp`).
    Image { mime: String, data: Vec<u8> },
}

impl std::fmt::Debug for FileSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Nunca caminhos nem bytes: só o tipo e o tamanho.
        match self {
            Self::Uris(text) => f.debug_struct("Uris").field("bytes", &text.len()).finish(),
            Self::Image { mime, data } => f
                .debug_struct("Image")
                .field("mime", mime)
                .field("bytes", &data.len())
                .finish(),
        }
    }
}

/// Por que o clipboard não deu arquivos nem imagem. Cada caso tem uma frase fixa (sem caminhos
/// nem conteúdo) que o usuário pode ver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileSourceError {
    /// O compositor não expõe o protocolo, ou a conexão Wayland falhou.
    Unavailable,
    /// O clipboard (a origem) não respondeu no prazo.
    TimedOut,
    /// A origem marcou o conteúdo como segredo.
    Protected,
    /// Nada de arquivos nem imagem: texto, vazio ou outro formato.
    Nothing,
    /// Há lista de arquivos, mas ela veio vazia, ilegível, não UTF-8 ou acima do limite.
    BadUriList,
    /// Há imagem, mas ela veio vazia, ilegível ou acima do limite.
    BadImage,
}

impl FileSourceError {
    pub fn message(self) -> &'static str {
        match self {
            Self::Unavailable => "o compositor não deu acesso ao clipboard",
            Self::TimedOut => "o app de origem não entregou o clipboard a tempo",
            Self::Protected => "clipboard protegido; operação recusada",
            Self::Nothing => "o clipboard não tem arquivos nem imagem",
            Self::BadUriList => "a lista de arquivos do clipboard veio ilegível",
            Self::BadImage => "a imagem do clipboard veio ilegível ou passa de 32 MiB",
        }
    }
}

/// Lê, sem tomar posse nem alterar o clipboard, a lista de arquivos copiada ou, sem ela, a
/// imagem copiada. Não usa Ctrl+C: nenhum formato anterior precisa ser salvo/restaurado.
pub fn read_file_source() -> Result<FileSource, FileSourceError> {
    let (tx, rx) = mpsc::channel();
    let _monitor =
        ClipboardMonitor::spawn_mode(tx, true).map_err(|_| FileSourceError::Unavailable)?;
    let event = rx
        .recv_timeout(READ_TIMEOUT + Duration::from_secs(1))
        .map_err(|_| FileSourceError::TimedOut)?;
    file_source(event)
}

/// Classifica o evento lido pelo monitor no modo de arquivos.
fn file_source(event: ClipEvent) -> Result<FileSource, FileSourceError> {
    if event.secret {
        return Err(FileSourceError::Protected);
    }
    if event.mimes.iter().any(|m| m == URI_LIST_MIME) {
        return event
            .text
            .filter(|t| !t.trim().is_empty())
            .map(FileSource::Uris)
            .ok_or(FileSourceError::BadUriList);
    }
    if TOOL_IMAGE_MIMES
        .iter()
        .any(|m| event.mimes.iter().any(|x| x == m))
    {
        return event
            .image
            .filter(|(_, data)| !data.is_empty())
            .map(|(mime, data)| FileSource::Image { mime, data })
            .ok_or(FileSourceError::BadImage);
    }
    Err(FileSourceError::Nothing)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recorder() -> (SeqNotify, mpsc::Receiver<SeqEvent>) {
        let (tx, rx) = mpsc::channel();
        (
            Box::new(move |e| {
                let _ = tx.send(e);
            }),
            rx,
        )
    }

    #[test]
    fn durante_a_sequencia_o_proprio_conteudo_e_o_de_antes() {
        let mut owned = Owned::default();
        let before = SelectionContent::text("de antes");
        let id = owned.set_sequence(SelectionContent::text("item"), Some(before.clone()));
        assert_eq!(owned.content(), Some(before));
        // Sem "de antes": vazio, e não o item (ninguém "devolve" o item depois).
        owned.set_sequence(SelectionContent::text("item"), None);
        assert_eq!(owned.content().map(|c| c.mimes().len()), Some(0));
        owned.cancelled(id + 1);
        assert_eq!(owned.content(), None);
    }

    #[test]
    fn copia_nova_depois_da_colagem_ainda_avisa_e_barra_o_proximo() {
        let (notify, events) = recorder();
        let t = Instant::now();
        let mut slot = SeqSlot::default();
        slot.arm_offer(7, Some(Duration::ZERO), t, notify);
        slot.request(7, "text/plain", t);
        slot.finish(t + SEQ_QUIET);
        slot.finish(t + SEQ_QUIET * 2);
        assert_eq!(events.try_recv(), Ok(SeqEvent::Pasted { requests: 1 }));
        assert!(events.try_recv().is_err(), "avisa a colagem uma vez");
        assert_eq!(slot.due(), None);
        assert!(slot.owns());
        // O usuário copia antes de o daemon processar o aviso.
        slot.lost(Some(7));
        assert_eq!(events.try_recv(), Ok(SeqEvent::Lost));
        assert!(!slot.owns(), "não oferecer nem restaurar por cima");
    }

    #[test]
    fn vigia_desarmada_so_conta_depois_do_atalho() {
        let (notify, events) = recorder();
        let t = Instant::now();
        let ms = Duration::from_millis;
        let mut slot = SeqSlot::default();
        slot.arm_offer(1, None, t, notify);
        // App que lê o clipboard ao ganhar foco, antes do atalho.
        slot.request(1, "text/plain", t + ms(500));
        assert_eq!(slot.due(), None);
        slot.arm_now(t + ms(600));
        slot.request(1, "text/plain", t + ms(601));
        slot.finish(t + ms(601) + SEQ_QUIET);
        assert_eq!(events.try_recv(), Ok(SeqEvent::Pasted { requests: 1 }));
    }

    #[test]
    fn oferta_da_sequencia_fica_fora_do_historico_mas_nao_das_ferramentas() {
        let mimes = vec!["text/plain".to_owned(), NO_HISTORY_MIME.to_owned()];
        assert!(skips_history(&mimes, false));
        assert!(!skips_history(&mimes, true));
        assert!(!skips_history(&mimes[..1], false));
        assert!(is_own_mime(NO_HISTORY_MIME), "não entra no snapshot");
    }

    #[test]
    fn ao_encerrar_volta_o_de_antes_ou_o_item_sem_a_dica() {
        let item = sequence_content(SelectionContent::text("item"));
        let before = SelectionContent::text("de antes");
        assert_eq!(ending_content(&item, Some(&before)), before);
        let left = ending_content(&item, None);
        assert_eq!(left, SelectionContent::text("item"));
        assert_eq!(left.get(HINT_MIME), None);
    }

    /// Só num compositor isolado (o nome do socket começa com `tbx`), nunca na sessão:
    /// `dbus-run-session -- kwin_wayland --virtual --socket tbx-seq --no-lockscreen &`
    /// `WAYLAND_DISPLAY=tbx-seq cargo test -p toolbox-linux --lib sequencia_isolada -- --ignored`
    #[test]
    #[ignore = "precisa de um compositor isolado"]
    fn sequencia_isolada_avanca_cancela_e_devolve() {
        let display = std::env::var("WAYLAND_DISPLAY").unwrap_or_default();
        assert!(
            display.starts_with("tbx"),
            "recusado: não é um compositor de teste"
        );
        let (tx, _rx) = mpsc::channel();
        let monitor = ClipboardMonitor::spawn(tx).expect("monitor");
        let wait = Duration::from_secs(2);
        let (events, received) = mpsc::channel();
        let offer = |text: &str, before: Option<&str>, follow: bool| {
            let events = events.clone();
            monitor
                .offer_sequence(
                    SeqOffer {
                        content: SelectionContent::text(text),
                        before: before.map(SelectionContent::text),
                        settle: Some(SEQ_SETTLE),
                        follow,
                        notify: Box::new(move |e| {
                            let _ = events.send(e);
                        }),
                    },
                    wait,
                )
                .expect("oferta")
        };
        let paste = || {
            std::process::Command::new("wl-paste")
                .arg("-n")
                .output()
                .expect("wl-paste")
                .stdout
        };
        let copy = |text: &str| {
            let status = std::process::Command::new("wl-copy").arg(text).status();
            assert!(status.expect("wl-copy").success());
        };

        offer("um", Some("de antes"), false);
        assert!(received.recv_timeout(wait).is_err(), "avançou sem colagem");
        assert_eq!(paste(), b"um");
        assert_eq!(
            received.recv_timeout(wait),
            Ok(SeqEvent::Pasted { requests: 1 })
        );
        assert!(offer("dois", Some("de antes"), true));
        assert!(monitor.end_sequence(wait).expect("encerrar"));
        assert_eq!(received.recv_timeout(wait), Ok(SeqEvent::Lost));
        assert_eq!(paste(), b"de antes");

        // Cópia do usuário depois da colagem e antes de o daemon reagir.
        offer("um", Some("de antes"), false);
        std::thread::sleep(SEQ_SETTLE * 2);
        assert_eq!(paste(), b"um");
        assert!(matches!(
            received.recv_timeout(wait),
            Ok(SeqEvent::Pasted { .. })
        ));
        copy("do usuário");
        assert_eq!(received.recv_timeout(wait), Ok(SeqEvent::Lost));
        assert!(!offer("dois", Some("de antes"), true));
        assert!(!monitor.end_sequence(wait).expect("encerrar"));
        assert_eq!(paste(), "do usuário".as_bytes());

        // Outra função do próprio ToolBox trocando o clipboard também cancela.
        offer("três", None, false);
        monitor
            .set_selection(SelectionContent::text("do histórico"), wait)
            .expect("set_selection");
        assert_eq!(received.recv_timeout(wait), Ok(SeqEvent::Lost));

        // Sem "de antes": fica o item, agora sem a dica.
        offer("quatro", None, false);
        assert!(monitor.end_sequence(wait).expect("encerrar"));
        assert_eq!(paste(), b"quatro");
    }

    #[test]
    fn gate_agrupa_os_pedidos_de_uma_colagem_e_espera_o_silencio() {
        let t = Instant::now();
        let ms = Duration::from_millis;
        let mut gate = PasteGate::new(t, Some(SEQ_SETTLE));
        assert_eq!(gate.due(), None);
        assert!(gate.request("text/plain", t + ms(1000)));
        assert_eq!(gate.due(), Some(t + ms(1000) + SEQ_QUIET));
        assert!(gate.request("UTF8_STRING", t + ms(1100)));
        assert_eq!(gate.due(), Some(t + ms(1100) + SEQ_QUIET));
        assert_eq!(gate.requests(), 2);
    }

    #[test]
    fn gate_ignora_a_dica_do_klipper_e_o_pedido_logo_depois_de_oferecer() {
        let t = Instant::now();
        let mut gate = PasteGate::new(t, Some(SEQ_SETTLE));
        assert!(!gate.request(HINT_MIME, t + Duration::from_secs(1)));
        assert!(!gate.request("text/plain", t + Duration::from_millis(2)));
        assert_eq!(gate.due(), None);
        // A colagem que o próprio ToolBox dispara não espera.
        let mut ours = PasteGate::new(t, Some(Duration::ZERO));
        assert!(ours.request("text/plain", t + Duration::from_millis(2)));
    }

    #[test]
    fn voice_card_private_text_carries_the_history_exclusion_hint() {
        let content = SelectionContent::private_text("resultado da prévia");
        assert_eq!(content.get(HINT_MIME), Some(&b"secret"[..]));
        assert_eq!(
            content.get("text/plain"),
            Some("resultado da prévia".as_bytes())
        );
        assert!(
            !SelectionContent::text("a")
                .mimes()
                .contains(&HINT_MIME.to_owned())
        );
    }

    #[test]
    fn oferta_em_sequencia_leva_a_dica_de_segredo() {
        let content = sequence_content(SelectionContent::text("a"));
        assert_eq!(content.get(HINT_MIME), Some(&b"secret"[..]));
        assert_eq!(content.get("text/plain"), Some(&b"a"[..]));
    }

    #[test]
    fn owned_content_lasts_until_its_own_offer_is_cancelled() {
        let mut owned = Owned::default();
        let old = owned.set(SelectionContent::text("a"));
        let new = owned.set(SelectionContent::text("b"));
        owned.cancelled(old);
        assert_eq!(owned.content(), Some(SelectionContent::text("b")));
        owned.cancelled(new);
        assert_eq!(owned.content(), None);
    }

    #[test]
    fn own_offers_do_not_count_as_app_copies() {
        let text = vec!["text/plain;charset=utf-8".to_owned()];
        assert!(app_change(&text));
        let mut own = text.clone();
        own.push(OWN_MIME.to_owned());
        assert!(!app_change(&own));
    }

    #[test]
    fn uri_list_read_plan_keeps_secret_hint_and_never_reads_plain_text() {
        let jobs = plan_files(&mimes(&[
            "text/plain",
            "image/png",
            "text/uri-list",
            HINT_MIME,
        ]));
        assert_eq!(
            jobs.iter().map(|j| j.mime.as_str()).collect::<Vec<_>>(),
            [HINT_MIME, "text/uri-list"]
        );
        assert_eq!(jobs[1].limit, MAX_TEXT_BYTES);
        assert!(plan_files(&mimes(&["text/plain", "text/html"])).is_empty());
    }

    #[test]
    fn without_uri_list_the_file_plan_reads_the_copied_image() {
        // O que o Spectacle oferece depois do Meta+Shift+S.
        let jobs = plan_files(&mimes(&[
            "image/webp",
            "application/x-qt-image",
            "image/png",
        ]));
        assert_eq!(
            jobs.iter()
                .map(|j| (j.mime.as_str(), j.kind))
                .collect::<Vec<_>>(),
            [("image/png", Kind::Image)]
        );
        assert_eq!(jobs[0].limit, MAX_TOOL_IMAGE_BYTES);
        let jobs = plan_files(&mimes(&["image/webp"]));
        assert_eq!(jobs[0].mime, "image/webp");
    }

    #[test]
    fn file_source_tells_each_failure_apart() {
        let event = |list: &[&str], text: Option<&str>, image: Option<&[u8]>| ClipEvent {
            mimes: mimes(list),
            text: text.map(str::to_owned),
            image: image.map(|d| ("image/png".to_owned(), d.to_vec())),
            secret: false,
        };
        assert_eq!(
            file_source(event(&["text/uri-list"], Some("file:///a.png\r\n"), None)),
            Ok(FileSource::Uris("file:///a.png\r\n".into()))
        );
        assert_eq!(
            file_source(event(&["image/png"], None, Some(b"\x89PNG"))),
            Ok(FileSource::Image {
                mime: "image/png".into(),
                data: b"\x89PNG".to_vec()
            })
        );
        assert_eq!(
            file_source(event(&["text/uri-list"], None, None)),
            Err(FileSourceError::BadUriList)
        );
        assert_eq!(
            file_source(event(&["image/png"], None, None)),
            Err(FileSourceError::BadImage)
        );
        assert_eq!(
            file_source(event(&["text/plain"], Some("x"), None)),
            Err(FileSourceError::Nothing)
        );
        let mut secret = event(&["image/png"], None, Some(b"x"));
        secret.secret = true;
        assert_eq!(file_source(secret), Err(FileSourceError::Protected));
        // O Debug nunca mostra caminhos.
        let shown = format!("{:?}", FileSource::Uris("file:///segredo.png".into()));
        assert!(!shown.contains("segredo"), "{shown}");
    }

    fn mimes(list: &[&str]) -> Vec<String> {
        list.iter().map(|m| (*m).to_owned()).collect()
    }

    #[test]
    fn plano_prefere_dica_texto_utf8_e_png() {
        let jobs = plan(&mimes(&[
            "text/plain",
            "image/jpeg",
            "text/plain;charset=utf-8",
            "x-kde-passwordManagerHint",
            "image/png",
        ]));
        let got: Vec<_> = jobs.iter().map(|j| (j.mime.as_str(), j.kind)).collect();
        assert_eq!(
            got,
            [
                ("x-kde-passwordManagerHint", Kind::Hint),
                ("text/plain;charset=utf-8", Kind::Text),
                ("image/png", Kind::Image),
            ]
        );
    }

    #[test]
    fn plano_ignora_mime_desconhecido_e_aplica_limites() {
        assert!(plan(&mimes(&["application/x-foo", "text/html"])).is_empty());
        let jobs = plan(&mimes(&["text/plain", "image/jpeg"]));
        assert_eq!(jobs[0].limit, MAX_TEXT_BYTES);
        assert_eq!(jobs[1].limit, MAX_IMAGE_BYTES);
    }

    #[test]
    fn dica_secret_so_com_valor_exato() {
        assert!(is_secret_hint(b"secret"));
        assert!(is_secret_hint(b"secret\n"));
        assert!(!is_secret_hint(b"public"));
        assert!(!is_secret_hint(b""));
    }

    #[test]
    fn conteudo_oferecido_por_formato() {
        let full = SelectionContent::text("olá");
        assert_eq!(full.mimes(), TEXT_OFFER_MIMES);
        assert_eq!(full.len(), "olá".len());
        let plain = SelectionContent::plain_text("olá");
        assert_eq!(plain.mimes(), PLAIN_OFFER_MIMES);
        let image = SelectionContent::image("image/png", Arc::from(&[1u8, 2, 3][..]));
        assert_eq!(image.mimes(), ["image/png"]);
        assert!(!image.is_empty());
        // O Debug do pedido nunca mostra o conteúdo.
        let (reply, _rx) = mpsc::sync_channel(1);
        let shown = format!(
            "{:?}",
            Command::SetSelection(SelectionContent::text("segredo"), reply)
        );
        assert!(!shown.contains("segredo"), "{shown}");
    }

    #[test]
    fn escrita_com_prazo_entrega_tudo_e_desiste_de_leitor_parado() {
        let (rx, tx) = open_pipe().expect("pipe");
        let data = vec![7u8; 200 * 1024];
        clear_nonblock(&rx).expect("leitor bloqueante");
        let reader = std::thread::spawn(move || {
            let mut file = std::fs::File::from(rx);
            let mut got = Vec::new();
            std::io::Read::read_to_end(&mut file, &mut got).expect("leitura");
            got.len()
        });
        write_with_deadline(&tx, &data, Instant::now() + Duration::from_secs(5)).expect("escrita");
        drop(tx);
        assert_eq!(reader.join().expect("leitor"), data.len());

        // Ninguém lê: o pipe enche e a escrita desiste no prazo.
        let (_rx, tx) = open_pipe().expect("pipe");
        let started = Instant::now();
        let err = write_with_deadline(&tx, &data, Instant::now() + Duration::from_millis(50))
            .expect_err("prazo");
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn pipe_de_leitura_e_nao_bloqueante() {
        let (rx, _tx) = open_pipe().expect("pipe");
        let mut b = [0u8; 4];
        // SAFETY: buffer válido de 4 bytes; fd nosso.
        let n = unsafe { libc::read(rx.as_raw_fd(), b.as_mut_ptr().cast(), 4) };
        assert_eq!(n, -1);
        assert_eq!(io::Error::last_os_error().kind(), io::ErrorKind::WouldBlock);
    }
}
