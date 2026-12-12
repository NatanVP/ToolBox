//! Histórico de clipboard no daemon: `ClipboardMonitor` → [`ClipHistory`] → [`ClipStore`].
//!
//! - O histórico vive na memória, num `Arc<Mutex<_>>` compartilhado entre a thread do serviço
//!   (`toolbox-clip`), o laço principal (janela ativa, configuração, limpar) e o hook do Handy
//!   ([`ClipTransient`]).
//! - Todo acesso ao disco acontece só na thread do serviço, em ordem: um "limpar" nunca é
//!   desfeito por uma gravação atrasada.
//! - Gravação com debounce: a primeira mudança abre um prazo único de [`SAVE_DELAY`]; as
//!   seguintes entram na mesma gravação. Sem mudança pendente, a thread dorme em `recv()` (sem
//!   timer periódico). O encerramento grava o que estiver pendente.
//! - O disco espelha a memória enquanto `persist = true`; com `persist = false` (ou o histórico
//!   desligado) a cópia em disco é apagada. Um índice de versão desconhecida nunca é
//!   sobrescrito nem apagado automaticamente: o serviço segue só em memória e avisa.
//! - Logs: só contagens, tamanhos, tipo e motivo; nunca o conteúdo nem o `app_id` copiado.
//! - Janela do histórico ([`ClipAccess`], usada pela thread de trabalho): cópia das entradas
//!   para abrir, colar uma entrada (a seleção posta pela colagem nunca volta como entrada nova)
//!   e favoritar; as mudanças entram na mesma gravação com debounce.

use std::io;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::clip_ui::SeqBoard;
use toolbox_core::clip_history::{
    ClipHistory, ClipboardConfig, Content, Entry, FavoriteOutcome, PushOutcome,
};
use toolbox_linux::clip_window;
use toolbox_linux::clipboard::{ClipEvent, ClipboardMonitor};
use toolbox_linux::clipboard::{SelectionContent, SeqNotify, SeqOffer};
use toolbox_linux::keyboard::KeySink;

use crate::clip_store::{ClipStore, capture_from_event, foreign_index};

/// Prazo entre a primeira mudança pendente e a gravação.
pub const SAVE_DELAY: Duration = Duration::from_secs(2);

/// Aviso da bandeja quando o compositor não oferece o protocolo.
pub const UNSUPPORTED_WARNING: &str =
    "Histórico de clipboard indisponível: o compositor não oferece ext-data-control";

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// Estado compartilhado (memória).
#[derive(Debug)]
struct Core {
    history: ClipHistory,
    /// `app_id` da janela ativa (KWin), dono provável da cópia; nunca o título.
    app: Option<String>,
    /// `dictation.terminal_apps`: colar com Ctrl+Shift+V nesses apps.
    terminal_apps: Vec<String>,
    /// Monitor do compositor para o `set_selection` da colagem. Fraco: só o [`ClipService`]
    /// o mantém vivo (parar o monitor não espera a janela).
    monitor: Weak<ClipboardMonitor>,
}

type Shared = Arc<Mutex<Core>>;

fn lock(shared: &Shared) -> MutexGuard<'_, Core> {
    // Um pânico com o lock na mão deixa no máximo uma entrada a mais ou a menos: não vale
    // derrubar o histórico por isso.
    shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

enum Msg {
    Clip(ClipEvent),
    Config(ClipboardConfig),
    Clear(Sender<()>),
    /// O histórico mudou fora da thread (janela): agenda a gravação.
    Changed,
    /// Grava o pendente agora e responde (testes).
    #[cfg(test)]
    Flush(Sender<()>),
    Stop,
}

/// Avisa o histórico de que o ditado vai pôr um texto na seleção (hook do Handy). Clonável e
/// usável de qualquer thread.
#[derive(Debug, Clone)]
pub struct ClipTransient(Shared);

impl ClipTransient {
    /// O Handy vai colar um de `texts` pelo clipboard (o reescrito, ou o original se o hook cair
    /// para ele) e depois restaurar o anterior: essas cópias ficam de fora do histórico (janela
    /// de `TRANSIENT_WINDOW_MS`). Vazios são ignorados.
    pub fn expect_any(&self, texts: &[&str]) {
        if texts.iter().any(|t| !t.is_empty()) {
            lock(&self.0).history.expect_transient_any(texts, now_ms());
        }
    }

    /// Classificação em vigor, inclusive se houve recarga depois da reescrita.
    pub fn is_terminal(&self, app_id: &str) -> bool {
        lock(&self.0)
            .terminal_apps
            .iter()
            .any(|terminal| terminal.eq_ignore_ascii_case(app_id))
    }

    /// Monitor do compositor (Fase 3, Task 1: a seleção de texto oferece o resultado e o
    /// clipboard restaurado por ele, que mantém a oferta viva). `None` com o histórico desligado
    /// ou sem `ext-data-control`.
    pub fn monitor(&self) -> Option<Arc<ClipboardMonitor>> {
        lock(&self.0).monitor.upgrade()
    }
}

/// Por que a janela não abre.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unavailable {
    /// `[clipboard] enabled = false`.
    Disabled,
    /// Sem monitor (compositor sem ext-data-control): colar não funcionaria.
    NoMonitor,
}

/// "Colar em sequência": cópias dos itens marcados, na ordem. São cópias (não ids), então o
/// histórico pode mudar no meio sem trocar o que vai ser colado. Soltar o valor apaga tudo.
pub struct PasteSequence {
    items: Vec<Content>,
    next: usize,
}

impl std::fmt::Debug for PasteSequence {
    /// Só as contagens: o conteúdo nunca vai para o log.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PasteSequence")
            .field("total", &self.total())
            .field("next", &self.next)
            .finish_non_exhaustive()
    }
}

impl PasteSequence {
    pub fn new(items: Vec<Content>) -> Option<Self> {
        (!items.is_empty()).then_some(Self { items, next: 0 })
    }

    pub fn total(&self) -> usize {
        self.items.len()
    }

    /// Número (a partir de 1) do item que será colado agora.
    pub fn position(&self) -> usize {
        self.next + 1
    }

    pub fn current(&self) -> Option<&Content> {
        self.items.get(self.next)
    }

    /// O item atual foi colado.
    pub fn advance(&mut self) {
        self.next = (self.next + 1).min(self.items.len());
    }

    pub fn finished(&self) -> bool {
        self.next >= self.items.len()
    }
}

/// Acesso da janela do histórico ao serviço. Clonável e usável de qualquer thread.
#[derive(Debug, Clone)]
pub struct ClipAccess {
    shared: Shared,
    tx: Sender<Msg>,
}

impl ClipAccess {
    /// Cópia das entradas (mais recentes primeiro) e o `app_id` da janela ativa, que recebe a
    /// colagem. As imagens são `Arc`: a cópia só duplica os textos.
    pub fn snapshot(&self) -> Result<(Vec<Entry>, Option<String>), Unavailable> {
        let core = lock(&self.shared);
        if !core.history.config().enabled {
            return Err(Unavailable::Disabled);
        }
        if core.monitor.strong_count() == 0 {
            return Err(Unavailable::NoMonitor);
        }
        Ok((core.history.entries().to_vec(), core.app.clone()))
    }

    /// Prepara a colagem de `id`: devolve o conteúdo e os terminais. Um texto é avisado ao
    /// histórico como seleção transitória, para a cópia que a própria colagem gera (e a
    /// repetição do Klipper) não voltar como entrada nova; uma imagem volta como repetida.
    fn prepare_paste(&self, id: u64) -> Option<(Content, Vec<String>)> {
        let mut core = lock(&self.shared);
        let content = core.history.get(id)?.content.clone();
        if let Content::Text(text) = &content {
            core.history.expect_transient(text, now_ms());
        }
        Some((content, core.terminal_apps.clone()))
    }

    /// Colou `id`: sobe para o topo e agenda a gravação.
    fn pasted(&self, id: u64) {
        if lock(&self.shared).history.touch(id, now_ms()) {
            let _ = self.tx.send(Msg::Changed);
        }
    }

    /// Cola a entrada `id` no app em foco (`set_selection` confirmado + atalho do app). `Ok(false)`
    /// = a entrada sumiu do histórico enquanto a janela estava aberta.
    pub fn paste(
        &self,
        id: u64,
        plain: bool,
        app_hint: Option<&str>,
        keys: &dyn KeySink,
    ) -> io::Result<bool> {
        let monitor = lock(&self.shared).monitor.upgrade().ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotConnected, "monitor de clipboard parado")
        })?;
        let Some((content, terminal_apps)) = self.prepare_paste(id) else {
            return Ok(false);
        };
        clip_window::paste(&monitor, keys, &content, plain, app_hint, &terminal_apps)?;
        self.pasted(id);
        Ok(true)
    }

    /// Cópias dos conteúdos de `ids`, nessa ordem; os que já sumiram ficam de fora.
    pub fn copies(&self, ids: &[u64]) -> Vec<Content> {
        let core = lock(&self.shared);
        ids.iter()
            .filter_map(|&id| core.history.get(id).map(|e| e.content.clone()))
            .collect()
    }

    /// Aguarda a limpeza em memória antes que a fila possa iniciar outra colagem.
    pub fn clear(&self) {
        let (done, wait) = mpsc::channel();
        if self.tx.send(Msg::Clear(done)).is_ok() {
            let _ = wait.recv();
        }
    }

    /// `app_id` da janela ativa agora (decide o atalho de colar).
    pub fn active_app(&self) -> Option<String> {
        lock(&self.shared).app.clone()
    }

    /// Manda o atalho de colar do app (colar em sequência: o item já está no clipboard).
    pub fn paste_key(&self, app: Option<&str>, keys: &dyn KeySink) -> io::Result<()> {
        let terminal_apps = lock(&self.shared).terminal_apps.clone();
        keys.send_combo(clip_window::paste_combo(app, &terminal_apps))
    }

    fn monitor(&self) -> io::Result<Arc<ClipboardMonitor>> {
        lock(&self.shared).monitor.upgrade().ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotConnected, "monitor de clipboard parado")
        })
    }

    /// Alterna o favorito de `id`. Marcar acima de `max_favorites_mib` é recusado
    /// ([`FavoriteOutcome::OverLimit`]).
    pub fn toggle_favorite(&self, id: u64) -> FavoriteOutcome {
        let outcome = {
            let mut core = lock(&self.shared);
            match core.history.get(id).map(|e| e.favorite) {
                Some(current) => core.history.set_favorite(id, !current),
                None => FavoriteOutcome::NotFound,
            }
        };
        if outcome == FavoriteOutcome::Set {
            let _ = self.tx.send(Msg::Changed);
        }
        outcome
    }

    /// Teto dos favoritos em MiB, para o aviso.
    pub fn max_favorites_mib(&self) -> u32 {
        lock(&self.shared).history.config().max_favorites_mib
    }
}

impl SeqBoard for ClipAccess {
    fn save(&self) -> Option<SelectionContent> {
        if let Some(own) = self.monitor().ok()?.own_content() {
            // Vazio: não há o que devolver depois.
            return (!own.is_empty()).then_some(own);
        }
        match toolbox_linux::selection::snapshot_clipboard() {
            Ok(snapshot) => snapshot.into_content(),
            Err(error) => {
                tracing::info!(%error, "clipboard não salvo: a sequência não vai restaurá-lo");
                None
            }
        }
    }

    /// A oferta leva a dica de segredo: nem o nosso histórico nem o Klipper guardam o item.
    fn offer(
        &self,
        content: &Content,
        before: Option<SelectionContent>,
        settle: Option<Duration>,
        follow: bool,
        notify: SeqNotify,
    ) -> io::Result<bool> {
        let offer = SeqOffer {
            content: clip_window::selection_for(content, false),
            before,
            settle,
            follow,
            notify,
        };
        self.monitor()?.offer_sequence(offer, SEQ_OFFER_WAIT)
    }

    fn arm(&self) {
        let result = self.monitor().and_then(|m| m.arm_sequence(SEQ_OFFER_WAIT));
        if let Err(error) = result {
            tracing::warn!(%error, "vigia da sequência não armada");
        }
    }

    fn end(&self) {
        let result = self.monitor().and_then(|m| m.end_sequence(SEQ_OFFER_WAIT));
        if let Err(error) = result {
            tracing::warn!(%error, "clipboard de antes da sequência não restaurado");
        }
    }
}

/// Prazo para o compositor confirmar uma oferta da sequência.
const SEQ_OFFER_WAIT: Duration = Duration::from_millis(500);

/// Tempo para o gerenciador de clipboard ler o conteúdo devolvido antes de o daemon sair.
const SEQ_HANDOVER_WAIT: Duration = Duration::from_millis(200);

/// Dono da thread do serviço e do monitor; o `Drop` grava o pendente e encerra.
#[derive(Debug)]
pub struct ClipService {
    shared: Shared,
    tx: Sender<Msg>,
    thread: Option<JoinHandle<()>>,
    monitor: Option<Arc<ClipboardMonitor>>,
    /// O compositor recusou o protocolo: não tentar de novo a cada reload.
    unsupported: bool,
    enabled: bool,
}

/// Disco do serviço (só a thread do serviço mexe).
struct Disk {
    dir: Option<PathBuf>,
    store: Option<ClipStore>,
    /// Índice de versão desconhecida: nem gravar nem apagar.
    blocked: bool,
    persist: bool,
}

impl Disk {
    /// Abre o diretório e lê o histórico (só com `persist`). `Err` = seguir só em memória.
    fn open_and_load(&mut self, config: &ClipboardConfig) -> Option<ClipHistory> {
        let dir = self.dir.clone()?;
        let mut store = match ClipStore::open(dir) {
            Ok(s) => s,
            Err(error) => {
                tracing::warn!(%error, "histórico de clipboard: diretório indisponível; só em memória");
                return None;
            }
        };
        match store.load(config.clone(), now_ms()) {
            Ok((history, skipped)) => {
                tracing::info!(
                    entradas = history.entries().len(),
                    bytes = history.total_bytes(),
                    puladas = skipped,
                    "histórico de clipboard carregado"
                );
                self.store = Some(store);
                Some(history)
            }
            Err(error) => {
                tracing::warn!(
                    %error,
                    "histórico de clipboard no disco não lido; seguindo só em memória, sem sobrescrever"
                );
                self.blocked = true;
                None
            }
        }
    }

    fn save(&mut self, shared: &Shared) {
        if !self.persist || self.blocked {
            return;
        }
        let Some(store) = &mut self.store else {
            return;
        };
        // Cópia barata (imagens em `Arc`): o disco não segura o lock.
        let snapshot = lock(shared).history.clone();
        let started = Instant::now();
        match store.save(&snapshot) {
            Ok(()) => tracing::debug!(
                entradas = snapshot.entries().len(),
                ms = started.elapsed().as_millis() as u64,
                "histórico de clipboard gravado"
            ),
            Err(error) => tracing::warn!(%error, "falha ao gravar o histórico de clipboard"),
        }
    }

    /// Apaga a cópia em disco (limpar, ou persistência desligada). Não cria o diretório.
    fn wipe(&mut self, explicit: bool) {
        if self.blocked && !explicit {
            return;
        }
        let Some(dir) = &self.dir else {
            return;
        };
        if !dir.exists() {
            return;
        }
        if !explicit && foreign_index(dir) {
            tracing::warn!("histórico de clipboard no disco de versão desconhecida: mantido");
            return;
        }
        let result = match &mut self.store {
            Some(store) => store.clear(),
            None => ClipStore::open(dir.clone()).and_then(|mut s| s.clear()),
        };
        match result {
            Ok(()) => {
                self.blocked = false;
                tracing::info!("cópia do histórico de clipboard no disco apagada");
            }
            Err(error) => {
                tracing::warn!(%error, "falha ao apagar o histórico de clipboard no disco")
            }
        }
    }

    /// Aplica `persist` depois de uma recarga.
    fn reconfigure(&mut self, config: &ClipboardConfig, shared: &Shared) {
        let persist = config.enabled && config.persist;
        if persist == self.persist {
            return;
        }
        self.persist = persist;
        if persist {
            // Ligada agora: o disco estava vazio (desligada = apagado); grava a memória.
            if self.store.is_none() && !self.blocked {
                match self.dir.clone().map(ClipStore::open) {
                    Some(Ok(store)) => self.store = Some(store),
                    Some(Err(error)) => {
                        tracing::warn!(%error, "histórico de clipboard: diretório indisponível");
                    }
                    None => {}
                }
            }
            self.save(shared);
        } else {
            self.wipe(false);
            self.store = None;
        }
    }
}

impl ClipService {
    /// Cria o histórico (lendo o disco se `persist`) e a thread do serviço. `dir` = diretório da
    /// persistência (`clip_store::default_dir()`); `None` = só memória. O monitor é ligado à
    /// parte, por [`ClipService::start_monitor`].
    pub fn start(config: ClipboardConfig, dir: Option<PathBuf>) -> io::Result<Self> {
        let persist = config.enabled && config.persist;
        let mut disk = Disk {
            dir,
            store: None,
            blocked: false,
            persist,
        };
        let history = if persist {
            disk.open_and_load(&config)
        } else {
            // Persistência desligada: nada fica no disco.
            disk.wipe(false);
            None
        }
        .unwrap_or_else(|| ClipHistory::new(config.clone()));
        let shared: Shared = Arc::new(Mutex::new(Core {
            history,
            app: None,
            terminal_apps: Vec::new(),
            monitor: Weak::new(),
        }));
        let (tx, rx) = mpsc::channel();
        let thread_shared = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name("toolbox-clip".into())
            .spawn(move || run(rx, thread_shared, disk))?;
        Ok(Self {
            shared,
            tx,
            thread: Some(thread),
            monitor: None,
            unsupported: false,
            enabled: config.enabled,
        })
    }

    /// Liga o monitor do compositor (se o histórico está ligado). `Err` = sem histórico; o
    /// chamador avisa na bandeja.
    pub fn start_monitor(&mut self) -> io::Result<()> {
        if !self.enabled || self.monitor.is_some() || self.unsupported {
            return Ok(());
        }
        // Testes unitários nunca conectam ao compositor: o monitor real receberia a seleção
        // atual do usuário (dado privado) e criaria entradas fora do controle do teste.
        // O caminho real é coberto pelo teste ao vivo de `clipboard.rs`.
        if cfg!(test) {
            return Ok(());
        }
        self.connect_monitor()
    }

    fn connect_monitor(&mut self) -> io::Result<()> {
        let (clip_tx, clip_rx) = mpsc::channel::<ClipEvent>();
        let monitor = match ClipboardMonitor::spawn(clip_tx) {
            Ok(m) => m,
            Err(e) => {
                self.unsupported = e.kind() == io::ErrorKind::Unsupported;
                return Err(e);
            }
        };
        // Repassa os eventos do monitor para a fila do serviço; termina quando o monitor some.
        let tx = self.tx.clone();
        std::thread::Builder::new()
            .name("toolbox-clip-fwd".into())
            .spawn(move || {
                for ev in clip_rx {
                    if tx.send(Msg::Clip(ev)).is_err() {
                        break;
                    }
                }
            })?;
        let monitor = Arc::new(monitor);
        lock(&self.shared).monitor = Arc::downgrade(&monitor);
        self.monitor = Some(monitor);
        tracing::info!("histórico de clipboard ligado");
        Ok(())
    }

    /// Antes de derrubar o monitor (saída do daemon ou histórico desligado): devolve o clipboard de antes
    /// de uma sequência em andamento e espera o Klipper copiá-lo (a nossa oferta morre com o
    /// processo). Um crash, panic ou SIGKILL não passa por aqui e não restaura nada.
    pub fn end_sequence(&self) {
        let Some(monitor) = &self.monitor else {
            return;
        };
        match monitor.end_sequence(SEQ_OFFER_WAIT) {
            Ok(true) => std::thread::sleep(SEQ_HANDOVER_WAIT),
            Ok(false) => {}
            Err(error) => tracing::warn!(%error, "sequência não encerrada na saída"),
        }
    }

    /// Canal para o hook do ditado.
    pub fn transient(&self) -> ClipTransient {
        ClipTransient(Arc::clone(&self.shared))
    }

    /// Acesso da janela do histórico (thread de trabalho).
    pub fn access(&self) -> ClipAccess {
        ClipAccess {
            shared: Arc::clone(&self.shared),
            tx: self.tx.clone(),
        }
    }

    /// `dictation.terminal_apps` em vigor (partida e recarga): o atalho de colar da janela.
    pub fn set_terminal_apps(&self, apps: &[String]) {
        let mut core = lock(&self.shared);
        if core.terminal_apps != apps {
            core.terminal_apps = apps.to_vec();
        }
    }

    /// Janela ativa mudou (só o `app_id`): marca a origem das próximas cópias.
    pub fn set_app(&self, app_id: &str) {
        let mut core = lock(&self.shared);
        if core.app.as_deref() != Some(app_id) {
            core.app = (!app_id.is_empty()).then(|| app_id.to_owned());
        }
    }

    /// `[clipboard]` da recarga. Desligado → monitor parado e histórico limpo; ligado de novo →
    /// tenta o monitor (o `Err` volta para o aviso da bandeja).
    pub fn set_config(&mut self, config: ClipboardConfig) -> io::Result<()> {
        if *lock(&self.shared).history.config() == config {
            return Ok(());
        }
        self.enabled = config.enabled;
        let _ = self.tx.send(Msg::Config(config));
        if self.enabled {
            self.start_monitor()
        } else {
            // Antes de derrubar o monitor: a oferta da sequência morreria com ele.
            self.end_sequence();
            self.monitor = None;
            Ok(())
        }
    }

    /// Grava o pendente e espera até `timeout`.
    #[cfg(test)]
    fn flush(&self, timeout: Duration) -> bool {
        let (done, wait) = mpsc::channel();
        self.tx.send(Msg::Flush(done)).is_ok() && wait.recv_timeout(timeout).is_ok()
    }

    #[cfg(test)]
    fn push_event(&self, ev: ClipEvent) {
        let _ = self.tx.send(Msg::Clip(ev));
    }

    /// Contagem e bytes (diagnóstico; nunca o conteúdo).
    #[cfg(test)]
    fn stats(&self) -> (usize, usize) {
        let core = lock(&self.shared);
        (core.history.entries().len(), core.history.total_bytes())
    }
}

impl Drop for ClipService {
    fn drop(&mut self) {
        // Primeiro o monitor: nenhuma cópia nova depois do último save.
        self.monitor = None;
        let _ = self.tx.send(Msg::Stop);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn kind(ev: &ClipEvent) -> &'static str {
    match (&ev.text, &ev.image) {
        _ if ev.secret => "segredo",
        (Some(_), _) => "texto",
        (None, Some(_)) => "imagem",
        (None, None) => "outro",
    }
}

/// Registra uma cópia; `true` se o histórico mudou.
fn on_clip(shared: &Shared, ev: ClipEvent) -> bool {
    let tipo = kind(&ev);
    let mut core = lock(shared);
    let app = core.app.clone();
    let Some(capture) = capture_from_event(ev, app) else {
        tracing::debug!(tipo, "cópia sem texto nem imagem: ignorada");
        return false;
    };
    let bytes = capture.content.len();
    let (outcome, removed) = core.history.push(capture, now_ms());
    match outcome {
        PushOutcome::Added(_) | PushOutcome::Bumped(_) => {
            tracing::debug!(
                tipo,
                bytes,
                entradas = core.history.entries().len(),
                removidas = removed.len(),
                resultado = if matches!(outcome, PushOutcome::Added(_)) {
                    "nova"
                } else {
                    "repetida"
                },
                "cópia no histórico"
            );
            true
        }
        PushOutcome::Ignored(reason) => {
            tracing::debug!(tipo, bytes, motivo = ?reason, "cópia ignorada");
            !removed.is_empty()
        }
    }
}

fn run(rx: Receiver<Msg>, shared: Shared, mut disk: Disk) {
    // Prazo único da gravação pendente; `None` = nada a gravar, dormir em `recv()`.
    let mut due: Option<Instant> = None;
    loop {
        let msg = match due {
            Some(at) => match rx.recv_timeout(at.saturating_duration_since(Instant::now())) {
                Ok(m) => m,
                Err(RecvTimeoutError::Timeout) => {
                    due = None;
                    disk.save(&shared);
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => Msg::Stop,
            },
            None => rx.recv().unwrap_or(Msg::Stop),
        };
        let changed = match msg {
            Msg::Clip(ev) => on_clip(&shared, ev),
            Msg::Config(config) => {
                let removed = lock(&shared).history.set_config(config.clone(), now_ms());
                disk.reconfigure(&config, &shared);
                !removed.is_empty()
            }
            Msg::Changed => true,
            Msg::Clear(done) => {
                let removed = lock(&shared).history.clear(true);
                let _ = done.send(());
                tracing::info!(removidas = removed.len(), "histórico de clipboard limpo");
                due = None;
                disk.wipe(true);
                false
            }
            #[cfg(test)]
            Msg::Flush(done) => {
                if due.take().is_some() {
                    disk.save(&shared);
                }
                let _ = done.send(());
                false
            }
            Msg::Stop => {
                if due.is_some() {
                    disk.save(&shared);
                }
                return;
            }
        };
        if changed && due.is_none() && disk.persist {
            due = Some(Instant::now() + SAVE_DELAY);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// Só num compositor isolado (socket `tbx*`), nunca na sessão:
    /// `dbus-run-session -- kwin_wayland --virtual --socket tbx-seq --no-lockscreen &`
    /// `WAYLAND_DISPLAY=tbx-seq cargo test -p toolboxd sequencia_isolada -- --ignored`
    #[test]
    #[ignore = "precisa de um compositor isolado"]
    fn sequencia_isolada_nao_volta_ao_historico_nem_sobrevive_ao_desligar() {
        use crate::clip_ui::{ClipUi, NoticeSlot, SeqBoard};
        let display = std::env::var("WAYLAND_DISPLAY").unwrap_or_default();
        assert!(display.starts_with("tbx"), "recusado: não é de teste");
        let mut svc = ClipService::start(Default::default(), None).unwrap();
        svc.connect_monitor().unwrap();
        let settle = || std::thread::sleep(Duration::from_millis(600));
        let paste = || {
            std::process::Command::new("wl-paste")
                .arg("-n")
                .output()
                .expect("wl-paste")
                .stdout
        };
        let copy = |t: &str| {
            let status = std::process::Command::new("wl-copy").arg(t).status();
            assert!(status.expect("wl-copy").success());
        };
        let top = |svc: &ClipService| {
            let core = lock(&svc.shared);
            core.history.entries().first().map(|e| e.content.clone())
        };
        let start = |svc: &ClipService| {
            let mut ui = ClipUi::new(
                Some(svc.access()),
                NoticeSlot::default(),
                Default::default(),
            );
            ui.seq_start(
                vec![Content::Text("um".into()), Content::Text("dois".into())],
                None,
                &mut |_, _| Ok(()),
                &mut |_, e| panic!("{e}"),
            );
            ui
        };

        let order = |svc: &ClipService| {
            let core = lock(&svc.shared);
            let entries = core.history.entries();
            entries
                .iter()
                .map(|e| e.content.clone())
                .collect::<Vec<_>>()
        };
        copy("outro");
        settle();
        copy("de antes");
        settle();
        // O "de antes" não é o topo: assim uma volta dele aparece.
        let other = lock(&svc.shared).history.entries()[1].id;
        svc.access().pasted(other);
        let expected = order(&svc);
        assert_eq!(expected.len(), 2);

        // Fim normal: o histórico não muda.
        let mut ui = start(&svc);
        ui.end_seq();
        settle();
        assert_eq!(paste(), b"de antes");
        assert_eq!(order(&svc), expected, "o texto devolvido voltou ao topo");

        // Limpar histórico no meio: nada volta.
        let mut ui = start(&svc);
        ui.clear_history();
        settle();
        assert_eq!(top(&svc), None, "algo voltou ao histórico limpo");
        assert_eq!(paste(), b"de antes");

        // Sem clipboard anterior legível, o `save` não inventa um vazio.
        let _ui = start(&svc);
        let access = svc.access();
        let monitor = access.monitor().unwrap();
        assert!(monitor.end_sequence(Duration::from_secs(1)).unwrap());
        let offer = SeqOffer {
            content: SelectionContent::text("item"),
            before: None,
            settle: None,
            follow: false,
            notify: Box::new(|_| {}),
        };
        monitor
            .offer_sequence(offer, Duration::from_secs(1))
            .unwrap();
        assert_eq!(access.save(), None);

        // Desligar o histórico devolve o clipboard antes de derrubar o monitor.
        copy("de antes");
        settle();
        let _ui = start(&svc);
        drop(monitor);
        let off = ClipboardConfig {
            enabled: false,
            ..Default::default()
        };
        // O `wl-paste` depois do monitor derrubado só vê o que outro processo guardou: a
        // conferência é o aviso de fim, dado antes de o monitor cair.
        let (tx, rx) = mpsc::channel();
        let offer = SeqOffer {
            content: SelectionContent::text("item"),
            before: Some(SelectionContent::text("de antes")),
            settle: None,
            follow: false,
            notify: Box::new(move |e| {
                let _ = tx.send(e);
            }),
        };
        let monitor = svc.access().monitor().unwrap();
        monitor
            .offer_sequence(offer, Duration::from_secs(1))
            .unwrap();
        drop(monitor);
        svc.set_config(off).unwrap();
        assert_eq!(
            rx.try_recv(),
            Ok(toolbox_linux::clipboard::SeqEvent::Lost),
            "monitor derrubado sem encerrar a sequência"
        );
    }

    fn text(t: &str) -> ClipEvent {
        ClipEvent {
            mimes: vec!["text/plain;charset=utf-8".into()],
            text: Some(t.into()),
            image: None,
            secret: false,
        }
    }

    fn persist() -> ClipboardConfig {
        ClipboardConfig {
            persist: true,
            ..ClipboardConfig::default()
        }
    }

    fn tmp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "toolbox-clip-service-{name}-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn index_lines(dir: &std::path::Path) -> Option<usize> {
        fs::read_to_string(dir.join("index.tsv"))
            .ok()
            // Sem o cabeçalho nem a linha `#next_id`.
            .map(|s| {
                s.lines()
                    .filter(|l| !l.starts_with('#'))
                    .count()
                    .saturating_sub(1)
            })
    }

    const WAIT: Duration = Duration::from_secs(5);

    #[test]
    fn captures_saves_with_debounce_and_reloads() {
        let dir = tmp("save");
        let svc = ClipService::start(persist(), Some(dir.clone())).expect("serviço");
        svc.set_app("org.kde.kate");
        svc.push_event(text("primeiro sintético"));
        svc.push_event(text("segundo sintético"));
        svc.push_event(text("primeiro sintético")); // repetida: sobe, não duplica
        assert!(svc.flush(WAIT));
        assert_eq!(svc.stats().0, 2);
        assert_eq!(index_lines(&dir), Some(2));
        drop(svc);

        let svc = ClipService::start(persist(), Some(dir.clone())).expect("serviço");
        assert_eq!(svc.stats().0, 2, "carregado na partida");
        drop(svc);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pending_save_happens_on_its_own_deadline_and_on_drop() {
        let dir = tmp("deadline");
        let svc = ClipService::start(persist(), Some(dir.clone())).expect("serviço");
        svc.push_event(text("sintético"));
        // Antes do prazo nada foi gravado; o `Drop` grava o pendente.
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(index_lines(&dir), None);
        drop(svc);
        assert_eq!(index_lines(&dir), Some(1));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn excluded_app_secret_and_transient_never_enter() {
        let dir = tmp("filters");
        let svc = ClipService::start(persist(), Some(dir.clone())).expect("serviço");
        svc.set_app("org.keepassxc.KeePassXC");
        svc.push_event(text("de um gerenciador de senhas"));
        // A janela ativa é lida quando o evento é processado: esperar a fila.
        assert!(svc.flush(WAIT));
        svc.set_app("org.kde.kate");
        svc.push_event(ClipEvent {
            secret: true,
            text: None,
            ..text("")
        });
        svc.push_event(text("antes do ditado"));
        assert!(svc.flush(WAIT));
        svc.transient().expect_any(&["texto ditado sintético"]);
        svc.push_event(text("texto ditado sintético")); // seleção do Handy
        svc.push_event(text("antes do ditado")); // restauração do Handy
        assert!(svc.flush(WAIT));
        assert_eq!(svc.stats().0, 1);
        drop(svc);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn dictation_fallback_to_the_original_never_enters() {
        // O hook do Handy caiu para o original: o Handy cola o original, não o reescrito.
        let svc = ClipService::start(ClipboardConfig::default(), None).expect("serviço");
        svc.push_event(text("antes do ditado"));
        assert!(svc.flush(WAIT));
        svc.transient()
            .expect_any(&["Reescrito sintético.", "original sintético"]);
        svc.push_event(text("original sintético"));
        svc.push_event(text("antes do ditado"));
        assert!(svc.flush(WAIT));
        assert_eq!(svc.stats().0, 1);
    }

    #[test]
    fn clear_wipes_memory_and_disk() {
        let dir = tmp("clear");
        let svc = ClipService::start(persist(), Some(dir.clone())).expect("serviço");
        svc.push_event(text("sintético"));
        assert!(svc.flush(WAIT));
        assert_eq!(index_lines(&dir), Some(1));
        svc.access().clear();
        assert!(svc.flush(WAIT));
        assert_eq!(svc.stats(), (0, 0));
        assert_eq!(index_lines(&dir), None);
        drop(svc);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn persist_off_keeps_disk_empty_and_toggles_at_runtime() {
        let dir = tmp("toggle");
        // Sobra de uma sessão com `persist = true`.
        let svc = ClipService::start(persist(), Some(dir.clone())).expect("serviço");
        svc.push_event(text("sintético"));
        drop(svc);
        assert_eq!(index_lines(&dir), Some(1));
        // Partida com `persist = false`: a cópia em disco some.
        let mut svc =
            ClipService::start(ClipboardConfig::default(), Some(dir.clone())).expect("serviço");
        assert_eq!(index_lines(&dir), None);
        svc.push_event(text("só na memória"));
        assert!(svc.flush(WAIT));
        assert_eq!(index_lines(&dir), None);
        // Ligada na recarga: grava a memória; desligada de novo: apaga.
        let _ = svc.set_config(persist());
        assert!(svc.flush(WAIT));
        assert_eq!(index_lines(&dir), Some(1));
        let _ = svc.set_config(ClipboardConfig::default());
        assert!(svc.flush(WAIT));
        assert_eq!(index_lines(&dir), None);
        assert_eq!(svc.stats().0, 1, "a memória continua");
        // Histórico desligado: memória limpa.
        let _ = svc.set_config(ClipboardConfig {
            enabled: false,
            ..ClipboardConfig::default()
        });
        assert!(svc.flush(WAIT));
        assert_eq!(svc.stats().0, 0);
        drop(svc);
        let _ = fs::remove_dir_all(&dir);
    }

    fn ids(svc: &ClipService) -> Vec<u64> {
        lock(&svc.shared)
            .history
            .entries()
            .iter()
            .map(|e| e.id)
            .collect()
    }

    #[test]
    fn window_snapshot_needs_history_and_monitor() {
        let svc = ClipService::start(ClipboardConfig::default(), None).expect("serviço");
        // Nos testes o monitor nunca conecta: colar não funcionaria.
        assert_eq!(svc.access().snapshot().unwrap_err(), Unavailable::NoMonitor);
        let off = ClipboardConfig {
            enabled: false,
            ..ClipboardConfig::default()
        };
        let svc = ClipService::start(off, None).expect("serviço");
        assert_eq!(svc.access().snapshot().unwrap_err(), Unavailable::Disabled);
    }

    #[test]
    fn pasting_never_turns_its_own_selection_into_an_entry_and_bumps_and_saves() {
        let dir = tmp("paste");
        let svc = ClipService::start(persist(), Some(dir.clone())).expect("serviço");
        svc.set_terminal_apps(&["org.kde.konsole".into()]);
        svc.push_event(text("antigo sintético"));
        svc.push_event(text("novo sintético"));
        assert!(svc.flush(WAIT));
        let [new, old] = ids(&svc)[..] else {
            panic!("duas entradas")
        };
        let access = svc.access();
        let (content, terminals) = access.prepare_paste(old).expect("entrada");
        assert_eq!(content, Content::Text("antigo sintético".into()));
        assert_eq!(terminals, vec!["org.kde.konsole".to_owned()]);
        // A seleção posta pela colagem e a repetição do Klipper: nenhuma vira entrada.
        svc.push_event(text("antigo sintético"));
        svc.push_event(text("antigo sintético"));
        assert!(svc.flush(WAIT));
        assert_eq!(
            ids(&svc),
            vec![new, old],
            "nada mudou com a seleção da colagem"
        );
        access.pasted(old);
        assert_eq!(ids(&svc), vec![old, new], "a colada sobe para o topo");
        // A mudança entra na gravação com debounce.
        assert!(svc.flush(WAIT));
        assert_eq!(index_lines(&dir), Some(2));
        assert!(access.prepare_paste(999).is_none(), "id inexistente");
        drop(svc);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn favorites_respect_the_ceiling() {
        let config = ClipboardConfig {
            max_favorites_mib: 1,
            ..ClipboardConfig::default()
        };
        let svc = ClipService::start(config, None).expect("serviço");
        let big = "x".repeat(600 * 1024);
        svc.push_event(text(&big));
        svc.push_event(text(&format!("{big}y")));
        assert!(svc.flush(WAIT));
        let [b, a] = ids(&svc)[..] else {
            panic!("duas entradas")
        };
        let access = svc.access();
        assert_eq!(access.toggle_favorite(a), FavoriteOutcome::Set);
        assert_eq!(access.toggle_favorite(b), FavoriteOutcome::OverLimit);
        assert_eq!(access.max_favorites_mib(), 1);
        assert_eq!(access.toggle_favorite(a), FavoriteOutcome::Set, "desmarcar");
        assert_eq!(access.toggle_favorite(b), FavoriteOutcome::Set);
        assert_eq!(access.toggle_favorite(12345), FavoriteOutcome::NotFound);
    }

    #[test]
    fn unknown_index_version_is_never_overwritten() {
        let dir = tmp("version");
        fs::create_dir_all(&dir).expect("dir");
        fs::write(dir.join("index.tsv"), "TBCLIP 99\n").expect("índice");
        let svc = ClipService::start(persist(), Some(dir.clone())).expect("serviço");
        svc.push_event(text("sintético"));
        assert!(svc.flush(WAIT));
        drop(svc);
        assert_eq!(
            fs::read_to_string(dir.join("index.tsv")).expect("índice"),
            "TBCLIP 99\n"
        );
        // Nem a partida com `persist = false` o apaga; só o "limpar" explícito.
        let svc = ClipService::start(ClipboardConfig::default(), Some(dir.clone())).expect("svc");
        drop(svc);
        assert!(dir.join("index.tsv").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    fn seq_texts(texts: &[&str]) -> Vec<Content> {
        texts.iter().map(|t| Content::Text((*t).into())).collect()
    }

    #[test]
    fn sequencia_avanca_na_ordem_e_termina() {
        let mut seq = PasteSequence::new(seq_texts(&["a", "b", "c"])).expect("itens");
        let mut seen = Vec::new();
        while let Some(Content::Text(t)) = seq.current() {
            seen.push((seq.position(), seq.total(), t.to_string()));
            seq.advance();
        }
        assert_eq!(
            seen,
            [(1, 3, "a".into()), (2, 3, "b".into()), (3, 3, "c".into())]
        );
        assert!(seq.finished());
        seq.advance();
        assert!(seq.current().is_none());
    }

    #[test]
    fn sequencia_vazia_nao_existe_e_o_debug_nao_mostra_o_conteudo() {
        assert!(PasteSequence::new(Vec::new()).is_none());
        let one = PasteSequence::new(seq_texts(&["segredo"])).expect("item");
        assert!(!format!("{one:?}").contains("segredo"));
    }
}
