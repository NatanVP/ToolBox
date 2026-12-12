//! Janela do histórico de clipboard no daemon (`toolbox_linux::clip_window`).
//!
//! - Roda na thread de trabalho (dona do teclado virtual): abrir, colar e favoritar chegam em
//!   ordem, como os outros jobs. Os eventos da janela voltam à fila como
//!   [`Job::ClipWindow`](crate::worker::Job::ClipWindow), por uma thread de repasse que só existe
//!   depois da primeira abertura.
//! - Sob demanda: a conexão própria com o compositor (`ClipWindowHandle::spawn`) só é feita na
//!   primeira abertura. Uma falha vira `IntegrationError`; a próxima abertura tenta de novo.
//! - Colar: [`ClipAccess::paste`] avisa o histórico antes do `set_selection` (a seleção posta
//!   pela colagem nunca vira entrada nova) e sobe a entrada para o topo depois.
//! - Colar em sequência: guarda cópias ([`PasteSequence`]), é dono do clipboard com o item
//!   atual e cola o primeiro. Cada colagem (o app pede o conteúdo: [`Job::SeqClip`], sem ler o
//!   teclado) passa à oferta do próximo. A pílula mostra o próximo texto; o clique nela e a
//!   ação `paste_next` mandam o atalho de colar. No fim, no "×" e no prazo ([`SEQ_TTL`]) o
//!   clipboard de antes volta; se o usuário copiar outra coisa, a sequência acaba e a cópia
//!   dele fica.
//! - Favorito recusado pelo teto (`max_favorites_mib`): a estrela some da janela e a bandeja
//!   avisa até a próxima abertura.
//! - Logs: ids, contagens e tempos; nunca o conteúdo nem o `app_id`.

use std::io;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use toolbox_core::clip_history::{Content, FavoriteOutcome};
use toolbox_core::snippets::Snippet;
use toolbox_linux::clip_window::{ClipWindowEvent, ClipWindowHandle, SnippetItem};
use toolbox_linux::clipboard::{SEQ_SETTLE, SelectionContent, SeqEvent, SeqNotify};
use toolbox_linux::focus::{FOCUS_TIMEOUT, FocusGate, MENU_KEYBOARD};
use toolbox_linux::keyboard::KeySink;
use toolbox_linux::overlay::{PillGuard, PillOutcome};
use toolbox_linux::tray::{Notice, TrayNotifier};

use crate::activity::Activity;
use crate::clip_service::{ClipAccess, PasteSequence, Unavailable};
use crate::worker::Job;

/// Bandeja para os avisos da janela; preenchida depois que a bandeja sobe.
#[derive(Debug, Clone, Default)]
pub struct NoticeSlot(Arc<Mutex<Option<TrayNotifier>>>);

impl NoticeSlot {
    pub fn set(&self, notifier: TrayNotifier) {
        *self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(notifier);
    }

    pub(crate) fn notice(&self, notice: Option<Notice>) {
        if let Some(n) = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
        {
            n.set_notice(notice);
        }
    }
}

/// Texto do aviso de favorito recusado.
fn over_limit_text(mib: u32) -> String {
    format!("Favorito recusado: os favoritos passariam de {mib} MiB (clipboard.max_favorites_mib)")
}

/// Quanto a sequência espera pelo próximo clique antes de ser esquecida.
pub const SEQ_TTL: Duration = Duration::from_secs(5 * 60);
pub const SEQ_DONE: &str = "Sequência concluída";
pub const SEQ_NONE: &str = "Nenhuma sequência ativa: marque 2 ou mais itens no histórico";
pub const SEQ_GONE: &str = "Os itens marcados não estão mais no histórico";

pub const SEQ_LOST: &str = "Sequência cancelada: outra cópia no clipboard";
/// Quanto do próximo texto aparece na pílula.
const SEQ_PREVIEW_CHARS: usize = 30;

/// O clipboard durante a sequência (o real é o [`ClipAccess`]; os testes, um falso).
pub trait SeqBoard: Send + Sync + std::fmt::Debug {
    /// O clipboard de agora (`None`: vazio, segredo ou ilegível; não há o que restaurar).
    fn save(&self) -> Option<SelectionContent>;
    /// Oferece `content` ([`toolbox_linux::clipboard::SeqOffer`]). `Ok(false)`: com `follow`,
    /// o clipboard já não era da sequência.
    fn offer(
        &self,
        content: &Content,
        before: Option<SelectionContent>,
        settle: Option<Duration>,
        follow: bool,
        notify: SeqNotify,
    ) -> io::Result<bool>;
    /// O atalho de colar vai sair agora (ou a pessoa vai ter de apertá-lo).
    fn arm(&self);
    /// Devolve o clipboard de antes, se ele ainda for um item da sequência.
    fn end(&self);
}

/// Arma a vigia no último instante: depois da espera e das conferências de foco, antes da tecla.
struct ArmingKeys<'a> {
    keys: &'a (dyn KeySink + Sync),
    board: Option<Arc<dyn SeqBoard>>,
}

impl KeySink for ArmingKeys<'_> {
    fn send_combo(&self, combo: &str) -> io::Result<()> {
        if let Some(board) = &self.board {
            board.arm();
        }
        self.keys.send_combo(combo)
    }
}

/// "Próximo (2/3): começo do texto". Só vai para a tela, nunca para o log.
fn next_label(position: usize, total: usize, content: &Content) -> String {
    let preview = match content {
        Content::Text(text) => {
            let mut line = String::new();
            for word in text.split_whitespace() {
                if !line.is_empty() {
                    line.push(' ');
                }
                line.push_str(word);
                if line.chars().count() > SEQ_PREVIEW_CHARS {
                    break;
                }
            }
            match line.char_indices().nth(SEQ_PREVIEW_CHARS) {
                Some((end, _)) => format!("{}…", line[..end].trim_end()),
                None => line,
            }
        }
        Content::Image { .. } => "imagem".to_owned(),
    };
    format!("Próximo ({position}/{total}): {preview}")
}

/// Quem manda o atalho de colar no app `app_id`, com o item já oferecido (os testes anotam o
/// conteúdo).
pub type SeqPaste<'a> = dyn FnMut(&Content, Option<&str>) -> io::Result<()> + 'a;
type Report<'a> = dyn FnMut(&'static str, &io::Error) + 'a;

/// Sequência em andamento; soltar tira a pílula e apaga as cópias.
struct ActiveSeq {
    /// Número da oferta no clipboard: aviso de uma oferta anterior não vale.
    offer_id: u64,
    /// Número da pílula, pelo mesmo motivo.
    pill_id: u64,
    /// O clipboard de antes da sequência.
    saved: Option<SelectionContent>,
    items: PasteSequence,
    deadline: Instant,
    pill: Option<PillGuard>,
}

impl std::fmt::Debug for ActiveSeq {
    /// Só números e tamanhos: o clipboard de antes e os itens nunca vão para o log.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ActiveSeq")
            .field("offer_id", &self.offer_id)
            .field(
                "saved_bytes",
                &self.saved.as_ref().map(SelectionContent::len),
            )
            .field("items", &self.items)
            .finish_non_exhaustive()
    }
}

/// Estado da janela na thread de trabalho.
#[derive(Debug)]
pub struct ClipUi {
    /// `None` = histórico indisponível (o serviço não subiu).
    access: Option<ClipAccess>,
    window: Option<ClipWindowHandle>,
    /// Tema da próxima abertura (o de quem vem abrir).
    theme: toolbox_core::theme::Theme,
    /// Nome desse tema (`None`: sem tema próprio, [`crate::window_theme`]).
    origin: crate::activity::PillTheme,
    /// De quem abriu a janela que está (ou esteve) aberta: a recarga resolve o tema dela por
    /// esse nome, e não pelo de quem abre agora.
    window_origin: crate::activity::PillTheme,
    /// Tema da janela aberta.
    window_theme: toolbox_core::theme::Theme,
    notices: NoticeSlot,
    /// Este módulo pôs um aviso na bandeja (só ele o limpa).
    notice_shown: bool,
    activity: Activity,
    app_focus: Arc<FocusGate>,
    /// A fila de trabalho (guardada na abertura), para a pílula responder.
    jobs: Option<Sender<Job>>,
    seq: Option<ActiveSeq>,
    seq_id: u64,
    board: Option<Arc<dyn SeqBoard>>,
    /// Pedido do modo mouse do controle enquanto a janela estiver aberta.
    pad_hold: Option<crate::pad_mouse_hold::PadMouseGuard>,
    /// A janela foi reaberta com um `close()` ainda a caminho: o `Closed` que chegar antes do
    /// primeiro `Shown` da abertura nova é o da antiga e não solta o pedido.
    reopening: bool,
}

/// O evento marca o fim da janela do histórico ou das frases (o pedido do modo mouse cai).
pub fn closes_window(event: &ClipWindowEvent) -> bool {
    matches!(
        event,
        ClipWindowEvent::Closed
            | ClipWindowEvent::Paste { .. }
            | ClipWindowEvent::Sequence { .. }
            | ClipWindowEvent::Snippet { .. }
            | ClipWindowEvent::Error(_)
    )
}

impl ClipUi {
    pub fn new(access: Option<ClipAccess>, notices: NoticeSlot, app_focus: Arc<FocusGate>) -> Self {
        let board = access.clone().map(|a| Arc::new(a) as Arc<dyn SeqBoard>);
        Self {
            board,
            access,
            window: None,
            pad_hold: None,
            reopening: false,
            theme: toolbox_core::theme::Theme::toolbox(),
            origin: None,
            window_origin: None,
            window_theme: toolbox_core::theme::Theme::toolbox(),
            notices,
            notice_shown: false,
            activity: Activity::default(),
            app_focus,
            jobs: None,
            seq: None,
            seq_id: 0,
        }
    }

    /// Pílulas do daemon, para a sequência.
    pub fn set_activity(&mut self, activity: Activity) {
        self.activity = activity;
    }

    /// Limpa o histórico na mesma fila que consome os cliques e a ação `paste_next`.
    pub fn clear_history(&mut self) {
        self.end_seq();
        match &self.access {
            Some(access) => access.clear(),
            None => tracing::warn!("limpar histórico: histórico de clipboard indisponível"),
        }
    }

    pub fn seq_deadline(&self) -> Option<Instant> {
        self.seq.as_ref().map(|seq| seq.deadline)
    }

    pub fn expire_seq(&mut self, now: Instant) {
        if self.seq_deadline().is_some_and(|deadline| now >= deadline) {
            self.end_seq();
        }
    }

    /// Encerra a sequência e devolve o clipboard de antes (o monitor só o faz se o clipboard
    /// ainda for um item dela).
    pub fn end_seq(&mut self) {
        if self.seq.take().is_some()
            && let Some(board) = &self.board
        {
            board.end();
        }
    }

    /// Começa uma sequência (substitui a anterior) e cola o primeiro item.
    pub fn seq_start(
        &mut self,
        items: Vec<Content>,
        app: Option<&str>,
        paste: &mut SeqPaste<'_>,
        report: &mut Report<'_>,
    ) {
        let Some(items) = PasteSequence::new(items) else {
            self.end_seq();
            return self.activity.inform(SEQ_GONE.into());
        };
        // Substituindo outra sequência, o "de antes" é o dela: o atual é um item nosso.
        let saved = match self.seq.take() {
            Some(old) => old.saved,
            None => self.board.as_ref().and_then(|board| board.save()),
        };
        self.seq = Some(ActiveSeq {
            offer_id: 0,
            pill_id: 0,
            saved,
            items,
            deadline: Instant::now() + SEQ_TTL,
            pill: None,
        });
        // Desarmada: só o atalho que vem em seguida (depois do foco) arma a vigia.
        if self.offer_current(None, false, report) {
            self.paste_next(app, paste, report);
        }
    }

    /// Põe o item atual no clipboard. Falha, ou clipboard já de outro dono (`follow`),
    /// encerra a sequência.
    fn offer_current(
        &mut self,
        settle: Option<Duration>,
        follow: bool,
        report: &mut Report<'_>,
    ) -> bool {
        self.seq_id += 1;
        let Some(seq) = self.seq.as_mut() else {
            return false;
        };
        seq.offer_id = self.seq_id;
        seq.deadline = Instant::now() + SEQ_TTL;
        let (id, jobs) = (seq.offer_id, self.jobs.clone());
        let notify: SeqNotify = Box::new(move |event| {
            if let Some(jobs) = &jobs {
                let _ = jobs.send(Job::SeqClip { seq: id, event });
            }
        });
        let result = match (&self.board, seq.items.current()) {
            (Some(board), Some(content)) => {
                board.offer(content, seq.saved.clone(), settle, follow, notify)
            }
            _ => Err(io::ErrorKind::NotConnected.into()),
        };
        match result {
            Ok(true) => true,
            Ok(false) => {
                self.lose_seq();
                false
            }
            Err(e) => {
                report("colar em sequência", &e);
                self.end_seq();
                false
            }
        }
    }

    /// O clipboard agora é a cópia nova de alguém: nada a restaurar.
    fn lose_seq(&mut self) {
        self.seq = None;
        tracing::info!("sequência cancelada por outra cópia");
        self.activity.inform(SEQ_LOST.into());
    }

    fn show_pill(&mut self) {
        self.seq_id += 1;
        let Some(seq) = self.seq.as_mut() else {
            return;
        };
        let Some(content) = seq.items.current() else {
            return;
        };
        let label = next_label(seq.items.position(), seq.items.total(), content);
        seq.pill_id = self.seq_id;
        let (id, jobs) = (seq.pill_id, self.jobs.clone());
        seq.pill = self.activity.offer(label, SEQ_TTL, move |outcome| {
            if let Some(jobs) = jobs {
                let _ = jobs.send(Job::SeqPill { seq: id, outcome });
            }
        });
    }

    /// Cola o item atual (clique na pílula ou ação `paste_next`). Quem avança é o pedido do
    /// app pelo conteúdo ([`ClipUi::seq_clip`]): colagem que não chega não pula item.
    pub fn paste_next(
        &mut self,
        app: Option<&str>,
        paste: &mut SeqPaste<'_>,
        report: &mut Report<'_>,
    ) {
        self.expire_seq(Instant::now());
        let Some(seq) = self.seq.as_mut() else {
            return self.activity.inform(SEQ_NONE.into());
        };
        // A pílula antiga sai antes da colagem; a nova tem outro número.
        seq.pill = None;
        if let Some(content) = seq.items.current()
            && let Err(e) = paste(content, app)
        {
            report("colar em sequência", &e);
            // Sem o nosso atalho, o Ctrl+V da pessoa precisa contar.
            if let Some(board) = &self.board {
                board.arm();
            }
        }
        self.show_pill();
    }

    /// Aviso do clipboard sobre a oferta `id`.
    pub fn seq_clip(&mut self, id: u64, event: SeqEvent, report: &mut Report<'_>) {
        let Some(seq) = self.seq.as_mut().filter(|s| s.offer_id == id) else {
            return;
        };
        match event {
            SeqEvent::Pasted { requests } => {
                tracing::info!(
                    item = seq.items.position(),
                    total = seq.items.total(),
                    pedidos = requests,
                    "item da sequência colado"
                );
                seq.items.advance();
                if seq.items.finished() {
                    self.end_seq();
                    self.activity.inform(SEQ_DONE.into());
                } else if self.offer_current(Some(SEQ_SETTLE), true, report) {
                    self.show_pill();
                }
            }
            SeqEvent::Lost => self.lose_seq(),
        }
    }

    /// Resposta da pílula `id`; cliques pendentes de uma anterior não valem.
    pub fn seq_pill(
        &mut self,
        id: u64,
        outcome: PillOutcome,
        app: Option<&str>,
        paste: &mut SeqPaste<'_>,
        report: &mut Report<'_>,
    ) {
        if self.seq.as_ref().is_none_or(|s| s.pill_id != id) {
            return;
        }
        match outcome {
            PillOutcome::Action => self.paste_next(app, paste, report),
            PillOutcome::Dismiss | PillOutcome::Expired => {
                self.end_seq();
                tracing::info!("sequência de colagem encerrada sem terminar");
            }
        }
    }

    fn arming<'a>(&self, keys: &'a (dyn KeySink + Sync)) -> ArmingKeys<'a> {
        ArmingKeys {
            keys,
            board: self.board.clone(),
        }
    }

    /// [`ClipUi::paste_next`] colando de verdade no app ativo.
    pub fn paste_next_live(&mut self, keys: &(dyn KeySink + Sync), report: &mut Report<'_>) {
        let keys = self.arming(keys);
        let mut paste = sequence_paste(self.access.clone(), Arc::clone(&self.app_focus), &keys);
        self.paste_next(None, &mut paste, report);
    }

    /// [`ClipUi::seq_pill`] colando de verdade no app ativo.
    pub fn seq_pill_live(
        &mut self,
        id: u64,
        outcome: PillOutcome,
        keys: &(dyn KeySink + Sync),
        report: &mut Report<'_>,
    ) {
        let keys = self.arming(keys);
        let mut paste = sequence_paste(self.access.clone(), Arc::clone(&self.app_focus), &keys);
        self.seq_pill(id, outcome, None, &mut paste, report);
    }

    /// Tema da janela aberta, resolvido de novo pelo nome de quem a abriu
    /// ([`ClipUi::window_origin`]) na recarga do config.
    pub fn set_window_theme(&mut self, theme: &toolbox_core::theme::Theme) {
        self.window_theme = theme.clone();
        if let Some(window) = &self.window {
            window.set_theme(theme);
        }
    }

    /// Tema da próxima abertura e o nome dele, `origin` (o de quem vem abrir,
    /// [`crate::window_theme`]): a janela já aberta continua no tema de quem a abriu.
    /// [`ClipUi::open`] e [`ClipUi::open_snippets`] o aplicam ao abrir.
    pub fn set_opening_theme(
        &mut self,
        theme: &toolbox_core::theme::Theme,
        origin: crate::activity::PillTheme,
    ) {
        self.theme = theme.clone();
        self.origin = origin;
    }

    /// Nome do tema de quem abriu a janela (`None`: sem tema próprio).
    pub fn window_origin(&self) -> Option<&str> {
        self.window_origin.as_deref()
    }

    /// A janela abre agora: fica com o tema e o nome de quem a abriu.
    pub(crate) fn note_opened(&mut self) {
        self.window_origin = self.origin.clone();
        self.window_theme = self.theme.clone();
    }

    /// Tema em que o histórico e as frases abrem agora.
    #[cfg(test)]
    pub fn opening_theme(&self) -> &toolbox_core::theme::Theme {
        &self.theme
    }

    /// Tema da janela aberta.
    #[cfg(test)]
    pub fn window_theme(&self) -> &toolbox_core::theme::Theme {
        &self.window_theme
    }

    fn clear_notice(&mut self) {
        if std::mem::take(&mut self.notice_shown) {
            self.notices.notice(None);
        }
    }

    /// Abre a janela com o histórico atual e o app ativo. `jobs` recebe os eventos dela.
    pub fn open(&mut self, jobs: &Sender<Job>) -> io::Result<()> {
        let Some(access) = &self.access else {
            return Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "histórico de clipboard indisponível",
            ));
        };
        // Reabrir o histórico também precisa devolver o teclado antes de capturar o destino.
        if self.app_focus.is_held()
            && let Some(window) = &self.window
        {
            window.close();
            self.reopening = true;
        }
        wait_app_focus(&self.app_focus)?;
        let (entries, app) = match access.snapshot() {
            Ok(s) => s,
            Err(Unavailable::Disabled) => {
                tracing::info!("janela do clipboard: histórico desligado em [clipboard]");
                return Ok(());
            }
            // A bandeja já mostra o aviso do histórico indisponível.
            Err(Unavailable::NoMonitor) => {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "sem monitor de clipboard",
                ));
            }
        };
        self.clear_notice();
        self.jobs = Some(jobs.clone());
        if self.window.is_none() {
            self.window = Some(spawn_window(jobs)?);
        }
        tracing::debug!(entradas = entries.len(), "abrindo a janela do clipboard");
        self.note_opened();
        if let Some(w) = &self.window {
            w.set_theme(&self.theme);
            w.open(entries, app);
        }
        self.hold_pad_mouse();
        Ok(())
    }

    /// Abre a janela no modo "frases" (não depende do histórico); com `ask`, já nas
    /// perguntas daquela frase.
    pub fn open_snippets(
        &mut self,
        jobs: &Sender<Job>,
        snippets: &[Snippet],
        ask: Option<&str>,
    ) -> io::Result<()> {
        self.clear_notice();
        self.jobs = Some(jobs.clone());
        if self.window.is_none() {
            self.window = Some(spawn_window(jobs)?);
        }
        self.note_opened();
        if let Some(w) = &self.window {
            w.set_theme(&self.theme);
            w.open_snippets(
                snippets.iter().map(SnippetItem::new).collect(),
                ask.map(str::to_owned),
            );
        }
        self.hold_pad_mouse();
        Ok(())
    }

    /// A janela abriu: o controle vira mouse até ela fechar. Reabrir com a janela aberta
    /// mantém o mesmo pedido.
    fn hold_pad_mouse(&mut self) {
        if self.pad_hold.is_none() {
            self.pad_hold = crate::pad_mouse_hold::hold(crate::pad_mouse_hold::PadTool::ClipWindow);
        }
    }

    /// A janela fechou (escolha, Esc, clique fora ou erro): solta o pedido do modo mouse.
    pub fn release_pad_mouse(&mut self) {
        self.pad_hold = None;
    }

    /// O evento encerra a janela atual? O `Closed` atrasado da abertura anterior não conta:
    /// a janela nova ainda não apresentou o primeiro quadro.
    pub fn ends_current_window(&mut self, event: &ClipWindowEvent) -> bool {
        match event {
            ClipWindowEvent::Shown { .. } => {
                self.reopening = false;
                false
            }
            ClipWindowEvent::Closed if self.reopening => {
                self.reopening = false;
                false
            }
            ClipWindowEvent::Error(_) => {
                self.reopening = false;
                true
            }
            other => closes_window(other),
        }
    }

    /// Trata um evento da janela. Erros vão para `report` (tipo da falha, sem conteúdo).
    pub fn event(
        &mut self,
        ev: ClipWindowEvent,
        keys: &(dyn KeySink + Sync),
        report: &mut dyn FnMut(&'static str, &io::Error),
    ) {
        if self.ends_current_window(&ev) {
            self.release_pad_mouse();
        }
        match ev {
            ClipWindowEvent::Shown { first_frame_ms } => {
                tracing::debug!(ms = first_frame_ms, "janela do clipboard apresentada");
            }
            ClipWindowEvent::Focused => tracing::debug!("janela do clipboard com foco"),
            ClipWindowEvent::Closed => tracing::debug!("janela do clipboard fechada"),
            ClipWindowEvent::Paste {
                id,
                plain,
                app_hint,
                focus_returned,
            } => {
                let Some(access) = &self.access else {
                    return;
                };
                let target = HistoryTarget {
                    access,
                    gate: &self.app_focus,
                    expected: app_hint.as_deref(),
                    focus_returned,
                    keys,
                };
                if let Err(e) = target.wait() {
                    self.activity
                        .fail("Não colei: o foco não voltou ao app".into());
                    return report("colar do histórico", &e);
                }
                match access.paste(id, plain, app_hint.as_deref(), &target) {
                    Ok(true) => tracing::info!(id, sem_formatacao = plain, "entrada colada"),
                    Ok(false) => tracing::info!(id, "entrada sumiu do histórico; nada colado"),
                    Err(e) => report("colar do histórico", &e),
                }
            }
            ClipWindowEvent::Sequence {
                ids,
                app_hint,
                focus_returned,
            } => {
                let Some(access) = self.access.clone() else {
                    return;
                };
                let gate = Arc::clone(&self.app_focus);
                let arming = self.arming(keys);
                let target = HistoryTarget {
                    access: &access,
                    gate: &gate,
                    expected: app_hint.as_deref(),
                    focus_returned,
                    keys: &arming,
                };
                if let Err(e) = target.wait() {
                    self.activity
                        .fail("Não colei: o foco não voltou ao app".into());
                    return report("colar em sequência", &e);
                }
                let items = access.copies(&ids);
                let mut paste = live_paste(&access, &target);
                self.seq_start(items, app_hint.as_deref(), &mut paste, report);
            }
            // A thread de trabalho trata antes (é dona das frases).
            ClipWindowEvent::Snippet { .. } => {}
            // O cartão de prévia tem janela própria, na thread do texto com IA ou do Editar por voz.
            ClipWindowEvent::Preview { .. } | ClipWindowEvent::PreviewVoice { .. } => {}
            // Idem: o "Pedir à IA" abre o próprio cartão (`text_tools`).
            ClipWindowEvent::Prompt { .. } => {}
            ClipWindowEvent::ToggleFavorite { id } => {
                let Some(access) = &self.access else {
                    return;
                };
                match access.toggle_favorite(id) {
                    FavoriteOutcome::Set => {
                        tracing::debug!(id, "favorito alternado");
                        self.clear_notice();
                    }
                    FavoriteOutcome::NotFound => {
                        tracing::debug!(id, "favorito: entrada não existe mais");
                    }
                    FavoriteOutcome::OverLimit => {
                        tracing::info!(id, "favorito recusado: teto dos favoritos");
                        // A janela já pintou a estrela; desfaz.
                        if let Some(w) = &self.window {
                            w.set_favorite(id, false);
                        }
                        self.notices.notice(Some(Notice {
                            text: over_limit_text(access.max_favorites_mib()),
                            attention: true,
                        }));
                        self.notice_shown = true;
                    }
                }
            }
            ClipWindowEvent::Error(message) => {
                // A thread da janela pode ter terminado: a próxima abertura conecta de novo.
                self.window = None;
                report("janela do clipboard", &io::Error::other(message));
            }
        }
    }
}

/// Confere o destino depois que o KWin publica a saída da janela do ToolBox. O `leave` da
/// própria surface diz que ela perdeu o teclado, mas não diz quem o recebeu.
struct HistoryTarget<'a> {
    access: &'a ClipAccess,
    gate: &'a FocusGate,
    expected: Option<&'a str>,
    focus_returned: bool,
    keys: &'a (dyn KeySink + Sync),
}

impl HistoryTarget<'_> {
    fn wait(&self) -> io::Result<()> {
        wait_app_focus(self.gate)?;
        self.check()
    }

    fn check(&self) -> io::Result<()> {
        history_focus(
            self.access.active_app().as_deref(),
            self.expected,
            self.focus_returned,
        )
    }
}

impl KeySink for HistoryTarget<'_> {
    fn send_combo(&self, combo: &str) -> io::Result<()> {
        // A oferta ao compositor pode demorar: confira de novo imediatamente antes do atalho.
        if MENU_KEYBOARD.is_held() || self.gate.is_held() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        self.check()?;
        self.keys.send_combo(combo)
    }
}

fn history_focus(
    active: Option<&str>,
    expected: Option<&str>,
    focus_returned: bool,
) -> io::Result<()> {
    match (expected, active) {
        (Some(expected), Some(active)) if expected == active => Ok(()),
        (None, None) if focus_returned => Ok(()),
        (_, Some(_)) => Err(io::ErrorKind::PermissionDenied.into()),
        _ => Err(io::ErrorKind::TimedOut.into()),
    }
}

fn wait_app_focus(gate: &FocusGate) -> io::Result<()> {
    if MENU_KEYBOARD.wait_released(FOCUS_TIMEOUT) && gate.wait_released(FOCUS_TIMEOUT) {
        Ok(())
    } else {
        Err(io::ErrorKind::TimedOut.into())
    }
}

/// O app que recebe o próximo item é o que está em foco depois que o radial fecha.
fn sequence_paste(
    access: Option<ClipAccess>,
    gate: Arc<FocusGate>,
    keys: &(dyn KeySink + Sync),
) -> impl FnMut(&Content, Option<&str>) -> io::Result<()> + '_ {
    move |_, _| {
        wait_app_focus(&gate)?;
        let access = access.as_ref().ok_or(io::ErrorKind::NotConnected)?;
        let app = access.active_app();
        let target = HistoryTarget {
            access,
            gate: &gate,
            expected: app.as_deref(),
            focus_returned: true, // Os dois portões acabaram de confirmar a devolução.
            keys,
        };
        access.paste_key(app.as_deref(), &target)
    }
}

/// A colagem real de um item guardado.
fn live_paste<'a>(
    access: &'a ClipAccess,
    keys: &'a dyn KeySink,
) -> impl FnMut(&Content, Option<&str>) -> io::Result<()> + 'a {
    move |_, app| access.paste_key(app, keys)
}

/// Geração da última janela conectada (o repasse de uma janela antiga não manda `Closed`).
static WINDOW_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Conecta a janela e liga o repasse dos eventos para a fila de trabalho. O repasse termina
/// quando a janela (dona do outro lado do canal) é destruída.
fn spawn_window(jobs: &Sender<Job>) -> io::Result<ClipWindowHandle> {
    let (tx, rx) = mpsc::channel::<ClipWindowEvent>();
    let window = ClipWindowHandle::spawn(tx)?;
    let jobs = jobs.clone();
    let generation = WINDOW_GENERATION.fetch_add(1, Ordering::AcqRel) + 1;
    std::thread::Builder::new()
        .name("toolbox-clip-win-fwd".into())
        .spawn(move || {
            for ev in rx {
                if jobs.send(Job::ClipWindow(ev)).is_err() {
                    return;
                }
            }
            // A thread da janela acabou sem dizer nada: o pedido do modo mouse não pode ficar
            // preso. Uma janela mais nova já em uso não é afetada.
            if WINDOW_GENERATION.load(Ordering::Acquire) == generation {
                let _ = jobs.send(Job::ClipWindow(ClipWindowEvent::Closed));
            }
        })?;
    tracing::info!("janela do clipboard conectada ao compositor");
    Ok(window)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Default)]
    struct NoKeys;
    impl KeySink for NoKeys {
        fn send_combo(&self, _combo: &str) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_late_closed_from_the_previous_open_does_not_release_the_new_window() {
        let mut ui = ClipUi::new(
            None,
            NoticeSlot::default(),
            Arc::new(toolbox_linux::focus::FocusGate::default()),
        );
        ui.reopening = true;
        assert!(
            !ui.ends_current_window(&ClipWindowEvent::Closed),
            "o antigo"
        );
        assert!(
            ui.ends_current_window(&ClipWindowEvent::Closed),
            "o da janela nova"
        );
        ui.reopening = true;
        assert!(!ui.ends_current_window(&ClipWindowEvent::Shown {
            first_frame_ms: 1.0
        }));
        assert!(ui.ends_current_window(&ClipWindowEvent::Closed));
        // Erro sempre encerra.
        ui.reopening = true;
        assert!(ui.ends_current_window(&ClipWindowEvent::Error("x".into())));
    }

    #[test]
    fn only_final_events_release_the_pad_mouse_request() {
        assert!(closes_window(&ClipWindowEvent::Closed));
        assert!(closes_window(&ClipWindowEvent::Error("x".into())));
        assert!(!closes_window(&ClipWindowEvent::Focused));
        assert!(!closes_window(&ClipWindowEvent::Shown {
            first_frame_ms: 1.0
        }));
        assert!(!closes_window(&ClipWindowEvent::ToggleFavorite { id: 1 }));
    }

    #[test]
    fn theme_reload_is_kept_before_first_open() {
        let mut ui = ClipUi::new(None, NoticeSlot::default(), Arc::default());
        let mut theme = toolbox_core::theme::Theme::toolbox();
        theme.window.radius = 0.0;
        ui.set_opening_theme(&theme, None);
        assert_eq!(ui.theme, theme);
        theme.window.radius = 24.0;
        ui.set_opening_theme(&theme, Some("pixel".into()));
        assert_eq!(ui.theme, theme);
        assert!(ui.window.is_none());
        // Sem janela, retemar a aberta não muda a próxima abertura.
        ui.set_window_theme(&toolbox_core::theme::Theme::toolbox());
        assert_eq!(ui.theme, theme);
    }

    #[test]
    fn without_history_opening_is_a_clear_error_and_events_are_ignored() {
        let mut ui = ClipUi::new(None, NoticeSlot::default(), Arc::default());
        let (jobs, _rx) = mpsc::channel();
        let e = ui.open(&jobs).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::NotConnected);
        let mut reports = 0;
        ui.event(
            ClipWindowEvent::Paste {
                id: 1,
                plain: false,
                app_hint: None,
                focus_returned: true,
            },
            &NoKeys,
            &mut |_, _| reports += 1,
        );
        ui.event(ClipWindowEvent::Error("x".into()), &NoKeys, &mut |_, _| {
            reports += 1
        });
        assert_eq!(reports, 1, "só o erro da janela é reportado");
    }

    #[test]
    fn over_limit_text_names_the_setting() {
        assert!(over_limit_text(32).contains("32 MiB"));
        assert!(over_limit_text(32).contains("max_favorites_mib"));
    }

    /// Clipboard falso: as ofertas, o aviso da oferta atual e os encerramentos.
    #[derive(Clone, Default)]
    struct FakeBoard(Arc<Mutex<BoardState>>);
    #[derive(Default)]
    struct BoardState {
        before: Option<&'static str>,
        saves: usize,
        offers: Vec<(String, Option<Duration>, bool, bool)>,
        notify: Option<SeqNotify>,
        /// O clipboard já não é da sequência: a oferta condicional é recusada.
        taken: bool,
        ends: usize,
        log: Vec<&'static str>,
    }
    impl std::fmt::Debug for FakeBoard {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("FakeBoard")
        }
    }
    impl FakeBoard {
        fn state(&self) -> std::sync::MutexGuard<'_, BoardState> {
            self.0.lock().unwrap()
        }
        fn offered(&self) -> Vec<String> {
            self.state().offers.iter().map(|o| o.0.clone()).collect()
        }
        fn ends(&self) -> usize {
            self.state().ends
        }
    }
    impl SeqBoard for FakeBoard {
        fn save(&self) -> Option<SelectionContent> {
            let mut s = self.state();
            s.saves += 1;
            s.before.map(SelectionContent::text)
        }
        fn offer(
            &self,
            content: &Content,
            before: Option<SelectionContent>,
            settle: Option<Duration>,
            follow: bool,
            notify: SeqNotify,
        ) -> io::Result<bool> {
            let text = match content {
                Content::Text(t) => t.to_string(),
                Content::Image { .. } => "imagem".into(),
            };
            let mut s = self.state();
            if follow && s.taken {
                return Ok(false);
            }
            s.offers.push((text, settle, follow, before.is_some()));
            s.notify = Some(notify);
            Ok(true)
        }
        fn arm(&self) {
            self.state().log.push("armar");
        }
        fn end(&self) {
            self.state().ends += 1;
        }
    }

    /// O clipboard avisa a oferta atual e a resposta passa pela fila.
    fn clip_event(ui: &mut ClipUi, board: &FakeBoard, jobs: &mpsc::Receiver<Job>, e: SeqEvent) {
        let notify = board.state().notify.take().expect("oferta vigiada");
        notify(e);
        let Job::SeqClip { seq, event } = jobs.try_recv().expect("evento na fila") else {
            panic!("faltou o evento do clipboard");
        };
        ui.seq_clip(seq, event, &mut no_report);
    }

    fn pasted(ui: &mut ClipUi, board: &FakeBoard, jobs: &mpsc::Receiver<Job>) {
        clip_event(ui, board, jobs, SeqEvent::Pasted { requests: 1 });
    }

    #[test]
    fn cada_ctrl_v_avanca_oferece_o_proximo_e_restaura_no_fim() {
        let (mut ui, activity, jobs, board) = seq_ui();
        board.state().before = Some("de antes");
        let mut log = Vec::new();
        ui.seq_start(
            texts(&["a", "b", "c"]),
            None,
            &mut into(&mut log),
            &mut no_report,
        );
        // Só o primeiro é colado pelo ToolBox; sem pedido do app, nada avança.
        assert_eq!(board.offered(), ["a"]);
        // Desarmada até o atalho; as seguintes já armadas e condicionais.
        assert_eq!(board.state().offers[0].1, None);
        assert!(!board.state().offers[0].2);
        assert_eq!(activity.take_offer().unwrap().0, "Próximo (1/3): a");
        // Ctrl+V do usuário: o ToolBox não manda tecla nenhuma.
        pasted(&mut ui, &board, &jobs);
        assert_eq!(activity.take_offer().unwrap().0, "Próximo (2/3): b");
        assert_eq!(board.state().offers[1].1, Some(SEQ_SETTLE));
        assert!(board.state().offers[1].2 && board.state().offers[1].3);
        pasted(&mut ui, &board, &jobs);
        assert_eq!(board.ends(), 0);
        pasted(&mut ui, &board, &jobs);
        assert_eq!(board.offered(), ["a", "b", "c"]);
        assert_eq!(board.ends(), 1);
        assert_eq!(activity.infos(), [SEQ_DONE]);
        assert!(ui.seq.is_none());
        assert_eq!(log.len(), 1);
    }

    #[test]
    fn copiar_outra_coisa_cancela_sem_restaurar_e_aviso_velho_nao_vale() {
        let (mut ui, activity, jobs, board) = seq_ui();
        board.state().before = Some("de antes");
        let mut log = Vec::new();
        ui.seq_start(
            texts(&["a", "b"]),
            None,
            &mut into(&mut log),
            &mut no_report,
        );
        let old = board.state().notify.take().unwrap();
        // Sequência nova no meio: o clipboard salvo continua o de antes da primeira.
        ui.seq_start(
            texts(&["x", "y"]),
            None,
            &mut into(&mut log),
            &mut no_report,
        );
        assert_eq!(board.state().saves, 1);
        old(SeqEvent::Pasted { requests: 1 });
        let Job::SeqClip { seq, event } = jobs.try_recv().unwrap() else {
            panic!("faltou o evento");
        };
        ui.seq_clip(seq, event, &mut no_report);
        assert_eq!(board.offered(), ["a", "x"]);
        clip_event(&mut ui, &board, &jobs, SeqEvent::Lost);
        assert!(ui.seq.is_none());
        assert_eq!(board.ends(), 0, "a cópia nova do usuário fica");
        assert_eq!(activity.infos(), [SEQ_LOST]);
    }

    #[test]
    fn copia_feita_antes_de_o_daemon_reagir_nao_e_sobrescrita() {
        let (mut ui, activity, jobs, board) = seq_ui();
        let mut log = Vec::new();
        ui.seq_start(
            texts(&["a", "b"]),
            None,
            &mut into(&mut log),
            &mut no_report,
        );
        board.state().taken = true;
        pasted(&mut ui, &board, &jobs);
        assert!(ui.seq.is_none());
        assert_eq!(board.offered(), ["a"]);
        assert_eq!(activity.infos(), [SEQ_LOST]);
    }

    #[test]
    fn a_vigia_arma_no_instante_do_atalho_depois_das_conferencias() {
        let board = FakeBoard::default();
        struct Keys(FakeBoard);
        impl KeySink for Keys {
            fn send_combo(&self, _: &str) -> io::Result<()> {
                self.0.state().log.push("atalho");
                Ok(())
            }
        }
        let service = crate::clip_service::ClipService::start(Default::default(), None).unwrap();
        let (mut ui, _activity, _jobs, _) = seq_ui();
        ui.access = Some(service.access());
        ui.board = Some(Arc::new(board.clone()));
        let mut log = Vec::new();
        ui.seq_start(
            texts(&["a", "b"]),
            None,
            &mut into(&mut log),
            &mut no_report,
        );
        ui.paste_next_live(&Keys(board.clone()), &mut no_report);
        assert_eq!(board.state().log, ["armar", "atalho"]);
        // Sem foco não há atalho, mas o Ctrl+V da pessoa precisa contar.
        ui.app_focus.hold();
        ui.paste_next_live(&Keys(board.clone()), &mut |_, _| {});
        assert_eq!(board.state().log, ["armar", "atalho", "armar"]);
    }

    #[test]
    fn o_debug_da_sequencia_nao_mostra_conteudo() {
        let (mut ui, _activity, _jobs, board) = seq_ui();
        board.state().before = Some("zzz");
        let mut log = Vec::new();
        ui.seq_start(
            texts(&["a", "b"]),
            None,
            &mut into(&mut log),
            &mut no_report,
        );
        let debug = format!("{:?}", ui.seq);
        assert!(
            !debug.contains("122"),
            "bytes do clipboard no Debug: {debug}"
        );
    }

    #[test]
    fn rotulo_mostra_o_comeco_do_proximo_numa_linha() {
        let long = Content::Text(
            "  linha um
	linha dois e mais um bocado de texto"
                .into(),
        );
        assert_eq!(
            next_label(2, 3, &long),
            "Próximo (2/3): linha um linha dois e mais um…"
        );
        let image = Content::Image {
            mime: "image/png".into(),
            data: Arc::from([0u8]),
        };
        assert_eq!(next_label(1, 2, &image), "Próximo (1/2): imagem");
    }

    fn seq_ui() -> (ClipUi, Activity, mpsc::Receiver<Job>, FakeBoard) {
        let mut ui = ClipUi::new(None, NoticeSlot::default(), Arc::default());
        let activity = Activity::default();
        ui.set_activity(activity.clone());
        let (jobs, rx) = mpsc::channel();
        ui.jobs = Some(jobs);
        let board = FakeBoard::default();
        ui.board = Some(Arc::new(board.clone()));
        (ui, activity, rx, board)
    }

    fn texts(items: &[&str]) -> Vec<Content> {
        items.iter().map(|t| Content::Text((*t).into())).collect()
    }

    /// Colagem falsa: anota o texto e o app.
    fn into(
        log: &mut Vec<(String, Option<String>)>,
    ) -> impl FnMut(&Content, Option<&str>) -> io::Result<()> + '_ {
        |content, app| {
            if let Content::Text(t) = content {
                log.push((t.to_string(), app.map(str::to_owned)));
            }
            Ok(())
        }
    }

    fn no_report(_: &'static str, e: &io::Error) {
        panic!("erro inesperado: {e}");
    }

    #[test]
    fn cada_clique_na_pilula_cola_o_proximo_e_avisa_no_fim() {
        let (mut ui, activity, jobs, board) = seq_ui();
        let mut log = Vec::new();
        ui.seq_start(
            texts(&["a", "b", "c"]),
            Some("kate"),
            &mut into(&mut log),
            &mut no_report,
        );
        for (label, app) in [
            ("Próximo (2/3): b", "konsole"),
            ("Próximo (3/3): c", "kate"),
        ] {
            pasted(&mut ui, &board, &jobs);
            let (shown, click) = activity.take_offer().expect("oferta");
            assert_eq!(shown, label);
            click(PillOutcome::Action);
            let Ok(Job::SeqPill { seq, outcome }) = jobs.try_recv() else {
                panic!("o clique não voltou à fila");
            };
            ui.seq_pill(seq, outcome, Some(app), &mut into(&mut log), &mut no_report);
        }
        let app = |a: &str| Some(a.to_owned());
        assert_eq!(
            log,
            [
                ("a".into(), app("kate")),
                ("b".into(), app("konsole")),
                ("c".into(), app("kate"))
            ]
        );
        pasted(&mut ui, &board, &jobs);
        // A pílula do último clique já não vale.
        drop(activity.take_offer());
        assert!(activity.take_offer().is_none());
        assert_eq!(activity.infos(), [SEQ_DONE]);
        // Terminada: a ação `paste_next` só avisa.
        ui.paste_next(None, &mut into(&mut log), &mut no_report);
        assert_eq!(log.len(), 3);
        assert_eq!(activity.infos(), [SEQ_DONE, SEQ_NONE]);
    }

    #[test]
    fn dispensar_ou_vencer_apaga_a_sequencia_e_resposta_velha_nao_vale() {
        for end in [PillOutcome::Dismiss, PillOutcome::Expired] {
            let (mut ui, activity, jobs, board) = seq_ui();
            board.state().before = Some("de antes");
            let mut log = Vec::new();
            ui.seq_start(
                texts(&["a", "b"]),
                None,
                &mut into(&mut log),
                &mut no_report,
            );
            let (_, old) = activity.take_offer().expect("oferta");
            // Uma sequência nova substitui a anterior.
            ui.seq_start(
                texts(&["x", "y"]),
                None,
                &mut into(&mut log),
                &mut no_report,
            );
            old(PillOutcome::Dismiss);
            let Ok(Job::SeqPill { seq, outcome }) = jobs.try_recv() else {
                panic!("faltou a resposta");
            };
            ui.seq_pill(seq, outcome, None, &mut into(&mut log), &mut no_report);
            assert!(ui.seq.is_some(), "a resposta velha não cancela a nova");
            let (_, click) = activity.take_offer().expect("oferta nova");
            click(end);
            let Ok(Job::SeqPill { seq, outcome }) = jobs.try_recv() else {
                panic!("faltou a resposta");
            };
            ui.seq_pill(seq, outcome, None, &mut into(&mut log), &mut no_report);
            assert!(ui.seq.is_none());
            assert_eq!(log.len(), 2, "só os dois primeiros itens foram colados");
            assert_eq!(board.ends(), 1);
        }
    }

    #[test]
    fn limpar_historico_apaga_copias_e_invalida_clique_pendente() {
        let service = crate::clip_service::ClipService::start(Default::default(), None).unwrap();
        let (mut ui, activity, jobs, board) = seq_ui();
        ui.access = Some(service.access());
        let remaining: Arc<[u8]> = Arc::from([1, 2, 3]);
        let mut log = Vec::new();
        ui.seq_start(
            vec![
                Content::Text("primeiro".into()),
                Content::Image {
                    mime: "image/png".into(),
                    data: remaining.clone(),
                },
            ],
            None,
            &mut into(&mut log),
            &mut no_report,
        );
        pasted(&mut ui, &board, &jobs);
        let (_, click) = activity.take_offer().unwrap();
        click(PillOutcome::Action);
        ui.clear_history();
        assert_eq!(Arc::strong_count(&remaining), 1);
        let Job::SeqPill { seq, outcome } = jobs.try_recv().unwrap() else {
            panic!("faltou o clique");
        };
        ui.seq_pill(seq, outcome, None, &mut into(&mut log), &mut no_report);
        ui.paste_next(None, &mut into(&mut log), &mut no_report);
        assert_eq!(log, [("primeiro".into(), None)]);
    }

    #[test]
    fn clique_pendente_da_oferta_anterior_nao_pula_item() {
        let (mut ui, activity, jobs, _) = seq_ui();
        let mut log = Vec::new();
        ui.seq_start(
            texts(&["a", "b", "c"]),
            None,
            &mut into(&mut log),
            &mut no_report,
        );
        let (_, old) = activity.take_offer().unwrap();
        old(PillOutcome::Action);
        ui.paste_next(None, &mut into(&mut log), &mut no_report);
        let Job::SeqPill { seq, outcome } = jobs.try_recv().unwrap() else {
            panic!("faltou o clique");
        };
        ui.seq_pill(seq, outcome, None, &mut into(&mut log), &mut no_report);
        // Ninguém pediu o conteúdo: continua no mesmo item, colado uma vez só pelo clique velho.
        assert_eq!(log, [("a".into(), None), ("a".into(), None)]);
    }

    #[test]
    fn sequence_focus_timeout_preserves_the_next_item_for_both_actions() {
        let service = crate::clip_service::ClipService::start(Default::default(), None).unwrap();
        let (mut ui, activity, jobs, board) = seq_ui();
        ui.access = Some(service.access());
        let mut colados = Vec::new();
        ui.seq_start(
            texts(&["a", "b"]),
            None,
            &mut into(&mut colados),
            &mut no_report,
        );

        pasted(&mut ui, &board, &jobs);
        // A ação pelo radial substitui a oferta anterior.
        drop(activity.take_offer().unwrap());
        let mut errors = Vec::new();
        let mut report = |_, error: &io::Error| errors.push(error.kind());
        service.set_app("toolboxd");
        ui.app_focus.hold();
        ui.paste_next_live(&NoKeys, &mut report);
        let (label, click) = activity.take_offer().unwrap();
        assert_eq!(label, "Próximo (2/2): b");
        click(PillOutcome::Action);
        let Job::SeqPill { seq, outcome } = jobs.try_recv().unwrap() else {
            panic!("faltou o clique");
        };
        ui.seq_pill_live(seq, outcome, &NoKeys, &mut report);
        let (label, _) = activity.take_offer().unwrap();
        assert_eq!(label, "Próximo (2/2): b");
        assert_eq!(errors, [io::ErrorKind::TimedOut; 2]);

        ui.app_focus.release();
        ui.paste_next(None, &mut into(&mut colados), &mut no_report);
        assert_eq!(colados, [("a".into(), None), ("b".into(), None)]);
    }

    #[test]
    fn sem_foco_confirmado_o_historico_nao_tenta_colar() {
        let service = crate::clip_service::ClipService::start(Default::default(), None).unwrap();
        let mut ui = ClipUi::new(
            Some(service.access()),
            NoticeSlot::default(),
            Arc::default(),
        );
        let activity = Activity::default();
        ui.set_activity(activity.clone());
        let mut reports = Vec::new();
        for event in [
            ClipWindowEvent::Paste {
                id: 1,
                plain: false,
                app_hint: Some("kate".into()),
                focus_returned: false,
            },
            ClipWindowEvent::Sequence {
                ids: vec![1, 2],
                app_hint: Some("kate".into()),
                focus_returned: false,
            },
        ] {
            ui.event(event, &NoKeys, &mut |_, e| reports.push(e.kind()));
        }
        assert_eq!(reports, [io::ErrorKind::TimedOut; 2]);
        assert_eq!(
            activity.notices(),
            ["Não colei: o foco não voltou ao app"; 2]
        );
    }

    #[test]
    fn historico_espera_o_relatorio_e_confere_o_destino_antes_do_atalho() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        #[derive(Default)]
        struct CountKeys(AtomicUsize);
        impl KeySink for CountKeys {
            fn send_combo(&self, _combo: &str) -> io::Result<()> {
                self.0.fetch_add(1, Ordering::Relaxed);
                Ok(())
            }
        }

        let service = crate::clip_service::ClipService::start(Default::default(), None).unwrap();
        let gate = FocusGate::new();
        let access = service.access();
        let keys = CountKeys::default();
        let target = HistoryTarget {
            access: &access,
            gate: &gate,
            expected: Some("org.kde.kate"),
            focus_returned: true,
            keys: &keys,
        };
        gate.hold();
        service.set_app("toolboxd");
        std::thread::scope(|scope| {
            scope.spawn(|| {
                // O leave já chegou. O relatório do app de destino ainda está a caminho.
                std::thread::sleep(Duration::from_millis(20));
                service.set_app("org.kde.kate");
                gate.release();
            });
            target.wait().unwrap();
        });
        target.send_combo("ctrl+v").unwrap();

        // A troca durante a confirmação da oferta do clipboard bloqueia o atalho.
        service.set_app("org.kde.konsole");
        assert_eq!(
            target.send_combo("ctrl+v").unwrap_err().kind(),
            io::ErrorKind::PermissionDenied,
        );
        assert_eq!(keys.0.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn historico_recusa_outro_app_mesmo_com_leave() {
        assert_eq!(
            history_focus(Some("org.kde.konsole"), Some("org.kde.kate"), true)
                .unwrap_err()
                .kind(),
            io::ErrorKind::PermissionDenied,
        );
        assert!(history_focus(None, Some("org.kde.kate"), true).is_err());
    }

    #[test]
    fn prazo_da_sequencia_existe_sem_o_callback_da_pilula() {
        let (mut ui, activity, _, _) = seq_ui();
        let mut log = Vec::new();
        ui.seq_start(
            texts(&["a", "b"]),
            None,
            &mut into(&mut log),
            &mut no_report,
        );
        drop(activity.take_offer().unwrap()); // Uma oferta nova substituiu a da sequência.
        let deadline = ui.seq_deadline().unwrap();
        ui.expire_seq(deadline - Duration::from_millis(1));
        assert!(ui.seq.is_some());
        ui.expire_seq(deadline);
        ui.paste_next(None, &mut into(&mut log), &mut no_report);
        assert_eq!(log, [("a".into(), None)]);
        assert!(ui.seq_deadline().is_none());
    }

    #[test]
    fn colagem_que_falha_nao_pula_o_item() {
        let (mut ui, activity, _, _) = seq_ui();
        let mut errors = 0;
        ui.seq_start(
            texts(&["a", "b"]),
            None,
            &mut |_, _| Err(io::ErrorKind::TimedOut.into()),
            &mut |_, _| errors += 1,
        );
        assert_eq!(errors, 1);
        let (label, _) = activity.take_offer().expect("oferta para tentar de novo");
        assert_eq!(label, "Próximo (1/2): a");
        let mut log = Vec::new();
        ui.paste_next(None, &mut into(&mut log), &mut no_report);
        assert_eq!(log[0].0, "a");
    }

    #[test]
    fn sequencia_de_um_item_termina_na_hora_e_vazia_so_avisa() {
        let (mut ui, activity, jobs, board) = seq_ui();
        let mut log = Vec::new();
        ui.seq_start(texts(&["só"]), None, &mut into(&mut log), &mut no_report);
        pasted(&mut ui, &board, &jobs);
        drop(activity.take_offer()); // No overlay, a guarda já a tirou.
        assert!(activity.take_offer().is_none() && ui.seq.is_none());
        ui.seq_start(Vec::new(), None, &mut into(&mut log), &mut no_report);
        assert_eq!(activity.infos(), [SEQ_DONE, SEQ_GONE]);
        assert_eq!(log.len(), 1);
    }
}
