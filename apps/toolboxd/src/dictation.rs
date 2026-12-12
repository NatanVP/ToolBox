//! Ditado com modo no daemon (D12, `docs/research/11-modos-de-ditado.md` §3.1–3.5).
//!
//! [`Dictation`] é o [`HookHandler`] do socket do hook e a fila de sessões ([`Sessions`]) da
//! thread de trabalho. O texto que chega pelo hook casa com a sessão parada mais antiga
//! ([`SessionQueue`]); [`plan_hook`] decide se ele volta como veio ou se é reescrito.
//!
//! A reescrita roda numa thread própria por pedido (`toolbox-rewrite`), nunca no laço de input,
//! na thread de trabalho (Handy e ações) nem na do pedido do hook, que só espera o resultado com
//! prazo de [`REWRITE_DEADLINE`]. Enquanto ela roda:
//! - a bandeja mostra "Reescrevendo via <provedor>";
//! - novos ditados são recusados (o Handy está processando), com aviso na bandeja;
//! - `DictationCancel` ([`Dictation::abort_rewrite`]) responde vazio: o Handy não cola nada.
//!
//! Em qualquer erro (provedor indisponível, prazo, resposta recusada pela validação), o texto
//! original volta e a bandeja avisa. Logs: só modo, provedor, bytes, ms e resultado; nunca o
//! texto, a resposta ou a chave.

use std::collections::{HashSet, VecDeque};
use std::hash::{BuildHasher, Hasher};
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use toolbox_core::DictationMode;
use toolbox_core::action::TextAiOp;
use toolbox_core::dictation::{
    DictationConfig, DictationTarget, ProviderConfig, ProviderKind, SessionQueue, VoiceSelection,
    WindowTarget, WindowTargetRegistry,
};
use toolbox_core::rewrite::{
    AppKind, ModeSpec, ProviderError, Refusal, Rejected, RewriteProvider, RewriteRequest, Style,
    VoiceEditError, canary, input_ok, text_mode, validate_output, validate_output_detailed,
    voice_edit_mode,
};
use toolbox_core::smart::{apply_spoken_commands, spoken_breaks};
use toolbox_linux::clip_window::{
    HANDY_UNAVAILABLE_MSG, PreviewCard, PreviewChoice, VoiceCardEvent, VoiceCardPort,
    VoiceCardRefiner, VoiceCardSink, VoicePreviewCloser, VoicePreviewOutcome,
    voice_card_show_preview_cancellable,
};
use toolbox_linux::clipboard::{ClipboardMonitor, SelectionContent};
use toolbox_linux::focus::{FOCUS_TIMEOUT, FocusGate};
use toolbox_linux::handy_log::HandyLog;
use toolbox_linux::keyboard::KeySink;
use toolbox_linux::overlay::{PillGuard, PillOutcome};
use toolbox_linux::selection::{
    ClipboardStamp, Selected, SelectionError, SelectionPort, WaylandPort, read_selection,
    replace_dictation_original, replace_selection_in,
};
use toolbox_linux::tray::{Notice, TrayNotifier};

use crate::activity::{Activity, ActivityGuard};
use crate::clip_service::ClipTransient;
use crate::hook::AfterReply;
#[cfg(test)]
use crate::hook::HookHandler;
use crate::logic::{HookPlan, app_kind, local_output, plan_hook};
use crate::worker::{Job, Sessions, WindowStartReply};

/// Prazo total de uma reescrita (o hook espera 25 s; o Handy desiste em 30 s).
pub const REWRITE_DEADLINE: Duration = Duration::from_secs(20);
/// Folga extra reservada antes do `deadline` do hook no modo "Editar por voz", para o daemon
/// responder `OK 0` antes de o cliente do hook estourar o prazo e colar a fala sobre a seleção.
const VOICE_EDIT_REPLY_MARGIN: Duration = Duration::from_secs(1);

fn voice_edit_hard_deadline(deadline: Instant) -> Instant {
    deadline
        .checked_sub(VOICE_EDIT_REPLY_MARGIN)
        .unwrap_or(deadline)
}
/// Aviso da pílula quando "Editar por voz" começa sem texto selecionado.
pub const VOICE_EDIT_NO_SELECTION: &str = "Selecione um texto antes";
/// Aviso quando a seleção passa do limite da IA (`rewrite::MAX_INPUT_BYTES`, 8 KiB).
pub const VOICE_EDIT_TOO_LARGE: &str = "Seleção grande demais para a IA (máx. 8 KiB)";
/// Aviso quando falta o monitor de clipboard para ler a seleção.
pub const VOICE_EDIT_NO_CLIPBOARD: &str =
    "Editar por voz precisa do histórico de clipboard ligado ([clipboard] enabled = true)";

/// Lê a seleção atual (real: [`WaylandPort`]; testes: porta falsa).
pub type VoiceSelectionReader = Arc<dyn Fn(bool) -> Result<Selected, SelectionError> + Send + Sync>;

/// Mostra o cartão de prévia com botão de microfone (injetável nos testes).
pub type VoicePreviewer = Arc<
    dyn Fn(
            PreviewCard,
            Arc<dyn VoiceCardPort>,
            VoiceCardRefiner,
        ) -> std::io::Result<VoicePreviewOutcome>
        + Send
        + Sync,
>;

/// Validação de destino mantida até o envio do atalho de colar (`Ctrl+V`), inclusive depois
/// do snapshot bloqueante e da preparação da oferta no clipboard.
pub struct VoicePasteGuard {
    pub expected_app: String,
    pub is_valid: Arc<dyn Fn() -> bool + Send + Sync>,
}

/// Cola o resultado aprovado na prévia do Editar por voz no app em foco, devolvendo o carimbo
/// do clipboard após a colagem (para oferecer "Colar o original").
pub type VoiceEditPaster = Arc<
    dyn Fn(&str, bool, &VoicePasteGuard) -> Result<Option<ClipboardStamp>, SelectionError>
        + Send
        + Sync,
>;

/// Copia o resultado aprovado para o clipboard quando a pessoa escolhe "Copiar" na prévia.
pub type ClipboardCopier = Arc<dyn Fn(&str) -> std::io::Result<()> + Send + Sync>;

/// Lê a seleção por `port` depois de esperar o foco voltar ao app (mesmo caminho do `text_ai`).
pub fn read_selection_from_port<P: SelectionPort + ?Sized>(
    port: &P,
    terminal: bool,
) -> Result<Selected, SelectionError> {
    if !port.wait_focus() {
        return Err(SelectionError::FocusChanged);
    }
    read_selection(port, terminal)
}

/// Monta o provedor `name` da configuração. `Err` traz um motivo curto, sem segredo.
pub trait ProviderFactory: Send + Sync + 'static {
    fn build(
        &self,
        name: &str,
        config: &ProviderConfig,
    ) -> Result<Box<dyn RewriteProvider>, String>;
}

/// Provedores reais (`toolbox_linux::rewrite`), com a chave lida do armazenamento de segredos.
#[derive(Debug, Default)]
pub struct RealProviders;

impl ProviderFactory for RealProviders {
    fn build(
        &self,
        name: &str,
        config: &ProviderConfig,
    ) -> Result<Box<dyn RewriteProvider>, String> {
        use toolbox_linux::rewrite::{build, secrets};
        match secrets::default_source() {
            Some(source) => build(name, config, &source).map_err(|e| e.to_string()),
            // Sem HOME não há arquivo de segredos; um provedor sem chave ainda funciona.
            None => build(name, config, &NoSecrets).map_err(|e| e.to_string()),
        }
    }
}

/// Nenhum segredo disponível.
struct NoSecrets;

impl toolbox_linux::rewrite::secrets::SecretSource for NoSecrets {
    fn get(
        &self,
        _name: &str,
    ) -> Result<
        Option<toolbox_linux::rewrite::secrets::Secret>,
        toolbox_linux::rewrite::secrets::SecretError,
    > {
        Ok(None)
    }
}

/// Para onde vão os avisos do ditado (a bandeja, ou nada).
pub trait Notify: Send + Sync + 'static {
    fn notice(&self, notice: Option<Notice>);
}

impl Notify for TrayNotifier {
    fn notice(&self, notice: Option<Notice>) {
        self.set_notice(notice);
    }
}

/// Resultado entregue ao pedido do hook que espera a reescrita.
enum Msg {
    Done(Result<Rewritten, PipelineError>),
    VoiceEdit(Result<String, VoiceEditRunError>),
    Cancelled,
}

/// Texto reescrito e aprovado pelas validações, com o modelo que respondeu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rewritten {
    pub text: String,
    pub model: String,
}

/// Por que o pipeline não entregou texto reescrito: o chamador cola [`fallback_output`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PipelineError {
    Provider(ProviderError),
    Rejected(Rejected),
}

/// O pipeline de um ditado com IA (Smart Dictation), sem fila, bandeja nem espera do hook:
/// pré-processamento determinístico ([`apply_spoken_commands`]: "nova linha" e "novo parágrafo"
/// viram quebras), provedor e validações da saída ([`validate_output`], que inclui as do
/// `toolbox_core::smart`). É o mesmo código do hook (na thread `toolbox-rewrite`) e do
/// `toolboxd eval-dictation`, para o avaliador medir exatamente o que o usuário recebe.
pub fn rewrite_pipeline(
    provider: &dyn RewriteProvider,
    req: &RewriteRequest<'_>,
    deadline: Instant,
    cancel: &AtomicBool,
) -> Result<Rewritten, PipelineError> {
    input_ok(req.text).map_err(PipelineError::Provider)?;
    // Texto selecionado ("Editar por voz" / `text_ai`): já vem escrito, sem comandos falados.
    if matches!(req.mode.style, Style::Text(_)) {
        let out = provider
            .rewrite(req, deadline, cancel)
            .map_err(PipelineError::Provider)?;
        let text = validate_output(req, &out.text).map_err(PipelineError::Rejected)?;
        return Ok(Rewritten {
            text,
            model: out.model,
        });
    }
    // Só comando falado ("Nova linha."): nada para a IA (nem cota gasta), só as quebras.
    if let Some(text) = breaks_only(req.text, req.app_hint) {
        return Ok(Rewritten {
            text,
            model: String::new(),
        });
    }
    let prepared = apply_spoken_commands(req.text);
    let req = RewriteRequest {
        text: &prepared,
        ..*req
    };
    let out = provider
        .rewrite(&req, deadline, cancel)
        .map_err(PipelineError::Provider)?;
    let text = validate_output(&req, &out.text).map_err(PipelineError::Rejected)?;
    Ok(Rewritten {
        text,
        model: out.model,
    })
}

/// O que é colado quando a reescrita falha: a transcrição com os comandos falados já como
/// quebras de linha, ajustada ao destino (num terminal, as quebras viram espaço).
pub fn fallback_output(text: &str, app: AppKind) -> String {
    breaks_only(text, app).unwrap_or_else(|| local_output(&apply_spoken_commands(text), app))
}

/// Ditado que era só comando falado ("Nova linha.", "Novo parágrafo."): as quebras pedidas,
/// sem IA. Num terminal, nada (um Enter colado executaria o comando). `None` se há texto.
pub fn breaks_only(text: &str, app: AppKind) -> Option<String> {
    let breaks = spoken_breaks(text)?;
    Some(if app == AppKind::Terminal {
        String::new()
    } else {
        breaks
    })
}

/// Reescrita em andamento.
struct InFlight {
    id: u64,
    provider: String,
    cancel: Arc<AtomicBool>,
    reply: Sender<Msg>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ExternalWindow {
    app_id: String,
    pid: Option<u32>,
    window_id: Option<String>,
}

struct Inner {
    config: DictationConfig,
    queue: SessionQueue,
    /// `app_id` da janela ativa (KWin); nunca o título.
    app_id: String,
    /// Nossa própria surface (prévia/menu) está como janela ativa no KWin.
    own_focus: bool,
    /// Última janela externa `(app_id, pid, window_id)`, para distinguir o retorno da prévia de
    /// uma troca (inclusive entre duas janelas do mesmo processo).
    last_external: Option<ExternalWindow>,
    /// Quantos ciclos `própria surface → mesma janela externa` são aceitos durante uma prévia.
    preview_returns_left: u8,
    in_flight: Option<InFlight>,
    /// Provedores já avisados como indisponíveis (o aviso de log sai uma vez).
    warned: HashSet<String>,
}

/// Tolera um único retorno do foco da nossa prévia para a mesma janela externa enquanto o cartão
/// de prévia do "Editar por voz" está aberto e fechando.
struct PreviewReturnGuard<'a>(&'a Dictation);

impl<'a> PreviewReturnGuard<'a> {
    fn enter(service: &'a Dictation) -> Self {
        service.lock().preview_returns_left = 1;
        Self(service)
    }
}

impl Drop for PreviewReturnGuard<'_> {
    fn drop(&mut self) {
        self.0.lock().preview_returns_left = 0;
    }
}

const ORIGINAL_TTL: Duration = Duration::from_secs(8);
const HANDY_PASTE_WAIT: Duration = Duration::from_secs(5);

pub struct OriginalCandidate {
    text: Arc<str>,
    app_id: String,
    terminal: bool,
    focus_at: u64,
    activity: Activity,
}

/// A resposta da pílula entrega o texto só quando há clique. O Debug é opaco
/// porque os trabalhos da fila também são depurados.
pub struct OriginalPaste {
    text: Arc<str>,
    app_id: String,
    terminal: bool,
    focus_epoch: Arc<AtomicU64>,
    focus_at: u64,
    session_epoch: Arc<AtomicU64>,
    session_at: u64,
    deadline: Instant,
    clipboard: ClipboardStamp,
}

impl std::fmt::Debug for OriginalPaste {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OriginalPaste").finish_non_exhaustive()
    }
}

impl OriginalPaste {
    fn eligible(&self, now: Instant) -> bool {
        now < self.deadline && self.context_current()
    }

    fn context_current(&self) -> bool {
        self.focus_epoch.load(Ordering::Acquire) == self.focus_at
            && self.session_epoch.load(Ordering::Acquire) == self.session_at
    }

    pub fn paste(&self, clip: Option<&ClipTransient>, keys: &dyn KeySink, activity: &Activity) {
        if !self.eligible(Instant::now()) {
            activity.fail("O prazo acabou ou a janela do ditado mudou".into());
            return;
        }
        let Some((clip, monitor)) = clip.and_then(|clip| Some((clip, clip.monitor()?))) else {
            activity.fail("Clipboard indisponível para colar o original".into());
            return;
        };
        let transient = |texts: &[&str]| clip.expect_any(texts);
        // A ação admitida antes do prazo precisa terminar, mesmo se o relógio vencer
        // entre Ctrl+Z e o atalho de colar. Só a mudança de foco ou sessão interrompe.
        let active = || self.context_current().then(|| self.app_id.clone());
        let port = WaylandPort::new(&monitor, keys, &transient, &active);
        // O hash e o contador detectam mudanças no clipboard. Digitação e colagens com
        // a mesma oferta podem mudar o Undo sem mudar o clipboard; nunca lemos o teclado.
        // O KWin informa a janela, não o painel com foco. Um terminal integrado (como o
        // do VS Code) classificado como editor pode receber Ctrl+Z.
        let terminal = self.terminal || clip.is_terminal(&self.app_id);
        if let Err(e) =
            replace_dictation_original(&port, &self.text, terminal, &self.app_id, &self.clipboard)
        {
            activity.fail(e.user_message().into());
        }
    }
}

fn offer_original(
    activity: &Activity,
    jobs: Sender<Job>,
    original: OriginalPaste,
) -> Option<PillGuard> {
    let ttl = original.deadline.saturating_duration_since(Instant::now());
    activity.offer("Colar o original".into(), ttl, move |outcome| {
        if outcome == PillOutcome::Action && original.eligible(Instant::now()) {
            let _ = jobs.send(Job::DictationOriginal(original));
        }
    })
}

/// Serviço do ditado com modo. Compartilhado por `Arc` entre o hook, a thread de trabalho e o
/// laço principal (configuração e janela ativa).
pub struct Dictation {
    inner: Mutex<Inner>,
    providers: Box<dyn ProviderFactory>,
    notify: Mutex<Option<Box<dyn Notify>>>,
    /// Pílula e ícone de "processando" enquanto a reescrita roda.
    activity: Mutex<Activity>,
    /// Preparação ou gravação confirmada, até a parada, cancelamento ou falha.
    recording: Mutex<Option<ActivityGuard>>,
    original: Mutex<Option<PillGuard>>,
    original_jobs: OnceLock<Sender<Job>>,
    /// Invalida "Colar o original" em troca de janela, novo ditado ou cancelamento.
    focus_epoch: Arc<AtomicU64>,
    /// Conta só mudanças de janela ativa (`set_app`), para conferir o foco do "Editar por voz".
    window_epoch: Arc<AtomicU64>,
    /// A atividade de cada sessão da fila, com o tema do gesto que a começou fixado, pelo
    /// instante de início ([`SessionQueue::push`]): a reescrita chega depois, talvez com outro
    /// trabalho no meio, e a pílula dela sai no tema da sessão. No máximo
    /// [`toolbox_core::dictation::MAX_SESSIONS`], como a fila.
    session_pills: Mutex<VecDeque<(Instant, Activity)>>,
    /// Leitura da seleção para o modo "Editar por voz" (injetável nos testes).
    selection_reader: Mutex<Option<VoiceSelectionReader>>,
    /// Portão de foco do app ativo (esperado antes de ler seleção e depois da prévia).
    app_focus: Mutex<Option<Arc<FocusGate>>>,
    /// `[text_ai] preview`: também vale para "Editar por voz".
    preview: AtomicBool,
    /// Tema do cartão de prévia.
    theme: Arc<Mutex<toolbox_core::theme::Theme>>,
    /// Cartão de prévia com microfone (injetável nos testes: nenhuma janela real).
    previewer: Mutex<VoicePreviewer>,
    /// Cola o resultado aprovado na prévia do Editar por voz (fora do hook).
    paster: Mutex<Option<VoiceEditPaster>>,
    /// Cópia para o clipboard quando a pessoa escolhe "Copiar" na prévia.
    copier: Mutex<Option<ClipboardCopier>>,
    /// Destinos ativos de ditado para janelas do ToolBox (prévia / Perguntar sobre a tela).
    window_targets: Mutex<WindowTargetRegistry<VoiceCardSink>>,
    /// Marcador vazio ao lado do socket do hook (suprime fallback em falha de transporte).
    window_marker: Mutex<Option<PathBuf>>,
    /// Época de pausa da sessão (logind), usada na oferta "Colar o original" após a prévia.
    session_epoch: Mutex<Arc<AtomicU64>>,
    /// Cartões de prévia por voz abertos agora, para fechar imediatamente se a sessão pausar.
    active_previews: Arc<Mutex<Vec<(u64, VoicePreviewCloser)>>>,
    /// Só em testes: roda a prévia de `AfterReply` inline (sem spawnar thread extra).
    #[cfg(test)]
    preview_inline: AtomicBool,
    next_window_id: AtomicU64,
    next_id: AtomicU64,
}

impl std::fmt::Debug for Dictation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Dictation").finish_non_exhaustive()
    }
}

/// Como terminou um pedido do hook (campo `resultado` do log).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Ok,
    Original(&'static str),
    Cancelled,
}

impl Dictation {
    pub fn new(config: DictationConfig, providers: impl ProviderFactory) -> Self {
        let theme = Arc::new(Mutex::new(toolbox_core::theme::Theme::toolbox()));
        let preview_theme = Arc::clone(&theme);
        let active_previews: Arc<Mutex<Vec<(u64, VoicePreviewCloser)>>> =
            Arc::new(Mutex::new(Vec::new()));
        let previews_for_cb = Arc::clone(&active_previews);
        let preview_seq = Arc::new(AtomicU64::new(1));
        let previewer: VoicePreviewer = Arc::new(move |card, voice, refine| {
            struct PreviewCloserGuard {
                list: Arc<Mutex<Vec<(u64, VoicePreviewCloser)>>>,
                id: u64,
            }
            impl Drop for PreviewCloserGuard {
                fn drop(&mut self) {
                    self.list
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .retain(|(id, _)| *id != self.id);
                }
            }
            let theme = preview_theme
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            let id = preview_seq.fetch_add(1, Ordering::Relaxed);
            // Cartão de prévia aberto: o controle vira mouse até fechar (qualquer desfecho).
            let _pad_hold = crate::pad_mouse_hold::hold(crate::pad_mouse_hold::PadTool::Card);
            let _guard = PreviewCloserGuard {
                list: Arc::clone(&previews_for_cb),
                id,
            };
            let list = Arc::clone(&previews_for_cb);
            voice_card_show_preview_cancellable(card, &theme, voice, refine, move |closer| {
                list.lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push((id, closer));
            })
        });
        Dictation {
            inner: Mutex::new(Inner {
                config,
                queue: SessionQueue::new(),
                app_id: String::new(),
                own_focus: false,
                last_external: None,
                preview_returns_left: 0,
                in_flight: None,
                warned: HashSet::new(),
            }),
            providers: Box::new(providers),
            notify: Mutex::new(None),
            activity: Mutex::new(Activity::default()),
            recording: Mutex::new(None),
            original: Mutex::new(None),
            original_jobs: OnceLock::new(),
            focus_epoch: Arc::new(AtomicU64::new(0)),
            window_epoch: Arc::new(AtomicU64::new(0)),
            session_pills: Mutex::new(VecDeque::new()),
            selection_reader: Mutex::new(None),
            app_focus: Mutex::new(None),
            preview: AtomicBool::new(false),
            theme,
            previewer: Mutex::new(previewer),
            paster: Mutex::new(None),
            copier: Mutex::new(None),
            window_targets: Mutex::new(WindowTargetRegistry::new()),
            window_marker: Mutex::new(None),
            session_epoch: Mutex::new(Arc::new(AtomicU64::new(0))),
            active_previews,
            #[cfg(test)]
            preview_inline: AtomicBool::new(false),
            next_window_id: AtomicU64::new(1),
            next_id: AtomicU64::new(1),
        }
    }

    /// Liga a leitura de seleção, a cópia da prévia e o portão de foco ao compositor real.
    pub fn set_selection_port(
        self: &Arc<Self>,
        clip: Option<ClipTransient>,
        keys: crate::text_tools::SharedKeySink,
        app_focus: Arc<FocusGate>,
    ) {
        *self
            .app_focus
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&app_focus));
        let Some(clip) = clip else {
            return;
        };
        let copy_clip = clip.clone();
        *self.copier.lock().unwrap_or_else(PoisonError::into_inner) =
            Some(Arc::new(move |text: &str| {
                let monitor = copy_clip.monitor().ok_or_else(|| {
                    std::io::Error::new(std::io::ErrorKind::NotConnected, "clipboard indisponível")
                })?;
                // Copiar da prévia usa a dica de exclusão do histórico: o resultado fica só no
                // clipboard vivo, nunca no histórico nem no disco (`clipboard.persist`).
                monitor.set_selection(SelectionContent::private_text(text), Duration::from_secs(1))
            }));
        let paste_clip = clip.clone();
        let paste_keys = Arc::clone(&keys);
        let paste_focus = Arc::clone(&app_focus);
        let paste_service = Arc::downgrade(self);
        let paster: VoiceEditPaster = Arc::new(move |text, terminal, guard| {
            let Some(service) = paste_service.upgrade() else {
                return Err(SelectionError::FocusChanged);
            };
            let Some(monitor) = paste_clip.monitor() else {
                return Err(SelectionError::Io(std::io::Error::new(
                    std::io::ErrorKind::NotConnected,
                    "clipboard indisponível",
                )));
            };
            let transient = |texts: &[&str]| paste_clip.expect_any(texts);
            let active = || (guard.is_valid)().then(|| guard.expected_app.clone());
            let port = WaylandPort::new(&monitor, &*paste_keys, &transient, &active)
                .with_app_focus(&paste_focus);
            replace_selection_in(&port, text, terminal, &guard.expected_app)?;
            if port.take_clipboard_lost() {
                service.notice(Some(Notice {
                    text: "O clipboard anterior não pôde ser restaurado".into(),
                    attention: true,
                }));
            }
            Ok(ClipboardStamp::capture(&monitor).ok())
        });
        *self.paster.lock().unwrap_or_else(PoisonError::into_inner) = Some(paster);
        let service = Arc::downgrade(self);
        let reader: VoiceSelectionReader = Arc::new(move |terminal| {
            let Some(service) = service.upgrade() else {
                return Err(SelectionError::FocusChanged);
            };
            let Some(monitor) = clip.monitor() else {
                return Err(SelectionError::Io(std::io::Error::new(
                    std::io::ErrorKind::NotConnected,
                    "clipboard indisponível",
                )));
            };
            let transient = |texts: &[&str]| clip.expect_any(texts);
            let active = || {
                let inner = service.lock();
                (!inner.app_id.is_empty()).then(|| inner.app_id.clone())
            };
            let port =
                WaylandPort::new(&monitor, &*keys, &transient, &active).with_app_focus(&app_focus);
            let result = read_selection_from_port(&port, terminal);
            if port.take_clipboard_lost() {
                service.notice(Some(Notice {
                    text: "O clipboard anterior não pôde ser restaurado".into(),
                    attention: true,
                }));
            }
            result
        });
        *self
            .selection_reader
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(reader);
    }

    #[cfg(test)]
    pub fn set_selection_reader(&self, reader: VoiceSelectionReader) {
        *self
            .selection_reader
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(reader);
    }

    /// Liga a prévia antes de substituir (`[text_ai] preview`), também no "Editar por voz".
    pub fn set_preview(&self, on: bool) {
        self.preview.store(on, Ordering::Release);
    }

    /// Tema do cartão de prévia.
    pub fn set_theme(&self, theme: &toolbox_core::theme::Theme) {
        *self.theme.lock().unwrap_or_else(PoisonError::into_inner) = theme.clone();
    }

    /// Liga a época de pausa da sessão (logind) para a oferta "Colar o original" da prévia.
    pub fn set_session_epoch(&self, epoch: Arc<AtomicU64>) {
        *self
            .session_epoch
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = epoch;
    }

    fn session_epoch_handle(&self) -> Arc<AtomicU64> {
        Arc::clone(
            &self
                .session_epoch
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        )
    }

    /// Chamado quando a sessão pausa/suspende ou volta: encerra qualquer cartão de prévia
    /// aberto e cancela a reescrita em andamento para que nada antigo cole depois da pausa.
    pub fn on_session_epoch_changed(&self) {
        let closers: Vec<VoicePreviewCloser> = self
            .active_previews
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|(_, closer)| closer.clone())
            .collect();
        for closer in closers {
            closer.close();
        }
        let _ = self.abort_rewrite();
    }

    /// Configura o caminho do marcador de destino de janela ao lado do socket do hook.
    pub fn set_window_marker(&self, path: PathBuf) {
        *self
            .window_marker
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(path);
    }

    fn write_window_marker(&self, present: bool) {
        let Some(path) = self
            .window_marker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        else {
            return;
        };
        if present {
            let _ = std::fs::OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .mode(0o600)
                .open(&path);
        } else {
            let _ = std::fs::remove_file(&path);
        }
    }

    /// Cria uma porta de voz reutilizável para um cartão do ToolBox (prévia ou Perguntar sobre a tela).
    pub fn voice_card_port(self: &Arc<Self>) -> Arc<dyn VoiceCardPort> {
        Arc::new(DaemonVoicePort {
            dictation: Arc::clone(self),
            window_id: self.next_window_id.fetch_add(1, Ordering::Relaxed),
            generation: AtomicU64::new(0),
        })
    }

    fn register_window_target(&self, target: WindowTarget, sink: VoiceCardSink) {
        if let Some(old) = self
            .window_targets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .register(target, sink)
        {
            old(VoiceCardEvent::Cancelled);
        }
    }

    fn unregister_window_target(&self, target: WindowTarget) -> bool {
        self.window_targets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .unregister(target)
    }

    #[cfg(test)]
    pub fn set_previewer(&self, previewer: VoicePreviewer) {
        *self
            .previewer
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = previewer;
    }

    #[cfg(test)]
    pub fn set_paster(&self, paster: VoiceEditPaster) {
        *self.paster.lock().unwrap_or_else(PoisonError::into_inner) = Some(paster);
    }

    #[cfg(test)]
    pub fn set_preview_inline(&self, inline: bool) {
        self.preview_inline.store(inline, Ordering::Release);
    }

    #[cfg(test)]
    pub fn set_copier(&self, copier: ClipboardCopier) {
        *self.copier.lock().unwrap_or_else(PoisonError::into_inner) = Some(copier);
    }

    #[cfg(test)]
    pub fn set_app_focus(&self, gate: Arc<FocusGate>) {
        *self
            .app_focus
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(gate);
    }

    /// Lê a seleção atual para uma nova sessão de "Editar por voz". Em `Err(aviso)`, a gravação
    /// não começa e o chamador encerra a preparação com `aviso` na pílula, sem cancelar o Handy.
    pub fn prepare_voice_edit(&self) -> Result<VoiceSelection, &'static str> {
        let reader = self
            .selection_reader
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .ok_or(VOICE_EDIT_NO_CLIPBOARD)?;
        if let Some(gate) = self
            .app_focus
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            && !gate.wait_released(FOCUS_TIMEOUT)
        {
            return Err(SelectionError::FocusChanged.user_message());
        }
        let session_epoch = self.session_epoch_handle();
        let session_at = session_epoch.load(Ordering::Acquire);
        if !session_at.is_multiple_of(2) {
            return Err("Sessão pausada; nada foi substituído");
        }
        let (terminal, window_id) = {
            let inner = self.lock();
            (
                app_kind(&inner.config, &inner.app_id) == AppKind::Terminal,
                inner
                    .last_external
                    .as_ref()
                    .and_then(|w| w.window_id.clone()),
            )
        };
        let selected = reader(terminal).map_err(|e| match e {
            SelectionError::NoSelection => VOICE_EDIT_NO_SELECTION,
            SelectionError::TooLarge => VOICE_EDIT_TOO_LARGE,
            other => other.user_message(),
        })?;
        if selected.text.trim().is_empty() {
            return Err(VOICE_EDIT_NO_SELECTION);
        }
        if input_ok(&selected.text).is_err() {
            return Err(VOICE_EDIT_TOO_LARGE);
        }
        if session_epoch.load(Ordering::Acquire) != session_at {
            return Err("Sessão pausada; nada foi substituído");
        }
        let focus_at = self.window_epoch.load(Ordering::Acquire);
        Ok(VoiceSelection {
            text: selected.text.into(),
            app_id: selected.app,
            window_id,
            focus_at,
            session_at,
        })
    }

    /// Liga a pílula e o ícone de "processando" (overlay e bandeja nascem depois do serviço).
    pub fn set_activity(&self, activity: Activity) {
        *self
            .activity
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = activity;
    }

    pub fn set_original_jobs(&self, jobs: Sender<Job>) {
        let _ = self.original_jobs.set(jobs);
    }

    /// Arma o observador antes de devolver a reescrita ao Handy. A espera só começa depois
    /// de o socket aceitar a resposta. Sem a confirmação da colagem não se oferece Ctrl+Z.
    pub fn original_after_reply(
        self: &Arc<Self>,
        candidate: OriginalCandidate,
        monitor: Arc<ClipboardMonitor>,
        session_epoch: Arc<AtomicU64>,
        session_at: u64,
    ) -> Option<AfterReply> {
        let jobs = self.original_jobs.get()?.clone();
        let log = HandyLog::open_default().ok()?;
        let service = Arc::clone(self);
        Some(Box::new(move || {
            if !matches!(log.wait_pasted(Instant::now() + HANDY_PASTE_WAIT), Ok(true)) {
                return;
            }
            let Ok(clipboard) = ClipboardStamp::capture(&monitor) else {
                return;
            };
            let original = OriginalPaste {
                text: candidate.text,
                app_id: candidate.app_id,
                terminal: candidate.terminal,
                focus_epoch: Arc::clone(&service.focus_epoch),
                focus_at: candidate.focus_at,
                session_epoch,
                session_at,
                deadline: Instant::now() + ORIGINAL_TTL,
                clipboard,
            };
            let mut pill = service
                .original
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if original.eligible(Instant::now()) {
                *pill = offer_original(&candidate.activity, jobs, original);
            }
        }))
    }

    fn activity(&self) -> Activity {
        self.activity
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn set_recording(&self, guard: Option<ActivityGuard>) {
        // A guarda antiga cai fora do lock: o Drop também publica na bandeja.
        let old = std::mem::replace(
            &mut *self
                .recording
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
            guard,
        );
        drop(old);
    }

    fn invalidate_original(&self) {
        self.focus_epoch.fetch_add(1, Ordering::AcqRel);
        self.original
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        // Fila, configuração e flags: um pânico com o lock na mão não deixa nada inválido a
        // ponto de valer derrubar o ditado.
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Liga os avisos à bandeja (ela nasce depois do serviço).
    pub fn set_notifier(&self, notify: impl Notify) {
        *self
            .notify
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Box::new(notify));
    }

    fn notice(&self, notice: Option<Notice>) {
        if let Some(n) = self
            .notify
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
        {
            n.notice(notice);
        }
    }

    /// `[dictation]` mudou (reload).
    pub fn set_config(&self, config: &DictationConfig) {
        let mut inner = self.lock();
        if inner.config != *config {
            inner.config = config.clone();
            inner.warned.clear();
        }
    }

    /// Um evento de janela ativa invalida a oferta, inclusive entre janelas do mesmo app.
    #[cfg(test)]
    pub fn set_app(&self, app_id: &str) {
        self.set_window(app_id, None, None, false);
    }

    /// Atualiza a janela ativa vinda do KWin. `own = true` quando a janela é do próprio
    /// `toolboxd` (menu radial ou cartão de prévia): durante a prévia do "Editar por voz", um
    /// único retorno à mesma janela externa (mesmo `app_id`, `pid` e `window_id` real do KWin)
    /// não conta como troca de janela.
    pub fn set_window(&self, app_id: &str, pid: Option<u32>, window_id: Option<&str>, own: bool) {
        let mut inner = self.lock();
        if own {
            app_id.clone_into(&mut inner.app_id);
            inner.own_focus = true;
            if inner.preview_returns_left == 0 {
                self.window_epoch.fetch_add(1, Ordering::AcqRel);
                drop(inner);
                self.invalidate_original();
            }
            return;
        }
        let returned_from_preview = inner.own_focus
            && inner.preview_returns_left > 0
            && inner.last_external.as_ref().is_some_and(|last| {
                // Dois IDs ausentes NUNCA são a mesma janela: sem ID, na dúvida, é troca.
                window_id.is_some()
                    && last.app_id == app_id
                    && last.pid == pid
                    && last.window_id.as_deref() == window_id
            });
        app_id.clone_into(&mut inner.app_id);
        inner.own_focus = false;
        inner.last_external = (!app_id.is_empty()).then(|| ExternalWindow {
            app_id: app_id.to_owned(),
            pid,
            window_id: window_id.map(str::to_owned),
        });
        if returned_from_preview {
            inner.preview_returns_left -= 1;
            return;
        }
        self.window_epoch.fetch_add(1, Ordering::AcqRel);
        drop(inner);
        self.invalidate_original();
    }

    /// `DictationCancel` do usuário: a reescrita em andamento responde vazio. `true` se havia uma.
    pub fn abort_rewrite(&self) -> bool {
        let Some(flight) = self.lock().in_flight.take() else {
            return false;
        };
        flight.cancel.store(true, Ordering::Relaxed);
        let _ = flight.reply.send(Msg::Cancelled);
        self.notice(None);
        tracing::info!(provedor = %flight.provider, "reescrita cancelada pelo usuário");
        true
    }

    /// A atividade (com o tema fixado) da sessão que começou em `since`, tirada da lista.
    fn session_pill(&self, since: Instant) -> Option<Activity> {
        let mut pills = self
            .session_pills
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let index = pills.iter().position(|(t, _)| *t == since)?;
        pills.remove(index).map(|(_, activity)| activity)
    }

    /// Reescreve `text` com `provider`, esperando até `deadline`; a pílula sai em `pill` (a
    /// atividade da sessão). Devolve o texto a colar.
    fn rewrite(
        &self,
        text: &str,
        spec: &ModeSpec,
        provider: &str,
        app: AppKind,
        deadline: Instant,
        pill: Option<Activity>,
    ) -> (String, Outcome) {
        let original = |why| (fallback_output(text, app), Outcome::Original(why));
        if input_ok(text).is_err() {
            return original("grande_demais");
        }
        // Só comando falado: as quebras, sem provedor nem aviso na bandeja.
        if let Some(breaks) = breaks_only(text, app) {
            return (breaks, Outcome::Ok);
        }
        let (config, glossary) = {
            let inner = self.lock();
            if let Some(f) = &inner.in_flight {
                tracing::warn!(provedor = %f.provider, "reescrita já em andamento");
                return original("ocupado");
            }
            (
                inner.config.provider(provider),
                inner.config.glossary.clone(),
            )
        };
        let Some(config) = config else {
            return original("provedor_inexistente");
        };
        let chatgpt = is_chatgpt(&config);
        let built = match self.providers.build(provider, &config) {
            Ok(p) => p,
            Err(why) => {
                tracing::warn!(provedor = %provider, motivo = %why, "provedor indisponível");
                let hint = if chatgpt { LOGIN_HINT } else { why.as_str() };
                self.notice(Some(Notice {
                    text: format!("IA indisponível ({hint}); colado o texto original"),
                    attention: true,
                }));
                return original("erro");
            }
        };

        let deadline = deadline.min(Instant::now() + REWRITE_DEADLINE);
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let canary = canary(entropy(id));
        let cancel = Arc::new(AtomicBool::new(false));
        let (reply, rx) = mpsc::channel();
        {
            let mut inner = self.lock();
            if inner.in_flight.is_some() {
                return original("ocupado");
            }
            inner.in_flight = Some(InFlight {
                id,
                provider: provider.to_owned(),
                cancel: Arc::clone(&cancel),
                reply: reply.clone(),
            });
        }
        self.notice(Some(Notice {
            text: format!("Reescrevendo via {provider}"),
            attention: false,
        }));
        // Até esta função voltar (resultado, prazo, cancelamento ou pânico). Sem posição de
        // escolha: o ditado vem do botão, a pílula fica no centro de baixo da tela.
        // No tema da sessão (o do gesto que começou a gravação); sem ela, o do trabalho atual.
        let _busy = pill
            .unwrap_or_else(|| {
                self.activity
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .clone()
            })
            .begin(crate::activity::DICTATION, false);

        let job = {
            let (spec, text, glossary, canary, cancel) = (
                spec.clone(),
                text.to_owned(),
                glossary.clone(),
                canary.clone(),
                Arc::clone(&cancel),
            );
            move || {
                let req = RewriteRequest {
                    mode: &spec,
                    text: &text,
                    glossary: &glossary,
                    app_hint: app,
                    canary: &canary,
                };
                let result = rewrite_pipeline(built.as_ref(), &req, deadline, &cancel);
                // O pedido pode já ter desistido (prazo ou cancelamento): ninguém escuta.
                let _ = reply.send(Msg::Done(result));
            }
        };
        if let Err(e) = std::thread::Builder::new()
            .name("toolbox-rewrite".into())
            .spawn(job)
        {
            tracing::error!(error = %e, "sem thread para a reescrita");
            self.finish(id, None);
            return original("erro");
        }

        let wait = deadline.saturating_duration_since(Instant::now());
        let result = match rx.recv_timeout(wait) {
            Ok(Msg::Cancelled) => return (String::new(), Outcome::Cancelled),
            Ok(Msg::Done(r)) => r,
            Ok(Msg::VoiceEdit(_))
            | Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
                cancel.store(true, Ordering::Relaxed);
                Err(PipelineError::Provider(ProviderError::Timeout))
            }
        };
        let (out, outcome, warning) = match result {
            Ok(out) => (out.text, Outcome::Ok, None),
            Err(PipelineError::Rejected(rejected)) => (
                fallback_output(text, app),
                Outcome::Original(rejected.log_value()),
                Some(format!(
                    "Reescrita via {provider} descartada; colado o texto original"
                )),
            ),
            Err(PipelineError::Provider(ProviderError::Cancelled)) => {
                return (String::new(), Outcome::Cancelled);
            }
            Err(PipelineError::Provider(e)) => {
                let unavailable = matches!(e, ProviderError::Network);
                if unavailable && self.lock().warned.insert(provider.to_owned()) {
                    // Uma vez por provedor até ele voltar (ou a configuração mudar).
                    tracing::warn!(provedor = %provider, "provedor indisponível");
                }
                let text_warning = format!(
                    "IA falhou ({}); colado o texto original",
                    failure_cause(&e, chatgpt)
                );
                let result = if e == ProviderError::Timeout {
                    "timeout"
                } else {
                    "erro"
                };
                (
                    fallback_output(text, app),
                    Outcome::Original(result),
                    Some(text_warning),
                )
            }
        };
        if outcome == Outcome::Ok {
            self.lock().warned.remove(provider);
        }
        self.finish(
            id,
            warning.map(|text| Notice {
                text,
                attention: true,
            }),
        );
        (out, outcome)
    }

    /// Fim da reescrita `id`: libera a vaga e troca o aviso da bandeja. Se o usuário cancelou
    /// (a vaga já foi tomada), não mexe em nada.
    fn finish(&self, id: u64, notice: Option<Notice>) {
        let mut inner = self.lock();
        if inner.in_flight.as_ref().is_some_and(|f| f.id == id) {
            inner.in_flight = None;
            drop(inner);
            self.notice(notice);
        }
    }

    /// Uma chamada de IA para "Editar por voz": aplica `spec` ao texto selecionado `selected`
    /// com [`validate_output_detailed`], respeitando cancelamento e prazo. Nunca devolve a fala.
    fn rewrite_voice_edit_once(
        &self,
        selected: &str,
        spec: &ModeSpec,
        ctx: &VoiceEditContext<'_>,
        cancel: Arc<AtomicBool>,
    ) -> Result<String, VoiceEditRunError> {
        let provider = ctx.provider;
        let app = ctx.app;
        let deadline = ctx.deadline;
        let activity = ctx.activity;
        let config = {
            let inner = self.lock();
            if let Some(f) = &inner.in_flight {
                tracing::warn!(provedor = %f.provider, "reescrita já em andamento");
                return Err(VoiceEditRunError::Busy);
            }
            inner.config.provider(provider)
        };
        let Some(config) = config else {
            return Err(VoiceEditRunError::NoProvider(provider.to_owned()));
        };
        let chatgpt = is_chatgpt(&config);
        if cancel.load(Ordering::Acquire) {
            return Err(VoiceEditRunError::Cancelled);
        }
        if Instant::now() >= deadline {
            return Err(VoiceEditRunError::Provider(ProviderError::Timeout, chatgpt));
        }
        let built = match self.providers.build(provider, &config) {
            Ok(p) => p,
            Err(why) => {
                tracing::warn!(provedor = %provider, motivo = %why, "provedor indisponível");
                let hint = if chatgpt { LOGIN_HINT.into() } else { why };
                return Err(VoiceEditRunError::Unavailable(hint));
            }
        };

        let deadline = deadline.min(Instant::now() + REWRITE_DEADLINE);
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let canary = canary(entropy(id));
        let (reply, rx) = mpsc::channel::<Msg>();
        {
            let mut inner = self.lock();
            if inner.in_flight.is_some() {
                return Err(VoiceEditRunError::Busy);
            }
            inner.in_flight = Some(InFlight {
                id,
                provider: provider.to_owned(),
                cancel: Arc::clone(&cancel),
                reply: reply.clone(),
            });
        }
        self.notice(Some(Notice {
            text: format!("Editando via {provider}…"),
            attention: false,
        }));
        let _busy = activity.begin(crate::activity::DICTATION, false);

        let job = {
            let (spec, selected, canary, cancel) = (
                spec.clone(),
                selected.to_owned(),
                canary.clone(),
                Arc::clone(&cancel),
            );
            move || {
                let req = RewriteRequest {
                    mode: &spec,
                    text: &selected,
                    glossary: &[],
                    app_hint: app,
                    canary: &canary,
                };
                let result = match built.rewrite(&req, deadline, &cancel) {
                    Ok(out) => validate_output_detailed(&req, &out.text)
                        .map_err(VoiceEditRunError::Rejected),
                    Err(ProviderError::Cancelled) => Err(VoiceEditRunError::Cancelled),
                    Err(e) => Err(VoiceEditRunError::Provider(e, chatgpt)),
                };
                let _ = reply.send(Msg::VoiceEdit(result));
            }
        };
        if let Err(e) = std::thread::Builder::new()
            .name("toolbox-rewrite".into())
            .spawn(job)
        {
            tracing::error!(error = %e, "sem thread para a reescrita");
            self.finish(id, None);
            return Err(VoiceEditRunError::Provider(ProviderError::Network, chatgpt));
        }

        let wait = deadline.saturating_duration_since(Instant::now());
        let result = match rx.recv_timeout(wait) {
            Ok(Msg::Cancelled) => {
                self.finish(id, None);
                return Err(VoiceEditRunError::Cancelled);
            }
            Ok(Msg::VoiceEdit(r)) => r,
            Ok(Msg::Done(_)) | Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
                cancel.store(true, Ordering::Relaxed);
                Err(VoiceEditRunError::Provider(ProviderError::Timeout, chatgpt))
            }
        };
        if result.is_ok() {
            self.lock().warned.remove(provider);
        } else if let Err(VoiceEditRunError::Provider(ProviderError::Network, _)) = &result
            && self.lock().warned.insert(provider.to_owned())
        {
            tracing::warn!(provedor = %provider, "provedor indisponível");
        }
        self.finish(id, None);
        result
    }

    fn fail_voice_edit(&self, activity: &Activity, tray_msg: String, pill_msg: String) {
        activity.fail(pill_msg);
        self.notice(Some(Notice {
            text: tray_msg,
            attention: true,
        }));
    }

    fn wait_voice_edit_focus(&self, limit: Instant) -> Result<(), &'static str> {
        let Some(gate) = self
            .app_focus
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        else {
            return Ok(());
        };
        if !gate.is_held() {
            return Ok(());
        }
        let wait = limit
            .saturating_duration_since(Instant::now())
            .min(FOCUS_TIMEOUT);
        if wait.is_zero() {
            return Err("O prazo acabou; nada foi substituído");
        }
        if !gate.wait_released(wait) {
            return Err(SelectionError::FocusChanged.user_message());
        }
        Ok(())
    }

    fn report_voice_edit_error(
        &self,
        activity: &Activity,
        err: &VoiceEditRunError,
    ) -> &'static str {
        match err {
            VoiceEditRunError::Cancelled => "cancelado",
            VoiceEditRunError::Busy => {
                self.fail_voice_edit(
                    activity,
                    "Já há uma reescrita em andamento; nada foi substituído".into(),
                    "Já há uma reescrita em andamento".into(),
                );
                "ocupado"
            }
            VoiceEditRunError::NoProvider(p) => {
                self.fail_voice_edit(
                    activity,
                    format!("Provedor de IA `{p}` não existe; nada foi substituído"),
                    "Não deu para editar: provedor de IA não existe".into(),
                );
                "provedor_inexistente"
            }
            VoiceEditRunError::Unavailable(hint) => {
                self.fail_voice_edit(
                    activity,
                    format!("IA indisponível ({hint}); nada foi substituído"),
                    "Não deu para editar: IA indisponível".into(),
                );
                "provedor_indisponivel"
            }
            VoiceEditRunError::Provider(e, chatgpt) => {
                let pill_cause = if *e == ProviderError::Timeout {
                    "a IA demorou demais"
                } else {
                    "a IA falhou"
                };
                self.fail_voice_edit(
                    activity,
                    format!(
                        "IA falhou ({}); nada foi substituído",
                        failure_cause(e, *chatgpt)
                    ),
                    format!("Não deu para editar: {pill_cause}"),
                );
                if *e == ProviderError::Timeout {
                    "timeout"
                } else {
                    "erro"
                }
            }
            VoiceEditRunError::Rejected(r) => {
                self.fail_voice_edit(
                    activity,
                    format!(
                        "Resposta da IA descartada ({}); nada foi substituído",
                        r.reason()
                    ),
                    format!("Não deu para editar: {}", r.reason()),
                );
                r.kind.log_value()
            }
        }
    }

    /// Aplica uma instrução falada sobre o texto que está na prévia agora, pelo mesmo provedor
    /// do Editar por voz.
    fn voice_card_refine(
        &self,
        current_text: &str,
        spoken: &str,
        provider: &str,
        app: AppKind,
        activity: &Activity,
        cancel_card: &Arc<AtomicBool>,
    ) -> Result<String, String> {
        if cancel_card.load(Ordering::Acquire) {
            return Err("Cancelado".into());
        }
        let spec = voice_edit_mode(spoken, current_text, provider).map_err(|e| match e {
            VoiceEditError::EmptyInstruction => "Nenhuma fala detectada".to_owned(),
            VoiceEditError::InstructionTooLarge => "Pedido falado grande demais".to_owned(),
            VoiceEditError::EmptySelection => VOICE_EDIT_NO_SELECTION.to_owned(),
            VoiceEditError::SelectionTooLarge => VOICE_EDIT_TOO_LARGE.to_owned(),
        })?;
        // A mesma flag da janela (não uma cópia do valor): fechar o cartão interrompe o provedor.
        let cancel = Arc::clone(cancel_card);
        let deadline = Instant::now() + REWRITE_DEADLINE;
        self.rewrite_voice_edit_once(
            current_text,
            &spec,
            &VoiceEditContext {
                provider,
                app,
                deadline,
                activity,
            },
            cancel,
        )
        .map_err(|err| match err {
            VoiceEditRunError::Cancelled => "Cancelado".into(),
            VoiceEditRunError::Busy => "Já há uma reescrita em andamento".into(),
            VoiceEditRunError::NoProvider(p) => format!("Provedor `{p}` não existe"),
            VoiceEditRunError::Unavailable(_) => "IA indisponível".into(),
            VoiceEditRunError::Provider(ProviderError::Timeout, _) => "A IA demorou demais".into(),
            VoiceEditRunError::Provider(_, _) => "A IA falhou".into(),
            VoiceEditRunError::Rejected(r) => format!("Resposta descartada: {}", r.reason()),
        })
    }

    /// Executa o laço da prévia do Editar por voz fora do hook do Handy (depois de `OK 0`),
    /// deixando o Handy livre para gravar ajustes pelo botão de microfone.
    fn run_voice_edit_preview(self: &Arc<Self>, session: VoicePreviewSession) {
        let VoicePreviewSession {
            selection,
            mut active_spec,
            mut out,
            provider,
            app,
            target_app,
            candidate_focus_at,
            session_epoch,
            session_at,
            activity,
            started,
        } = session;
        let session_valid =
            || session_at.is_multiple_of(2) && session_epoch.load(Ordering::Acquire) == session_at;
        let previewer = self
            .previewer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        loop {
            if !session_valid() {
                let msg = "Sessão pausada; nada foi substituído";
                self.fail_voice_edit(&activity, msg.into(), msg.into());
                return;
            }
            let preview_guard = PreviewReturnGuard::enter(self);
            let card = PreviewCard {
                title: "Editar por voz".into(),
                before: selection.text.to_string(),
                after: Ok(out.clone()),
            };
            let voice = self.voice_card_port();
            let refine_service = Arc::clone(self);
            let refine_provider = provider.clone();
            let refine_activity = activity.clone();
            let refine_epoch = Arc::clone(&session_epoch);
            let refine: VoiceCardRefiner = Arc::new(move |current, spoken, cancel| {
                if refine_epoch.load(Ordering::Acquire) != session_at {
                    return Err("Sessão pausada".into());
                }
                refine_service.voice_card_refine(
                    current,
                    spoken,
                    &refine_provider,
                    app,
                    &refine_activity,
                    cancel,
                )
            });
            let outcome = match previewer(card, voice, refine) {
                Ok(outcome) => outcome,
                Err(e) => {
                    tracing::warn!(erro = ?e.kind(), "cartão de prévia não abriu");
                    self.fail_voice_edit(
                        &activity,
                        "Prévia indisponível; nada foi substituído".into(),
                        "Não deu para editar: prévia indisponível".into(),
                    );
                    return;
                }
            };
            out = outcome.text;
            match outcome.choice {
                PreviewChoice::Paste => {
                    if !session_valid() {
                        let msg = "Sessão pausada; nada foi substituído";
                        self.fail_voice_edit(&activity, msg.into(), msg.into());
                        return;
                    }
                    if let Err(msg) = self.wait_voice_edit_focus(Instant::now() + FOCUS_TIMEOUT) {
                        self.fail_voice_edit(&activity, msg.into(), msg.into());
                        return;
                    }
                    drop(preview_guard);
                    let target_valid = {
                        let service = Arc::clone(self);
                        let expected_app = selection.app_id.clone();
                        let expected_window_id = selection.window_id.clone();
                        let focus_at = selection.focus_at;
                        let epoch = Arc::clone(&session_epoch);
                        Arc::new(move || {
                            if !session_at.is_multiple_of(2)
                                || epoch.load(Ordering::Acquire) != session_at
                            {
                                return false;
                            }
                            if service.window_epoch.load(Ordering::Acquire) != focus_at {
                                return false;
                            }
                            let inner = service.lock();
                            if inner.own_focus {
                                return false;
                            }
                            if let Some(expected) = expected_app.as_deref()
                                && !inner.app_id.is_empty()
                                && inner.app_id != expected
                            {
                                return false;
                            }
                            // Sem ID real da janela na leitura da seleção não há como provar que
                            // é a mesma: na dúvida, não cola (a prévia segue com Copiar).
                            let Some(expected_id) = expected_window_id.as_deref() else {
                                return false;
                            };
                            inner
                                .last_external
                                .as_ref()
                                .and_then(|w| w.window_id.as_deref())
                                == Some(expected_id)
                        })
                    };
                    if !target_valid() {
                        let msg = if !session_valid() {
                            "Sessão pausada; nada foi substituído"
                        } else {
                            SelectionError::FocusChanged.user_message()
                        };
                        self.fail_voice_edit(&activity, msg.into(), msg.into());
                        return;
                    }
                    let Some(paster) = self
                        .paster
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .clone()
                    else {
                        self.fail_voice_edit(
                            &activity,
                            VOICE_EDIT_NO_CLIPBOARD.into(),
                            "Clipboard indisponível para substituir".into(),
                        );
                        return;
                    };
                    let terminal = app == AppKind::Terminal;
                    let guard = VoicePasteGuard {
                        expected_app: selection
                            .app_id
                            .clone()
                            .filter(|app_id| !app_id.is_empty())
                            .unwrap_or_else(|| "<target>".into()),
                        is_valid: target_valid,
                    };
                    let stamp = match paster(&out, terminal, &guard) {
                        Ok(stamp) => stamp,
                        Err(err) => {
                            let msg = if !session_valid() {
                                "Sessão pausada; nada foi substituído"
                            } else {
                                err.user_message()
                            };
                            self.fail_voice_edit(&activity, msg.into(), msg.into());
                            return;
                        }
                    };
                    let original_text: Arc<str> = if terminal {
                        local_output(&selection.text, app).into()
                    } else {
                        Arc::clone(&selection.text)
                    };
                    if let (Some(clipboard), Some(jobs)) = (stamp, self.original_jobs.get())
                        && !target_app.is_empty()
                        && !original_text.is_empty()
                        && out != *original_text
                    {
                        let original = OriginalPaste {
                            text: original_text,
                            app_id: target_app,
                            terminal,
                            focus_epoch: Arc::clone(&self.focus_epoch),
                            focus_at: candidate_focus_at,
                            session_epoch,
                            session_at,
                            deadline: Instant::now() + ORIGINAL_TTL,
                            clipboard,
                        };
                        let mut pill = self.original.lock().unwrap_or_else(PoisonError::into_inner);
                        if original.eligible(Instant::now()) {
                            *pill = offer_original(&activity, jobs.clone(), original);
                        }
                    }
                    tracing::info!(
                        modo = "editar",
                        provedor = %provider,
                        bytes_in = selection.text.len(),
                        bytes_out = out.len(),
                        ms = started.elapsed().as_millis() as u64,
                        resultado = "ok",
                        "ditado"
                    );
                    return;
                }
                PreviewChoice::Copy => {
                    if !session_valid() {
                        let msg = "Sessão pausada; nada foi copiado";
                        self.fail_voice_edit(&activity, msg.into(), msg.into());
                        return;
                    }
                    let copied = self
                        .copier
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .clone()
                        .is_some_and(|copy| copy(&out).is_ok());
                    if copied {
                        activity.inform("Editar por voz: resultado copiado".into());
                        self.notice(Some(Notice {
                            text: "Editar por voz: resultado copiado".into(),
                            attention: false,
                        }));
                    } else {
                        self.fail_voice_edit(
                            &activity,
                            "Prévia indisponível; nada foi substituído".into(),
                            "Não deu para copiar o resultado".into(),
                        );
                    }
                    return;
                }
                PreviewChoice::Cancel => {
                    self.notice(Some(Notice {
                        text: "Editar por voz: cancelado; nada foi substituído".into(),
                        attention: false,
                    }));
                    return;
                }
                PreviewChoice::Redo => {
                    if !session_valid() {
                        let msg = "Sessão pausada; nada foi substituído";
                        self.fail_voice_edit(&activity, msg.into(), msg.into());
                        return;
                    }
                    if let Err(msg) = self.wait_voice_edit_focus(Instant::now() + FOCUS_TIMEOUT) {
                        self.fail_voice_edit(&activity, msg.into(), msg.into());
                        return;
                    }
                    drop(preview_guard);
                    if self.window_epoch.load(Ordering::Acquire) != selection.focus_at {
                        let msg = SelectionError::FocusChanged.user_message();
                        self.fail_voice_edit(&activity, msg.into(), msg.into());
                        return;
                    }
                    out = match self.rewrite_voice_edit_once(
                        &selection.text,
                        &active_spec,
                        &VoiceEditContext {
                            provider: &provider,
                            app,
                            deadline: Instant::now() + REWRITE_DEADLINE,
                            activity: &activity,
                        },
                        Arc::new(AtomicBool::new(false)),
                    ) {
                        Ok(text) => text,
                        Err(err) => {
                            let _ = self.report_voice_edit_error(&activity, &err);
                            return;
                        }
                    };
                    if !session_valid() {
                        let msg = "Sessão pausada; nada foi substituído";
                        self.fail_voice_edit(&activity, msg.into(), msg.into());
                        return;
                    }
                    if self.window_epoch.load(Ordering::Acquire) != selection.focus_at {
                        let msg = SelectionError::FocusChanged.user_message();
                        self.fail_voice_edit(&activity, msg.into(), msg.into());
                        return;
                    }
                }
                PreviewChoice::Shorter => {
                    if !session_valid() {
                        let msg = "Sessão pausada; nada foi substituído";
                        self.fail_voice_edit(&activity, msg.into(), msg.into());
                        return;
                    }
                    if let Err(msg) = self.wait_voice_edit_focus(Instant::now() + FOCUS_TIMEOUT) {
                        self.fail_voice_edit(&activity, msg.into(), msg.into());
                        return;
                    }
                    drop(preview_guard);
                    if self.window_epoch.load(Ordering::Acquire) != selection.focus_at {
                        let msg = SelectionError::FocusChanged.user_message();
                        self.fail_voice_edit(&activity, msg.into(), msg.into());
                        return;
                    }
                    active_spec = text_mode(TextAiOp::MaisCurto, &selection.text, None, &provider);
                    out = match self.rewrite_voice_edit_once(
                        &selection.text,
                        &active_spec,
                        &VoiceEditContext {
                            provider: &provider,
                            app,
                            deadline: Instant::now() + REWRITE_DEADLINE,
                            activity: &activity,
                        },
                        Arc::new(AtomicBool::new(false)),
                    ) {
                        Ok(text) => text,
                        Err(err) => {
                            let _ = self.report_voice_edit_error(&activity, &err);
                            return;
                        }
                    };
                    if !session_valid() {
                        let msg = "Sessão pausada; nada foi substituído";
                        self.fail_voice_edit(&activity, msg.into(), msg.into());
                        return;
                    }
                    if self.window_epoch.load(Ordering::Acquire) != selection.focus_at {
                        let msg = SelectionError::FocusChanged.user_message();
                        self.fail_voice_edit(&activity, msg.into(), msg.into());
                        return;
                    }
                }
            }
        }
    }

    fn transcribe_voice_edit(
        self: &Arc<Self>,
        transcript: &str,
        selection: Option<VoiceSelection>,
        pill: Option<Activity>,
        deadline: Instant,
        started: Instant,
    ) -> (String, Option<OriginalCandidate>, Option<AfterReply>) {
        let activity = pill.unwrap_or_else(|| self.activity().pinned());
        if transcript.is_empty() {
            tracing::info!(modo = "editar", sessao = true, "ditado vazio");
            return (String::new(), None, None);
        }
        let Some(selection) = selection else {
            tracing::info!(
                modo = "editar",
                resultado = "sem_selecao",
                "editar por voz sem seleção"
            );
            return (String::new(), None, None);
        };
        let (provider, app, target_app) = {
            let inner = self.lock();
            let provider = inner
                .config
                .mode(DictationMode::voice_edit())
                .and_then(|spec| spec.provider)
                .unwrap_or_else(|| inner.config.default_provider.clone());
            let app = app_kind(&inner.config, &inner.app_id);
            (provider, app, inner.app_id.clone())
        };
        let spec = match voice_edit_mode(transcript, &selection.text, &provider) {
            Ok(spec) => spec,
            Err(VoiceEditError::EmptyInstruction) => {
                tracing::info!(
                    modo = "editar",
                    provedor = %provider,
                    bytes_in = selection.text.len(),
                    bytes_out = 0usize,
                    ms = started.elapsed().as_millis() as u64,
                    resultado = "ruido_ou_vazio",
                    "ditado"
                );
                return (String::new(), None, None);
            }
            Err(VoiceEditError::InstructionTooLarge) => {
                self.fail_voice_edit(
                    &activity,
                    "Pedido falado grande demais; nada foi substituído".into(),
                    "Pedido falado grande demais".into(),
                );
                return (String::new(), None, None);
            }
            Err(VoiceEditError::EmptySelection) => {
                self.fail_voice_edit(
                    &activity,
                    VOICE_EDIT_NO_SELECTION.into(),
                    VOICE_EDIT_NO_SELECTION.into(),
                );
                return (String::new(), None, None);
            }
            Err(VoiceEditError::SelectionTooLarge) => {
                self.fail_voice_edit(
                    &activity,
                    VOICE_EDIT_TOO_LARGE.into(),
                    VOICE_EDIT_TOO_LARGE.into(),
                );
                return (String::new(), None, None);
            }
        };
        let session_epoch = self.session_epoch_handle();
        let session_at = selection.session_at;
        if !session_at.is_multiple_of(2) || session_epoch.load(Ordering::Acquire) != session_at {
            let msg = "Sessão pausada; nada foi substituído";
            self.fail_voice_edit(&activity, msg.into(), msg.into());
            tracing::info!(
                modo = "editar",
                provedor = %provider,
                bytes_in = selection.text.len(),
                bytes_out = 0usize,
                ms = started.elapsed().as_millis() as u64,
                resultado = "sessao_pausada",
                "ditado"
            );
            return (String::new(), None, None);
        }
        if self.window_epoch.load(Ordering::Acquire) != selection.focus_at {
            let msg = SelectionError::FocusChanged.user_message();
            self.fail_voice_edit(&activity, msg.into(), msg.into());
            tracing::info!(
                modo = "editar",
                provedor = %provider,
                bytes_in = selection.text.len(),
                bytes_out = 0usize,
                ms = started.elapsed().as_millis() as u64,
                resultado = "janela_mudou",
                "ditado"
            );
            return (String::new(), None, None);
        }
        let candidate_focus_at = self.focus_epoch.load(Ordering::Acquire);

        let preview_enabled = self.preview.load(Ordering::Acquire);
        let hard_deadline = voice_edit_hard_deadline(deadline);

        let out = match self.rewrite_voice_edit_once(
            &selection.text,
            &spec,
            &VoiceEditContext {
                provider: &provider,
                app,
                deadline: hard_deadline,
                activity: &activity,
            },
            Arc::new(AtomicBool::new(false)),
        ) {
            Ok(text) => text,
            Err(err) => {
                let resultado = self.report_voice_edit_error(&activity, &err);
                tracing::info!(
                    modo = "editar",
                    provedor = %provider,
                    bytes_in = selection.text.len(),
                    bytes_out = 0usize,
                    ms = started.elapsed().as_millis() as u64,
                    resultado,
                    "ditado"
                );
                return (String::new(), None, None);
            }
        };

        if session_epoch.load(Ordering::Acquire) != session_at {
            let msg = "Sessão pausada; nada foi substituído";
            self.fail_voice_edit(&activity, msg.into(), msg.into());
            tracing::info!(
                modo = "editar",
                provedor = %provider,
                bytes_in = selection.text.len(),
                bytes_out = 0usize,
                ms = started.elapsed().as_millis() as u64,
                resultado = "sessao_pausada",
                "ditado"
            );
            return (String::new(), None, None);
        }
        if self.window_epoch.load(Ordering::Acquire) != selection.focus_at {
            let msg = SelectionError::FocusChanged.user_message();
            self.fail_voice_edit(&activity, msg.into(), msg.into());
            tracing::info!(
                modo = "editar",
                provedor = %provider,
                bytes_in = selection.text.len(),
                bytes_out = 0usize,
                ms = started.elapsed().as_millis() as u64,
                resultado = "janela_mudou",
                "ditado"
            );
            return (String::new(), None, None);
        }

        if preview_enabled {
            // Responde OK 0 imediatamente para o Handy sair de Stage::Processing e poder gravar
            // ajustes pelo botão de microfone da prévia.
            let service = Arc::clone(self);
            let session = VoicePreviewSession {
                selection,
                active_spec: spec,
                out,
                provider,
                app,
                target_app,
                candidate_focus_at,
                session_epoch,
                session_at,
                activity,
                started,
            };
            let run = move || {
                service.run_voice_edit_preview(session);
            };
            #[cfg(test)]
            let inline = self.preview_inline.load(Ordering::Acquire);
            #[cfg(not(test))]
            let inline = false;
            let after: AfterReply = if inline {
                Box::new(run)
            } else {
                Box::new(move || {
                    if let Err(e) = std::thread::Builder::new()
                        .name("toolbox-voice-preview".into())
                        .spawn(run)
                    {
                        tracing::error!(error = %e, "sem thread para a prévia do editar por voz");
                    }
                })
            };
            return (String::new(), None, Some(after));
        }

        let original_text: Arc<str> = if app == AppKind::Terminal {
            local_output(&selection.text, app).into()
        } else {
            Arc::clone(&selection.text)
        };
        let candidate = (!target_app.is_empty()
            && !original_text.is_empty()
            && out != *original_text)
            .then(|| OriginalCandidate {
                text: original_text,
                app_id: target_app,
                terminal: app == AppKind::Terminal,
                focus_at: candidate_focus_at,
                activity,
            });
        tracing::info!(
            modo = "editar",
            provedor = %provider,
            bytes_in = selection.text.len(),
            bytes_out = out.len(),
            ms = started.elapsed().as_millis() as u64,
            resultado = "ok",
            "ditado"
        );
        (out, candidate, None)
    }
}

/// Parâmetros de uma chamada de IA para "Editar por voz" ou refinamento na prévia.
struct VoiceEditContext<'a> {
    provider: &'a str,
    app: AppKind,
    deadline: Instant,
    activity: &'a Activity,
}

struct VoicePreviewSession {
    selection: VoiceSelection,
    active_spec: ModeSpec,
    out: String,
    provider: String,
    app: AppKind,
    target_app: String,
    candidate_focus_at: u64,
    session_epoch: Arc<AtomicU64>,
    session_at: u64,
    activity: Activity,
    started: Instant,
}

/// Porta de voz entregue a um cartão do ToolBox (prévia ou Perguntar sobre a tela).
struct DaemonVoicePort {
    dictation: Arc<Dictation>,
    window_id: u64,
    generation: AtomicU64,
}

impl VoiceCardPort for DaemonVoicePort {
    fn start(&self, sink: VoiceCardSink) {
        let generation = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
        let target = WindowTarget {
            window_id: self.window_id,
            generation,
        };
        self.dictation
            .register_window_target(target, Arc::clone(&sink));
        let Some(jobs) = self.dictation.original_jobs.get() else {
            self.dictation.unregister_window_target(target);
            sink(VoiceCardEvent::Started(Err(HANDY_UNAVAILABLE_MSG.into())));
            return;
        };
        let on_started = WindowStartReply(Arc::new(move |res| {
            sink(VoiceCardEvent::Started(res));
        }));
        if jobs
            .send(Job::StartWindowDictation { target, on_started })
            .is_err()
        {
            self.dictation.unregister_window_target(target);
        }
    }

    fn stop(&self) {
        let generation = self.generation.load(Ordering::Acquire);
        if generation == 0 {
            return;
        }
        let target = WindowTarget {
            window_id: self.window_id,
            generation,
        };
        if let Some(jobs) = self.dictation.original_jobs.get() {
            let _ = jobs.send(Job::StopWindowDictation(target));
        }
    }

    fn cancel(&self) {
        let generation = self.generation.load(Ordering::Acquire);
        if generation == 0 {
            return;
        }
        let target = WindowTarget {
            window_id: self.window_id,
            generation,
        };
        self.dictation.unregister_window_target(target);
        if let Some(jobs) = self.dictation.original_jobs.get() {
            let _ = jobs.send(Job::CancelWindowDictation(target));
        }
    }
}

enum VoiceEditRunError {
    Busy,
    NoProvider(String),
    Unavailable(String),
    Provider(ProviderError, bool),
    Rejected(Refusal),
    Cancelled,
}

/// Dica mostrada quando falta login na assinatura ChatGPT.
pub const LOGIN_HINT: &str = "faça login: toolboxd chatgpt login";

/// Dica mostrada quando há (ou pode haver) login, mas falta o aceite de enviar o texto à OpenAI.
pub const CONSENT_HINT: &str = "falta autorizar o envio do texto à OpenAI: rode `toolboxd \
                                chatgpt login` de novo e confirme, ou declare consent = true \
                                em [dictation.providers.chatgpt]";

/// Dica mostrada quando a carteira de senhas (Secret Service) não respondeu: o login pode
/// existir, então não manda logar de novo. Também usada pelo `doctor`.
pub const WALLET_HINT: &str = "carteira de senhas indisponível: abra a Carteira do KDE (ou rode \
                               toolboxd chatgpt status)";

/// O provedor é a assinatura ChatGPT?
fn is_chatgpt(config: &ProviderConfig) -> bool {
    config.kind == ProviderKind::Chatgpt
}

/// Causa curta de uma falha da IA, para a bandeja. Nunca traz texto ditado nem chave.
pub(crate) fn failure_cause(e: &ProviderError, chatgpt: bool) -> String {
    match e {
        ProviderError::Auth if chatgpt => LOGIN_HINT.into(),
        ProviderError::Consent if chatgpt => CONSENT_HINT.into(),
        ProviderError::SecretStore => WALLET_HINT.into(),
        ProviderError::Auth => "chave recusada ou ausente: confira secrets.toml".into(),
        ProviderError::Consent => "provedor remoto sem consent = true".into(),
        ProviderError::Network => "sem rede ou IA fora do ar".into(),
        other => other.to_string(),
    }
}

/// Entropia do canário sem dependência nova: o `RandomState` da std é semeado pelo SO.
pub fn entropy(id: u64) -> u64 {
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(id);
    if let Ok(t) = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
        h.write_u128(t.as_nanos());
    }
    h.finish()
}

impl Dictation {
    #[cfg(test)]
    pub fn transcribe(
        self: &Arc<Self>,
        text: &str,
        deadline: Instant,
    ) -> (String, Option<OriginalCandidate>) {
        let (out, candidate, after) = self.transcribe_for_hook(text, deadline);
        if let Some(after) = after {
            after();
        }
        (out, candidate)
    }

    #[cfg(test)]
    pub fn transcription(self: &Arc<Self>, text: &str, deadline: Instant) -> String {
        self.transcribe(text, deadline).0
    }

    #[cfg(test)]
    pub fn as_hook(self: &Arc<Self>) -> Arc<dyn HookHandler> {
        Arc::new(DictationHook(Arc::clone(self)))
    }

    pub fn transcribe_for_hook(
        self: &Arc<Self>,
        text: &str,
        deadline: Instant,
    ) -> (String, Option<OriginalCandidate>, Option<AfterReply>) {
        let started = Instant::now();
        let (plan, pill, app_id, focus_at) = {
            let mut inner = self.lock();
            let taken = inner.queue.take_voice_session_for_hook(started);
            let pill = taken.as_ref().and_then(|s| self.session_pill(s.started));
            let session = match taken {
                Some(taken) if matches!(taken.target, DictationTarget::Window(_)) => {
                    let DictationTarget::Window(target) = taken.target else {
                        unreachable!();
                    };
                    drop(inner);
                    if taken.ended_by_handy
                        && let Some(jobs) = self.original_jobs.get()
                    {
                        let _ = jobs.send(Job::WindowDictationEndedByHandy(target));
                    }
                    let sink = if taken.discarded {
                        None
                    } else {
                        self.window_targets
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .take(target)
                    };
                    let resultado = if let Some(sink) = sink {
                        sink(VoiceCardEvent::Transcript(text.to_owned()));
                        "ok"
                    } else {
                        "descartado"
                    };
                    tracing::info!(
                        modo = "janela",
                        provedor = "-",
                        bytes_in = text.len(),
                        bytes_out = 0usize,
                        ms = started.elapsed().as_millis() as u64,
                        resultado,
                        "ditado"
                    );
                    // O marcador só cai DEPOIS de o `OK 0` ter sido entregue ao hook: se a
                    // resposta falhar, o cliente ainda o encontra e mantém a saída vazia em vez
                    // de devolver a fala ao Handy.
                    let service = Arc::clone(self);
                    let after: AfterReply = Box::new(move || {
                        let present = service.lock().queue.has_window_sessions();
                        service.write_window_marker(present);
                    });
                    return (String::new(), None, Some(after));
                }
                Some(taken) if taken.mode.is_voice_edit() => {
                    drop(inner);
                    return self.transcribe_voice_edit(
                        text,
                        taken.selection,
                        pill,
                        deadline,
                        started,
                    );
                }
                other => other.map(|s| s.mode),
            };
            if text.is_empty() {
                // O cliente do hook avisa também a transcrição vazia, só para consumir a sessão
                // (senão ela casaria com o texto do próximo ditado).
                tracing::info!(sessao = session.is_some(), "ditado vazio");
                return (String::new(), None, None);
            }
            (
                plan_hook(&inner.config, session, &inner.app_id),
                pill,
                inner.app_id.clone(),
                self.focus_epoch.load(Ordering::Acquire),
            )
        };
        let mut candidate = None;
        let (mode, provider, (out, outcome)) = match plan {
            HookPlan::Untouched { app } => return (local_output(text, app), None, None),
            HookPlan::Local { mode, app } => (mode, None, (local_output(text, app), Outcome::Ok)),
            HookPlan::Rewrite {
                spec,
                provider,
                app,
            } => {
                let activity = pill.unwrap_or_else(|| self.activity().pinned());
                let r = self.rewrite(
                    text,
                    &spec,
                    &provider,
                    app,
                    deadline,
                    Some(activity.clone()),
                );
                if r.1 == Outcome::Ok && !app_id.is_empty() && breaks_only(text, app).is_none() {
                    let original = local_output(text, app);
                    if !original.is_empty() && r.0 != original {
                        candidate = Some(OriginalCandidate {
                            text: original.into(),
                            app_id,
                            terminal: app == AppKind::Terminal,
                            focus_at,
                            activity,
                        });
                    }
                }
                (spec.id, Some(provider), r)
            }
        };
        let resultado = match outcome {
            Outcome::Ok => "ok",
            Outcome::Original(why) => why,
            Outcome::Cancelled => "cancelado",
        };
        tracing::info!(
            modo = %mode,
            provedor = provider.as_deref().unwrap_or("-"),
            bytes_in = text.len(),
            bytes_out = out.len(),
            ms = started.elapsed().as_millis() as u64,
            resultado,
            "ditado"
        );
        (out, candidate, None)
    }
}

#[cfg(test)]
struct DictationHook(Arc<Dictation>);

#[cfg(test)]
impl HookHandler for DictationHook {
    fn transcription(&self, text: &str, deadline: Instant) -> String {
        self.reply(text, deadline).0
    }

    fn reply(&self, text: &str, deadline: Instant) -> (String, Option<AfterReply>) {
        let (out, _, after) = self.0.transcribe_for_hook(text, deadline);
        (out, after)
    }
}

impl Sessions for Arc<Dictation> {
    fn busy(&self) -> Option<String> {
        self.lock().in_flight.as_ref().map(|f| f.provider.clone())
    }

    fn refused(&self, provider: &str) {
        self.notice(Some(Notice {
            text: format!("Ditado recusado: reescrevendo via {provider}"),
            attention: true,
        }));
    }

    fn preparing(&self) {
        self.set_recording(Some(self.activity().begin_preparing_recording()));
    }

    fn start_failed(&self, notice: &'static str) {
        self.set_recording(None);
        self.activity().fail(notice.into());
    }

    fn prepare_voice_edit(&self) -> Result<VoiceSelection, &'static str> {
        Dictation::prepare_voice_edit(self)
    }

    fn started(&self, mode: DictationMode) {
        self.started_with_selection(mode, None);
    }

    fn started_with_selection(&self, mode: DictationMode, selection: Option<VoiceSelection>) {
        self.invalidate_original();
        let now = Instant::now();
        let has_window = {
            let mut inner = self.lock();
            inner.queue.push_with_selection(mode, now, selection);
            inner.queue.has_window_sessions()
        };
        self.write_window_marker(has_window);
        // Na thread de trabalho, durante o trabalho que começou a gravação: o tema dele.
        let pinned = self
            .activity
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .pinned();
        {
            let mut pills = self
                .session_pills
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if pills.len() >= toolbox_core::dictation::MAX_SESSIONS {
                pills.pop_front();
            }
            pills.push_back((now, pinned.clone()));
        }
        self.set_recording(Some(pinned.begin_unconfirmed_recording()));
    }

    fn window_target_active(&self, target: WindowTarget) -> bool {
        self.window_targets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_active(target)
    }

    fn has_window_session(&self, target: WindowTarget) -> bool {
        self.lock().queue.has_window_session(target)
    }

    fn prepare_window_marker(&self) {
        self.write_window_marker(true);
    }

    fn started_window(&self, target: WindowTarget) {
        // Não chama `invalidate_original()` nem abre a pílula: o cartão já mostra "Gravando…"
        // e a oferta "Colar o original" do Editar por voz continua válida após o refinamento.
        let now = Instant::now();
        self.lock().queue.push_with_target(
            DictationMode::Plain,
            now,
            None,
            DictationTarget::Window(target),
        );
        self.write_window_marker(true);
    }

    fn cancel_window(&self, target: WindowTarget) -> bool {
        let removed_target = self.unregister_window_target(target);
        let (marked_queue, has_window) = {
            let mut inner = self.lock();
            let marked = inner.queue.cancel_window(target, Instant::now());
            (marked, inner.queue.has_window_sessions())
        };
        self.write_window_marker(has_window);
        removed_target || marked_queue
    }

    fn drop_window(&self, target: WindowTarget) -> bool {
        let removed_target = self.unregister_window_target(target);
        let (removed_queue, has_window) = {
            let mut inner = self.lock();
            let removed = inner.queue.drop_window(target);
            (removed, inner.queue.has_window_sessions())
        };
        self.write_window_marker(has_window);
        removed_target || removed_queue
    }

    fn active_target(&self) -> Option<DictationTarget> {
        self.lock().queue.active_target()
    }

    fn recording_confirmed(&self) {
        let voice_edit = self
            .lock()
            .queue
            .active_mode()
            .is_some_and(DictationMode::is_voice_edit);
        let activity = self
            .session_pills
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .back()
            .map(|(_, activity)| activity.clone());
        if let Some(activity) = activity {
            let guard = if voice_edit {
                activity.begin_recording_with(crate::activity::RECORDING_VOICE_EDIT)
            } else {
                activity.begin_recording()
            };
            self.set_recording(Some(guard));
        }
    }

    fn stopped(&self) {
        self.set_recording(None);
        if !self.lock().queue.stopped(Instant::now()) {
            tracing::debug!("parada sem sessão gravando");
        }
    }

    fn cancelled(&self) {
        self.set_recording(None);
        self.invalidate_original();
        self.session_pills
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
        let pending = self
            .window_targets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .drain_all();
        for sink in pending {
            sink(VoiceCardEvent::Cancelled);
        }
        let n = self.lock().queue.cancel();
        if n > 0 {
            tracing::debug!(sessoes = n, "sessões de ditado descartadas");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::Receiver;
    use toolbox_core::rewrite::RewriteOutput;

    /// O que o provedor falso faz.
    #[derive(Debug, Clone)]
    enum Script {
        /// Responde este texto.
        Reply(&'static str),
        /// Repete o canário (injeção).
        EchoCanary,
        Fail(ProviderError),
        /// Fica preso até o cancelamento ou o prazo.
        Hang,
    }

    struct FakeProvider(Script);

    impl RewriteProvider for FakeProvider {
        fn id(&self) -> &str {
            "falso"
        }
        fn is_local(&self) -> bool {
            true
        }
        fn rewrite(
            &self,
            req: &RewriteRequest<'_>,
            deadline: Instant,
            cancel: &AtomicBool,
        ) -> Result<RewriteOutput, ProviderError> {
            let out = |text: String| {
                Ok(RewriteOutput {
                    text,
                    model: "m".into(),
                })
            };
            match &self.0 {
                Script::Reply(t) => out((*t).to_owned()),
                Script::EchoCanary => out(format!("ok {}", req.canary)),
                Script::Fail(e) => Err(e.clone()),
                Script::Hang => {
                    while Instant::now() < deadline {
                        if cancel.load(Ordering::Relaxed) {
                            return Err(ProviderError::Cancelled);
                        }
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(ProviderError::Timeout)
                }
            }
        }
    }

    /// `None` = falha ao montar o provedor.
    struct Factory(Option<Script>);

    impl ProviderFactory for Factory {
        fn build(&self, _: &str, _: &ProviderConfig) -> Result<Box<dyn RewriteProvider>, String> {
            self.0
                .clone()
                .map(|s| Box::new(FakeProvider(s)) as Box<dyn RewriteProvider>)
                .ok_or_else(|| "sem segredo".into())
        }
    }

    struct Notices(Mutex<mpsc::Sender<Option<Notice>>>);

    impl Notify for Notices {
        fn notice(&self, notice: Option<Notice>) {
            let _ = self.0.lock().unwrap().send(notice);
        }
    }

    fn service(script: Option<Script>) -> (Arc<Dictation>, Receiver<Option<Notice>>) {
        let d = Arc::new(Dictation::new(DictationConfig::default(), Factory(script)));
        let (tx, rx) = mpsc::channel();
        d.set_notifier(Notices(Mutex::new(tx)));
        (d, rx)
    }

    fn mode(id: &str) -> DictationMode {
        DictationMode::parse(id).expect("modo")
    }

    /// Uma sessão completa (início e parada) no modo `id`.
    fn session(d: &Arc<Dictation>, id: &str) {
        d.started(mode(id));
        d.stopped();
    }

    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(5)
    }

    fn texts(rx: &Receiver<Option<Notice>>) -> Vec<Option<(String, bool)>> {
        rx.try_iter()
            .map(|n| n.map(|n| (n.text, n.attention)))
            .collect()
    }

    const DITADO: &str = "isso é um teste do ditado com tópicos e mais algumas palavras";

    #[test]
    fn text_without_a_toolbox_session_is_only_sanitized() {
        let (d, rx) = service(Some(Script::Reply("NÃO")));
        d.set_app("org.kde.konsole");
        // Sem reescrita, mas num terminal: sem Enter nem sequência de escape.
        assert_eq!(d.transcription("a\nb\u{1b}[201~\n", soon()), "a b");
        d.set_app("org.kde.kate");
        assert_eq!(d.transcription("a\nb\n", soon()), "a\nb");
        // Gravando ainda (sem parada): o texto não é desta sessão.
        d.started(mode("corrigido"));
        assert_eq!(d.transcription("x", soon()), "x");
        assert!(texts(&rx).is_empty());
    }

    #[test]
    fn normal_mode_passes_through_and_flattens_in_terminals() {
        let (d, rx) = service(Some(Script::Reply("NÃO")));
        session(&d, "normal");
        assert_eq!(d.transcription("a\nb", soon()), "a\nb");
        d.set_app("org.kde.konsole");
        session(&d, "normal");
        assert_eq!(d.transcription("ls\n-la", soon()), "ls -la");
        assert!(texts(&rx).is_empty(), "sem provedor, sem aviso");
    }

    #[test]
    fn rewrite_uses_the_provider_and_shows_progress_in_the_tray() {
        let (d, rx) = service(Some(Script::Reply("\"Reescrita de teste.\"")));
        session(&d, "corrigido");
        assert_eq!(d.transcription(DITADO, soon()), "Reescrita de teste.");
        assert_eq!(
            texts(&rx),
            vec![Some(("Reescrevendo via chatgpt".into(), false)), None]
        );
        assert_eq!(d.busy(), None);
        // Cada texto com o seu modo, inclusive gravando o próximo antes do texto chegar.
        session(&d, "corrigido");
        d.started(mode("normal"));
        assert_eq!(d.transcription(DITADO, soon()), "Reescrita de teste.");
        d.stopped();
        assert_eq!(d.transcription(DITADO, soon()), DITADO);
    }

    #[test]
    fn command_only_dictation_pastes_the_breaks_without_calling_the_ai() {
        // O provedor falso falharia: se for chamado, o teste vê o aviso na bandeja.
        let (d, rx) = service(Some(Script::Fail(ProviderError::Network)));
        session(&d, "natural");
        assert_eq!(d.transcription("Nova linha.", soon()), "\n");
        session(&d, "profissional");
        assert_eq!(d.transcription("Novo parágrafo.", soon()), "\n\n");
        d.set_app("org.kde.konsole");
        session(&d, "natural");
        assert_eq!(d.transcription("Nova linha.", soon()), "");
        assert!(texts(&rx).is_empty(), "provedor não foi chamado");
        // O pipeline (o mesmo do eval) também não chama o provedor.
        let spec = DictationConfig::default()
            .mode(mode("natural"))
            .expect("natural");
        let req = RewriteRequest {
            mode: &spec,
            text: "Novo parágrafo.",
            glossary: &[],
            app_hint: AppKind::Other,
            canary: "",
        };
        let p = FakeProvider(Script::Fail(ProviderError::Network));
        let r = rewrite_pipeline(&p, &req, soon(), &AtomicBool::new(false));
        assert_eq!(r.map(|r| r.text), Ok("\n\n".into()));
        assert_eq!(fallback_output("Nova linha.", AppKind::Other), "\n");
        assert_eq!(
            fallback_output("Oi. Nova linha. Tchau.", AppKind::Other),
            "Oi.\nTchau."
        );
    }

    #[test]
    fn orphan_session_never_rewrites_another_dictation() {
        let (d, rx) = service(Some(Script::Reply("REESCRITO")));
        // "Corrigido" sem fala: o Handy não chama o hook e a sessão sobra.
        session(&d, "corrigido");
        // O próximo ditado é normal: o texto dele não pode ir para o provedor.
        session(&d, "normal");
        assert_eq!(d.transcription(DITADO, soon()), DITADO);
        assert!(texts(&rx).is_empty(), "provedor não foi chamado");
        // Texto vazio (cliente do hook) consome a sessão sem colar nada.
        session(&d, "corrigido");
        assert_eq!(d.transcription("", soon()), "");
        assert!(d.lock().queue.is_empty());
        assert_eq!(
            d.transcription(DITADO, soon()),
            DITADO,
            "sem sessão: intacto"
        );
        // Cancelar descarta tudo o que estava pendente.
        session(&d, "corrigido");
        d.started(mode("topicos"));
        d.cancelled();
        assert!(d.lock().queue.is_empty());
        assert_eq!(d.transcription(DITADO, soon()), DITADO);
        assert!(texts(&rx).is_empty());
    }

    #[test]
    fn provider_down_returns_the_original_and_warns() {
        let (d, rx) = service(Some(Script::Fail(ProviderError::Network)));
        d.set_app("kitty");
        session(&d, "topicos");
        assert_eq!(d.transcription("um\ndois", soon()), "um dois");
        let n = texts(&rx);
        assert_eq!(n.len(), 2);
        assert_eq!(
            n[1],
            Some((
                "IA falhou (sem rede ou IA fora do ar); colado o texto original".into(),
                true
            ))
        );
        assert!(d.lock().warned.contains("chatgpt"));
        // Montar o provedor falhou (ex.: segredo ausente): o mesmo caminho.
        let (d, rx) = service(None);
        session(&d, "profissional");
        assert_eq!(d.transcription(DITADO, soon()), DITADO);
        assert!(
            texts(&rx)
                .last()
                .is_some_and(|n| n.as_ref().is_some_and(|n| n.1))
        );
    }

    #[test]
    fn failure_cause_tells_how_to_fix() {
        // Falta login → login; falta só o consentimento → como dar o consentimento (não
        // "faça login" para sempre).
        assert_eq!(failure_cause(&ProviderError::Auth, true), LOGIN_HINT);
        let consent = failure_cause(&ProviderError::Consent, true);
        assert_eq!(consent, CONSENT_HINT);
        assert!(consent.contains("consent = true") && consent.contains("chatgpt login"));
        // Carteira fora do ar não é falta de login.
        let wallet = failure_cause(&ProviderError::SecretStore, true);
        assert_eq!(wallet, WALLET_HINT);
        assert!(wallet.contains("Carteira do KDE") && wallet.contains("chatgpt status"));
        assert!(!wallet.contains("faça login"));
        for e in [ProviderError::Auth, ProviderError::Consent] {
            assert!(!failure_cause(&e, false).contains("chatgpt"));
        }
        // Config antiga sem [dictation]: o embutido `chatgpt` é reconhecido pela variante.
        let builtin = DictationConfig::default()
            .provider(toolbox_core::dictation::DEFAULT_PROVIDER)
            .expect("embutido");
        assert!(is_chatgpt(&builtin));
        assert!(!is_chatgpt(&ProviderConfig::local_ollama()));
        assert_eq!(
            failure_cause(&ProviderError::Timeout, true),
            "prazo esgotado"
        );
        assert!(failure_cause(&ProviderError::Network, true).contains("rede"));
    }

    #[test]
    fn spoken_commands_survive_the_fallback_and_unfaithful_output_is_discarded() {
        // IA fora do ar: o original colado já sai com as quebras ditadas.
        let (d, _rx) = service(Some(Script::Fail(ProviderError::Network)));
        session(&d, "natural");
        assert_eq!(
            d.transcription("Oi, pessoal. Nova linha. Até amanhã.", soon()),
            "Oi, pessoal.\nAté amanhã."
        );
        // Num terminal a quebra vira espaço, como qualquer outra.
        d.set_app("kitty");
        session(&d, "natural");
        assert_eq!(
            d.transcription("Oi. Novo parágrafo. Tchau.", soon()),
            "Oi. Tchau."
        );
        // Resposta que perdeu a negação: descartada, o original volta.
        let (d, rx) = service(Some(Script::Reply("Pode mandar pro cliente ainda.")));
        session(&d, "corrigido");
        let ditado = "Pode mandar. Mas não manda pro cliente ainda.";
        assert_eq!(d.transcription(ditado, soon()), ditado);
        assert!(
            texts(&rx)
                .last()
                .is_some_and(|n| n.as_ref().is_some_and(|n| n.0.contains("descartada")))
        );
        // Resposta de assistente: descartada.
        let (d, _rx) = service(Some(Script::Reply("Claro! A capital é Canberra.")));
        session(&d, "natural");
        let pergunta = "Qual é a capital da Austrália?";
        assert_eq!(d.transcription(pergunta, soon()), pergunta);
    }

    #[test]
    fn suspicious_output_is_discarded() {
        let (d, rx) = service(Some(Script::EchoCanary));
        session(&d, "corrigido");
        assert_eq!(d.transcription(DITADO, soon()), DITADO);
        assert!(
            texts(&rx)
                .last()
                .is_some_and(|n| n.as_ref().is_some_and(|n| n.1))
        );
    }

    #[test]
    fn deadline_returns_the_original_in_time() {
        let (d, _rx) = service(Some(Script::Hang));
        session(&d, "corrigido");
        let t = Instant::now();
        let out = d.transcription(DITADO, Instant::now() + Duration::from_millis(150));
        assert_eq!(out, DITADO);
        assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
        assert_eq!(d.busy(), None, "vaga liberada");
    }

    #[test]
    fn cancel_answers_empty_and_dictation_is_refused_meanwhile() {
        let (d, rx) = service(Some(Script::Hang));
        session(&d, "corrigido");
        let worker = {
            let d = Arc::clone(&d);
            std::thread::spawn(move || d.transcription(DITADO, soon()))
        };
        let t = Instant::now();
        while d.busy().is_none() {
            assert!(
                t.elapsed() < Duration::from_secs(2),
                "a reescrita não começou"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(d.busy().as_deref(), Some("chatgpt"));
        d.refused("chatgpt");
        assert!(d.abort_rewrite());
        assert!(!d.abort_rewrite(), "nada mais a cancelar");
        assert_eq!(worker.join().unwrap(), "", "vazio: o Handy não cola nada");
        assert!(t.elapsed() < Duration::from_secs(2));
        assert_eq!(d.busy(), None);
        assert_eq!(
            texts(&rx),
            vec![
                Some(("Reescrevendo via chatgpt".into(), false)),
                Some(("Ditado recusado: reescrevendo via chatgpt".into(), true)),
                None
            ]
        );
    }

    #[test]
    fn preparacao_mostra_gravacao_ate_confirmar_amostras() {
        let (d, _) = service(None);
        let activity = Activity::default();
        d.set_activity(activity.clone());
        d.preparing();
        assert_eq!(activity.current(), Some("Preparando…"));
        d.started(mode("normal"));
        assert_eq!(activity.current(), Some("Gravando…"));
        d.recording_confirmed();
        assert_eq!(activity.current(), Some("Pode falar"));
        d.stopped();
        assert_eq!(activity.current(), None);

        d.preparing();
        d.start_failed("Não foi possível iniciar o Handy");
        assert_eq!(activity.current(), None);
        assert_eq!(activity.notices(), ["Não foi possível iniciar o Handy"]);
    }

    #[test]
    fn oferta_do_original_descarta_texto_ao_expirar_ou_dispensar() {
        use toolbox_linux::overlay::PillOutcome;
        for outcome in [PillOutcome::Expired, PillOutcome::Dismiss] {
            let activity = Activity::default();
            let (jobs, queue) = mpsc::channel();
            let text: Arc<str> = "transcrição sintética".into();
            let weak = Arc::downgrade(&text);
            let epoch = Arc::new(AtomicU64::new(0));
            let original = OriginalPaste {
                text,
                app_id: "kate".into(),
                terminal: false,
                focus_epoch: Arc::clone(&epoch),
                focus_at: 0,
                session_epoch: epoch,
                session_at: 0,
                deadline: Instant::now() + Duration::from_secs(8),
                clipboard: ClipboardStamp::from_snapshot(&Default::default(), None),
            };
            offer_original(&activity, jobs, original);
            assert!(weak.upgrade().is_some());
            let (label, callback) = activity.take_offer().unwrap();
            assert_eq!(label, "Colar o original");
            callback(outcome);
            assert!(weak.upgrade().is_none());
            assert!(queue.try_recv().is_err());
        }
    }

    #[test]
    fn so_reescrita_diferente_do_original_gera_oferta_e_terminal_preserva_o_modo() {
        let (d, _) = service(Some(Script::Reply("Reescrita de teste.")));
        d.set_app("org.kde.konsole");
        let (_, without_session) = d.transcribe("Texto de teste.", soon());
        assert!(without_session.is_none());
        session(&d, "corrigido");
        let (rewritten, candidate) = d.transcribe("Texto de teste.", soon());
        assert_eq!(rewritten, "Reescrita de teste.");
        let candidate = candidate.unwrap();
        assert!(candidate.terminal);
        assert_eq!(&*candidate.text, "Texto de teste.");
    }

    #[test]
    fn recording_pill_lives_from_start_to_stop_cancel_or_failure() {
        use crate::activity::{DICTATION, RECORDING_UNCONFIRMED};
        let (d, _rx) = service(Some(Script::Reply("Reescrita de teste.")));
        let activity = Activity::default();
        d.set_activity(activity.clone());
        assert_eq!(activity.current(), None);
        // O toggle aceito mostra "Gravando…" até que venha a confirmação ou a parada.
        d.started(mode("corrigido"));
        assert_eq!(activity.current(), Some(RECORDING_UNCONFIRMED));
        d.stopped();
        assert_eq!(activity.current(), None);
        // Cancelamento, ou falha do toggle (o worker cancela): some também.
        d.started(mode("normal"));
        assert_eq!(activity.current(), Some(RECORDING_UNCONFIRMED));
        d.cancelled();
        assert_eq!(activity.current(), None);
        // Um fim perdido: o próximo início substitui a guarda velha (uma pílula só) e a próxima
        // parada a tira.
        d.started(mode("normal"));
        d.started(mode("normal"));
        assert_eq!(activity.current(), Some(RECORDING_UNCONFIRMED));
        d.stopped();
        assert_eq!(activity.current(), None);
        // Parada repetida (sem gravação) não abre nada.
        d.stopped();
        assert_eq!(activity.current(), None);
        // Gravando ao mesmo tempo que outro trabalho: a bandeja mostra o mais novo e volta.
        let rewrite = activity.begin(DICTATION, false);
        d.started(mode("normal"));
        assert_eq!(activity.current(), Some(RECORDING_UNCONFIRMED));
        d.cancelled();
        assert_eq!(activity.current(), Some(DICTATION));
        drop(rewrite);
        assert_eq!(activity.current(), None);
    }

    #[test]
    fn rewrite_pill_keeps_the_theme_of_the_session_that_recorded() {
        let (d, _rx) = service(Some(Script::Reply("Reescrita de teste.")));
        let activity = Activity::default();
        d.set_activity(activity.clone());
        let named = |t: &str| Some(Arc::<str>::from(t));
        // Gravação começada numa gaveta cyberpunk e parada.
        activity.set_theme(named("cyberpunk"));
        d.started(mode("corrigido"));
        d.stopped();
        // Antes de o texto chegar, a fila passa a outro trabalho (gaveta jellykit).
        activity.set_theme(named("jellykit"));
        let other = activity.begin(crate::activity::OCR, true);
        assert_eq!(d.transcription(DITADO, soon()), "Reescrita de teste.");
        drop(other);
        // Gravação (cyberpunk), o outro trabalho (jellykit) e a reescrita (cyberpunk).
        assert_eq!(
            activity.themes(),
            [named("cyberpunk"), named("jellykit"), named("cyberpunk")]
        );
        assert!(d.session_pills.lock().expect("lock").is_empty());
    }

    #[test]
    fn cancelled_recording_leaves_the_queue() {
        let (d, _rx) = service(Some(Script::Reply("NÃO")));
        d.started(mode("corrigido"));
        d.cancelled();
        // Nenhuma sessão: o texto que chegar (atalho do Handy) fica intacto.
        assert!(d.lock().queue.is_empty());
        assert_eq!(d.transcription(DITADO, soon()), DITADO);
    }

    #[test]
    fn reload_changes_modes_and_providers() {
        let (d, _rx) = service(Some(Script::Reply("Saída.")));
        let c = DictationConfig {
            terminal_apps: vec!["xterm".into()],
            ..DictationConfig::default()
        };
        d.set_config(&c);
        d.set_app("xterm");
        session(&d, "normal");
        assert_eq!(d.transcription("a\nb", soon()), "a b");
    }

    // ----------------------------------------- Leva 4, Task 1: Editar por voz

    /// Porta de seleção falsa para testar leitura da seleção, terminal e foco sem compositor.
    #[derive(Default)]
    struct FakePort {
        app: Mutex<Option<String>>,
        primary: Mutex<Option<String>>,
        copy_yields: Mutex<Option<String>>,
        clipboard: Mutex<Option<String>>,
        changes: AtomicU64,
        focus_ok: AtomicBool,
        combos: Mutex<Vec<String>>,
        on_snapshot: Mutex<Option<Box<dyn FnMut() + Send>>>,
        on_offer: Mutex<Option<Box<dyn FnMut() + Send>>>,
        /// O documento do app em foco: Ctrl+V troca o trecho selecionado pelo clipboard e
        /// Ctrl+Z desfaz a última colagem.
        doc: Mutex<String>,
        undo: Mutex<Vec<String>>,
    }

    impl FakePort {
        fn new(app: Option<&str>, selection: Option<&str>, terminal: bool) -> Arc<Self> {
            Arc::new(Self {
                app: Mutex::new(app.map(str::to_owned)),
                primary: Mutex::new(if terminal {
                    selection.map(str::to_owned)
                } else {
                    None
                }),
                copy_yields: Mutex::new(if terminal {
                    None
                } else {
                    selection.map(str::to_owned)
                }),
                clipboard: Mutex::new(Some("clipboard anterior".into())),
                changes: AtomicU64::new(1),
                focus_ok: AtomicBool::new(true),
                combos: Mutex::new(Vec::new()),
                on_snapshot: Mutex::new(None),
                on_offer: Mutex::new(None),
                doc: Mutex::new(selection.unwrap_or_default().to_owned()),
                undo: Mutex::new(Vec::new()),
            })
        }

        fn doc(&self) -> String {
            self.doc.lock().unwrap().clone()
        }

        fn combos(&self) -> Vec<String> {
            self.combos.lock().unwrap().clone()
        }
    }

    impl toolbox_linux::selection::SelectionPort for FakePort {
        fn primary_text(&self) -> std::io::Result<Option<String>> {
            Ok(self.primary.lock().unwrap().clone())
        }
        fn clipboard_text(&self) -> std::io::Result<Option<String>> {
            Ok(self.clipboard.lock().unwrap().clone())
        }
        fn snapshot_clipboard(
            &self,
        ) -> Result<toolbox_linux::selection::ClipSnapshot, toolbox_linux::selection::SnapshotError>
        {
            if let Some(cb) = self.on_snapshot.lock().unwrap().as_mut() {
                cb();
            }
            Ok(match self.clipboard.lock().unwrap().as_deref() {
                Some(t) => toolbox_linux::selection::ClipSnapshot::text_only(t),
                None => toolbox_linux::selection::ClipSnapshot::default(),
            })
        }
        fn offer_clipboard(
            &self,
            content: toolbox_linux::clipboard::SelectionContent,
        ) -> std::io::Result<()> {
            if let Some(cb) = self.on_offer.lock().unwrap().as_mut() {
                cb();
            }
            *self.clipboard.lock().unwrap() = content
                .get("text/plain;charset=utf-8")
                .or_else(|| content.get("text/plain"))
                .and_then(|b| std::str::from_utf8(b).ok())
                .map(str::to_owned);
            self.changes.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }
        fn clear_primary(&self) -> std::io::Result<()> {
            *self.primary.lock().unwrap() = None;
            Ok(())
        }
        fn clipboard_changes(&self) -> Option<u64> {
            Some(self.changes.load(Ordering::Relaxed))
        }
        fn send_combo(&self, combo: &str) -> std::io::Result<()> {
            self.combos.lock().unwrap().push(combo.to_owned());
            if combo == "ctrl+v" {
                let pasted = self.clipboard.lock().unwrap().clone().unwrap_or_default();
                let before = std::mem::replace(&mut *self.doc.lock().unwrap(), pasted);
                self.undo.lock().unwrap().push(before);
            }
            if combo == "ctrl+z"
                && let Some(before) = self.undo.lock().unwrap().pop()
            {
                *self.doc.lock().unwrap() = before;
            }
            if combo == "ctrl+c"
                && let Some(text) = self.copy_yields.lock().unwrap().clone()
            {
                *self.clipboard.lock().unwrap() = Some(text);
                self.changes.fetch_add(1, Ordering::Relaxed);
            }
            Ok(())
        }
        fn wait_focus(&self) -> bool {
            self.focus_ok.load(Ordering::Relaxed)
        }
        fn wait(&self, _duration: Duration) {}
        fn expect_transient(&self, _texts: &[&str]) {}
        fn active_app(&self) -> Option<String> {
            self.app.lock().unwrap().clone()
        }
    }

    type OriginalHook = Arc<dyn Fn(&OriginalPaste) + Send + Sync>;

    /// Backend de teste para o `Worker` que registra toggles e cancelamentos.
    #[derive(Default)]
    struct RecordingBackend {
        recording: bool,
        fail_toggle: bool,
        toggles: Arc<Mutex<Vec<DictationMode>>>,
        cancels: Arc<AtomicU64>,
        /// Executa o "Colar o original" no lugar do backend real.
        on_original: Option<OriginalHook>,
    }

    impl crate::worker::Backend for RecordingBackend {
        fn toggle(&mut self, mode: DictationMode) -> std::io::Result<Option<HandyLog>> {
            self.toggles.lock().unwrap().push(mode);
            if self.fail_toggle {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "handy sem resposta",
                ));
            }
            self.recording = !self.recording;
            Ok(None)
        }
        fn cancel(&mut self) -> std::io::Result<()> {
            self.recording = false;
            self.cancels.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }
        fn recording(&self) -> bool {
            self.recording
        }
        fn mark_handy_idle(&mut self) {
            self.recording = false;
        }
        fn paste_dictation_original(&mut self, original: &OriginalPaste) {
            if let Some(f) = &self.on_original {
                f(original);
            }
        }
        fn run(&mut self, _: &toolbox_core::Action) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// Provedor falso que captura cada pedido recebido e responde da fila.
    #[derive(Clone)]
    struct CapturingFactory {
        seen: Arc<Mutex<Vec<(toolbox_core::rewrite::Style, String, String)>>>,
        replies: Arc<Mutex<VecDeque<Result<String, ProviderError>>>>,
        on_call: Option<Arc<dyn Fn() + Send + Sync>>,
    }

    struct CapturingProvider(CapturingFactory);

    impl RewriteProvider for CapturingProvider {
        fn id(&self) -> &str {
            "captura"
        }
        fn is_local(&self) -> bool {
            true
        }
        fn rewrite(
            &self,
            req: &RewriteRequest<'_>,
            _deadline: Instant,
            _cancel: &AtomicBool,
        ) -> Result<RewriteOutput, ProviderError> {
            self.0.seen.lock().unwrap().push((
                req.mode.style,
                req.mode.instruction.clone(),
                req.text.to_owned(),
            ));
            if let Some(cb) = &self.0.on_call {
                cb();
            }
            let next = self
                .0
                .replies
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| Ok("Saída padrão.".into()));
            next.map(|text| RewriteOutput {
                text,
                model: "m".into(),
            })
        }
    }

    impl ProviderFactory for CapturingFactory {
        fn build(&self, _: &str, _: &ProviderConfig) -> Result<Box<dyn RewriteProvider>, String> {
            Ok(Box::new(CapturingProvider(self.clone())))
        }
    }

    struct GuardedFakePort<'a> {
        port: &'a FakePort,
        guard: &'a VoicePasteGuard,
    }

    impl toolbox_linux::selection::SelectionPort for GuardedFakePort<'_> {
        fn primary_text(&self) -> std::io::Result<Option<String>> {
            self.port.primary_text()
        }
        fn clipboard_text(&self) -> std::io::Result<Option<String>> {
            self.port.clipboard_text()
        }
        fn snapshot_clipboard(
            &self,
        ) -> Result<toolbox_linux::selection::ClipSnapshot, toolbox_linux::selection::SnapshotError>
        {
            self.port.snapshot_clipboard()
        }
        fn offer_clipboard(
            &self,
            content: toolbox_linux::clipboard::SelectionContent,
        ) -> std::io::Result<()> {
            self.port.offer_clipboard(content)
        }
        fn clear_primary(&self) -> std::io::Result<()> {
            self.port.clear_primary()
        }
        fn clipboard_changes(&self) -> Option<u64> {
            self.port.clipboard_changes()
        }
        fn send_combo(&self, combo: &str) -> std::io::Result<()> {
            self.port.send_combo(combo)
        }
        fn wait_focus(&self) -> bool {
            self.port.wait_focus()
        }
        fn wait(&self, duration: Duration) {
            self.port.wait(duration)
        }
        fn expect_transient(&self, texts: &[&str]) {
            self.port.expect_transient(texts)
        }
        fn active_app(&self) -> Option<String> {
            (self.guard.is_valid)().then(|| self.guard.expected_app.clone())
        }
    }

    fn bind_fake_port(d: &Dictation, port: Arc<FakePort>) {
        let read_port = Arc::clone(&port);
        d.set_selection_reader(Arc::new(move |terminal| {
            read_selection_from_port(read_port.as_ref(), terminal)
        }));
        let paste_port = port;
        d.set_paster(Arc::new(move |text, terminal, guard| {
            let guarded = GuardedFakePort {
                port: paste_port.as_ref(),
                guard,
            };
            replace_selection_in(&guarded, text, terminal, &guard.expected_app)?;
            let snap = paste_port.snapshot_clipboard().unwrap_or_default();
            Ok(Some(ClipboardStamp::from_snapshot(
                &snap,
                paste_port.clipboard_changes(),
            )))
        }));
    }

    #[test]
    fn voice_edit_reads_selection_on_start_shows_fale_o_pedido_and_cleans_on_cancel() {
        let (d, _) = service(Some(Script::Reply("ok")));
        let activity = Activity::default();
        d.set_activity(activity.clone());
        d.set_app("org.kde.kate");
        let port = FakePort::new(Some("org.kde.kate"), Some("texto antigo"), false);
        bind_fake_port(&d, Arc::clone(&port));

        let toggles = Arc::new(Mutex::new(Vec::new()));
        let cancels = Arc::new(AtomicU64::new(0));
        let backend = RecordingBackend {
            toggles: Arc::clone(&toggles),
            cancels: Arc::clone(&cancels),
            ..RecordingBackend::default()
        };
        let (ev_tx, ev_rx) = mpsc::channel();
        let w = crate::worker::Worker::spawn(backend, Arc::clone(&d), ev_tx).expect("worker");
        w.send(Job::StartDictation(DictationMode::voice_edit()));
        let ev = ev_rx.recv_timeout(Duration::from_secs(2)).expect("evento");
        assert!(matches!(
            ev,
            toolbox_core::DaemonEvent::DictationStart { recording: true }
        ));
        assert_eq!(*toggles.lock().unwrap(), [DictationMode::voice_edit()]);
        assert_eq!(port.combos(), ["ctrl+c"]);
        assert_eq!(activity.current(), Some("Gravando…"));

        d.recording_confirmed();
        assert_eq!(activity.current(), Some("Fale o pedido"));

        // Cancelar no meio limpa a fila e o rótulo.
        w.send(Job::CancelDictation);
        assert!(w.finish(Instant::now() + Duration::from_secs(2)));
        assert_eq!(cancels.load(Ordering::Relaxed), 1);
        assert_eq!(activity.current(), None);
        assert!(d.lock().queue.is_empty());

        // Em terminal: lê via PRIMARY sem mandar Ctrl+C.
        d.set_app("org.kde.konsole");
        let term_port = FakePort::new(Some("org.kde.konsole"), Some("comando"), true);
        bind_fake_port(&d, Arc::clone(&term_port));
        let sel = d.prepare_voice_edit().expect("seleção do terminal");
        assert_eq!(&*sel.text, "comando");
        assert!(term_port.combos().is_empty(), "sem ctrl+c no terminal");
    }

    #[test]
    fn voice_edit_refuses_empty_oversized_or_unfocused_selection_and_cancels_handy() {
        let cases: &[(&str, Option<&str>, bool, &str)] = &[
            ("vazio", None, true, VOICE_EDIT_NO_SELECTION),
            ("espacos", Some("   \n "), true, VOICE_EDIT_NO_SELECTION),
            (
                "foco",
                Some("texto"),
                false,
                "A janela mudou; nada foi substituído",
            ),
        ];
        for (name, selection, focus_ok, expected) in cases {
            let (d, _) = service(Some(Script::Reply("ok")));
            let activity = Activity::default();
            d.set_activity(activity.clone());
            d.set_app("org.kde.kate");
            let port = FakePort::new(Some("org.kde.kate"), *selection, false);
            port.focus_ok.store(*focus_ok, Ordering::Relaxed);
            bind_fake_port(&d, port);

            let toggles = Arc::new(Mutex::new(Vec::new()));
            let cancels = Arc::new(AtomicU64::new(0));
            let backend = RecordingBackend {
                toggles: Arc::clone(&toggles),
                cancels: Arc::clone(&cancels),
                ..RecordingBackend::default()
            };
            let (ev_tx, ev_rx) = mpsc::channel();
            let w = crate::worker::Worker::spawn(backend, Arc::clone(&d), ev_tx).expect("worker");
            w.send(Job::StartDictation(DictationMode::voice_edit()));
            let ev = ev_rx.recv_timeout(Duration::from_secs(2)).expect("evento");
            assert!(
                matches!(
                    ev,
                    toolbox_core::DaemonEvent::DictationStart { recording: false }
                ),
                "{name}"
            );
            assert!(w.finish(Instant::now() + Duration::from_secs(2)));
            assert!(toggles.lock().unwrap().is_empty(), "{name}: não grava");
            assert_eq!(
                cancels.load(Ordering::Relaxed),
                0,
                "{name}: não cancela Handy que não iniciou"
            );
            assert_eq!(activity.notices(), [*expected], "{name}");
            assert!(d.lock().queue.is_empty(), "{name}");
        }

        // Seleção acima de MAX_INPUT_BYTES (8 KiB): mesma recusa com aviso de tamanho.
        let huge = "a".repeat(toolbox_core::rewrite::MAX_INPUT_BYTES + 1);
        let (d, _) = service(Some(Script::Reply("ok")));
        let activity = Activity::default();
        d.set_activity(activity.clone());
        d.set_app("org.kde.kate");
        let port = FakePort::new(Some("org.kde.kate"), Some(&huge), false);
        bind_fake_port(&d, port);
        let toggles = Arc::new(Mutex::new(Vec::new()));
        let cancels = Arc::new(AtomicU64::new(0));
        let backend = RecordingBackend {
            toggles: Arc::clone(&toggles),
            cancels: Arc::clone(&cancels),
            ..RecordingBackend::default()
        };
        let (ev_tx, ev_rx) = mpsc::channel();
        let w = crate::worker::Worker::spawn(backend, Arc::clone(&d), ev_tx).expect("worker");
        w.send(Job::StartDictation(DictationMode::voice_edit()));
        let ev = ev_rx.recv_timeout(Duration::from_secs(2)).expect("evento");
        assert!(matches!(
            ev,
            toolbox_core::DaemonEvent::DictationStart { recording: false }
        ));
        assert!(w.finish(Instant::now() + Duration::from_secs(2)));
        assert!(toggles.lock().unwrap().is_empty());
        assert_eq!(cancels.load(Ordering::Relaxed), 0);
        assert_eq!(activity.notices(), [VOICE_EDIT_TOO_LARGE]);

        // Handy não responde ao toggle: seleção descartada e falha registrada.
        let (d, _) = service(Some(Script::Reply("ok")));
        let activity = Activity::default();
        d.set_activity(activity.clone());
        d.set_app("org.kde.kate");
        let port = FakePort::new(Some("org.kde.kate"), Some("texto"), false);
        bind_fake_port(&d, port);
        let backend = RecordingBackend {
            fail_toggle: true,
            ..RecordingBackend::default()
        };
        let (ev_tx, ev_rx) = mpsc::channel();
        let w = crate::worker::Worker::spawn(backend, Arc::clone(&d), ev_tx).expect("worker");
        w.send(Job::StartDictation(DictationMode::voice_edit()));
        assert!(w.finish(Instant::now() + Duration::from_secs(2)));
        let events: Vec<_> = ev_rx.try_iter().collect();
        assert!(events.iter().any(|e| matches!(
            e,
            toolbox_core::DaemonEvent::DictationStart { recording: false }
        )));
        assert!(d.lock().queue.is_empty());
    }

    #[test]
    fn voice_edit_uses_transcript_as_instruction_and_offers_selected_text_as_original() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let replies = Arc::new(Mutex::new(VecDeque::from([
            Ok("Prezado, poderia enviar o relatório hoje?".into()),
            Ok("Linha 1.\nLinha 2.".into()),
        ])));
        let factory = CapturingFactory {
            seen: Arc::clone(&seen),
            replies,
            on_call: None,
        };
        let d = Arc::new(Dictation::new(DictationConfig::default(), factory));
        d.set_app("org.kde.kate");
        let port = FakePort::new(Some("org.kde.kate"), Some("oi chefe manda hoje"), false);
        bind_fake_port(&d, port);
        let sel = d.prepare_voice_edit().expect("sel");
        d.started_with_selection(DictationMode::voice_edit(), Some(sel));
        d.stopped();

        let (out, candidate) = d.transcribe("deixe mais formal", soon());
        assert_eq!(out, "Prezado, poderia enviar o relatório hoje?");
        let calls = seen.lock().unwrap().clone();
        assert_eq!(calls.len(), 1);
        assert_eq!(
            calls[0].0,
            toolbox_core::rewrite::Style::Text(toolbox_core::action::TextAiOp::Custom)
        );
        assert_eq!(calls[0].1, "deixe mais formal");
        assert_eq!(calls[0].2, "oi chefe manda hoje");

        // "Colar o original" devolve o texto selecionado de antes, não a fala.
        let candidate = candidate.expect("oferta do original");
        assert_eq!(&*candidate.text, "oi chefe manda hoje");
        assert!(!candidate.terminal);
        assert_eq!(candidate.app_id, "org.kde.kate");

        // Restaurar no editor usa Ctrl+Z + Ctrl+V com o texto selecionado de antes.
        let restore_port = FakePort::new(Some("org.kde.kate"), None, false);
        let stamp = ClipboardStamp::from_snapshot(
            &toolbox_linux::selection::ClipSnapshot::text_only("clipboard anterior"),
            restore_port.clipboard_changes(),
        );
        replace_dictation_original(
            restore_port.as_ref(),
            &candidate.text,
            candidate.terminal,
            &candidate.app_id,
            &stamp,
        )
        .expect("restaurar no editor");
        assert_eq!(restore_port.combos(), ["ctrl+z", "ctrl+v"]);

        // Num terminal: saída numa linha só e `terminal = true` (sem Ctrl+Z ao restaurar).
        d.set_app("org.kde.konsole");
        let term_port = FakePort::new(Some("org.kde.konsole"), Some("linha 1\nlinha 2"), true);
        bind_fake_port(&d, term_port);
        let sel = d.prepare_voice_edit().expect("sel terminal");
        d.started_with_selection(DictationMode::voice_edit(), Some(sel));
        d.stopped();
        let (out, candidate) = d.transcribe("corrija", soon());
        assert_eq!(out, "Linha 1. Linha 2.");
        let candidate = candidate.expect("original terminal");
        assert!(candidate.terminal);
        assert_eq!(&*candidate.text, "linha 1 linha 2");

        // Restaurar no terminal NUNCA manda Ctrl+Z (só Ctrl+Shift+V).
        let term_restore = FakePort::new(Some("org.kde.konsole"), None, true);
        let term_stamp = ClipboardStamp::from_snapshot(
            &toolbox_linux::selection::ClipSnapshot::text_only("clipboard anterior"),
            term_restore.clipboard_changes(),
        );
        replace_dictation_original(
            term_restore.as_ref(),
            &candidate.text,
            candidate.terminal,
            &candidate.app_id,
            &term_stamp,
        )
        .expect("restaurar no terminal");
        assert_eq!(term_restore.combos(), ["ctrl+shift+v"]);
    }

    #[test]
    fn voice_edit_respects_preview_paste_copy_redo_shorter_and_cancel() {
        use toolbox_linux::clip_window::PreviewChoice;
        let seen = Arc::new(Mutex::new(Vec::new()));
        let replies = Arc::new(Mutex::new(VecDeque::from([
            Ok("Versão 1.".into()),
            Ok("Versão 2.".into()),
            Ok("Curta.".into()),
            Ok("Para copiar.".into()),
            Ok("Cancelada.".into()),
        ])));
        let factory = CapturingFactory {
            seen: Arc::clone(&seen),
            replies,
            on_call: None,
        };
        let d = Arc::new(Dictation::new(DictationConfig::default(), factory));
        d.set_preview(true);
        d.set_preview_inline(true);
        d.set_window("org.kde.kate", Some(7), Some("{kate-a}"), false);
        let copied = Arc::new(Mutex::new(Vec::new()));
        let copied_ref = Arc::clone(&copied);
        d.set_copier(Arc::new(move |text| {
            copied_ref.lock().unwrap().push(text.to_owned());
            Ok(())
        }));
        let pasted = Arc::new(Mutex::new(Vec::new()));
        let pasted_ref = Arc::clone(&pasted);
        d.set_paster(Arc::new(move |text, _terminal, _guard| {
            pasted_ref.lock().unwrap().push(text.to_owned());
            Ok(Some(ClipboardStamp::from_snapshot(
                &toolbox_linux::selection::ClipSnapshot::text_only("anterior"),
                None,
            )))
        }));

        let cards = Arc::new(Mutex::new(Vec::new()));
        let choices = Arc::new(Mutex::new(VecDeque::from([
            PreviewChoice::Redo,
            PreviewChoice::Shorter,
            PreviewChoice::Paste,
            PreviewChoice::Copy,
            PreviewChoice::Cancel,
        ])));
        let cards_ref = Arc::clone(&cards);
        let choices_ref = Arc::clone(&choices);
        d.set_previewer(Arc::new(move |card, _voice, _refine| {
            let text = card.after.clone().unwrap_or_default();
            cards_ref.lock().unwrap().push(card);
            Ok(VoicePreviewOutcome {
                choice: choices_ref.lock().unwrap().pop_front().unwrap(),
                text,
            })
        }));

        let start = |d: &Arc<Dictation>, sel: &str| {
            let port = FakePort::new(Some("org.kde.kate"), Some(sel), false);
            let read_port = Arc::clone(&port);
            d.set_selection_reader(Arc::new(move |terminal| {
                read_selection_from_port(read_port.as_ref(), terminal)
            }));
            let s = d.prepare_voice_edit().expect("sel");
            d.started_with_selection(DictationMode::voice_edit(), Some(s));
            d.stopped();
        };

        // 1. Redo -> Shorter -> Paste: hook responde vazio (Handy liberado) e a prévia cola "Curta.".
        start(&d, "texto original grande");
        let (out, candidate) = d.transcribe("melhore o texto", soon());
        assert_eq!(out, "", "com prévia ligada o hook devolve OK 0");
        assert!(candidate.is_none());
        assert_eq!(*pasted.lock().unwrap(), ["Curta."]);
        let calls = seen.lock().unwrap().clone();
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[0].1, "melhore o texto");
        assert_eq!(calls[1].1, "melhore o texto");
        assert_eq!(
            calls[2].0,
            toolbox_core::rewrite::Style::Text(toolbox_core::action::TextAiOp::MaisCurto)
        );
        assert_eq!(calls[2].2, "texto original grande");

        // 2. Copy: copia para o clipboard e não cola.
        start(&d, "texto original");
        let (out, _) = d.transcribe("traduza", soon());
        assert_eq!(out, "");
        assert_eq!(*copied.lock().unwrap(), ["Para copiar."]);
        assert_eq!(pasted.lock().unwrap().len(), 1);

        // 3. Cancel: devolve vazio e não cola nada.
        start(&d, "texto original");
        let (out, _) = d.transcribe("traduza", soon());
        assert_eq!(out, "");
        assert_eq!(pasted.lock().unwrap().len(), 1);

        assert_eq!(cards.lock().unwrap()[0].title, "Editar por voz");
        assert_eq!(cards.lock().unwrap()[0].before, "texto original grande");
    }

    #[test]
    fn voice_edit_errors_noise_and_focus_change_paste_nothing_and_release_memory() {
        // 1. Falhas da IA e resposta recusada: cola nada e libera a seleção da memória.
        for script in [
            Some(Script::Fail(ProviderError::Network)),
            Some(Script::Fail(ProviderError::Auth)),
            Some(Script::Fail(ProviderError::Quota { retry_after: None })),
            Some(Script::EchoCanary),
            Some(Script::Reply("Claro! Aqui está o texto.")),
            None,
        ] {
            let (d, rx) = service(script);
            let activity = Activity::default();
            d.set_activity(activity.clone());
            d.set_app("org.kde.kate");
            let text: Arc<str> = "texto precioso".into();
            let weak = Arc::downgrade(&text);
            let focus_at = d.window_epoch.load(Ordering::Acquire);
            d.started_with_selection(
                DictationMode::voice_edit(),
                Some(toolbox_core::dictation::VoiceSelection {
                    text,
                    app_id: Some("org.kde.kate".into()),
                    window_id: None,
                    focus_at,
                    session_at: 0,
                }),
            );
            d.stopped();
            let (out, candidate) = d.transcribe("deixe formal", soon());
            assert_eq!(out, "", "erro nunca cola a fala nem substitui");
            assert!(candidate.is_none());
            assert!(weak.upgrade().is_none(), "seleção saiu da memória");
            assert!(!activity.notices().is_empty(), "aviso na pílula");
            assert!(
                texts(&rx)
                    .iter()
                    .any(|n| n.as_ref().is_some_and(|(_, att)| *att)),
                "aviso na bandeja"
            );
        }

        // 2. Transcrição vazia ou só ruído: não chama IA e cola nada.
        for noise in ["", "   ", "...", "[BLANK_AUDIO]", "hã"] {
            let seen = Arc::new(Mutex::new(Vec::new()));
            let factory = CapturingFactory {
                seen: Arc::clone(&seen),
                replies: Arc::new(Mutex::new(VecDeque::new())),
                on_call: None,
            };
            let d = Arc::new(Dictation::new(DictationConfig::default(), factory));
            d.set_app("org.kde.kate");
            let text: Arc<str> = "selecionado".into();
            let weak = Arc::downgrade(&text);
            let focus_at = d.window_epoch.load(Ordering::Acquire);
            d.started_with_selection(
                DictationMode::voice_edit(),
                Some(toolbox_core::dictation::VoiceSelection {
                    text,
                    app_id: Some("org.kde.kate".into()),
                    window_id: None,
                    focus_at,
                    session_at: 0,
                }),
            );
            d.stopped();
            let (out, candidate) = d.transcribe(noise, soon());
            assert_eq!(out, "", "{noise:?}");
            assert!(candidate.is_none(), "{noise:?}");
            assert!(seen.lock().unwrap().is_empty(), "IA não chamada: {noise:?}");
            assert!(weak.upgrade().is_none(), "seleção liberada: {noise:?}");
        }

        // 3. Foco mudando antes da IA: não chama IA e não cola nada.
        let seen = Arc::new(Mutex::new(Vec::new()));
        let factory = CapturingFactory {
            seen: Arc::clone(&seen),
            replies: Arc::new(Mutex::new(VecDeque::new())),
            on_call: None,
        };
        let d = Arc::new(Dictation::new(DictationConfig::default(), factory));
        let activity = Activity::default();
        d.set_activity(activity.clone());
        d.set_app("org.kde.kate");
        let port = FakePort::new(Some("org.kde.kate"), Some("texto"), false);
        bind_fake_port(&d, port);
        let sel = d.prepare_voice_edit().expect("sel");
        d.started_with_selection(DictationMode::voice_edit(), Some(sel));
        d.stopped();
        d.set_app("firefox");
        let (out, candidate) = d.transcribe("corrija", soon());
        assert_eq!(out, "");
        assert!(candidate.is_none());
        assert!(seen.lock().unwrap().is_empty());
        assert_eq!(activity.notices(), ["A janela mudou; nada foi substituído"]);

        // 4. Foco mudando enquanto a IA roda: descarta o resultado e não cola nada.
        let d_holder: Arc<Mutex<Option<Arc<Dictation>>>> = Arc::new(Mutex::new(None));
        let d_cb = Arc::clone(&d_holder);
        let factory = CapturingFactory {
            seen: Arc::new(Mutex::new(Vec::new())),
            replies: Arc::new(Mutex::new(VecDeque::from([Ok("Editado.".into())]))),
            on_call: Some(Arc::new(move || {
                if let Some(d) = d_cb.lock().unwrap().as_ref() {
                    d.set_app("firefox");
                }
            })),
        };
        let d = Arc::new(Dictation::new(DictationConfig::default(), factory));
        *d_holder.lock().unwrap() = Some(Arc::clone(&d));
        let activity = Activity::default();
        d.set_activity(activity.clone());
        d.set_app("org.kde.kate");
        let port = FakePort::new(Some("org.kde.kate"), Some("texto"), false);
        bind_fake_port(&d, port);
        let sel = d.prepare_voice_edit().expect("sel");
        d.started_with_selection(DictationMode::voice_edit(), Some(sel));
        d.stopped();
        let (out, candidate) = d.transcribe("corrija", soon());
        assert_eq!(out, "");
        assert!(candidate.is_none());
        assert_eq!(activity.notices(), ["A janela mudou; nada foi substituído"]);

        // 5. Cancelar no meio da chamada de IA: devolve vazio e libera vaga.
        let (d, _) = service(Some(Script::Hang));
        d.set_app("org.kde.kate");
        let port = FakePort::new(Some("org.kde.kate"), Some("texto"), false);
        bind_fake_port(&d, port);
        let sel = d.prepare_voice_edit().expect("sel");
        d.started_with_selection(DictationMode::voice_edit(), Some(sel));
        d.stopped();
        let worker = {
            let d = Arc::clone(&d);
            std::thread::spawn(move || d.transcribe("corrija", soon()))
        };
        let t = Instant::now();
        while d.busy().is_none() {
            assert!(t.elapsed() < Duration::from_secs(2));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(d.abort_rewrite());
        assert_eq!(worker.join().unwrap().0, "");
        assert_eq!(d.busy(), None);
    }

    #[test]
    fn voice_edit_through_worker_toggle_does_not_false_trigger_focus_change() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let replies = Arc::new(Mutex::new(VecDeque::from([Ok("Texto editado.".into())])));
        let factory = CapturingFactory {
            seen: Arc::clone(&seen),
            replies,
            on_call: None,
        };
        let d = Arc::new(Dictation::new(DictationConfig::default(), factory));
        let activity = Activity::default();
        d.set_activity(activity.clone());
        d.set_app("org.kde.kate");
        let port = FakePort::new(Some("org.kde.kate"), Some("texto inicial"), false);
        bind_fake_port(&d, port);

        let (ev_tx, ev_rx) = mpsc::channel();
        let w = crate::worker::Worker::spawn(RecordingBackend::default(), Arc::clone(&d), ev_tx)
            .expect("worker");
        w.send(Job::StartDictation(DictationMode::voice_edit()));
        let ev = ev_rx.recv_timeout(Duration::from_secs(2)).expect("evento");
        assert!(matches!(
            ev,
            toolbox_core::DaemonEvent::DictationStart { recording: true }
        ));
        w.send(Job::StopDictation(DictationMode::voice_edit()));
        assert!(w.finish(Instant::now() + Duration::from_secs(2)));

        let (out, candidate) = d.transcribe("deixe formal", soon());
        assert_eq!(out, "Texto editado.");
        assert_eq!(&*candidate.expect("original").text, "texto inicial");
        assert!(activity.notices().is_empty(), "{:?}", activity.notices());
    }

    #[test]
    fn voice_edit_precondition_failure_keeps_pending_session_and_original_without_cancelling_handy()
    {
        let (d, _) = service(Some(Script::Reply("ok")));
        let activity = Activity::default();
        d.set_activity(activity.clone());
        d.set_app("org.kde.kate");

        // Um ditado anterior já parou e aguarda o hook do Handy (e pode ter oferta "Colar o original").
        d.started(mode("corrigido"));
        d.stopped();
        let focus_before = d.focus_epoch.load(Ordering::Acquire);

        // Sem seleção: falha de pré-condição não deve cancelar o Handy nem derrubar a fila.
        let port = FakePort::new(Some("org.kde.kate"), None, false);
        bind_fake_port(&d, port);
        let toggles = Arc::new(Mutex::new(Vec::new()));
        let cancels = Arc::new(AtomicU64::new(0));
        let backend = RecordingBackend {
            toggles: Arc::clone(&toggles),
            cancels: Arc::clone(&cancels),
            ..RecordingBackend::default()
        };
        let (ev_tx, ev_rx) = mpsc::channel();
        let w = crate::worker::Worker::spawn(backend, Arc::clone(&d), ev_tx).expect("worker");
        w.send(Job::StartDictation(DictationMode::voice_edit()));
        let ev = ev_rx.recv_timeout(Duration::from_secs(2)).expect("evento");
        assert!(matches!(
            ev,
            toolbox_core::DaemonEvent::DictationStart { recording: false }
        ));
        assert!(w.finish(Instant::now() + Duration::from_secs(2)));

        assert!(toggles.lock().unwrap().is_empty(), "não acionou o Handy");
        assert_eq!(
            cancels.load(Ordering::Relaxed),
            0,
            "não cancela o Handy quando nada foi iniciado"
        );
        assert_eq!(
            d.focus_epoch.load(Ordering::Acquire),
            focus_before,
            "não invalida a oferta 'Colar o original' do ditado anterior"
        );
        assert_eq!(activity.notices(), [VOICE_EDIT_NO_SELECTION]);
        assert_eq!(activity.current(), None);
        // A sessão anterior continua intacta para o hook do Handy.
        assert_eq!(
            d.lock().queue.take_for_hook(Instant::now()),
            Some(mode("corrigido"))
        );
    }

    #[test]
    fn voice_edit_shows_preparing_pill_before_reading_selection() {
        let (d, _) = service(Some(Script::Reply("ok")));
        let activity = Activity::default();
        d.set_activity(activity.clone());
        d.set_app("org.kde.kate");

        let seen_during_read = Arc::new(Mutex::new(None));
        let seen_cb = Arc::clone(&seen_during_read);
        let act_cb = activity.clone();
        d.set_selection_reader(Arc::new(move |_terminal| {
            *seen_cb.lock().unwrap() = act_cb.current();
            Err(SelectionError::NoSelection)
        }));

        let (ev_tx, ev_rx) = mpsc::channel();
        let w = crate::worker::Worker::spawn(RecordingBackend::default(), Arc::clone(&d), ev_tx)
            .expect("worker");
        w.send(Job::StartDictation(DictationMode::voice_edit()));
        let ev = ev_rx.recv_timeout(Duration::from_secs(2)).expect("evento");
        assert!(matches!(
            ev,
            toolbox_core::DaemonEvent::DictationStart { recording: false }
        ));
        assert!(w.finish(Instant::now() + Duration::from_secs(2)));

        assert_eq!(
            *seen_during_read.lock().unwrap(),
            Some("Preparando…"),
            "pílula 'Preparando…' precisa aparecer antes de esperar foco e ler a seleção"
        );
        assert_eq!(activity.current(), None, "start_failed limpa a preparação");
        assert_eq!(activity.notices(), [VOICE_EDIT_NO_SELECTION]);
    }

    #[test]
    fn voice_edit_preview_rejects_switch_to_second_window_of_same_app() {
        use toolbox_linux::clip_window::PreviewChoice;
        let factory = CapturingFactory {
            seen: Arc::new(Mutex::new(Vec::new())),
            replies: Arc::new(Mutex::new(VecDeque::from([Ok("Texto editado.".into())]))),
            on_call: None,
        };
        let d = Arc::new(Dictation::new(DictationConfig::default(), factory));
        let activity = Activity::default();
        d.set_activity(activity.clone());
        d.set_preview(true);
        d.set_preview_inline(true);
        d.set_app("org.kde.kate");

        let pasted = Arc::new(Mutex::new(Vec::new()));
        let pasted_ref = Arc::clone(&pasted);
        let d_cb = Arc::clone(&d);
        d.set_previewer(Arc::new(move |card, _voice, _refine| {
            // A pessoa trocou para uma segunda janela do mesmo app (dois Kate).
            d_cb.set_app("org.kde.kate");
            Ok(VoicePreviewOutcome {
                choice: PreviewChoice::Paste,
                text: card.after.unwrap_or_default(),
            })
        }));

        let port = FakePort::new(Some("org.kde.kate"), Some("texto original"), false);
        bind_fake_port(&d, port);
        d.set_paster(Arc::new(move |text, _, _| {
            pasted_ref.lock().unwrap().push(text.to_owned());
            Ok(None)
        }));
        let sel = d.prepare_voice_edit().expect("sel");
        d.started_with_selection(DictationMode::voice_edit(), Some(sel));
        d.stopped();

        let (out, candidate) = d.transcribe("corrija", soon());
        assert_eq!(out, "", "não cola na segunda janela do mesmo app");
        assert!(candidate.is_none());
        assert!(pasted.lock().unwrap().is_empty());
        assert_eq!(activity.notices(), ["A janela mudou; nada foi substituído"]);
    }

    #[test]
    fn voice_edit_original_candidate_captures_focus_epoch_before_ai() {
        let d_holder: Arc<Mutex<Option<Arc<Dictation>>>> = Arc::new(Mutex::new(None));
        let d_cb = Arc::clone(&d_holder);
        let factory = CapturingFactory {
            seen: Arc::new(Mutex::new(Vec::new())),
            replies: Arc::new(Mutex::new(VecDeque::from([Ok("Texto editado.".into())]))),
            on_call: Some(Arc::new(move || {
                // Uma invalidação de foco/oferta durante a IA não pode virar o focus_at do candidato.
                if let Some(d) = d_cb.lock().unwrap().as_ref() {
                    d.invalidate_original();
                }
            })),
        };
        let d = Arc::new(Dictation::new(DictationConfig::default(), factory));
        *d_holder.lock().unwrap() = Some(Arc::clone(&d));
        d.set_app("org.kde.kate");
        let port = FakePort::new(Some("org.kde.kate"), Some("texto original"), false);
        bind_fake_port(&d, port);
        let sel = d.prepare_voice_edit().expect("sel");
        d.started_with_selection(DictationMode::voice_edit(), Some(sel));
        d.stopped();
        let focus_before_ai = d.focus_epoch.load(Ordering::Acquire);

        let (out, candidate) = d.transcribe("corrija", soon());
        assert_eq!(out, "Texto editado.");
        let candidate = candidate.expect("candidato");
        assert_eq!(
            candidate.focus_at, focus_before_ai,
            "focus_at do candidato deve ser lido antes da IA, não depois"
        );
    }

    #[test]
    fn voice_edit_preview_allows_own_overlay_roundtrip_and_rejects_same_app_switch_in_kwin_sequence()
     {
        use toolbox_linux::clip_window::PreviewChoice;
        let own_pid = Some(std::process::id());
        let kate_pid = Some(std::process::id().wrapping_add(10));

        // 1. Ciclo normal no KWin: prévia própria toma foco (own=true) e devolve ao mesmo Kate.
        let factory = CapturingFactory {
            seen: Arc::new(Mutex::new(Vec::new())),
            replies: Arc::new(Mutex::new(VecDeque::from([Ok("Editado no KWin.".into())]))),
            on_call: None,
        };
        let d = Arc::new(Dictation::new(DictationConfig::default(), factory));
        let activity = Activity::default();
        let gate = Arc::new(FocusGate::new());
        d.set_activity(activity.clone());
        d.set_app_focus(Arc::clone(&gate));
        d.set_preview(true);
        d.set_preview_inline(true);
        d.set_window("org.kde.kate", kate_pid, Some("{kate-1}"), false);
        let port = FakePort::new(Some("org.kde.kate"), Some("texto original"), false);
        bind_fake_port(&d, port);
        let pasted = Arc::new(Mutex::new(Vec::new()));
        let pasted_ref = Arc::clone(&pasted);
        d.set_paster(Arc::new(move |text, _, _| {
            pasted_ref.lock().unwrap().push(text.to_owned());
            Ok(None)
        }));
        let sel = d.prepare_voice_edit().expect("sel");
        d.started_with_selection(DictationMode::voice_edit(), Some(sel));
        d.stopped();

        let d_cb = Arc::clone(&d);
        let gate_cb = Arc::clone(&gate);
        d.set_previewer(Arc::new(move |card, _voice, _refine| {
            // Cartão de prévia abriu e tomou foco de teclado.
            gate_cb.hold();
            d_cb.set_window("toolboxd", own_pid, Some("{preview}"), true);
            // Ao fechar no Paste, o KWin devolve o foco ao mesmo Kate logo em seguida.
            let d_ret = Arc::clone(&d_cb);
            let gate_ret = Arc::clone(&gate_cb);
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(15));
                d_ret.set_window("org.kde.kate", kate_pid, Some("{kate-1}"), false);
                gate_ret.release();
            });
            Ok(VoicePreviewOutcome {
                choice: PreviewChoice::Paste,
                text: card.after.unwrap_or_default(),
            })
        }));
        let (out, _) = d.transcribe("corrija", soon());
        assert_eq!(out, "", "hook responde OK 0; prévia cola pelo ToolBox");
        assert_eq!(*pasted.lock().unwrap(), ["Editado no KWin."]);
        assert!(activity.notices().is_empty(), "{:?}", activity.notices());

        // 2. Com a prévia aberta, a pessoa troca para uma segunda janela do Kate (mesmo PID!) e clica Colar.
        let factory = CapturingFactory {
            seen: Arc::new(Mutex::new(Vec::new())),
            replies: Arc::new(Mutex::new(VecDeque::from([Ok("Não colar.".into())]))),
            on_call: None,
        };
        let d = Arc::new(Dictation::new(DictationConfig::default(), factory));
        let activity = Activity::default();
        let gate = Arc::new(FocusGate::new());
        d.set_activity(activity.clone());
        d.set_app_focus(Arc::clone(&gate));
        d.set_preview(true);
        d.set_preview_inline(true);
        d.set_window("org.kde.kate", kate_pid, Some("{kate-1}"), false);
        let port = FakePort::new(Some("org.kde.kate"), Some("texto original"), false);
        bind_fake_port(&d, port);
        let pasted2 = Arc::new(Mutex::new(Vec::new()));
        let pasted2_ref = Arc::clone(&pasted2);
        d.set_paster(Arc::new(move |text, _, _| {
            pasted2_ref.lock().unwrap().push(text.to_owned());
            Ok(None)
        }));
        let sel = d.prepare_voice_edit().expect("sel");
        d.started_with_selection(DictationMode::voice_edit(), Some(sel));
        d.stopped();

        let d_cb = Arc::clone(&d);
        let gate_cb = Arc::clone(&gate);
        d.set_previewer(Arc::new(move |card, _voice, _refine| {
            // Cartão abre -> retorna diretamente para Kate #2 (mesmo app_id e mesmo PID, outro window_id!).
            gate_cb.hold();
            d_cb.set_window("toolboxd", own_pid, Some("{preview}"), true);
            d_cb.set_window("org.kde.kate", kate_pid, Some("{kate-2}"), false);
            gate_cb.release();
            Ok(VoicePreviewOutcome {
                choice: PreviewChoice::Paste,
                text: card.after.unwrap_or_default(),
            })
        }));
        let (out, _) = d.transcribe("corrija", soon());
        assert_eq!(out, "");
        assert!(
            pasted2.lock().unwrap().is_empty(),
            "troca para Kate #2 durante a prévia deve recusar"
        );
        assert_eq!(activity.notices(), ["A janela mudou; nada foi substituído"]);
    }

    #[test]
    fn voice_card_window_target_delivers_transcript_without_pasting_and_discards_stale() {
        use crate::hook::{HookServer, Outcome, SOCKET_NAME, run_hook};
        let dir = std::env::temp_dir().join(format!(
            "toolboxd-voice-window-target-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("pasta");
        let sock = dir.join(SOCKET_NAME);

        let (d, _notices) = service(Some(Script::Reply("NÃO CHAMAR IA")));
        let toggles = Arc::new(Mutex::new(Vec::new()));
        let cancels = Arc::new(AtomicU64::new(0));
        let backend = RecordingBackend {
            toggles: Arc::clone(&toggles),
            cancels: Arc::clone(&cancels),
            ..RecordingBackend::default()
        };
        let (ev_tx, _ev_rx) = mpsc::channel();
        let w = crate::worker::Worker::spawn(backend, Arc::clone(&d), ev_tx).expect("worker");
        d.set_original_jobs(w.sender().expect("jobs"));

        let mut server = HookServer::bind(&sock).expect("bind");
        server.spawn(d.as_hook()).expect("spawn");

        // 1. Gravação com destino de janela (start + stop): hook responde OK 0 e entrega à janela.
        let voice = d.voice_card_port();
        let (tx, rx) = mpsc::channel();
        voice.start(Arc::new(move |ev| {
            let _ = tx.send(ev);
        }));
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)),
            Ok(VoiceCardEvent::Started(Ok(())))
        );
        voice.stop();
        // Aguarda o worker processar o stop.
        let t = Instant::now();
        while d.active_target().is_some() {
            assert!(t.elapsed() < Duration::from_secs(2));
            std::thread::sleep(Duration::from_millis(5));
        }
        let mut out = Vec::new();
        let outcome = run_hook(
            &b"deixe em topicos"[..],
            &mut out,
            Some(&sock),
            Duration::from_secs(5),
        );
        assert_eq!(outcome, Outcome::Daemon);
        assert!(out.is_empty(), "destino de janela nunca cola no app");
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)),
            Ok(VoiceCardEvent::Transcript("deixe em topicos".into()))
        );

        // 2. Fim pelo próprio Handy (sem stop): ainda entrega à janela e libera o Handy para o próximo start.
        let (tx2, rx2) = mpsc::channel();
        voice.start(Arc::new(move |ev| {
            let _ = tx2.send(ev);
        }));
        assert_eq!(
            rx2.recv_timeout(Duration::from_secs(2)),
            Ok(VoiceCardEvent::Started(Ok(())))
        );
        let mut out = Vec::new();
        let outcome = run_hook(
            &b"mais conciso"[..],
            &mut out,
            Some(&sock),
            Duration::from_secs(5),
        );
        assert_eq!(outcome, Outcome::Daemon);
        assert!(out.is_empty());
        assert_eq!(
            rx2.recv_timeout(Duration::from_secs(2)),
            Ok(VoiceCardEvent::Transcript("mais conciso".into()))
        );

        // 3. Cancelar durante a gravação chama handy.cancel() e descarta qualquer entrega.
        let (tx3, rx3) = mpsc::channel();
        voice.start(Arc::new(move |ev| {
            let _ = tx3.send(ev);
        }));
        assert_eq!(
            rx3.recv_timeout(Duration::from_secs(2)),
            Ok(VoiceCardEvent::Started(Ok(())))
        );
        voice.cancel();
        let t = Instant::now();
        while cancels.load(Ordering::Relaxed) == 0 {
            assert!(t.elapsed() < Duration::from_secs(2));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(w.finish(Instant::now() + Duration::from_secs(2)));
        drop(server);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn voice_card_preview_refines_over_current_preview_text_and_original_stays_pre_first_edit() {
        use crate::hook::{HookServer, Outcome, SOCKET_NAME, run_hook};
        use toolbox_linux::clip_window::PreviewChoice;

        let dir = std::env::temp_dir().join(format!(
            "toolboxd-voice-preview-refine-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("pasta");
        let sock = dir.join(SOCKET_NAME);

        let seen = Arc::new(Mutex::new(Vec::new()));
        let replies = Arc::new(Mutex::new(VecDeque::from([
            Ok("Prezado, envie hoje.".into()),
            Ok("- Prezado\n- Envie hoje".into()),
            Ok("- Envie hoje".into()),
        ])));
        let factory = CapturingFactory {
            seen: Arc::clone(&seen),
            replies,
            on_call: None,
        };
        let d = Arc::new(Dictation::new(DictationConfig::default(), factory));
        let activity = Activity::default();
        d.set_activity(activity.clone());
        d.set_preview(true);
        d.set_window("org.kde.kate", Some(7), Some("{kate-a}"), false);

        let (ev_tx, _ev_rx) = mpsc::channel();
        let w = crate::worker::Worker::spawn(RecordingBackend::default(), Arc::clone(&d), ev_tx)
            .expect("worker");
        d.set_original_jobs(w.sender().expect("jobs"));

        let pasted = Arc::new(Mutex::new(Vec::new()));
        let pasted_ref = Arc::clone(&pasted);
        let port = FakePort::new(Some("org.kde.kate"), Some("oi chefe manda hoje"), false);
        bind_fake_port(&d, port);
        d.set_paster(Arc::new(move |text, _, _| {
            pasted_ref.lock().unwrap().push(text.to_owned());
            Ok(Some(ClipboardStamp::from_snapshot(
                &toolbox_linux::selection::ClipSnapshot::text_only("clip anterior"),
                None,
            )))
        }));

        let (done_tx, done_rx) = mpsc::channel();
        let sock_for_preview = sock.clone();
        let d_for_preview = Arc::clone(&d);
        d.set_previewer(Arc::new(move |card, voice, refine| {
            assert_eq!(card.before, "oi chefe manda hoje");
            let mut current = card.after.expect("primeira edição");
            assert_eq!(current, "Prezado, envie hoje.");

            // Ajuste 1 por voz pelo socket real do hook (Handy já está livre!).
            for spoken in ["agora em topicos", "deixe mais curto"] {
                let (vtx, vrx) = mpsc::channel();
                voice.start(Arc::new(move |ev| {
                    let _ = vtx.send(ev);
                }));
                assert_eq!(
                    vrx.recv_timeout(Duration::from_secs(2)),
                    Ok(VoiceCardEvent::Started(Ok(())))
                );
                voice.stop();
                let t = Instant::now();
                while d_for_preview.active_target().is_some() {
                    assert!(t.elapsed() < Duration::from_secs(2));
                    std::thread::sleep(Duration::from_millis(5));
                }
                let mut hook_out = Vec::new();
                let outcome = run_hook(
                    spoken.as_bytes(),
                    &mut hook_out,
                    Some(&sock_for_preview),
                    Duration::from_secs(5),
                );
                assert_eq!(outcome, Outcome::Daemon);
                assert!(
                    hook_out.is_empty(),
                    "ajuste por voz nunca é colado pelo hook"
                );
                let VoiceCardEvent::Transcript(transcript) = vrx
                    .recv_timeout(Duration::from_secs(2))
                    .expect("transcrição")
                else {
                    panic!("esperava Transcript");
                };
                current = refine(&current, &transcript, &Arc::new(AtomicBool::new(false)))
                    .expect("refinamento");
            }

            let _ = done_tx.send(current.clone());
            Ok(VoicePreviewOutcome {
                choice: PreviewChoice::Paste,
                text: current,
            })
        }));

        let mut server = HookServer::bind(&sock).expect("bind");
        server.spawn(d.as_hook()).expect("spawn");

        let sel = d.prepare_voice_edit().expect("sel");
        d.started_with_selection(DictationMode::voice_edit(), Some(sel));
        d.stopped();

        // Hook 1: devolve OK 0 imediatamente (libera o Handy) e roda a prévia no AfterReply.
        let mut out = Vec::new();
        let outcome = run_hook(
            &b"deixe formal"[..],
            &mut out,
            Some(&sock),
            Duration::from_secs(5),
        );
        assert_eq!(outcome, Outcome::Daemon);
        assert!(out.is_empty(), "hook 1 devolve OK 0 para liberar o Handy");

        let final_text = done_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("prévia terminou");
        assert_eq!(final_text, "- Envie hoje");
        // Aguarda o paster concluir logo após a prévia retornar.
        let t = Instant::now();
        while pasted.lock().unwrap().is_empty() {
            assert!(t.elapsed() < Duration::from_secs(2));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(*pasted.lock().unwrap(), ["- Envie hoje"]);

        // Cada ajuste foi aplicado sobre o texto que estava na prévia naquele momento!
        let calls = seen.lock().unwrap().clone();
        assert_eq!(calls.len(), 3);
        assert_eq!(
            (calls[0].1.as_str(), calls[0].2.as_str()),
            ("deixe formal", "oi chefe manda hoje")
        );
        assert_eq!(
            (calls[1].1.as_str(), calls[1].2.as_str()),
            ("agora em topicos", "Prezado, envie hoje.")
        );
        assert_eq!(
            (calls[2].1.as_str(), calls[2].2.as_str()),
            ("deixe mais curto", "- Prezado\n- Envie hoje")
        );

        assert!(w.finish(Instant::now() + Duration::from_secs(2)));
        drop(server);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn voice_card_handy_unavailable_reports_standard_message() {
        let (d, _) = service(Some(Script::Reply("ok")));
        let backend = RecordingBackend {
            fail_toggle: true,
            ..RecordingBackend::default()
        };
        let (ev_tx, _ev_rx) = mpsc::channel();
        let w = crate::worker::Worker::spawn(backend, Arc::clone(&d), ev_tx).expect("worker");
        d.set_original_jobs(w.sender().expect("jobs"));

        let voice = d.voice_card_port();
        let (tx, rx) = mpsc::channel();
        voice.start(Arc::new(move |ev| {
            let _ = tx.send(ev);
        }));
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)),
            Ok(VoiceCardEvent::Started(Err(HANDY_UNAVAILABLE_MSG.into())))
        );
        assert!(w.finish(Instant::now() + Duration::from_secs(2)));
    }

    #[test]
    fn voice_card_preview_rejects_paste_when_session_pauses_and_resumes() {
        use toolbox_linux::clip_window::PreviewChoice;

        let (d, _) = service(Some(Script::Reply("texto editado")));
        let activity = Activity::default();
        d.set_activity(activity);
        d.set_preview(true);
        d.set_preview_inline(true);
        let epoch = Arc::new(AtomicU64::new(0));
        d.set_session_epoch(Arc::clone(&epoch));
        d.set_window("org.kde.kate", Some(4242), Some("{kate-a}"), false);

        let port = FakePort::new(Some("org.kde.kate"), Some("texto original"), false);
        bind_fake_port(&d, Arc::clone(&port));
        let pasted = Arc::new(Mutex::new(Vec::new()));
        let pasted_ref = Arc::clone(&pasted);
        d.set_paster(Arc::new(move |text, _, _| {
            pasted_ref.lock().unwrap().push(text.to_owned());
            Ok(Some(ClipboardStamp::from_snapshot(
                &toolbox_linux::selection::ClipSnapshot::text_only("clip anterior"),
                None,
            )))
        }));

        let epoch_cb = Arc::clone(&epoch);
        d.set_previewer(Arc::new(move |card, _voice, _refine| {
            // Sessão pausa (ímpar) e volta (par) com janela/foco intactos enquanto a prévia estava aberta.
            epoch_cb.fetch_add(1, Ordering::AcqRel);
            epoch_cb.fetch_add(1, Ordering::AcqRel);
            Ok(VoicePreviewOutcome {
                choice: PreviewChoice::Paste,
                text: card.after.expect("editado"),
            })
        }));

        let sel = d.prepare_voice_edit().expect("sel");
        d.started_with_selection(DictationMode::voice_edit(), Some(sel));
        d.stopped();
        let (out, _, after) =
            d.transcribe_for_hook("melhore", Instant::now() + Duration::from_secs(5));
        assert!(out.is_empty());
        after.expect("after")();

        assert!(
            pasted.lock().unwrap().is_empty(),
            "prévia aberta antes da pausa não pode colar depois que a época mudou"
        );
        assert!(
            d.original.lock().unwrap().is_none(),
            "não pode armar Colar o original com a época nova"
        );
    }

    #[test]
    fn voice_card_window_marker_outlives_the_reply_until_it_is_delivered() {
        let dir = std::env::temp_dir().join(format!("toolboxd-marker-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("pasta");
        let marker = dir.join("hook.sock.window");
        let (d, _) = service(None);
        d.set_window_marker(marker.clone());
        let target = WindowTarget {
            window_id: 9,
            generation: 1,
        };
        d.register_window_target(target, Arc::new(|_| {}));
        d.lock().queue.push_with_target(
            DictationMode::Plain,
            Instant::now(),
            None,
            DictationTarget::Window(target),
        );
        d.write_window_marker(true);
        d.stopped();
        let (out, _, after) =
            d.transcribe_for_hook("fala", Instant::now() + Duration::from_secs(5));
        assert!(out.is_empty());
        assert!(
            marker.exists(),
            "se a resposta falhar agora, o hook ainda precisa achar o marcador"
        );
        after.expect("after")();
        assert!(
            !marker.exists(),
            "sem sessões de janela o marcador cai depois da entrega"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn voice_card_missing_window_ids_never_count_as_the_same_window() {
        use toolbox_linux::clip_window::PreviewChoice;

        // 1. Seleção lida sem ID real da janela: na dúvida, não cola.
        let (d, _) = service(Some(Script::Reply("texto editado")));
        let activity = Activity::default();
        d.set_activity(activity.clone());
        d.set_preview(true);
        d.set_preview_inline(true);
        d.set_window("org.kde.kate", Some(4242), None, false);
        let port = FakePort::new(Some("org.kde.kate"), Some("texto original"), false);
        bind_fake_port(&d, Arc::clone(&port));
        d.set_previewer(Arc::new(move |card, _voice, _refine| {
            Ok(VoicePreviewOutcome {
                choice: PreviewChoice::Paste,
                text: card.after.expect("editado"),
            })
        }));
        let sel = d.prepare_voice_edit().expect("sel");
        d.started_with_selection(DictationMode::voice_edit(), Some(sel));
        d.stopped();
        let (out, _, after) =
            d.transcribe_for_hook("melhore", Instant::now() + Duration::from_secs(5));
        assert!(out.is_empty());
        after.expect("after")();
        assert!(
            !port.combos().iter().any(|c| c == "ctrl+v"),
            "sem ID da janela não pode enviar Ctrl+V: {:?}",
            port.combos()
        );
        assert_eq!(port.doc(), "texto original");

        // 2. O retorno da prévia sem ID nos dois lados é troca de janela, não a mesma.
        let (d, _) = service(None);
        d.set_preview(true);
        d.set_window("org.kde.kate", Some(1), None, false);
        let epoch = d.window_epoch.load(Ordering::Acquire);
        d.lock().preview_returns_left = 1;
        d.set_window("org.kde.kate", Some(1), None, true);
        d.set_window("org.kde.kate", Some(1), None, false);
        assert_ne!(
            d.window_epoch.load(Ordering::Acquire),
            epoch,
            "dois IDs ausentes não são a mesma janela"
        );
    }

    #[test]
    fn voice_card_nominal_flow_pastes_for_real_then_original_restores_the_document() {
        use toolbox_linux::clip_window::PreviewChoice;

        let (d, _) = service(Some(Script::Reply("Texto editado.")));
        let activity = Activity::default();
        d.set_activity(activity.clone());
        d.set_preview(true);
        d.set_preview_inline(true);
        let epoch = Arc::new(AtomicU64::new(0));
        d.set_session_epoch(Arc::clone(&epoch));
        d.set_window("org.kde.kate", Some(4242), Some("{kate-a}"), false);

        let port = FakePort::new(Some("org.kde.kate"), Some("texto original"), false);
        bind_fake_port(&d, Arc::clone(&port));
        let restore_port = Arc::clone(&port);
        let restored = Arc::new(AtomicBool::new(false));
        let restored_ref = Arc::clone(&restored);
        let backend = RecordingBackend {
            on_original: Some(Arc::new(move |original| {
                replace_dictation_original(
                    restore_port.as_ref(),
                    &original.text,
                    original.terminal,
                    &original.app_id,
                    &original.clipboard,
                )
                .expect("colar o original");
                restored_ref.store(true, Ordering::Release);
            })),
            ..RecordingBackend::default()
        };
        let (ev_tx, _ev_rx) = mpsc::channel();
        let w = crate::worker::Worker::spawn(backend, Arc::clone(&d), ev_tx).expect("worker");
        d.set_original_jobs(w.sender().expect("jobs"));
        d.set_previewer(Arc::new(move |card, _voice, _refine| {
            Ok(VoicePreviewOutcome {
                choice: PreviewChoice::Paste,
                text: card.after.expect("editado"),
            })
        }));

        let sel = d.prepare_voice_edit().expect("sel");
        d.started_with_selection(DictationMode::voice_edit(), Some(sel));
        d.stopped();
        let (out, _, after) =
            d.transcribe_for_hook("melhore", Instant::now() + Duration::from_secs(5));
        assert!(out.is_empty());
        after.expect("after")();

        // Colagem real (Ctrl+V pela porta): o documento agora tem o texto da prévia.
        assert_eq!(port.doc(), "Texto editado.");
        assert_eq!(
            port.clipboard.lock().unwrap().as_deref(),
            Some("clipboard anterior"),
            "clipboard do usuário devolvido"
        );

        // A pílula "Colar o original" aciona a reversão pelo trabalhador.
        let (label, click) = activity.take_offer().expect("pílula Colar o original");
        assert_eq!(label, "Colar o original");
        click(toolbox_linux::overlay::PillOutcome::Action);
        let t = Instant::now();
        while !restored.load(Ordering::Acquire) {
            assert!(t.elapsed() < Duration::from_secs(2), "reversão não rodou");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            port.doc(),
            "texto original",
            "o documento volta ao texto de antes da primeira edição"
        );
        assert!(w.finish(Instant::now() + Duration::from_secs(2)));
    }

    #[test]
    fn voice_card_preview_rejects_paste_when_focus_or_session_changes_during_snapshot_or_offer() {
        use toolbox_linux::clip_window::PreviewChoice;

        // 1. Troca para outra janela do mesmo PID durante o snapshot bloqueante do clipboard.
        let (d, _) = service(Some(Script::Reply("texto editado")));
        let activity = Activity::default();
        d.set_activity(activity.clone());
        d.set_preview(true);
        d.set_preview_inline(true);
        d.set_window("org.kde.kate", Some(9001), Some("{kate-a}"), false);

        let port = FakePort::new(Some("org.kde.kate"), Some("texto original"), false);
        bind_fake_port(&d, Arc::clone(&port));
        d.set_previewer(Arc::new(move |card, _voice, _refine| {
            Ok(VoicePreviewOutcome {
                choice: PreviewChoice::Paste,
                text: card.after.expect("editado"),
            })
        }));

        let sel = d.prepare_voice_edit().expect("sel");
        // Arma a troca de foco para a segunda janela do mesmo processo bem na hora do snapshot.
        let d_snap = Arc::clone(&d);
        *port.on_snapshot.lock().unwrap() = Some(Box::new(move || {
            d_snap.set_window("org.kde.kate", Some(9001), Some("{kate-b}"), false);
        }));
        d.started_with_selection(DictationMode::voice_edit(), Some(sel));
        d.stopped();
        let (out, _, after) =
            d.transcribe_for_hook("melhore", Instant::now() + Duration::from_secs(5));
        assert!(out.is_empty());
        after.expect("after")();

        assert!(
            !port.combos().iter().any(|c| c == "ctrl+v"),
            "troca durante o snapshot não pode enviar Ctrl+V: {:?}",
            port.combos()
        );
        assert_eq!(
            port.clipboard.lock().unwrap().as_deref(),
            Some("clipboard anterior"),
            "clipboard anterior preservado"
        );
        assert_eq!(activity.notices(), ["A janela mudou; nada foi substituído"]);

        // 2. Pausa da sessão durante a preparação da oferta (offer_clipboard) também aborta Ctrl+V e restaura o clipboard.
        let (d, _) = service(Some(Script::Reply("texto editado")));
        let activity = Activity::default();
        d.set_activity(activity.clone());
        d.set_preview(true);
        d.set_preview_inline(true);
        let epoch = Arc::new(AtomicU64::new(0));
        d.set_session_epoch(Arc::clone(&epoch));
        d.set_window("org.kde.kate", Some(9001), Some("{kate-a}"), false);

        let port = FakePort::new(Some("org.kde.kate"), Some("texto original"), false);
        bind_fake_port(&d, Arc::clone(&port));
        d.set_previewer(Arc::new(move |card, _voice, _refine| {
            Ok(VoicePreviewOutcome {
                choice: PreviewChoice::Paste,
                text: card.after.expect("editado"),
            })
        }));

        let sel = d.prepare_voice_edit().expect("sel");
        let epoch_offer = Arc::clone(&epoch);
        let offered = Arc::new(AtomicBool::new(false));
        let offered_cb = Arc::clone(&offered);
        *port.on_offer.lock().unwrap() = Some(Box::new(move || {
            if !offered_cb.swap(true, Ordering::AcqRel) {
                epoch_offer.fetch_add(1, Ordering::AcqRel);
            }
        }));
        d.started_with_selection(DictationMode::voice_edit(), Some(sel));
        d.stopped();
        let (out, _, after) =
            d.transcribe_for_hook("melhore", Instant::now() + Duration::from_secs(5));
        assert!(out.is_empty());
        after.expect("after")();

        assert!(
            !port.combos().iter().any(|c| c == "ctrl+v"),
            "pausa durante offer_clipboard não pode enviar Ctrl+V: {:?}",
            port.combos()
        );
        assert_eq!(
            port.clipboard.lock().unwrap().as_deref(),
            Some("clipboard anterior"),
            "clipboard anterior restaurado após abortar a colagem"
        );
        assert!(d.original.lock().unwrap().is_none());
    }

    #[test]
    fn voice_card_close_during_refine_cancels_the_provider_and_frees_dictation() {
        let (d, _) = service(Some(Script::Hang));
        let cancel = Arc::new(AtomicBool::new(false));
        let worker = {
            let (d, cancel) = (Arc::clone(&d), Arc::clone(&cancel));
            std::thread::spawn(move || {
                let started = Instant::now();
                let r = d.voice_card_refine(
                    "texto atual",
                    "deixe mais curto",
                    toolbox_core::dictation::DEFAULT_PROVIDER,
                    AppKind::Other,
                    &Activity::default(),
                    &cancel,
                );
                (r, started.elapsed())
            })
        };
        // Espera o provedor travado entrar e só então "fecha o cartão" (a janela sinaliza a flag).
        let t = Instant::now();
        while d.busy().is_none() {
            assert!(t.elapsed() < Duration::from_secs(2), "provedor não iniciou");
            std::thread::sleep(Duration::from_millis(2));
        }
        cancel.store(true, Ordering::Release);
        let (r, took) = worker.join().expect("thread");
        assert_eq!(r, Err("Cancelado".to_owned()));
        assert!(
            took < Duration::from_secs(2),
            "fechar tem que cancelar o provedor, não esperar o prazo: {took:?}"
        );
        assert!(d.busy().is_none(), "o ditado não pode ficar ocupado");
    }

    #[test]
    fn voice_card_stop_then_close_cancels_handy_and_discards_late_hook_over_socket() {
        use crate::hook::{HookServer, Outcome, SOCKET_NAME, run_hook};

        let dir = std::env::temp_dir().join(format!(
            "toolboxd-voice-stop-close-late-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("pasta");
        let sock = dir.join(SOCKET_NAME);

        let (d, _) = service(None);
        let cancels = Arc::new(AtomicU64::new(0));
        let backend = RecordingBackend {
            cancels: Arc::clone(&cancels),
            ..RecordingBackend::default()
        };
        let (ev_tx, _ev_rx) = mpsc::channel();
        let w = crate::worker::Worker::spawn(backend, Arc::clone(&d), ev_tx).expect("worker");
        d.set_original_jobs(w.sender().expect("jobs"));

        let mut server = HookServer::bind(&sock).expect("bind");
        server.spawn(d.as_hook()).expect("spawn");

        // 1. Primeiro clique (start), segundo clique (stop) -> Handy processando.
        let voice = d.voice_card_port();
        let (tx, rx) = mpsc::channel();
        voice.start(Arc::new(move |ev| {
            let _ = tx.send(ev);
        }));
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)),
            Ok(VoiceCardEvent::Started(Ok(())))
        );
        voice.stop();
        let t = Instant::now();
        while d.active_target().is_some() {
            assert!(t.elapsed() < Duration::from_secs(2));
            std::thread::sleep(Duration::from_millis(5));
        }

        // 2. Cartão fecha ANTES do hook chegar: deve cancelar o processamento pendente no Handy.
        voice.cancel();
        let t = Instant::now();
        while cancels.load(Ordering::Relaxed) == 0 {
            assert!(
                t.elapsed() < Duration::from_secs(1),
                "fechar depois do stop precisa cancelar o processamento no Handy"
            );
            std::thread::sleep(Duration::from_millis(5));
        }

        // 3. Hook tardio chega pelo socket: precisa responder vazio (nada colado!).
        let mut out = Vec::new();
        let outcome = run_hook(
            &b"deixe mais curto"[..],
            &mut out,
            Some(&sock),
            Duration::from_secs(5),
        );
        assert_eq!(outcome, Outcome::Daemon);
        assert!(
            out.is_empty(),
            "hook tardio após stop->fechar não pode colar a instrução falada: {:?}",
            String::from_utf8_lossy(&out)
        );
        assert!(rx.try_recv().is_err(), "cartão fechado não recebe nada");

        assert!(w.finish(Instant::now() + Duration::from_secs(2)));
        drop(server);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Teste ao vivo em circuito fechado, sem áudio e sem mouse: as peças reais do daemon (socket do
/// hook, `Dictation` com o cliente Ollama real, thread de trabalho) contra um servidor HTTP falso
/// em `127.0.0.1`, e o **binário** `toolboxd` chamado pelo link `hooks/transcription`, como o
/// Handy faz. Só o Handy é simulado (o toggle do CLI tem os testes dele em `toolbox-linux`).
///
/// Rodar (o binário precisa estar compilado):
/// `cargo build -p toolboxd && TOOLBOXD_BIN=$PWD/target/debug/toolboxd \
///  cargo test -p toolboxd live -- --ignored --test-threads=1 --nocapture`
#[cfg(test)]
mod live_tests {
    use super::*;
    use crate::hook::HookServer;
    use crate::worker::{Backend, Job, Worker};
    use std::io::{self, BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::sync::atomic::AtomicUsize;
    use toolbox_core::Action;
    use toolbox_core::dictation::ProviderKind;

    /// Handy simulado: só alterna a presunção de gravação.
    #[derive(Debug, Default)]
    struct FakeHandy(bool);

    impl Backend for FakeHandy {
        fn toggle(&mut self, _: DictationMode) -> io::Result<Option<HandyLog>> {
            self.0 = !self.0;
            Ok(None)
        }
        fn cancel(&mut self) -> io::Result<()> {
            self.0 = false;
            Ok(())
        }
        fn recording(&self) -> bool {
            self.0
        }
        fn run(&mut self, _: &Action) -> io::Result<()> {
            Ok(())
        }
    }

    /// Como o servidor falso responde.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Reply {
        Ok,
        Error500,
        /// Demora 3 s (para o cancelamento).
        Slow,
    }

    /// Servidor no lugar do Ollama: confere o pedido e responde como o `/api/chat`.
    struct FakeOllama {
        port: u16,
        hits: Arc<AtomicUsize>,
        reply: Arc<Mutex<Reply>>,
    }

    impl FakeOllama {
        fn start() -> FakeOllama {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
            let port = listener.local_addr().expect("porta").port();
            let hits = Arc::new(AtomicUsize::new(0));
            let reply = Arc::new(Mutex::new(Reply::Ok));
            let (h, r) = (Arc::clone(&hits), Arc::clone(&reply));
            std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let (h, r) = (Arc::clone(&h), Arc::clone(&r));
                    std::thread::spawn(move || serve(stream, &h, &r));
                }
            });
            FakeOllama { port, hits, reply }
        }

        fn set(&self, reply: Reply) {
            *self.reply.lock().unwrap() = reply;
        }

        fn hits(&self) -> usize {
            self.hits.load(Ordering::SeqCst)
        }
    }

    fn serve(stream: std::net::TcpStream, hits: &AtomicUsize, reply: &Mutex<Reply>) {
        let mut reader = BufReader::new(stream.try_clone().expect("clone"));
        let mut line = String::new();
        reader.read_line(&mut line).expect("linha");
        assert_eq!(line.trim_end(), "POST /api/chat HTTP/1.1");
        let mut len = 0;
        loop {
            line.clear();
            reader.read_line(&mut line).expect("cabeçalho");
            if line.trim_end().is_empty() {
                break;
            }
            if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                len = v.trim().parse().expect("tamanho");
            }
        }
        let mut body = vec![0; len];
        reader.read_exact(&mut body).expect("corpo");
        let body = String::from_utf8(body).expect("utf-8");
        for field in [
            "\"think\":false",
            "\"stream\":false",
            "\"model\":\"qwen3:4b\"",
        ] {
            assert!(body.contains(field), "{field}");
        }
        // O ditado vai só na mensagem do usuário, como JSON dentro da string.
        assert!(body.contains("{\\\"transcricao\\\":"));
        hits.fetch_add(1, Ordering::SeqCst);
        let mode = *reply.lock().unwrap();
        let (status, json) = match mode {
            Reply::Error500 => (
                "500 Internal Server Error",
                "{\"error\":\"falso\"}".to_owned(),
            ),
            Reply::Ok | Reply::Slow => {
                if mode == Reply::Slow {
                    std::thread::sleep(Duration::from_secs(3));
                }
                let content = "Reescrita pelo servidor falso.";
                (
                    "200 OK",
                    format!(
                        "{{\"model\":\"qwen3:4b\",\"message\":{{\"role\":\"assistant\",\
                         \"content\":\"{content}\"}},\"done\":true,\"done_reason\":\"stop\"}}"
                    ),
                )
            }
        };
        let mut out = stream;
        let _ = write!(
            out,
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
             Connection: close\r\n\r\n{json}",
            json.len()
        );
    }

    fn config(port: u16) -> DictationConfig {
        let mut c = DictationConfig::default();
        c.providers.insert(
            "local".into(),
            ProviderConfig {
                kind: ProviderKind::Ollama,
                base_url: format!("http://127.0.0.1:{port}"),
                model: "qwen3:4b".into(),
                secret: None,
                consent: None,
            },
        );
        // O provedor padrão é o ChatGPT: a fixture precisa selecionar o falso explicitamente.
        c.default_provider = "local".into();
        c
    }

    /// Pasta temporária 0700 que some no fim.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Scratch {
            let dir = std::env::temp_dir().join(format!("toolboxd-live-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("hooks")).expect("pasta");
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).expect("0700");
            Scratch(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// O que o Handy faz: executa o hook sem argumentos, texto no stdin, cola o stdout.
    fn handy_runs_hook(link: &Path, runtime: &Path, text: &str) -> (String, Duration) {
        let t = Instant::now();
        let mut child = Command::new(link)
            .env_clear()
            .env("XDG_RUNTIME_DIR", runtime)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("hook");
        child
            .stdin
            .take()
            .expect("stdin")
            .write_all(text.as_bytes())
            .expect("escrever");
        let out = child.wait_with_output().expect("saída");
        assert!(out.status.success(), "o hook sai sempre com 0");
        (String::from_utf8(out.stdout).expect("utf-8"), t.elapsed())
    }

    /// Um gesto completo (início + parada) pela thread de trabalho real.
    fn gesture(d: &Arc<Dictation>, id: &str) {
        let (tx, _rx) = mpsc::channel();
        let w = Worker::spawn(FakeHandy::default(), Arc::clone(d), tx).expect("worker");
        let m = DictationMode::parse(id).expect("modo");
        w.send(Job::StartDictation(m));
        w.send(Job::StopDictation(m));
        assert!(w.finish(Instant::now() + Duration::from_secs(2)));
    }

    #[test]
    #[ignore = "ao vivo: precisa de TOOLBOXD_BIN (binário compilado); sem áudio nem mouse"]
    fn hook_binary_with_fake_ollama() {
        let bin = PathBuf::from(std::env::var_os("TOOLBOXD_BIN").expect("TOOLBOXD_BIN"));
        let scratch = Scratch::new();
        let link = scratch.0.join("hooks").join("transcription");
        std::os::unix::fs::symlink(&bin, &link).expect("link do hook");

        let ollama = FakeOllama::start();
        let d = Arc::new(Dictation::new(config(ollama.port), RealProviders));
        let mut server =
            HookServer::bind(&scratch.0.join(crate::hook::SOCKET_NAME)).expect("socket");
        server.spawn(d.as_hook()).expect("servidor do hook");
        let ditado = "isso é um teste do ditado sem áudio com algumas palavras a mais";

        // 1. Atalho do próprio Handy (sem sessão): intacto, nada sai.
        let (out, ms) = handy_runs_hook(&link, &scratch.0, ditado);
        assert_eq!(out, ditado);
        eprintln!("sem sessão: intacto em {ms:?}");

        // 2. Modo normal: intacto e sem provedor.
        gesture(&d, "normal");
        let (out, ms) = handy_runs_hook(&link, &scratch.0, ditado);
        assert_eq!(out, ditado);
        assert_eq!(ollama.hits(), 0);
        eprintln!("normal: intacto em {ms:?}, 0 pedidos ao provedor");

        // 3. Modo corrigido: reescrito pelo provedor (cliente Ollama real).
        gesture(&d, "corrigido");
        let (out, ms) = handy_runs_hook(&link, &scratch.0, ditado);
        assert_eq!(out, "Reescrita pelo servidor falso.");
        assert_eq!(ollama.hits(), 1);
        eprintln!("corrigido: reescrito em {ms:?}");

        // 4. Normal num terminal: quebras de linha viram espaço.
        d.set_app("org.kde.konsole");
        gesture(&d, "normal");
        let (out, _) = handy_runs_hook(&link, &scratch.0, "git status\ngit diff");
        assert_eq!(out, "git status git diff");
        d.set_app("org.kde.kate");
        eprintln!("terminal: achatado");

        // 5. Provedor com erro 500: o original volta.
        ollama.set(Reply::Error500);
        gesture(&d, "corrigido");
        let (out, ms) = handy_runs_hook(&link, &scratch.0, ditado);
        assert_eq!(out, ditado);
        assert_eq!(ollama.hits(), 2);
        eprintln!("provedor 500: original em {ms:?}");

        // 6. Provedor fora do ar (porta fechada, como o Ollama não instalado): o original volta.
        let closed = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = closed.local_addr().expect("porta").port();
        drop(closed);
        d.set_config(&config(port));
        gesture(&d, "corrigido");
        let (out, ms) = handy_runs_hook(&link, &scratch.0, ditado);
        assert_eq!(out, ditado);
        assert!(d.lock().warned.contains("local"), "avisado uma vez");
        eprintln!("provedor fora do ar: original em {ms:?}");

        // 7. Cancelamento durante uma reescrita lenta: vazio (o Handy não cola nada), e um novo
        //    ditado é recusado enquanto ela roda.
        d.set_config(&config(ollama.port));
        ollama.set(Reply::Slow);
        gesture(&d, "corrigido");
        let hook = {
            let (link, runtime) = (link.clone(), scratch.0.clone());
            std::thread::spawn(move || handy_runs_hook(&link, &runtime, ditado))
        };
        let t = Instant::now();
        while d.busy().is_none() {
            assert!(
                t.elapsed() < Duration::from_secs(3),
                "a reescrita não começou"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let (tx, _rx) = mpsc::channel();
        let w = Worker::spawn(FakeHandy::default(), Arc::clone(&d), tx).expect("worker");
        w.send(Job::StartDictation(DictationMode::Plain));
        assert!(w.finish(Instant::now() + Duration::from_secs(2)));
        assert!(
            d.lock().queue.is_empty(),
            "ditado recusado: nenhuma sessão nova"
        );
        assert!(d.abort_rewrite());
        let (out, ms) = hook.join().expect("hook");
        assert_eq!(out, "");
        assert!(ms < Duration::from_secs(3), "{ms:?}");
        eprintln!("cancelado: vazio em {ms:?}");
    }

    #[test]
    #[ignore = "ao vivo isolado: precisa de TOOLBOXD_BIN; sem Handy real"]
    fn voice_card_hook_binary_window_target() {
        let bin = PathBuf::from(std::env::var_os("TOOLBOXD_BIN").expect("TOOLBOXD_BIN"));
        let scratch = Scratch::new();
        let link = scratch.0.join("hooks").join("transcription");
        std::os::unix::fs::symlink(&bin, &link).expect("link do hook");

        let ollama = FakeOllama::start();
        let d = Arc::new(Dictation::new(config(ollama.port), RealProviders));
        let (ev_tx, _ev_rx) = mpsc::channel();
        let w = Worker::spawn(FakeHandy::default(), Arc::clone(&d), ev_tx).expect("worker");
        d.set_original_jobs(w.sender().expect("jobs"));

        let mut server =
            HookServer::bind(&scratch.0.join(crate::hook::SOCKET_NAME)).expect("socket");
        server.spawn(d.as_hook()).expect("servidor do hook");

        // Destino de janela pelo binário real do hook: stdout vazio e texto entregue à janela.
        let voice = d.voice_card_port();
        let (tx, rx) = mpsc::channel();
        voice.start(Arc::new(move |ev| {
            let _ = tx.send(ev);
        }));
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)),
            Ok(VoiceCardEvent::Started(Ok(())))
        );
        voice.stop();
        let t = Instant::now();
        while d.active_target().is_some() {
            assert!(t.elapsed() < Duration::from_secs(2));
            std::thread::sleep(Duration::from_millis(5));
        }
        let (out, ms) = handy_runs_hook(&link, &scratch.0, "deixe mais curto");
        assert_eq!(
            out, "",
            "destino de janela nunca devolve texto para o Handy colar"
        );
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)),
            Ok(VoiceCardEvent::Transcript("deixe mais curto".into()))
        );
        assert_eq!(
            ollama.hits(),
            0,
            "entrega para janela não chama reescrita de ditado"
        );
        eprintln!("voice_card_hook_binary_window_target: entregue em {ms:?}");
        assert!(w.finish(Instant::now() + Duration::from_secs(2)));
    }
}
