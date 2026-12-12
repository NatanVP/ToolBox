//! IA no texto selecionado (Fase 3, Task 1): a ação `text_ai`.
//!
//! A thread de trabalho só dispara ([`TextTools::start`]); o pedido roda numa thread própria
//! (`toolbox-text-ai`), um por vez, para uma IA lenta não segurar o ditado nem as outras ações.
//! O fluxo é o de [`transform_selection`]: lê a seleção, reescreve com o motor do Smart
//! Dictation ([`text_mode`] + provedor + [`validate_output`], com as validações por op de
//! `toolbox_core::rewrite`) e cola no lugar, devolvendo o clipboard anterior.
//!
//! Em qualquer falha (sem seleção, provedor indisponível, prazo, resposta recusada pela
//! validação, janela trocada) NADA é substituído e a bandeja avisa. O provedor é o
//! `dictation.default_provider` (padrão: `chatgpt`). Precisa do monitor de clipboard do
//! histórico (`[clipboard] enabled = true`), que mantém viva a oferta do clipboard restaurado.
//!
//! Logs: só op, provedor, bytes, ms e resultado; nunca o texto selecionado, a resposta, o
//! clipboard nem o `app_id`.
//!
//! Fase 3, Task 2: a ação `transform` (ferramentas sem IA, `toolbox_core::transform`) usa a
//! mesma thread, a mesma trava de um pedido por vez e a mesma seleção
//! ([`TextTools::start_transform`]). Texto substitui a seleção; as ops sem entrada (UUID, senha,
//! hora atual) não leem a seleção e colam no cursor; a contagem só avisa; o QR code vai para o
//! clipboard como `image/png`. As datas usam o fuso local (`toolbox_linux::localtime`).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use toolbox_core::action::{PasteFormat, StudioOpen, TextAiOp};
use toolbox_core::dictation::{DictationConfig, ProviderKind};
use toolbox_core::rewrite::{
    AppKind, ProviderError, Refusal, RewriteRequest, canary, input_ok, text_mode,
    validate_output_detailed,
};
use toolbox_core::snippets::{self, Expansion, SnippetCtx};
use toolbox_core::transform::{
    self as tf, Options as TransformOptions, TransformOp, TransformOutput,
};
use toolbox_linux::clip_window::{PreviewCard, PreviewChoice, PromptCard};
use toolbox_linux::clipboard::SelectionContent;
use toolbox_linux::keyboard::KeySink;
use toolbox_linux::selection::{
    SelectionError, SelectionPort, SnapshotError, TransformError, Transformed, WaylandPort,
    read_selection, replace_selection, transform_selection,
};
use toolbox_linux::tray::Notice;

use crate::activity::{Activity, text_ai_label};
use crate::clip_service::ClipTransient;
use crate::dictation::{
    LOGIN_HINT, Notify, ProviderFactory, REWRITE_DEADLINE, entropy, failure_cause,
};
use crate::logic::app_kind;

/// Aviso quando falta o monitor de clipboard.
pub const NO_CLIPBOARD: &str =
    "Texto com IA precisa do histórico de clipboard ligado ([clipboard] enabled = true)";
/// O mesmo, para as ferramentas de texto sem IA.
pub const NO_CLIPBOARD_TRANSFORM: &str =
    "Ferramentas de texto precisam do histórico de clipboard ligado ([clipboard] enabled = true)";

/// O mesmo, para as frases prontas.
pub const NO_CLIPBOARD_SNIPPET: &str =
    "Frases prontas precisam do histórico de clipboard ligado ([clipboard] enabled = true)";
/// O mesmo, para o "Colar como…".
pub const NO_CLIPBOARD_PASTE_AS: &str =
    "Colar como… precisa do histórico de clipboard ligado ([clipboard] enabled = true)";
/// A frase pede `{clipboard}` e não há texto utilizável.
const SNIPPET_NO_CLIPBOARD_TEXT: &str =
    "A frase usa o clipboard, mas não há texto nele (vazio, grande demais ou senha)";

/// A ferramenta agiu, mas o clipboard que havia antes se perdeu.
const CLIPBOARD_LOST: &str = "O clipboard anterior não pôde ser restaurado";

/// "Pedir à IA" sem seleção nem texto no clipboard.
pub const ASK_NO_TEXT: &str = "Selecione ou copie um texto primeiro";
/// "Pedir à IA" deu certo.
pub const ASK_COPIED: &str = "Resultado copiado";
/// Quantos pedidos o cartão lembra (só em memória).
const ASK_HISTORY: usize = 5;

/// Mostra o cartão do pedido e bloqueia até o Enter (`Some`) ou o Esc (`None`).
pub type Asker = Arc<dyn Fn(PromptCard) -> std::io::Result<Option<String>> + Send + Sync>;

/// Teclado virtual compartilhado com a thread de trabalho.
pub type SharedKeySink = Arc<dyn KeySink + Sync>;

/// Por que a IA não entregou texto (nada é substituído).
#[derive(Debug, Clone, PartialEq, Eq)]
enum AiFailure {
    /// Acima de `rewrite::MAX_INPUT_BYTES`.
    TooLarge,
    NoProvider(String),
    /// O provedor nem foi montado (login, chave): o motivo curto, sem segredo.
    Unavailable(String),
    Provider(ProviderError, bool),
    Rejected(Refusal),
}

impl AiFailure {
    fn message(&self) -> String {
        match self {
            AiFailure::TooLarge => {
                "Seleção grande demais para a IA (máx. 8 KiB); nada foi substituído".into()
            }
            AiFailure::NoProvider(p) => {
                format!("Provedor de IA `{p}` não existe; nada foi substituído")
            }
            AiFailure::Unavailable(why) => {
                format!("IA indisponível ({why}); nada foi substituído")
            }
            AiFailure::Provider(e, chatgpt) => format!(
                "IA falhou ({}); nada foi substituído",
                failure_cause(e, *chatgpt)
            ),
            AiFailure::Rejected(r) => format!(
                "Resposta da IA descartada ({}); nada foi substituído",
                r.reason()
            ),
        }
    }

    /// Causa curta para a pílula, depois de "Não deu para <verbo>: ". Nunca conteúdo.
    fn pill_cause(&self) -> &'static str {
        match self {
            AiFailure::TooLarge => "seleção grande demais",
            AiFailure::NoProvider(_) => "provedor de IA não existe",
            AiFailure::Unavailable(_) => "IA indisponível",
            AiFailure::Provider(ProviderError::Timeout, _) => "a IA demorou demais",
            AiFailure::Provider(..) => "a IA falhou",
            AiFailure::Rejected(r) => r.reason(),
        }
    }

    /// Campo `resultado` do log.
    fn log_value(&self) -> &'static str {
        match self {
            AiFailure::TooLarge => "grande_demais",
            AiFailure::NoProvider(_) => "provedor_inexistente",
            AiFailure::Unavailable(_) => "provedor_indisponivel",
            AiFailure::Provider(ProviderError::Timeout, _) => "timeout",
            AiFailure::Provider(..) => "erro",
            AiFailure::Rejected(r) => r.kind.log_value(),
        }
    }
}

/// Verbo da op na frase de falha da pílula ("Não deu para <verbo>: ...").
fn op_verb(op: TextAiOp) -> &'static str {
    match op {
        TextAiOp::Corrigir => "corrigir",
        TextAiOp::Traduzir | TextAiOp::TraduzirEn | TextAiOp::TraduzirPt => "traduzir",
        TextAiOp::Resumir => "resumir",
        TextAiOp::Formal => "deixar formal",
        TextAiOp::Informal => "deixar informal",
        TextAiOp::MaisCurto => "encurtar",
        TextAiOp::Custom => "reescrever",
    }
}

/// Frase curta da pílula para uma falha da seleção (nunca conteúdo).
fn selection_pill_text(op: TextAiOp, e: &SelectionError) -> String {
    let cause = match e {
        SelectionError::NoSelection => "nenhum texto selecionado",
        SelectionError::TooLarge => "seleção grande demais",
        SelectionError::EmptyResult => "o resultado ficou vazio",
        SelectionError::ClipboardNotSaved(SnapshotError::Secret) => "o clipboard tem uma senha",
        SelectionError::ClipboardNotSaved(_) => "o clipboard não pôde ser guardado",
        SelectionError::ClipboardChanged => "o clipboard mudou",
        SelectionError::FocusChanged => "a janela mudou",
        SelectionError::Io(_) => "falha ao ler ou colar",
        SelectionError::RestoreFailed(_) => {
            return "Texto trocado, mas o clipboard anterior não voltou".into();
        }
    };
    format!("Não deu para {}: {cause}", op_verb(op))
}

/// Configuração e janela ativa, atualizadas pelo laço principal.
struct State {
    config: DictationConfig,
    /// `app_id` da janela ativa (KWin); nunca o título.
    app_id: String,
}

struct Shared {
    state: Mutex<State>,
    /// Um pedido por vez.
    busy: AtomicBool,
    providers: Box<dyn ProviderFactory>,
    notify: Arc<Mutex<Option<Box<dyn Notify>>>>,
    /// Pílula e ícone de "processando" enquanto a IA trabalha.
    activity: Mutex<Activity>,
    clip: Option<ClipTransient>,
    keys: SharedKeySink,
    app_focus: Arc<toolbox_linux::focus::FocusGate>,
    next_id: AtomicU64,
    /// `[text_ai] preview`.
    preview: AtomicBool,
    /// Quem mostra o cartão de prévia (injetável nos testes: nenhuma janela real).
    previewer: Mutex<Previewer>,
    /// Cartão do "Pedir à IA" (injetável como o `previewer`).
    asker: Mutex<Asker>,
    /// Últimos pedidos, do mais antigo ao mais recente. Nunca vão a disco nem a log.
    prompts: Mutex<Vec<String>>,
    /// Tema de quem vem pedir ([`TextTools::set_theme`]).
    theme: Mutex<toolbox_core::theme::Theme>,
    /// Tema do pedido em andamento: o de [`Shared::theme`] quando ele começou. Os cartões da
    /// prévia e do "Pedir à IA" abrem nele, mesmo que outro gesto troque o tema antes.
    request_theme: Arc<Mutex<toolbox_core::theme::Theme>>,
    /// Quem abre a janela do Estúdio (injetável nos testes: nenhum processo real).
    studio: Mutex<StudioLauncher>,
}

/// Mostra o cartão e bloqueia até a escolha.
pub type Previewer = Arc<dyn Fn(PreviewCard) -> std::io::Result<PreviewChoice> + Send + Sync>;

/// Por que o resultado da IA não substituiu a seleção.
enum Stop {
    Failed(AiFailure),
    /// Prévia: Esc ou "Cancelar".
    Cancelled,
    /// Prévia: o resultado foi só para o clipboard.
    Copied,
    /// Prévia: o cartão não abriu, ou o clipboard recusou a cópia.
    Card,
}

/// Abre o `toolbox-studio` com estes argumentos e, se houver, o texto no stdin. `Ok` diz só
/// que o processo nasceu: se ele morrer logo em seguida, o último argumento é chamado.
pub type StudioLauncher =
    Arc<dyn Fn(Vec<String>, Option<String>, StudioFailure) -> std::io::Result<()> + Send + Sync>;

/// Aviso de que o Estúdio não chegou a abrir.
pub type StudioFailure = Box<dyn FnOnce() + Send>;

/// Saída com erro antes disto conta como "não abriu"; depois, a janela já esteve em uso.
const STUDIO_STARTUP: Duration = Duration::from_secs(10);

/// Serviço da ação `text_ai`. Clonável (um `Arc`): a thread de trabalho dispara, o laço
/// principal atualiza configuração, janela ativa e bandeja.
#[derive(Clone)]
pub struct TextTools(Arc<Shared>);

impl std::fmt::Debug for TextTools {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextTools").finish_non_exhaustive()
    }
}

impl TextTools {
    pub fn new(
        config: DictationConfig,
        providers: impl ProviderFactory,
        clip: Option<ClipTransient>,
        keys: SharedKeySink,
        app_focus: Arc<toolbox_linux::focus::FocusGate>,
    ) -> Self {
        let request_theme = Arc::new(Mutex::new(toolbox_core::theme::Theme::toolbox()));
        let window_theme = Arc::clone(&request_theme);
        let previewer: Previewer = Arc::new(move |card| {
            let theme = window_theme
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone();
            // Enquanto o cartão estiver aberto o controle vira mouse (cai em qualquer desfecho).
            let _hold = crate::pad_mouse_hold::hold(crate::pad_mouse_hold::PadTool::Card);
            toolbox_linux::clip_window::show_preview(card, &theme)
        });
        let ask_theme = Arc::clone(&request_theme);
        let asker: Asker = Arc::new(move |card| {
            let theme = ask_theme
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone();
            let _hold = crate::pad_mouse_hold::hold(crate::pad_mouse_hold::PadTool::Card);
            toolbox_linux::clip_window::show_prompt(card, &theme)
        });
        TextTools(Arc::new(Shared {
            asker: Mutex::new(asker),
            prompts: Mutex::new(Vec::new()),
            preview: AtomicBool::new(false),
            previewer: Mutex::new(previewer),
            theme: Mutex::new(toolbox_core::theme::Theme::toolbox()),
            request_theme,
            state: Mutex::new(State {
                config,
                app_id: String::new(),
            }),
            busy: AtomicBool::new(false),
            providers: Box::new(providers),
            notify: Arc::new(Mutex::new(None)),
            activity: Mutex::new(Activity::default()),
            clip,
            keys,
            app_focus,
            next_id: AtomicU64::new(1),
            studio: Mutex::new(Arc::new(launch_studio)),
        }))
    }

    /// Troca quem abre a janela do Estúdio (testes).
    #[cfg(test)]
    pub fn set_studio_launcher(&self, launcher: StudioLauncher) {
        *self
            .0
            .studio
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = launcher;
    }

    /// Liga os avisos à bandeja (ela nasce depois).
    pub fn set_notifier(&self, notify: impl Notify) {
        *self
            .0
            .notify
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Box::new(notify));
    }

    /// Liga a pílula e o ícone de "processando" (overlay e bandeja nascem depois).
    pub fn set_activity(&self, activity: Activity) {
        *self
            .0
            .activity
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = activity;
    }

    /// `[dictation]` mudou (provedores, `terminal_apps`).
    pub fn set_config(&self, config: &DictationConfig) {
        let mut st = self.0.lock();
        if st.config != *config {
            st.config = config.clone();
        }
    }

    /// Janela ativa mudou (só o `app_id`).
    /// Liga a prévia antes de substituir (`[text_ai] preview`).
    pub fn set_preview(&self, on: bool) {
        self.0.preview.store(on, Ordering::Release);
    }

    #[cfg(test)]
    pub fn set_previewer(&self, previewer: Previewer) {
        *self
            .0
            .previewer
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = previewer;
    }

    #[cfg(test)]
    pub fn set_asker(&self, asker: Asker) {
        *self
            .0
            .asker
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = asker;
    }

    /// Tema dos cartões dos próximos pedidos: o de quem vem pedir, como o da janela do
    /// clipboard ([`crate::window_theme`]). O pedido em andamento fica com o dele.
    pub fn set_theme(&self, theme: &toolbox_core::theme::Theme) {
        *self
            .0
            .theme
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = theme.clone();
    }

    /// Tema em que os cartões do próximo pedido abrem.
    pub fn theme(&self) -> toolbox_core::theme::Theme {
        self.0
            .theme
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Tema dos cartões do pedido em andamento (ou do último).
    #[cfg(test)]
    fn request_theme(&self) -> toolbox_core::theme::Theme {
        self.0
            .request_theme
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub fn set_app(&self, app_id: &str) {
        let mut st = self.0.lock();
        if st.app_id != app_id {
            app_id.clone_into(&mut st.app_id);
        }
    }

    /// Dispara `op` sobre a seleção atual numa thread própria e volta logo. Com outro pedido em
    /// andamento, só avisa. `Err` = sem thread.
    pub fn start(&self, op: TextAiOp, instruction: Option<&str>) -> std::io::Result<()> {
        let instruction = instruction.map(str::to_owned);
        self.spawn(op.id(), move |shared| {
            shared.run(op, instruction.as_deref())
        })
    }

    /// "Pedir à IA" na mesma thread e trava. Com `repeat`, usa o último pedido sem perguntar.
    pub fn start_ask_ai(&self, repeat: bool) -> std::io::Result<()> {
        self.spawn("ask_ai", move |shared| {
            shared.with_port("ask_ai", NO_CLIPBOARD, |port| {
                shared.process_ask(port, repeat)
            })
        })
    }

    /// Fase 3, Task 2: dispara a ação `transform` (`length` só em `password`) na mesma thread e
    /// com a mesma trava da IA: duas ferramentas nunca disputam o clipboard.
    pub fn start_transform(&self, op: TransformOp, length: Option<u32>) -> std::io::Result<()> {
        self.spawn(op.as_str(), move |shared| shared.run_transform(op, length))
    }

    /// Frases prontas: expande e cola no cursor, pelo mesmo caminho (clipboard restaurado).
    pub fn start_snippet(&self, text: String, answers: Vec<String>) -> std::io::Result<()> {
        self.spawn("snippet", move |shared| {
            shared.with_port("snippet", NO_CLIPBOARD_SNIPPET, |port| {
                shared.process_snippet(port, &text, answers)
            })
        })
    }

    /// Estúdio: lê a seleção na mesma thread das ferramentas de texto (sem colar nada de volta)
    /// e abre a janela com o texto no stdin.
    pub fn start_studio(&self, open: StudioOpen, tool: Option<String>) -> std::io::Result<()> {
        self.spawn("studio", move |shared| {
            shared.run_studio(&open, tool.as_deref())
        })
    }

    /// Leva 2, Task 3: "Colar como…" na mesma thread e trava das ferramentas de texto.
    pub fn start_paste_as(&self, format: PasteFormat) -> std::io::Result<()> {
        self.spawn(format.id(), move |shared| {
            shared.with_port(format.id(), NO_CLIPBOARD_PASTE_AS, |port| {
                shared.process_paste_as(port, format)
            })
        })
    }

    /// Roda `job` na thread `toolbox-text-ai`, um por vez. Com outro em andamento, só avisa.
    fn spawn(
        &self,
        op: &'static str,
        job: impl FnOnce(&Shared) + Send + 'static,
    ) -> std::io::Result<()> {
        if self.0.busy.swap(true, Ordering::AcqRel) {
            tracing::info!(op, "ferramenta de texto recusada: outra em andamento");
            self.0.notice(Some(Notice {
                text: "Já há um texto sendo processado".into(),
                attention: true,
            }));
            return Ok(());
        }
        // Um pedido por vez (o `busy` acima): a atividade dele fica com o tema do trabalho que a
        // fila está começando agora, até o aviso de conclusão, mesmo que outro gesto venha antes.
        // Os cartões dele também.
        {
            let theme = self.theme();
            *self
                .0
                .request_theme
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = theme;
        }
        {
            let mut activity = self
                .0
                .activity
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *activity = activity.pinned();
        }
        let shared = Arc::clone(&self.0);
        let spawned = std::thread::Builder::new()
            .name("toolbox-text-ai".into())
            .spawn(move || {
                // Solta o `busy` também num pânico (panic = "unwind"): sem isto, um pânico
                // deixaria as ferramentas de texto recusadas até reiniciar o daemon.
                let _busy = BusyGuard(&shared.busy);
                job(&shared);
            });
        if let Err(e) = spawned {
            self.0.busy.store(false, Ordering::Release);
            return Err(e);
        }
        Ok(())
    }
}

/// Marca o fim do pedido ao sair de escopo, inclusive por pânico.
struct BusyGuard<'a>(&'a AtomicBool);

impl Drop for BusyGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        // Só configuração e app_id: um pânico com o lock na mão não deixa nada inválido.
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn notice(&self, notice: Option<Notice>) {
        send_notice(&self.notify, notice);
    }

    fn app_id(&self) -> Option<String> {
        let st = self.lock();
        (!st.app_id.is_empty()).then(|| st.app_id.clone())
    }

    /// O pedido inteiro, na thread `toolbox-text-ai`.
    fn run(&self, op: TextAiOp, instruction: Option<&str>) {
        self.with_port(op.id(), NO_CLIPBOARD, |port| {
            self.process(port, op, instruction)
        });
    }

    /// Fase 3, Task 2: a ação `transform`, na thread `toolbox-text-ai`.
    fn run_transform(&self, op: TransformOp, length: Option<u32>) {
        let opts = TransformOptions {
            length,
            utc_offset: toolbox_linux::localtime::utc_offset,
            ..TransformOptions::system()
        };
        self.with_port(op.as_str(), NO_CLIPBOARD_TRANSFORM, |port| {
            self.process_transform(port, op, &opts)
        });
    }

    /// A ação `studio`, na thread `toolbox-text-ai`. Sem o monitor de clipboard, abre vazio.
    fn run_studio(&self, open: &StudioOpen, tool: Option<&str>) {
        let monitor = self.clip.as_ref().and_then(|c| c.monitor().map(|m| (c, m)));
        match monitor {
            Some((clip, monitor)) => {
                let transient = |texts: &[&str]| clip.expect_any(texts);
                let active = || self.app_id();
                let port = WaylandPort::new(&monitor, &*self.keys, &transient, &active)
                    .with_app_focus(&self.app_focus);
                self.process_studio(&port, open, tool);
                self.warn_clipboard_lost(port.take_clipboard_lost());
            }
            None => self.open_studio(open, tool, None, "sem_clipboard"),
        }
    }

    /// Lê a seleção e abre a janela. Seleção vazia, grande demais ou ilegível: abre sem texto
    /// (a janela avisa), nunca trava nem registra o conteúdo.
    fn process_studio<P: SelectionPort + ?Sized>(
        &self,
        port: &P,
        open: &StudioOpen,
        tool: Option<&str>,
    ) {
        // O app ainda pode ser o radial. Espere antes de decidir se Ctrl+C é seguro.
        if !port.wait_focus() {
            return self.open_studio(open, tool, None, "janela_mudou");
        }
        let terminal = {
            let st = self.lock();
            app_kind(&st.config, &st.app_id) == AppKind::Terminal
        };
        match read_selection(port, terminal) {
            Ok(selected) => self.open_studio(open, tool, Some(selected.text), "ok"),
            Err(SelectionError::TooLarge) => {
                self.notice(Some(Notice {
                    text: "Seleção grande demais para o Estúdio (máximo de 1 MiB)".into(),
                    attention: true,
                }));
                self.open_studio(open, tool, None, "grande_demais");
            }
            Err(e) => self.open_studio(open, tool, None, selection_log_value(&e)),
        }
    }

    fn open_studio(
        &self,
        open: &StudioOpen,
        tool: Option<&str>,
        text: Option<String>,
        resultado: &str,
    ) {
        let mut args = Vec::new();
        if text.is_some() {
            args.push("--stdin".to_owned());
        }
        args.push("--open".to_owned());
        args.push(open.to_arg());
        if let Some(tool) = tool {
            args.push("--tool".to_owned());
            args.push(tool.to_owned());
        }
        let bytes = text.as_ref().map_or(0, String::len);
        let launcher = self
            .studio
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let notify = Arc::clone(&self.notify);
        let failed: StudioFailure = Box::new(move || send_notice(&notify, Some(studio_missing())));
        match launcher(args, text, failed) {
            Ok(()) => tracing::info!(op = "studio", bytes_in = bytes, resultado, "Estúdio aberto"),
            Err(e) => {
                tracing::warn!(op = "studio", erro = ?e.kind(), "Estúdio não abriu");
                self.notice(Some(studio_missing()));
            }
        }
    }

    /// Lê o que a frase pede, expande e cola. Campo pedido e ausente: nada é colado. Nunca
    /// registra a frase, os campos nem o resultado.
    fn process_snippet<P: SelectionPort + ?Sized>(
        &self,
        port: &P,
        text: &str,
        answers: Vec<String>,
    ) {
        let terminal = {
            let st = self.lock();
            app_kind(&st.config, &st.app_id) == AppKind::Terminal
        };
        let needs = snippets::needs(text);
        let result = (|| {
            // O clipboard primeiro: a leitura da seleção pode usar um Ctrl+C.
            let clipboard = match needs.clipboard {
                true => match port.clipboard_text() {
                    Ok(Some(text)) => Some(text),
                    _ => return Err((SNIPPET_NO_CLIPBOARD_TEXT, "sem_clipboard_texto")),
                },
                false => None,
            };
            let selection = match needs.selection {
                true => Some(
                    read_selection(port, terminal)
                        .map_err(|e| (e.user_message(), selection_log_value(&e)))?
                        .text,
                ),
                false => None,
            };
            let unix = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs() as i64);
            let ctx = SnippetCtx {
                unix,
                utc_offset: toolbox_linux::localtime::utc_offset(unix),
                clipboard,
                selection,
                answers,
            };
            let Expansion::Ready(out) = snippets::expand(text, &ctx) else {
                return Err(("Faltou responder um campo da frase", "sem_resposta"));
            };
            replace_selection(port, &out, terminal)
                .map(|()| out.len())
                .map_err(|e| (e.user_message(), selection_log_value(&e)))
        })();
        match result {
            Ok(bytes_out) => tracing::info!(bytes_out, resultado = "ok", "frase pronta"),
            Err((message, resultado)) => {
                tracing::info!(resultado, "frase pronta não colada");
                self.activity
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .fail(message.to_owned());
                self.notice(Some(Notice {
                    text: message.to_owned(),
                    attention: true,
                }));
            }
        }
    }

    /// Leva 2, Task 3: lê o clipboard, converte para `format` e cola restaurando o anterior.
    /// Clipboard vazio, imagem, segredo ou conversão recusada: aviso curto e nada é colado.
    /// Nunca registra o conteúdo do clipboard nem o resultado.
    fn process_paste_as<P: SelectionPort + ?Sized>(&self, port: &P, format: PasteFormat) {
        let started = Instant::now();
        let terminal = {
            let st = self.lock();
            app_kind(&st.config, &st.app_id) == AppKind::Terminal
        };
        let label = format.label();
        let mut bytes_in = 0usize;
        let mut bytes_out = 0usize;
        let result: Result<(), (&'static str, &'static str)> = (|| {
            let text = match port.clipboard_text() {
                Ok(Some(text)) if !text.trim().is_empty() => text,
                Ok(_) => {
                    return Err((
                        toolbox_core::paste_as::PasteAsError::Empty.user_message(),
                        "sem_clipboard_texto",
                    ));
                }
                Err(_) => {
                    return Err(("Falha ao ler a área de transferência", "erro_leitura"));
                }
            };
            bytes_in = text.len();
            let converted = toolbox_core::paste_as::convert(format, &text)
                .map_err(|e| (e.user_message(), e.log_value()))?;
            bytes_out = converted.len();
            replace_selection(port, &converted, terminal)
                .map_err(|e| (e.user_message(), selection_log_value(&e)))
        })();
        match result {
            Ok(()) => {
                tracing::info!(
                    op = format.id(),
                    bytes_in,
                    bytes_out,
                    ms = started.elapsed().as_millis() as u64,
                    resultado = "ok",
                    "colar como"
                );
                self.notice(Some(Notice {
                    text: format!("Colar como ({label}): colado"),
                    attention: false,
                }));
            }
            Err((message, resultado)) => {
                tracing::info!(
                    op = format.id(),
                    bytes_in,
                    bytes_out = 0usize,
                    ms = started.elapsed().as_millis() as u64,
                    resultado,
                    "colar como recusado ou falhou"
                );
                self.activity
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .fail(message.to_owned());
                self.notice(Some(Notice {
                    text: message.to_owned(),
                    attention: true,
                }));
            }
        }
    }

    /// Monta a [`WaylandPort`] real e chama `f`; sem o monitor de clipboard, só avisa.
    fn with_port(&self, op: &'static str, no_clipboard: &str, f: impl FnOnce(&WaylandPort<'_>)) {
        let monitor = self.clip.as_ref().and_then(|c| c.monitor().map(|m| (c, m)));
        let Some((clip, monitor)) = monitor else {
            tracing::warn!(
                op,
                resultado = "sem_clipboard",
                "ferramenta de texto indisponível"
            );
            return self.notice(Some(Notice {
                text: no_clipboard.into(),
                attention: true,
            }));
        };
        let transient = |texts: &[&str]| clip.expect_any(texts);
        let active = || self.app_id();
        let port = WaylandPort::new(&monitor, &*self.keys, &transient, &active)
            .with_app_focus(&self.app_focus);
        if !port.wait_focus() {
            tracing::warn!(
                op,
                resultado = "janela_mudou",
                "ferramenta de texto indisponível"
            );
            return self.notice(Some(Notice {
                text: SelectionError::FocusChanged.user_message().to_owned(),
                attention: true,
            }));
        }
        f(&port);
        self.warn_clipboard_lost(port.take_clipboard_lost());
    }

    /// Depois do resultado da ferramenta: o clipboard anterior não pôde ser guardado.
    fn warn_clipboard_lost(&self, lost: bool) {
        if !lost {
            return;
        }
        self.activity
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .fail(CLIPBOARD_LOST.to_owned());
        self.notice(Some(Notice {
            text: CLIPBOARD_LOST.into(),
            attention: true,
        }));
    }

    /// Lê, reescreve e cola por `port`, com os avisos e o log do resultado.
    fn process<P: SelectionPort + ?Sized>(
        &self,
        port: &P,
        op: TextAiOp,
        instruction: Option<&str>,
    ) {
        let started = Instant::now();
        let (config, app) = {
            let st = self.lock();
            (st.config.clone(), app_kind(&st.config, &st.app_id))
        };
        let provider = config.default_provider.clone();
        let mut bytes_in = 0;
        let mut bytes_out = 0;
        let preview = self.preview.load(Ordering::Acquire);
        let result = transform_selection(port, app == AppKind::Terminal, |text| {
            bytes_in = text.len();
            let rewrite = |op: TextAiOp, instruction: Option<&str>| {
                self.rewrite(op, instruction, text, &provider, &config, app)
            };
            let out = if preview {
                self.confirm(port, text, op, instruction, rewrite)
            } else {
                rewrite(op, instruction).map_err(Stop::Failed)
            };
            bytes_out = out.as_ref().map_or(0, String::len);
            out
        });
        let (notice, resultado, pill) = match &result {
            Ok(Transformed::Replaced) => (format!("{}: texto substituído", op.label()), "ok", None),
            Ok(Transformed::Unchanged) => (format!("{}: nada a mudar", op.label()), "igual", None),
            Err(TransformError::Selection(e)) => (
                e.user_message().to_owned(),
                selection_log_value(e),
                Some(selection_pill_text(op, e)),
            ),
            Err(TransformError::Transform(Stop::Cancelled)) => (
                format!("{}: cancelado; nada foi substituído", op.label()),
                "cancelado",
                None,
            ),
            Err(TransformError::Transform(Stop::Copied)) => (
                format!("{}: resultado copiado", op.label()),
                "copiado",
                None,
            ),
            Err(TransformError::Transform(Stop::Card)) => (
                "Prévia indisponível; nada foi substituído".to_owned(),
                "sem_previa",
                Some(format!("Não deu para {}: prévia indisponível", op_verb(op))),
            ),
            Err(TransformError::Transform(Stop::Failed(f))) => (
                f.message(),
                f.log_value(),
                Some(format!("Não deu para {}: {}", op_verb(op), f.pill_cause())),
            ),
        };
        // Nome da checagem que recusou (fixo; nunca o texto nem a resposta).
        let checagem = match &result {
            Err(TransformError::Transform(Stop::Failed(AiFailure::Rejected(r)))) => r.check,
            _ => "",
        };
        tracing::info!(
            op = op.id(),
            // A IA de texto só age sobre a seleção; vazio = nada foi lido.
            origem = if bytes_in > 0 { "selecao" } else { "" },
            provedor = %provider,
            bytes_in,
            bytes_out,
            ms = started.elapsed().as_millis() as u64,
            resultado,
            checagem,
            "texto com IA"
        );
        // Sucesso: a pílula só some (a guarda já caiu). Falha: aviso curto no lugar dela.
        if let Some(text) = pill {
            self.activity
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .fail(text);
        }
        self.notice(Some(Notice {
            text: notice,
            // Cancelar e copiar são escolhas do usuário, não falhas.
            attention: !matches!(
                result,
                Ok(_) | Err(TransformError::Transform(Stop::Cancelled | Stop::Copied))
            ),
        }));
    }

    /// Pega o texto (seleção, ou o clipboard), pergunta o pedido, chama a IA e deixa o
    /// resultado na área de transferência. Nada é colado; em falha o clipboard fica como estava.
    /// Nunca registra o pedido, o texto nem a resposta.
    fn process_ask<P: SelectionPort + ?Sized>(&self, port: &P, repeat: bool) {
        let (config, app) = {
            let st = self.lock();
            (st.config.clone(), app_kind(&st.config, &st.app_id))
        };
        let (text, origem) = match read_selection(port, app == AppKind::Terminal) {
            Ok(selected) => (selected.text, "selecao"),
            // Só sem seleção. Senhas não chegam aqui: `clipboard_text` não lê segredos.
            Err(SelectionError::NoSelection) => match port.clipboard_text() {
                Ok(Some(text)) if !text.trim().is_empty() => (text, "clipboard"),
                _ => return self.ask_failed(ASK_NO_TEXT, "sem_texto"),
            },
            Err(e) => return self.ask_failed(e.user_message(), selection_log_value(&e)),
        };
        // Antes do cartão: ninguém digita um pedido para um texto que não vai.
        if input_ok(&text).is_err() {
            return self.ask_failed(
                "Texto grande demais para a IA (máx. 8 KiB)",
                "grande_demais",
            );
        }
        let Some(prompt) = self.ask_prompt(&text, repeat) else {
            return;
        };
        let started = Instant::now();
        let provider = config.default_provider.clone();
        let result = self.rewrite(
            TextAiOp::Custom,
            Some(&prompt),
            &text,
            &provider,
            &config,
            app,
        );
        let (resultado, bytes_out) = match &result {
            Ok(out) => match port.offer_clipboard(SelectionContent::text(out)) {
                Ok(()) => ("ok", out.len()),
                Err(_) => ("erro", 0),
            },
            Err(f) => (f.log_value(), 0),
        };
        tracing::info!(
            op = "ask_ai",
            origem,
            provedor = %provider,
            bytes_in = text.len(),
            bytes_out,
            ms = started.elapsed().as_millis() as u64,
            resultado,
            "pedir à IA"
        );
        match result {
            Ok(_) if resultado == "ok" => {
                self.activity
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .inform(ASK_COPIED.to_owned());
                self.notice(Some(Notice {
                    text: ASK_COPIED.into(),
                    attention: false,
                }));
            }
            Ok(_) => self.ask_failed("Não deu para copiar o resultado", resultado),
            Err(f) => {
                self.activity
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .fail(format!(
                        "Não deu para {}: {}",
                        op_verb(TextAiOp::Custom),
                        f.pill_cause()
                    ));
                self.notice(Some(Notice {
                    text: f.message(),
                    attention: true,
                }));
            }
        }
    }

    /// O pedido: o último (no repetir) ou o digitado no cartão. `None` = não enviar.
    fn ask_prompt(&self, text: &str, repeat: bool) -> Option<String> {
        let history = self
            .prompts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if repeat && let Some(last) = history.last() {
            return Some(last.clone());
        }
        let asker = self
            .asker
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let card = PromptCard {
            text: text.to_owned(),
            history,
        };
        let prompt = match asker(card) {
            Ok(prompt) => prompt?,
            Err(e) => {
                tracing::warn!(erro = ?e.kind(), "cartão do pedido não abriu");
                self.ask_failed("Não deu para abrir o cartão do pedido", "sem_cartao");
                return None;
            }
        };
        let prompt = prompt.trim().to_owned();
        if prompt.is_empty() {
            return None;
        }
        let mut prompts = self
            .prompts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        prompts.retain(|p| *p != prompt);
        prompts.push(prompt.clone());
        let excess = prompts.len().saturating_sub(ASK_HISTORY);
        prompts.drain(..excess);
        Some(prompt)
    }

    /// Aviso curto na pílula e na bandeja. `message` é sempre texto fixo do ToolBox.
    fn ask_failed(&self, message: &str, resultado: &str) {
        tracing::info!(
            op = "ask_ai",
            resultado,
            "pedir à IA não enviado ou sem cópia"
        );
        self.activity
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .fail(message.to_owned());
        self.notice(Some(Notice {
            text: message.to_owned(),
            attention: true,
        }));
    }

    /// O laço da prévia: mostra o resultado (ou o erro) até o usuário decidir. "Refazer" e
    /// "Mais curto" partem sempre do texto selecionado original.
    fn confirm<P: SelectionPort + ?Sized>(
        &self,
        port: &P,
        before: &str,
        mut op: TextAiOp,
        mut instruction: Option<&str>,
        rewrite: impl Fn(TextAiOp, Option<&str>) -> Result<String, AiFailure>,
    ) -> Result<String, Stop> {
        let previewer = self
            .previewer
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        loop {
            let result = rewrite(op, instruction);
            let card = PreviewCard {
                title: op.label().to_owned(),
                before: before.to_owned(),
                after: result.as_ref().cloned().map_err(AiFailure::message),
            };
            let choice = previewer(card).map_err(|e| {
                tracing::warn!(erro = ?e.kind(), "cartão de prévia não abriu");
                Stop::Card
            })?;
            match choice {
                PreviewChoice::Paste => return result.map_err(Stop::Failed),
                PreviewChoice::Copy => {
                    let out = result.map_err(Stop::Failed)?;
                    return Err(match port.offer_clipboard(SelectionContent::text(&out)) {
                        Ok(()) => Stop::Copied,
                        Err(_) => Stop::Card,
                    });
                }
                PreviewChoice::Redo => {}
                PreviewChoice::Shorter => (op, instruction) = (TextAiOp::MaisCurto, None),
                PreviewChoice::Cancel => return Err(Stop::Cancelled),
            }
        }
    }

    /// A parte da IA: provedor, pedido e validações. `Err` = não substituir.
    fn rewrite(
        &self,
        op: TextAiOp,
        instruction: Option<&str>,
        text: &str,
        provider: &str,
        config: &DictationConfig,
        app: AppKind,
    ) -> Result<String, AiFailure> {
        input_ok(text).map_err(|_| AiFailure::TooLarge)?;
        let provider_config = config
            .provider(provider)
            .ok_or_else(|| AiFailure::NoProvider(provider.to_owned()))?;
        let chatgpt = provider_config.kind == ProviderKind::Chatgpt;
        let built = self
            .providers
            .build(provider, &provider_config)
            .map_err(|why| {
                tracing::warn!(provedor = %provider, motivo = %why, "provedor indisponível");
                AiFailure::Unavailable(if chatgpt { LOGIN_HINT.into() } else { why })
            })?;
        // Até o fim da IA (inclusive erro, prazo e pânico): a pílula perto da escolha no menu.
        let _busy = self
            .activity
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
            .begin(text_ai_label(op), true);
        self.notice(Some(Notice {
            text: match op {
                TextAiOp::Custom => format!("Pedido à IA via {provider}…"),
                _ => format!("{} via {provider}…", op.label()),
            },
            attention: false,
        }));
        let spec = text_mode(op, text, instruction, provider);
        let canary = canary(entropy(self.next_id.fetch_add(1, Ordering::Relaxed)));
        let req = RewriteRequest {
            mode: &spec,
            text,
            // O glossário é da transcrição do ditado; o texto selecionado já vem escrito.
            glossary: &[],
            app_hint: app,
            canary: &canary,
        };
        let cancel = AtomicBool::new(false);
        let out = built
            .rewrite(&req, Instant::now() + REWRITE_DEADLINE, &cancel)
            .map_err(|e| AiFailure::Provider(e, chatgpt))?;
        validate_output_detailed(&req, &out.text).map_err(|refusal| {
            tracing::warn!(
                op = op.id(),
                provedor = %provider,
                resultado = refusal.kind.log_value(),
                check = refusal.check,
                "resposta da IA descartada pela validação"
            );
            AiFailure::Rejected(refusal)
        })
    }
}

/// Por que a ação `transform` não substituiu a seleção.
#[derive(Debug)]
enum NotReplaced {
    Failed(tf::TransformError),
    /// Só aviso (contagem): a seleção fica.
    Notice(String),
    /// PNG para o clipboard (QR code): a seleção fica.
    Image(Vec<u8>),
}

/// Campo `resultado` do log para uma falha de transformação.
fn transform_log_value(e: &tf::TransformError) -> &'static str {
    match e {
        tf::TransformError::Empty => "sem_selecao",
        tf::TransformError::TooLarge => "grande_demais",
        tf::TransformError::OutputTooLarge => "resultado_grande_demais",
        tf::TransformError::Invalid(_) => "entrada_invalida",
        tf::TransformError::Param(_) => "parametro_invalido",
        tf::TransformError::Random => "sem_aleatorio",
        tf::TransformError::Image => "erro_imagem",
    }
}

impl Shared {
    /// Aplica `op` por `port`, com os avisos e o log do resultado. Nunca registra a entrada nem o
    /// resultado; os avisos de erro do `toolbox_core::transform` dizem onde, nunca o conteúdo.
    fn process_transform<P: SelectionPort + ?Sized>(
        &self,
        port: &P,
        op: TransformOp,
        opts: &TransformOptions,
    ) {
        let started = Instant::now();
        let terminal = {
            let st = self.lock();
            app_kind(&st.config, &st.app_id) == AppKind::Terminal
        };
        let mut bytes_in = 0;
        let mut bytes_out = 0;
        let label = op.label();
        let (notice, attention, resultado) = if op.needs_input() {
            let result = transform_selection(port, terminal, |text| {
                bytes_in = text.len();
                match tf::apply_with(op, text, opts) {
                    Ok(TransformOutput::Text(out)) => {
                        bytes_out = out.len();
                        Ok(out)
                    }
                    Ok(TransformOutput::Notice(n)) => Err(NotReplaced::Notice(n)),
                    Ok(TransformOutput::Image(png)) => {
                        bytes_out = png.len();
                        Err(NotReplaced::Image(png))
                    }
                    Err(e) => Err(NotReplaced::Failed(e)),
                }
            });
            match result {
                Ok(Transformed::Replaced) => (format!("{label}: texto substituído"), false, "ok"),
                Ok(Transformed::Unchanged) => (format!("{label}: nada a mudar"), false, "igual"),
                Err(TransformError::Selection(e)) => {
                    (e.user_message().to_owned(), true, selection_log_value(&e))
                }
                Err(TransformError::Transform(NotReplaced::Notice(n))) => {
                    // O resultado é só o aviso (a contagem): aparece também na pílula, perto
                    // de onde o item foi escolhido. Só números, nunca o conteúdo.
                    self.activity
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .inform(n.clone());
                    (format!("{label}: {n}"), false, "aviso")
                }
                Err(TransformError::Transform(NotReplaced::Image(png))) => {
                    // O PNG vira o clipboard do usuário (é o resultado pedido): não é marcado
                    // como transitório.
                    match port.offer_clipboard(SelectionContent::image("image/png", png.into())) {
                        Ok(()) => (
                            format!("{label}: imagem copiada para o clipboard"),
                            false,
                            "imagem",
                        ),
                        Err(e) => {
                            tracing::warn!(kind = ?e.kind(), "clipboard da imagem recusado");
                            (
                                format!("{label}: não deu para copiar a imagem"),
                                true,
                                "erro",
                            )
                        }
                    }
                }
                Err(TransformError::Transform(NotReplaced::Failed(e))) => (
                    format!("{label}: {e}; nada foi substituído"),
                    true,
                    transform_log_value(&e),
                ),
            }
        } else {
            // Sem entrada (UUID, senha, hora): não lê a seleção, cola no cursor.
            match tf::apply_with(op, "", opts) {
                Ok(TransformOutput::Text(out)) => {
                    bytes_out = out.len();
                    match replace_selection(port, &out, terminal) {
                        Ok(()) => (format!("{label}: inserido no cursor"), false, "ok"),
                        Err(e) => (e.user_message().to_owned(), true, selection_log_value(&e)),
                    }
                }
                // Hoje nenhuma op sem entrada devolve outra coisa; se um dia devolver, avisa.
                Ok(TransformOutput::Notice(n)) => (format!("{label}: {n}"), false, "aviso"),
                Ok(TransformOutput::Image(_)) => {
                    (format!("{label}: resultado inesperado"), true, "erro")
                }
                Err(e) => (format!("{label}: {e}"), true, transform_log_value(&e)),
            }
        };
        tracing::info!(
            op = op.as_str(),
            bytes_in,
            bytes_out,
            ms = started.elapsed().as_millis() as u64,
            resultado,
            "ferramenta de texto"
        );
        self.notice(Some(Notice {
            text: notice,
            attention,
        }));
    }
}

fn send_notice(notify: &Mutex<Option<Box<dyn Notify>>>, notice: Option<Notice>) {
    if let Some(n) = notify
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
    {
        n.notice(notice);
    }
}

fn studio_missing() -> Notice {
    Notice {
        text: "Não deu para abrir o Estúdio (toolbox-studio está instalado?)".into(),
        attention: true,
    }
}

/// Campo `resultado` do log para uma falha da seleção.
fn selection_log_value(e: &SelectionError) -> &'static str {
    match e {
        SelectionError::NoSelection => "sem_selecao",
        SelectionError::TooLarge => "grande_demais",
        SelectionError::EmptyResult => "vazio",
        SelectionError::ClipboardNotSaved(_) => "clipboard_nao_salvo",
        SelectionError::ClipboardChanged => "clipboard_mudou",
        SelectionError::FocusChanged => "janela_mudou",
        SelectionError::Io(_) => "erro",
        SelectionError::RestoreFailed(_) => "clipboard_nao_restaurado",
    }
}

/// Inicia o `toolbox-studio`. Pelo `systemd-run --user --scope` quando houver: a janela vai
/// para um escopo próprio e não morre num `systemctl --user restart toolboxd` (o escopo
/// executa o programa no mesmo processo, então o stdin chega). Sem ele, direto. Uma thread
/// curta escreve o texto no stdin, fecha o pipe e espera o processo para não deixar zumbi;
/// o texto nunca vai para argv nem para disco.
fn launch_studio(
    args: Vec<String>,
    text: Option<String>,
    failed: StudioFailure,
) -> std::io::Result<()> {
    let studio = studio_program(std::env::current_exe().ok().as_deref());
    let systemd_run = std::env::var_os("PATH").and_then(|path| {
        std::env::split_paths(&path)
            .map(|d| d.join("systemd-run"))
            .find(|f| f.is_file())
    });
    let mut command = match systemd_run {
        Some(run) => {
            let mut c = std::process::Command::new(run);
            c.args(["--user", "--scope", "--quiet", "--collect", "--"])
                .arg(&studio);
            c
        }
        None => std::process::Command::new(&studio),
    };
    command.args(&args);
    spawn_studio(command, text, failed)
}

/// O `toolbox-studio` instalado ao lado deste daemon; o PATH do systemd de usuário costuma
/// não ter o `~/.local/bin`. Sem ele, o nome, para o PATH resolver.
pub(crate) fn studio_program(daemon: Option<&Path>) -> PathBuf {
    daemon
        .map(|exe| exe.with_file_name("toolbox-studio"))
        .filter(|studio| is_executable(studio))
        .unwrap_or_else(|| PathBuf::from("toolbox-studio"))
}

/// Arquivo regular com bit de execução.
pub(crate) fn is_executable(file: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::metadata(file).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

fn spawn_studio(
    mut command: std::process::Command,
    text: Option<String>,
    failed: StudioFailure,
) -> std::io::Result<()> {
    use std::io::Write as _;
    use std::process::Stdio;
    // O Estúdio aberto pelo daemon pede o modo mouse até a janela fechar (o fim do processo é o
    // sinal): o guarda vai para a thread que o espera e cai com ela.
    let hold = crate::pad_mouse_hold::hold(crate::pad_mouse_hold::PadTool::Studio);
    let mut child = command
        .stdin(if text.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let started = Instant::now();
    let stdin = child.stdin.take();
    let (tx, rx) = std::sync::mpsc::channel::<std::process::Child>();
    let spawned = std::thread::Builder::new()
        .name("toolbox-studio".into())
        .spawn(move || {
            let _hold = hold;
            if let (Some(mut pipe), Some(text)) = (stdin, text) {
                if let Err(e) = pipe.write_all(text.as_bytes()) {
                    tracing::warn!(erro = ?e.kind(), "texto não chegou ao Estúdio");
                }
                drop(pipe);
            }
            // O `systemd-run` que não acha o programa só conta isso pela saída.
            if let Ok(mut child) = rx.recv()
                && let Ok(status) = child.wait()
                && !status.success()
            {
                tracing::warn!(
                    op = "studio",
                    codigo = status.code(),
                    "Estúdio saiu com erro"
                );
                if started.elapsed() < STUDIO_STARTUP {
                    failed();
                }
            }
        });
    match spawned {
        Ok(_) => {
            // O filho vai para a thread, que o espera.
            let _ = tx.send(child);
            Ok(())
        }
        Err(e) => {
            // Sem a thread não há quem escreva nem quem espere: não deixa janela vazia nem zumbi.
            let _ = child.kill();
            let _ = child.wait();
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::io;
    use std::time::Duration;
    use toolbox_core::dictation::ProviderConfig;
    use toolbox_core::rewrite::{RewriteOutput, RewriteProvider};
    use toolbox_linux::clipboard::SelectionContent;
    use toolbox_linux::focus::FocusGate;
    use toolbox_linux::selection::{ClipSnapshot, SnapshotError};

    /// Responde sempre o mesmo texto (ou erro) e guarda as mensagens pedidas.
    struct Provider {
        reply: Result<String, ProviderError>,
        seen: Arc<Mutex<Vec<String>>>,
    }

    impl RewriteProvider for Provider {
        fn id(&self) -> &str {
            "falso"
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
            let m = toolbox_core::rewrite::build_messages(req);
            self.seen
                .lock()
                .expect("lock")
                .push(format!("{}\n--\n{}", m.system, m.user));
            self.reply.clone().map(|text| RewriteOutput {
                text,
                model: "falso".into(),
            })
        }
    }

    struct Factory {
        reply: Result<String, ProviderError>,
        fail_build: bool,
        seen: Arc<Mutex<Vec<String>>>,
    }

    impl ProviderFactory for Factory {
        fn build(
            &self,
            _name: &str,
            _config: &ProviderConfig,
        ) -> Result<Box<dyn RewriteProvider>, String> {
            if self.fail_build {
                return Err("sem login".into());
            }
            Ok(Box::new(Provider {
                reply: self.reply.clone(),
                seen: Arc::clone(&self.seen),
            }))
        }
    }

    #[derive(Default)]
    struct Notices(Arc<Mutex<Vec<Notice>>>);

    impl Notify for Notices {
        fn notice(&self, notice: Option<Notice>) {
            if let Some(n) = notice {
                self.0.lock().expect("lock").push(n);
            }
        }
    }

    /// Seleção falsa: PRIMARY fixa, clipboard em memória.
    struct Port {
        primary: Option<String>,
        /// Leituras da PRIMARY (as ops sem entrada não leem).
        primary_reads: Cell<usize>,
        /// A PRIMARY foi esvaziada depois de uma substituição.
        primary_cleared: Cell<bool>,
        clipboard: RefCell<ClipSnapshot>,
        pasted: RefCell<Vec<String>>,
        /// MIMEs presentes no clipboard no momento de cada `ctrl+v`.
        pasted_mimes: RefCell<Vec<Vec<String>>>,
        /// App ativo conhecido (`None`: ponte do KWin fora, sem reserva por Ctrl+C).
        app: Option<String>,
        /// O que está selecionado de verdade no app: é o que um Ctrl+C copia.
        selected: RefCell<Option<String>>,
        /// Quanto a cópia demora a chegar ao clipboard.
        copy_delay: Duration,
        /// Tempo que falta para a cópia pendente chegar.
        pending: Cell<Option<Duration>>,
        snapshot_secret: bool,
        /// Ofertas, atalhos, esperas de foco e a espera antes de restaurar, em ordem.
        events: RefCell<Vec<String>>,
        /// O teclado do menu, como o overlay o marca.
        focus: Arc<FocusGate>,
        focus_timeout: Duration,
        after_focus: Option<Box<dyn Fn()>>,
    }

    impl Port {
        fn new(primary: Option<&str>) -> Self {
            Port {
                primary: primary.map(str::to_owned),
                primary_reads: Cell::new(0),
                primary_cleared: Cell::new(false),
                clipboard: RefCell::new(ClipSnapshot::text_only("anterior")),
                pasted: RefCell::new(Vec::new()),
                pasted_mimes: RefCell::new(Vec::new()),
                app: None,
                selected: RefCell::new(None),
                copy_delay: Duration::ZERO,
                pending: Cell::new(None),
                snapshot_secret: false,
                events: RefCell::new(Vec::new()),
                focus: Arc::new(FocusGate::new()),
                focus_timeout: Duration::from_secs(5),
                after_focus: None,
            }
        }

        /// Um navegador: a PRIMARY pode estar velha; o Ctrl+C copia `selected`.
        fn browser(primary: Option<&str>, selected: Option<&str>) -> Self {
            let port = Port {
                app: Some("firefox".into()),
                ..Port::new(primary)
            };
            *port.selected.borrow_mut() = selected.map(str::to_owned);
            port
        }

        fn deliver_copy(&self) {
            if let Some(text) = self.selected.borrow().as_deref() {
                *self.clipboard.borrow_mut() = ClipSnapshot::text_only(text);
            }
        }
    }

    impl SelectionPort for Port {
        fn primary_text(&self) -> io::Result<Option<String>> {
            self.primary_reads.set(self.primary_reads.get() + 1);
            if self.primary_cleared.get() {
                return Ok(None);
            }
            Ok(self.primary.clone())
        }
        fn clipboard_text(&self) -> io::Result<Option<String>> {
            Ok(self.clipboard.borrow().text().map(str::to_owned))
        }
        fn snapshot_clipboard(&self) -> Result<ClipSnapshot, SnapshotError> {
            if self.snapshot_secret {
                return Err(SnapshotError::Secret);
            }
            Ok(self.clipboard.borrow().clone())
        }
        fn offer_clipboard(&self, content: SelectionContent) -> io::Result<()> {
            let parts = content
                .mimes()
                .iter()
                .map(|m| (m.clone(), Arc::from(content.get(m).unwrap_or_default())))
                .collect();
            *self.clipboard.borrow_mut() = ClipSnapshot::from_parts(parts);
            let text = self
                .clipboard
                .borrow()
                .text()
                .unwrap_or_default()
                .to_owned();
            self.events.borrow_mut().push(format!("offer:{text}"));
            Ok(())
        }
        fn wait_focus(&self) -> bool {
            self.events.borrow_mut().push("focus".into());
            let ready = self.focus.wait_released(self.focus_timeout);
            if ready && let Some(update) = &self.after_focus {
                update();
            }
            ready
        }
        fn clear_primary(&self) -> io::Result<()> {
            self.primary_cleared.set(true);
            Ok(())
        }
        fn send_combo(&self, combo: &str) -> io::Result<()> {
            assert!(
                !self.focus.is_held(),
                "atalho enviado com o menu no teclado"
            );
            self.events.borrow_mut().push(combo.into());
            if combo == "ctrl+c" {
                if self.copy_delay.is_zero() {
                    self.deliver_copy();
                } else {
                    self.pending.set(Some(self.copy_delay));
                }
            }
            if combo.ends_with('v') {
                let snap = self.clipboard.borrow();
                let t = snap.text().unwrap_or_default().to_owned();
                let mimes = snap.content().mimes().to_vec();
                self.pasted.borrow_mut().push(t);
                self.pasted_mimes.borrow_mut().push(mimes);
            }
            Ok(())
        }
        fn wait(&self, duration: Duration) {
            self.events
                .borrow_mut()
                .push(format!("wait:{}", duration.as_millis()));
            if let Some(left) = self.pending.get() {
                if duration >= left {
                    self.pending.set(None);
                    self.deliver_copy();
                } else {
                    self.pending.set(Some(left - duration));
                }
            }
        }
        fn expect_transient(&self, _texts: &[&str]) {}
        fn active_app(&self) -> Option<String> {
            self.app.clone()
        }
    }

    struct NoKeys;
    impl KeySink for NoKeys {
        fn send_combo(&self, _combo: &str) -> io::Result<()> {
            Ok(())
        }
    }

    type Seen = Arc<Mutex<Vec<String>>>;

    fn tools(reply: Result<&str, ProviderError>, fail_build: bool) -> (TextTools, Notices, Seen) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let factory = Factory {
            reply: reply.map(str::to_owned),
            fail_build,
            seen: Arc::clone(&seen),
        };
        let t = TextTools::new(
            DictationConfig::default(),
            factory,
            None,
            Arc::new(NoKeys),
            Arc::default(),
        );
        let notices = Notices::default();
        t.set_notifier(Notices(Arc::clone(&notices.0)));
        (t, notices, seen)
    }

    fn last(n: &Notices) -> Notice {
        n.0.lock().expect("lock").last().cloned().expect("aviso")
    }

    #[test]
    fn corrected_text_replaces_the_selection_and_the_clipboard_comes_back() {
        let (t, notices, seen) = tools(Ok("Não vou à reunião amanhã."), false);
        let port = Port::new(Some("nao vou a reuniao amanha"));
        t.0.process(&port, TextAiOp::Corrigir, None);
        assert_eq!(*port.pasted.borrow(), ["Não vou à reunião amanhã."]);
        assert_eq!(port.clipboard.borrow().text(), Some("anterior"));
        let n = last(&notices);
        assert_eq!(n.text, "Corrigir: texto substituído");
        assert!(!n.attention);
        // O texto foi como dado JSON, com o prompt do texto selecionado.
        let msgs = seen.lock().expect("lock");
        assert!(msgs[0].contains("{\"texto\":\"nao vou a reuniao amanha\""));
        assert!(msgs[0].contains("Tarefa: Corrigir."));
        // O aviso nunca leva o texto.
        assert!(
            !notices
                .0
                .lock()
                .expect("lock")
                .iter()
                .any(|n| n.text.contains("reuni"))
        );
    }

    #[test]
    fn rejected_ai_output_never_touches_the_selection() {
        // Traduziu sem pedirem.
        let (t, notices, _) = tools(Ok("I won't go to the meeting tomorrow."), false);
        let port = Port::new(Some("nao vou a reuniao amanha"));
        t.0.process(&port, TextAiOp::Corrigir, None);
        assert!(port.pasted.borrow().is_empty());
        assert_eq!(port.clipboard.borrow().text(), Some("anterior"));
        let n = last(&notices);
        assert!(n.text.contains("descartada"), "{}", n.text);
        assert!(n.attention);
        // A pílula mostra a falha, sem conteúdo do texto.
        assert_eq!(
            pill_notices(&t),
            ["Não deu para corrigir: a IA respondeu no idioma errado"]
        );
    }

    fn pill_notices(t: &TextTools) -> Vec<String> {
        t.0.activity.lock().expect("lock").notices()
    }

    #[test]
    fn success_leaves_no_pill_notice_and_failures_say_why() {
        let (t, _, _) = tools(Ok("Não vou à reunião amanhã."), false);
        t.0.process(
            &Port::new(Some("nao vou a reuniao amanha")),
            TextAiOp::Corrigir,
            None,
        );
        assert!(pill_notices(&t).is_empty());
        let (t, _, _) = tools(Err(ProviderError::Timeout), false);
        t.0.process(&Port::new(Some("oi")), TextAiOp::MaisCurto, None);
        assert_eq!(
            pill_notices(&t),
            ["Não deu para encurtar: a IA demorou demais"]
        );
        let (t, _, _) = tools(Ok("Claro! Aqui está o texto."), false);
        t.0.process(&Port::new(Some("tudo certo")), TextAiOp::Formal, None);
        assert_eq!(
            pill_notices(&t),
            ["Não deu para deixar formal: a IA respondeu em vez de reescrever"]
        );
        let (t, _, _) = tools(Ok("x"), false);
        t.0.process(&Port::new(None), TextAiOp::Traduzir, None);
        assert_eq!(
            pill_notices(&t),
            ["Não deu para traduzir: nenhum texto selecionado"]
        );
    }

    #[test]
    fn no_selection_warns_and_never_calls_the_ai() {
        let (t, notices, seen) = tools(Ok("x"), false);
        let port = Port::new(None);
        t.0.process(&port, TextAiOp::Resumir, None);
        assert_eq!(last(&notices).text, "Selecione um texto primeiro");
        assert!(seen.lock().expect("lock").is_empty());
        assert!(port.pasted.borrow().is_empty());
    }

    #[test]
    fn provider_failures_keep_the_original() {
        let (t, notices, _) = tools(Err(ProviderError::Timeout), false);
        let port = Port::new(Some("oi"));
        t.0.process(&port, TextAiOp::Formal, None);
        assert!(port.pasted.borrow().is_empty());
        assert_eq!(
            last(&notices).text,
            "IA falhou (prazo esgotado); nada foi substituído"
        );
        let (t, notices, _) = tools(Ok("x"), true);
        t.0.process(&port, TextAiOp::Formal, None);
        assert!(port.pasted.borrow().is_empty());
        assert!(last(&notices).text.contains("toolboxd chatgpt login"));
        // Grande demais para a IA: nem chama o provedor.
        let (t, notices, seen) = tools(Ok("x"), false);
        let big = "a ".repeat(toolbox_core::rewrite::MAX_INPUT_BYTES);
        t.0.process(&Port::new(Some(&big)), TextAiOp::Formal, None);
        assert!(last(&notices).text.contains("grande demais"));
        assert!(seen.lock().expect("lock").is_empty());
    }

    #[test]
    fn custom_instruction_goes_to_the_prompt_and_unchanged_text_is_not_pasted() {
        let (t, notices, seen) = tools(Ok("Arr, 3 caixas, marujo!"), false);
        let port = Port::new(Some("Quero 3 caixas."));
        t.0.process(&port, TextAiOp::Custom, Some("Fale como um pirata."));
        assert_eq!(*port.pasted.borrow(), ["Arr, 3 caixas, marujo!"]);
        assert!(seen.lock().expect("lock")[0].contains("Tarefa: Fale como um pirata."));
        assert_eq!(last(&notices).text, "Instrução própria: texto substituído");

        let (t, notices, _) = tools(Ok("Tudo certo."), false);
        let port = Port::new(Some("Tudo certo."));
        t.0.process(&port, TextAiOp::Corrigir, None);
        assert!(port.pasted.borrow().is_empty());
        assert_eq!(last(&notices).text, "Corrigir: nada a mudar");
    }

    #[test]
    fn known_terminals_turn_off_the_copy_fallback() {
        // `process` passa `terminal = true` para estes, e a seleção não manda Ctrl+C.
        let config = DictationConfig::default();
        for id in [
            "org.kde.konsole",
            "konsole",
            "org.kde.yakuake",
            "yakuake",
            "Alacritty",
            "alacritty",
            "kitty",
            "foot",
            "org.wezfurlong.wezterm",
            "wezterm",
            "com.mitchellh.ghostty",
            "ghostty",
        ] {
            assert_eq!(app_kind(&config, id), AppKind::Terminal, "{id}");
        }
        assert_eq!(app_kind(&config, "org.kde.kate"), AppKind::Other);
        assert_eq!(app_kind(&config, ""), AppKind::Other);
    }

    #[test]
    fn without_the_clipboard_monitor_it_only_warns() {
        let (t, notices, seen) = tools(Ok("x"), false);
        t.start(TextAiOp::Corrigir, None).expect("thread");
        // A thread termina logo (sem monitor); espera o aviso com prazo.
        let deadline = Instant::now() + Duration::from_secs(5);
        while notices.0.lock().expect("lock").is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(last(&notices).text, NO_CLIPBOARD);
        assert!(seen.lock().expect("lock").is_empty());
    }

    // ---- Fase 3, Task 2: ação `transform` ----

    fn brasilia(_: i64) -> i32 {
        -3 * 3600
    }

    fn opts() -> TransformOptions {
        TransformOptions {
            length: None,
            now: 1_700_000_000,
            utc_offset: brasilia,
        }
    }

    #[test]
    fn transform_replaces_the_selection_and_the_clipboard_comes_back() {
        let (t, notices, seen) = tools(Ok("x"), false);
        let port = Port::new(Some("olá mundo"));
        t.0.process_transform(&port, TransformOp::Upper, &opts());
        assert_eq!(*port.pasted.borrow(), ["OLÁ MUNDO"]);
        assert_eq!(port.clipboard.borrow().text(), Some("anterior"));
        let n = last(&notices);
        assert_eq!(n.text, "MAIÚSCULAS: texto substituído");
        assert!(!n.attention);
        // Sem IA: o provedor nunca é chamado.
        assert!(seen.lock().expect("lock").is_empty());

        // As datas saem no fuso das `Options` (o daemon passa o local, não UTC).
        let port = Port::new(Some("0"));
        t.0.process_transform(&port, TransformOp::UnixToDate, &opts());
        let pasted = port.pasted.borrow();
        assert_eq!(pasted.len(), 1);
        assert!(
            pasted[0].starts_with("1969-12-31T21:00:00"),
            "{}",
            pasted[0]
        );
        assert!(pasted[0].ends_with("-03:00"), "{}", pasted[0]);
    }

    #[test]
    fn a_second_tool_without_a_new_selection_never_pastes_the_old_one_again() {
        // O relato: snake_case e depois camel_case sem selecionar de novo colava o texto velho.
        let (t, notices, _) = tools(Ok("x"), false);
        let port = Port::new(Some("meu texto"));
        t.0.process_transform(&port, TransformOp::SnakeCase, &opts());
        assert_eq!(*port.pasted.borrow(), ["meu_texto"]);
        assert!(port.primary_cleared.get());
        t.0.process_transform(&port, TransformOp::CamelCase, &opts());
        assert_eq!(*port.pasted.borrow(), ["meu_texto"]);
        let n = last(&notices);
        assert_eq!(n.text, "Selecione um texto primeiro");
        assert!(n.attention);
        // Uma seleção nova (mesmo o texto colado) volta a funcionar.
        port.primary_cleared.set(false);
        t.0.process_transform(&port, TransformOp::CamelCase, &opts());
        assert_eq!(port.pasted.borrow().len(), 2);
    }

    #[test]
    fn invalid_input_warns_without_content_and_pastes_nothing() {
        let (t, notices, _) = tools(Ok("x"), false);
        let port = Port::new(Some("{\"segredo\": tru"));
        t.0.process_transform(&port, TransformOp::JsonFormat, &opts());
        assert!(port.pasted.borrow().is_empty());
        assert_eq!(port.clipboard.borrow().text(), Some("anterior"));
        let n = last(&notices);
        assert!(n.attention);
        assert!(n.text.starts_with("Formatar JSON: "), "{}", n.text);
        assert!(n.text.ends_with("nada foi substituído"), "{}", n.text);
        assert!(!n.text.contains("segredo"), "{}", n.text);

        // Sem seleção: o aviso da seleção, nada colado.
        let port = Port::new(None);
        t.0.process_transform(&port, TransformOp::Upper, &opts());
        assert_eq!(last(&notices).text, "Selecione um texto primeiro");
        assert!(port.pasted.borrow().is_empty());
    }

    #[test]
    fn ops_without_input_never_read_the_selection_and_paste_at_the_cursor() {
        let (t, notices, _) = tools(Ok("x"), false);
        let port = Port::new(Some("não é para ler"));
        t.0.process_transform(&port, TransformOp::Uuid, &opts());
        assert_eq!(port.primary_reads.get(), 0);
        {
            let pasted = port.pasted.borrow();
            assert_eq!(pasted.len(), 1);
            assert_eq!(pasted[0].len(), 36, "{}", pasted[0]);
            assert_eq!(pasted[0].as_bytes()[14], b'4');
        }
        assert_eq!(port.clipboard.borrow().text(), Some("anterior"));
        assert_eq!(last(&notices).text, "UUID: inserido no cursor");

        let port = Port::new(None);
        let with_len = TransformOptions {
            length: Some(32),
            ..opts()
        };
        t.0.process_transform(&port, TransformOp::Password, &with_len);
        assert_eq!(port.primary_reads.get(), 0);
        assert_eq!(port.pasted.borrow()[0].chars().count(), 32);
        assert_eq!(last(&notices).text, "Senha: inserido no cursor");
    }

    #[test]
    fn count_only_warns_and_qr_code_goes_to_the_clipboard_as_png() {
        let (t, notices, _) = tools(Ok("x"), false);
        let port = Port::new(Some("uma duas três"));
        t.0.process_transform(&port, TransformOp::Count, &opts());
        assert!(port.pasted.borrow().is_empty());
        assert_eq!(port.clipboard.borrow().text(), Some("anterior"));
        let n = last(&notices);
        assert_eq!(n.text, "Contar: 1 linha · 3 palavras · 13 caracteres");
        assert!(!n.attention);
        // Na pílula, informativa (não de falha), só com os números.
        let activity = t.0.activity.lock().expect("lock").clone();
        assert_eq!(activity.infos(), ["1 linha · 3 palavras · 13 caracteres"]);
        assert!(activity.notices().is_empty());

        let port = Port::new(Some("https://example.org"));
        t.0.process_transform(&port, TransformOp::QrCode, &opts());
        assert!(port.pasted.borrow().is_empty());
        let clip = port.clipboard.borrow();
        assert_eq!(clip.text(), None);
        let png = clip.content();
        assert_eq!(png.mimes(), ["image/png"]);
        assert!(
            png.get("image/png")
                .unwrap_or_default()
                .starts_with(b"\x89PNG")
        );
        assert_eq!(
            last(&notices).text,
            "QR code: imagem copiada para o clipboard"
        );
    }

    // ---- Estúdio (Task 11) ----

    type Launches = Arc<Mutex<Vec<(Vec<String>, Option<String>)>>>;

    fn studio_tools() -> (TextTools, Notices, Launches) {
        let (t, notices, _) = tools(Ok("x"), false);
        let launches: Launches = Arc::default();
        let seen = launches.clone();
        t.set_studio_launcher(Arc::new(move |args, text, _| {
            seen.lock().expect("lock").push((args, text));
            Ok(())
        }));
        (t, notices, launches)
    }

    #[test]
    fn studio_action_spawns_with_stdin_and_args() {
        let (t, _, launches) = studio_tools();
        let port = Port::new(Some("Maçã\nbanana"));
        let open = StudioOpen::Category {
            category: toolbox_core::studio::Category::Text,
        };
        t.0.process_studio(&port, &open, Some("text.clean"));
        let got = launches.lock().expect("lock");
        assert_eq!(got.len(), 1);
        assert_eq!(
            got[0].0,
            ["--stdin", "--open", "category:text", "--tool", "text.clean"]
        );
        assert_eq!(got[0].1.as_deref(), Some("Maçã\nbanana"));
        // Nada é colado de volta: o Estúdio só lê.
        assert!(port.pasted.borrow().is_empty());
        // O texto nunca vai para argv.
        assert!(!got[0].0.iter().any(|a| a.contains("Maçã")));
    }

    #[test]
    fn studio_waits_before_deciding_whether_ctrl_c_is_safe() {
        let (t, _, launches) = studio_tools();
        t.set_app("toolboxd");
        let tools = t.clone();
        let port = Port {
            app: Some("org.kde.konsole".into()),
            after_focus: Some(Box::new(move || tools.set_app("org.kde.konsole"))),
            ..Port::browser(Some("seleção primária"), Some("texto do Ctrl+C"))
        };
        t.0.process_studio(&port, &StudioOpen::Last, None);
        assert!(!port.events.borrow().iter().any(|event| event == "ctrl+c"));
        assert_eq!(
            launches.lock().unwrap()[0].1.as_deref(),
            Some("seleção primária"),
        );
    }

    #[test]
    fn studio_focus_timeout_opens_without_reading_the_selection() {
        let (t, _, launches) = studio_tools();
        let port = Port {
            focus_timeout: Duration::ZERO,
            ..Port::new(Some("seleção primária"))
        };
        port.focus.hold();
        t.0.process_studio(&port, &StudioOpen::Last, None);
        assert_eq!(
            launches.lock().unwrap()[0],
            (vec!["--open".into(), "last".into()], None)
        );
        assert_eq!(port.primary_reads.get(), 0);
        assert_eq!(*port.events.borrow(), ["focus"]);
    }

    #[test]
    fn empty_selection_spawns_without_stdin() {
        let (t, _, launches) = studio_tools();
        let port = Port::new(None);
        t.0.process_studio(&port, &StudioOpen::Last, None);
        let got = launches.lock().expect("lock");
        assert_eq!(got[0].0, ["--open", "last"]);
        assert_eq!(got[0].1, None);
    }

    #[test]
    fn oversized_selection_spawns_without_text_and_notices() {
        let (t, notices, launches) = studio_tools();
        let big = "a".repeat(toolbox_linux::selection::MAX_SELECTION_BYTES + 1);
        let port = Port::new(Some(&big));
        t.0.process_studio(&port, &StudioOpen::Last, None);
        let got = launches.lock().expect("lock");
        assert_eq!(got[0].1, None);
        assert!(last(&notices).text.contains("grande demais"));
    }

    #[test]
    fn studio_launch_failure_notices_without_panicking() {
        let (t, notices, _) = tools(Ok("x"), false);
        t.set_studio_launcher(Arc::new(|_, _, _| {
            Err(io::Error::from(io::ErrorKind::NotFound))
        }));
        t.0.process_studio(&Port::new(Some("oi")), &StudioOpen::Last, None);
        assert!(last(&notices).text.contains("Estúdio"));
    }

    #[test]
    fn spawn_studio_delivers_text_on_stdin() {
        let dir = std::env::temp_dir().join(format!("studio-spawn-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let out = dir.join("recebido");
        let mut command = std::process::Command::new("sh");
        command.args(["-c", &format!("cat > '{}'", out.display())]);
        spawn_studio(command, Some("Maçã\n".into()), Box::new(|| {})).expect("spawn");
        let deadline = Instant::now() + Duration::from_secs(3);
        while std::fs::read_to_string(&out).ok().as_deref() != Some("Maçã\n") {
            assert!(Instant::now() < deadline, "o texto não chegou pelo stdin");
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Roda `script` como se fosse o Estúdio e diz se o aviso de falha foi chamado.
    fn studio_exit_reports_failure(script: &str) -> bool {
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let mut command = std::process::Command::new("sh");
        command.args(["-c", script]);
        spawn_studio(command, None, Box::new(move || tx.send(()).expect("canal"))).expect("spawn");
        // Sem falha, a thread larga o aviso sem chamá-lo e o canal fecha.
        rx.recv_timeout(Duration::from_secs(5)).is_ok()
    }

    #[test]
    fn studio_that_dies_at_start_reports_the_failure() {
        // O que o `systemd-run` faz quando não acha o programa: sai com erro logo de cara.
        assert!(studio_exit_reports_failure("exit 1"));
        assert!(!studio_exit_reports_failure("exit 0"));
    }

    #[test]
    fn studio_late_failure_shows_the_notice() {
        let (t, notices, _) = tools(Ok("x"), false);
        t.set_studio_launcher(Arc::new(|_, _, failed| {
            failed();
            Ok(())
        }));
        t.0.process_studio(&Port::new(Some("oi")), &StudioOpen::Last, None);
        assert!(last(&notices).text.contains("Estúdio"));
        assert!(last(&notices).attention);
    }

    #[test]
    fn studio_is_opened_by_the_path_beside_the_daemon() {
        let dir = std::env::temp_dir().join(format!("studio-sibling-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let daemon = dir.join("toolboxd");
        assert_eq!(studio_program(Some(&daemon)), Path::new("toolbox-studio"));
        assert_eq!(studio_program(None), Path::new("toolbox-studio"));
        use std::os::unix::fs::PermissionsExt as _;
        let studio = dir.join("toolbox-studio");
        std::fs::write(&studio, "").expect("arquivo");
        let mode = |bits| std::fs::Permissions::from_mode(bits);
        // Sem permissão de execução não serve: vale o do PATH.
        std::fs::set_permissions(&studio, mode(0o644)).expect("chmod");
        assert_eq!(studio_program(Some(&daemon)), Path::new("toolbox-studio"));
        std::fs::set_permissions(&studio, mode(0o755)).expect("chmod");
        assert_eq!(studio_program(Some(&daemon)), studio);
        let _ = std::fs::remove_dir_all(&dir);
    }
    // Leva 1, Task 4 — frases.
    #[test]
    fn snippet_expands_clipboard_and_selection_then_pastes() {
        let (tools, _notices, _seen) = tools(Ok("x"), false);
        let port = Port::new(Some("sel"));
        *port.clipboard.borrow_mut() = ClipSnapshot::text_only("copiado");
        tools
            .0
            .process_snippet(&port, "{seleção}+{clipboard}", Vec::new());
        assert_eq!(*port.pasted.borrow(), ["sel+copiado"]);
    }

    #[test]
    fn snippet_missing_its_clipboard_pastes_nothing() {
        let (tools, notices, _seen) = tools(Ok("x"), false);
        let port = Port::new(None);
        *port.clipboard.borrow_mut() = ClipSnapshot::default();
        tools
            .0
            .process_snippet(&port, "antes {clipboard}", Vec::new());
        assert!(port.pasted.borrow().is_empty());
        assert!(last(&notices).attention);
    }
    // Leva 1, Task 5 — prévia antes de substituir.
    type Cards = Arc<Mutex<Vec<PreviewCard>>>;

    fn with_preview(tools: &TextTools, choices: &[PreviewChoice]) -> Cards {
        let cards = Cards::default();
        let queue = Mutex::new(choices.to_vec());
        let seen = Arc::clone(&cards);
        tools.set_preview(true);
        tools.set_previewer(Arc::new(move |card| {
            seen.lock().expect("lock").push(card);
            let mut queue = queue.lock().expect("lock");
            Ok(if queue.is_empty() {
                PreviewChoice::Cancel
            } else {
                queue.remove(0)
            })
        }));
        cards
    }

    const SOURCE: &str = "isso ta errado";
    const FIXED: &str = "Isso tá errado.";

    #[test]
    fn preview_off_keeps_current_flow() {
        let (t, _notices, _seen) = tools(Ok(FIXED), false);
        let cards = with_preview(&t, &[]);
        t.set_preview(false);
        let port = Port::new(Some(SOURCE));
        t.0.process(&port, TextAiOp::Corrigir, None);
        assert_eq!(*port.pasted.borrow(), [FIXED]);
        assert!(cards.lock().expect("lock").is_empty());
    }

    #[test]
    fn preview_paste_uses_result() {
        let (t, _notices, _seen) = tools(Ok(FIXED), false);
        let cards = with_preview(&t, &[PreviewChoice::Paste]);
        let port = Port::new(Some(SOURCE));
        t.0.process(&port, TextAiOp::Corrigir, None);
        assert_eq!(*port.pasted.borrow(), [FIXED]);
        let cards = cards.lock().expect("lock");
        assert_eq!(cards[0].before, SOURCE);
        assert_eq!(cards[0].after.as_deref(), Ok(FIXED));
        assert!(!format!("{:?}", cards[0]).contains("errado"));
    }

    #[test]
    fn preview_cancel_pastes_nothing_and_keeps_clipboard() {
        let (t, _notices, _seen) = tools(Ok(FIXED), false);
        with_preview(&t, &[PreviewChoice::Cancel]);
        let port = Port::new(Some(SOURCE));
        t.0.process(&port, TextAiOp::Corrigir, None);
        assert!(port.pasted.borrow().is_empty());
        assert_eq!(port.clipboard.borrow().text(), Some("anterior"));
    }

    #[test]
    fn preview_copy_only_fills_the_clipboard() {
        let (t, _notices, _seen) = tools(Ok(FIXED), false);
        with_preview(&t, &[PreviewChoice::Copy]);
        let port = Port::new(Some(SOURCE));
        t.0.process(&port, TextAiOp::Corrigir, None);
        assert!(port.pasted.borrow().is_empty());
        assert_eq!(port.clipboard.borrow().text(), Some(FIXED));
    }

    #[test]
    fn shorter_reuses_original_input() {
        let (t, _notices, seen) = tools(Ok(FIXED), false);
        let cards = with_preview(
            &t,
            &[
                PreviewChoice::Redo,
                PreviewChoice::Shorter,
                PreviewChoice::Cancel,
            ],
        );
        t.0.process(&Port::new(Some(SOURCE)), TextAiOp::Corrigir, None);
        let seen = seen.lock().expect("lock");
        assert_eq!(seen.len(), 3);
        for request in seen.iter() {
            let user = request.split("\n--\n").nth(1);
            assert!(user.is_some_and(|u| u.contains(SOURCE)), "{request}");
        }
        assert_eq!(cards.lock().expect("lock").len(), 3);
        assert!(cards.lock().expect("lock")[2].title.contains("Mais curto"));
    }

    #[test]
    fn ai_error_shows_in_card() {
        let (t, _notices, _seen) = tools(Ok(FIXED), true);
        // Sem resultado, "Colar" não cola nada.
        let cards = with_preview(&t, &[PreviewChoice::Paste]);
        let port = Port::new(Some(SOURCE));
        t.0.process(&port, TextAiOp::Corrigir, None);
        assert!(port.pasted.borrow().is_empty());
        assert_eq!(port.clipboard.borrow().text(), Some("anterior"));
        let cards = cards.lock().expect("lock");
        let error = cards[0].after.as_ref().expect_err("erro no cartão");
        assert!(error.contains("IA indisponível"), "{error}");
        assert_eq!(cards[0].before, SOURCE);
    }

    // Pedir à IA.
    type Asked = Arc<Mutex<Vec<PromptCard>>>;

    /// Cartão falso: responde as entradas em ordem; sem mais nenhuma, é o Esc.
    fn with_asker(tools: &TextTools, answers: &[&str]) -> Asked {
        let asked = Asked::default();
        let queue = Mutex::new(answers.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>());
        let seen = Arc::clone(&asked);
        tools.set_asker(Arc::new(move |card| {
            seen.lock().expect("lock").push(card);
            let mut queue = queue.lock().expect("lock");
            Ok((!queue.is_empty()).then(|| queue.remove(0)))
        }));
        asked
    }

    const PROMPT: &str = "escreva como um pirata";

    fn user_of(request: &str) -> &str {
        request.split("\n--\n").nth(1).expect("mensagem do usuário")
    }

    /// A prévia do Texto com IA e o "Pedir à IA" abrem no tema de quem fez o pedido, mesmo
    /// que outro gesto troque o tema antes de o cartão aparecer; o pedido seguinte, no novo.
    #[test]
    fn cards_open_in_the_theme_of_the_request_that_started_them() {
        let named = |name: &str| {
            let mut t = toolbox_core::theme::Theme::toolbox();
            t.name = name.to_owned();
            t
        };
        let (t, _, _) = tools(Ok(FIXED), false);
        let card_theme = |t: &TextTools, change: Option<&str>| {
            let (go, wait) = std::sync::mpsc::channel::<()>();
            let (tx, rx) = std::sync::mpsc::channel();
            let probe = t.clone();
            t.spawn("teste", move |_| {
                let _ = wait.recv();
                let _ = tx.send(probe.request_theme().name);
            })
            .expect("thread");
            if let Some(name) = change {
                t.set_theme(&named(name));
            }
            go.send(()).expect("libera o pedido");
            let seen = rx
                .recv_timeout(std::time::Duration::from_secs(5))
                .expect("o cartão abriu");
            let until = Instant::now() + std::time::Duration::from_secs(5);
            while t.0.busy.load(Ordering::Acquire) && Instant::now() < until {
                std::thread::yield_now();
            }
            seen
        };
        t.set_theme(&named("pixel"));
        assert_eq!(card_theme(&t, Some("memphis")), "pixel");
        assert_eq!(card_theme(&t, None), "memphis");
    }

    #[test]
    fn ask_ai_uses_selection_then_clipboard_fallback() {
        let (t, _, seen) = tools(Ok(FIXED), false);
        let asked = with_asker(&t, &[PROMPT, PROMPT]);
        t.0.process_ask(&Port::new(Some(SOURCE)), false);
        t.0.process_ask(&Port::new(None), false);
        let seen = seen.lock().expect("lock");
        assert!(user_of(&seen[0]).contains(SOURCE));
        assert!(user_of(&seen[1]).contains("anterior"));
        let asked = asked.lock().expect("lock");
        assert_eq!(asked[0].text, SOURCE);
        assert_eq!(asked[1].text, "anterior");
    }

    #[test]
    fn selection_after_snippet_paste_is_fresh() {
        let (t, _, seen) = tools(Ok(FIXED), false);
        // A PRIMARY ficou com a frase; o editor selecionou o texto novo sem atualizá-la.
        let port = Port::browser(Some("opa tudo bem"), None);
        t.0.process_snippet(&port, "opa tudo bem", Vec::new());
        *port.selected.borrow_mut() = Some(SOURCE.into());
        t.0.process(&port, TextAiOp::Corrigir, None);
        let seen = seen.lock().expect("lock");
        assert!(user_of(&seen[0]).contains(SOURCE), "{}", seen[0]);
        assert!(!seen[0].contains("opa tudo bem"), "{}", seen[0]);
        assert_eq!(*port.pasted.borrow(), ["opa tudo bem", FIXED]);
        assert_eq!(port.clipboard.borrow().text(), Some("anterior"));
    }

    #[test]
    fn text_ai_never_falls_back_to_old_clipboard() {
        let (t, notices, seen) = tools(Ok(FIXED), false);
        let port = Port::browser(Some("opa tudo bem"), None);
        t.0.process(&port, TextAiOp::Corrigir, None);
        assert!(
            seen.lock().expect("lock").is_empty(),
            "texto velho foi à IA"
        );
        assert!(port.pasted.borrow().is_empty());
        assert_eq!(last(&notices).text, "Selecione um texto primeiro");
        assert_eq!(
            pill_notices(&t),
            ["Não deu para corrigir: nenhum texto selecionado"]
        );
        assert_eq!(port.clipboard.borrow().text(), Some("anterior"));
    }

    #[test]
    fn ask_ai_fallback_only_without_selection() {
        let (t, _, _) = tools(Ok(FIXED), false);
        let asked = with_asker(&t, &[PROMPT, PROMPT, PROMPT]);
        t.0.process_ask(&Port::browser(Some("velho"), Some(SOURCE)), false);
        t.0.process_ask(&Port::browser(Some("velho"), None), false);
        // Sem poder tentar a cópia, não se sabe se há seleção: nada de clipboard.
        let blind = Port {
            snapshot_secret: true,
            ..Port::browser(None, Some(SOURCE))
        };
        t.0.process_ask(&blind, false);
        let asked: Vec<String> = asked
            .lock()
            .expect("lock")
            .iter()
            .map(|c| c.text.clone())
            .collect();
        assert_eq!(asked, [SOURCE, "anterior"]);
    }

    #[test]
    fn late_copy_is_waited_for() {
        let (t, _, seen) = tools(Ok(FIXED), false);
        let port = Port {
            copy_delay: Duration::from_millis(700),
            ..Port::browser(None, Some(SOURCE))
        };
        t.0.process(&port, TextAiOp::Corrigir, None);
        let seen = seen.lock().expect("lock");
        assert_eq!(seen.len(), 1, "a cópia atrasada foi perdida");
        assert!(user_of(&seen[0]).contains(SOURCE));
        assert_eq!(port.clipboard.borrow().text(), Some("anterior"));
    }

    #[test]
    fn ask_ai_without_text_shows_notice() {
        let (t, notices, seen) = tools(Ok(FIXED), false);
        let asked = with_asker(&t, &[PROMPT]);
        let port = Port::new(None);
        *port.clipboard.borrow_mut() = ClipSnapshot::from_parts(Vec::new());
        t.0.process_ask(&port, false);
        assert!(asked.lock().expect("lock").is_empty(), "sem cartão");
        assert!(seen.lock().expect("lock").is_empty());
        assert_eq!(last(&notices).text, ASK_NO_TEXT);
        assert_eq!(pill_notices(&t), [ASK_NO_TEXT]);
    }

    #[test]
    fn ask_ai_sends_prompt_and_text_and_copies_result() {
        let (t, notices, seen) = tools(Ok(FIXED), false);
        with_asker(&t, &[PROMPT]);
        // A prévia ligada não muda este fluxo: o resultado vai para o clipboard.
        t.set_preview(true);
        let port = Port::new(Some(SOURCE));
        t.0.process_ask(&port, false);
        let seen = seen.lock().expect("lock");
        let (system, user) = seen[0].split_once("\n--\n").expect("mensagens");
        assert!(system.contains(&format!("Tarefa: {PROMPT}")), "{system}");
        assert!(user.contains(SOURCE) && !user.contains(PROMPT), "{user}");
        assert_eq!(port.clipboard.borrow().text(), Some(FIXED));
        assert!(port.pasted.borrow().is_empty(), "nada é colado");
        assert_eq!(last(&notices).text, ASK_COPIED);
        assert!(!last(&notices).attention);
    }

    #[test]
    fn ask_ai_esc_sends_nothing() {
        let (t, _, seen) = tools(Ok(FIXED), false);
        with_asker(&t, &[]);
        let port = Port::new(Some(SOURCE));
        t.0.process_ask(&port, false);
        assert!(seen.lock().expect("lock").is_empty());
        assert_eq!(port.clipboard.borrow().text(), Some("anterior"));
        assert!(pill_notices(&t).is_empty());
    }

    #[test]
    fn ask_ai_error_keeps_clipboard_intact() {
        let (t, notices, _) = tools(Err(ProviderError::Timeout), false);
        with_asker(&t, &[PROMPT]);
        let port = Port::new(Some(SOURCE));
        t.0.process_ask(&port, false);
        assert_eq!(port.clipboard.borrow().text(), Some("anterior"));
        assert!(port.pasted.borrow().is_empty());
        assert!(last(&notices).attention);
        assert_eq!(
            pill_notices(&t),
            ["Não deu para reescrever: a IA demorou demais"]
        );
    }

    thread_local! {
        static LOGS: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    }

    /// Escreve no buffer da própria thread: um teste não vê o log do outro.
    struct ThreadLogs;

    impl io::Write for ThreadLogs {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            LOGS.with_borrow_mut(|logs| logs.extend_from_slice(buf));
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn capture_logs(f: impl FnOnce()) -> String {
        static INIT: std::sync::Once = std::sync::Once::new();
        // Global, e não `with_default`: com subscriber só nesta thread, outro teste que passe
        // antes por um `tracing::` deixa o callsite marcado como desligado e o log some.
        INIT.call_once(|| {
            let subscriber = tracing_subscriber::fmt()
                .with_max_level(tracing::Level::TRACE)
                .with_ansi(false)
                .with_writer(|| ThreadLogs)
                .finish();
            tracing::subscriber::set_global_default(subscriber)
                .expect("único subscriber dos testes");
        });
        LOGS.with_borrow_mut(Vec::clear);
        f();
        LOGS.with_borrow(|logs| String::from_utf8_lossy(logs).into_owned())
    }

    #[test]
    fn ask_ai_prompt_never_logged() {
        let logs = capture_logs(|| {
            for reply in [Ok(FIXED), Err(ProviderError::Timeout)] {
                let (t, _, _) = tools(reply, false);
                with_asker(&t, &[PROMPT]);
                t.0.process_ask(&Port::new(Some(SOURCE)), false);
            }
        });
        // A captura funcionou: sem isto o teste passaria com o log vazio.
        assert!(logs.contains("pedir à IA"), "{logs}");
        for secret in [PROMPT, SOURCE, FIXED] {
            assert!(!logs.contains(secret), "{logs}");
        }
    }

    #[test]
    fn refusal_reason_logged_without_text() {
        let input = "nao vou na reuniao amanha com o cliente secreto";
        let output = "I will not attend the secret client meeting tomorrow.";
        // Com prévia ligada e usuário fechando o cartão (Esc/Cancelar): o motivo da recusa
        // ainda precisa aparecer no log do daemon, nunca o texto.
        let logs = capture_logs(|| {
            let (t, _, _) = tools(Ok(output), false);
            with_preview(&t, &[PreviewChoice::Cancel]);
            t.0.process(&Port::new(Some(input)), TextAiOp::Corrigir, None);
        });
        assert!(
            logs.contains("check=\"idioma_trocado\""),
            "esperava check=\"idioma_trocado\" no log:\n{logs}"
        );
        for secret in ["reuniao", "secreto", "attend", "tomorrow", "secret"] {
            assert!(!logs.contains(secret), "vazou texto no log:\n{logs}");
        }

        // Sem prévia: também registra o check, sem o texto.
        let logs = capture_logs(|| {
            let (t, _, _) = tools(Ok(output), false);
            t.0.process(&Port::new(Some(input)), TextAiOp::Corrigir, None);
        });
        assert!(
            logs.contains("check=\"idioma_trocado\""),
            "esperava check=\"idioma_trocado\" no log:\n{logs}"
        );
        for secret in ["reuniao", "secreto", "attend", "tomorrow", "secret"] {
            assert!(!logs.contains(secret), "vazou texto no log:\n{logs}");
        }
    }

    #[test]
    fn refusal_message_names_the_reason() {
        // 1. Idioma trocado com prévia ligada: cartão de prévia diz o motivo em português curto
        // em vez de só "descartada pela validação".
        let input = "nao vou na reuniao amanha com o cliente";
        let output = "I won't go to the client meeting tomorrow.";
        let (t, _, _) = tools(Ok(output), false);
        let cards = with_preview(&t, &[PreviewChoice::Cancel]);
        t.0.process(&Port::new(Some(input)), TextAiOp::Corrigir, None);
        let cards = cards.lock().expect("lock");
        let card_err = cards[0].after.as_ref().expect_err("erro no cartão");
        assert!(
            card_err.contains("idioma"),
            "cartão deveria citar o motivo (idioma), veio: {card_err}"
        );
        assert!(
            !card_err.contains("descartada pela validação"),
            "mensagem genérica demais no cartão: {card_err}"
        );
        assert!(!card_err.contains("reuniao") && !card_err.contains("meeting"));

        // 2. Sem prévia: aviso da bandeja e pílula também nomeiam o motivo.
        let cases: &[(TextAiOp, &str, &str, &str)] = &[
            (TextAiOp::Corrigir, input, output, "idioma"),
            (
                TextAiOp::Formal,
                "tudo certo por aqui",
                "Claro! Aqui está o texto.",
                "respondeu em vez de reescrever",
            ),
            (TextAiOp::Corrigir, input, "   ", "vazio"),
            (
                TextAiOp::MaisCurto,
                "Não autorize o pagamento do contrato hoje, só depois da reunião.",
                "Não autorize o pagamento do contrato hoje, só depois da reunião e confira tudo com muita calma.",
                "maior que o original",
            ),
            (
                TextAiOp::TraduzirPt,
                "I think we should postpone the meeting until tomorrow morning.",
                "I think we should postpone the meeting until tomorrow morning.",
                "sem traduzir",
            ),
        ];
        for &(op, src, reply, expected_reason) in cases {
            let (t, notices, _) = tools(Ok(reply), false);
            t.0.process(&Port::new(Some(src)), op, None);
            let notice = last(&notices).text;
            assert!(
                notice.contains(expected_reason),
                "{op:?}: aviso esperava '{expected_reason}', veio: {notice}"
            );
            assert!(
                !notice.contains("descartada pela validação"),
                "{op:?}: aviso genérico demais: {notice}"
            );
            let pills = pill_notices(&t);
            assert_eq!(pills.len(), 1, "{op:?}");
            assert!(
                pills[0].contains(expected_reason),
                "{op:?}: pílula esperava '{expected_reason}', veio: {}",
                pills[0]
            );
        }
    }

    #[test]
    fn ask_ai_is_repeatable_with_same_prompt() {
        let (t, _, seen) = tools(Ok(FIXED), false);
        let asked = with_asker(&t, &[PROMPT]);
        // Repetir sem nada enviado ainda: abre o cartão.
        t.0.process_ask(&Port::new(Some(SOURCE)), true);
        t.0.process_ask(&Port::new(Some("outro texto aqui")), true);
        assert_eq!(asked.lock().expect("lock").len(), 1);
        let seen = seen.lock().expect("lock");
        assert!(seen[1].contains(PROMPT));
        assert!(user_of(&seen[1]).contains("outro texto aqui"));
    }

    #[test]
    fn ask_ai_keeps_the_last_five_prompts_in_memory() {
        let (t, _, _) = tools(Ok(FIXED), false);
        let asked = with_asker(&t, &["1", "2", "3", "4", "5", "6", "3", "7"]);
        for _ in 0..8 {
            t.0.process_ask(&Port::new(Some(SOURCE)), false);
        }
        assert_eq!(
            asked.lock().expect("lock")[7].history,
            ["2", "4", "5", "6", "3"]
        );
    }

    #[test]
    fn paste_as_empty_or_image_clipboard_pastes_nothing() {
        // 1. Clipboard completamente vazio: aviso curto, nada colado.
        let (t, notices, _) = tools(Ok(FIXED), false);
        let port = Port::new(None);
        *port.clipboard.borrow_mut() = ClipSnapshot::default();
        t.0.process_paste_as(&port, PasteFormat::PlainText);
        assert!(port.pasted.borrow().is_empty(), "não pode colar nada");
        let notice = last(&notices);
        assert!(notice.attention);
        assert!(!notice.text.is_empty());
        assert_eq!(pill_notices(&t).len(), 1);

        // 2. Clipboard só com imagem PNG (sem MIME de texto): aviso curto, nada colado e imagem intacta.
        let (t, notices, _) = tools(Ok(FIXED), false);
        let port = Port::new(None);
        let png = Arc::from([0x89u8, b'P', b'N', b'G'].as_slice());
        *port.clipboard.borrow_mut() =
            ClipSnapshot::from_parts(vec![("image/png".into(), Arc::clone(&png))]);
        t.0.process_paste_as(&port, PasteFormat::OneLine);
        assert!(port.pasted.borrow().is_empty(), "não pode colar imagem");
        let notice = last(&notices);
        assert!(notice.attention);
        assert!(!notice.text.is_empty());
        assert_eq!(pill_notices(&t).len(), 1);
        assert_eq!(port.clipboard.borrow().bytes(), png.len());
    }

    /// Ordem de uma colagem: oferta, foco de volta, Ctrl+V, espera e só então a restauração.
    const PASTE_ORDER: [&str; 5] = [
        "offer:uma linha",
        "focus",
        "ctrl+v",
        "wait:600",
        "offer:uma\nlinha",
    ];

    fn port_with(text: &str) -> Port {
        let port = Port::new(None);
        *port.clipboard.borrow_mut() = ClipSnapshot::text_only(text);
        port
    }

    #[test]
    fn paste_as_uses_same_path_as_snippets() {
        let (t, _, _) = tools(Ok(FIXED), false);
        let paste_as = port_with("uma\nlinha");
        t.0.process_paste_as(&paste_as, PasteFormat::OneLine);
        let snippet = port_with("uma\nlinha");
        t.0.process_snippet(&snippet, "uma linha", Vec::new());
        assert_eq!(*paste_as.events.borrow(), PASTE_ORDER);
        assert_eq!(*snippet.events.borrow(), PASTE_ORDER);
    }

    #[test]
    fn paste_waits_for_overlay_to_release_focus() {
        let (t, notices, _) = tools(Ok(FIXED), false);
        let port = port_with("uma\nlinha");
        port.focus.hold();
        let gate = Arc::clone(&port.focus);
        let overlay = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            gate.release();
        });
        let started = std::time::Instant::now();
        // `Port::send_combo` falha o teste se o menu ainda estiver com o teclado.
        t.0.process_paste_as(&port, PasteFormat::OneLine);
        assert!(started.elapsed() >= Duration::from_millis(50));
        assert_eq!(*port.pasted.borrow(), ["uma linha"]);
        assert!(!last(&notices).attention);
        overlay.join().expect("overlay");
    }

    #[test]
    fn restore_happens_after_paste_delivered() {
        let (t, notices, _) = tools(Ok(FIXED), false);
        let port = port_with("uma\nlinha");
        t.0.process_paste_as(&port, PasteFormat::OneLine);
        assert_eq!(*port.events.borrow(), PASTE_ORDER);

        // O teclado não volta: nada é colado, não é "ok" e o clipboard volta ao que era.
        let mut port = port_with("uma\nlinha");
        port.focus_timeout = Duration::from_millis(20);
        port.focus.hold();
        t.0.process_paste_as(&port, PasteFormat::OneLine);
        assert!(port.pasted.borrow().is_empty());
        assert!(last(&notices).attention);
        assert_eq!(port.clipboard.borrow().text(), Some("uma\nlinha"));
    }

    #[test]
    fn paste_as_converts_and_restores_original_clipboard() {
        let (t, notices, _) = tools(Ok(FIXED), false);
        let port = Port::new(None);
        let original = ClipSnapshot::from_parts(vec![
            (
                "text/plain;charset=utf-8".into(),
                Arc::from("https://exemplo.com/a?x=1&utm_source=abc&ref=top".as_bytes()),
            ),
            (
                "text/html".into(),
                Arc::from("<a href=\"https://exemplo.com/a\">link</a>".as_bytes()),
            ),
        ]);
        *port.clipboard.borrow_mut() = original.clone();
        t.0.process_paste_as(&port, PasteFormat::CleanUrl);
        assert_eq!(*port.pasted.borrow(), ["https://exemplo.com/a?x=1"]);
        // O clipboard anterior (inclusive o text/html!) foi restaurado intacto.
        assert_eq!(*port.clipboard.borrow(), original);
        assert!(!last(&notices).attention);

        // PlainText cola somente text/plain (sem text/html) e restaura o HTML depois.
        let (t, notices, _) = tools(Ok(FIXED), false);
        let port = Port::new(None);
        let rich = ClipSnapshot::from_parts(vec![
            (
                "text/plain;charset=utf-8".into(),
                Arc::from("Olá mundo".as_bytes()),
            ),
            ("text/html".into(), Arc::from("<b>Olá mundo</b>".as_bytes())),
        ]);
        *port.clipboard.borrow_mut() = rich.clone();
        t.0.process_paste_as(&port, PasteFormat::PlainText);
        assert_eq!(*port.pasted.borrow(), ["Olá mundo"]);
        assert!(
            !port.pasted_mimes.borrow()[0]
                .iter()
                .any(|m| m == "text/html"),
            "PlainText não pode oferecer text/html durante o Ctrl+V"
        );
        assert_eq!(*port.clipboard.borrow(), rich);
        assert!(!last(&notices).attention);

        // Tabela inconsistente: recusa com aviso, nada colado e clipboard preservado.
        let (t, notices, _) = tools(Ok(FIXED), false);
        let port = Port::new(None);
        *port.clipboard.borrow_mut() = ClipSnapshot::text_only("a\tb\tc\n1\t2");
        t.0.process_paste_as(&port, PasteFormat::MarkdownTable);
        assert!(port.pasted.borrow().is_empty());
        assert!(last(&notices).attention);
        assert_eq!(pill_notices(&t).len(), 1);
        assert_eq!(port.clipboard.borrow().text(), Some("a\tb\tc\n1\t2"));
    }
}
