//! Janela do histórico de clipboard: surface layer-shell (camada overlay) na saída do cursor.
//!
//! Mesmo padrão do overlay do menu (D4/D5): uma surface por saída, só a que recebe
//! `wl_pointer.enter` sobrevive, e o painel é desenhado no centro dela com tiny-skia em shm.
//! Diferente do menu, a janela recebe teclado: `keyboard_interactivity = on_demand` **só**
//! depois de escolhida a saída e só enquanto ela existe; fechar destrói a surface e o foco
//! volta ao app anterior.
//!
//! Modo "frases" ([`ClipWindowHandle::open_snippets`]): a mesma busca e o mesmo teclado sobre
//! os nomes e a primeira linha das frases; Enter escolhe e, com `{perguntar:…}`, pede cada
//! resposta num campo antes de devolver [`ClipWindowEvent::Snippet`]. Esc fecha sem colar.
//!
//! Modo "prévia" ([`show_preview`]): um cartão junto ao cursor (a partir de [`PREVIEW_W`] px) com o
//! antes e o depois do Texto com IA. Enter cola, Ctrl+C copia, R refaz, M pede mais curto,
//! Esc cancela e ↑/↓ rolam. Teste manual: com `[text_ai] preview = true`, selecione um texto
//! num editor, escolha "Corrigir" no menu e confira cada tecla e botão.
//!
//! Teclas: digitar filtra; ↑/↓, PgUp/PgDn, Home/End escolhem; Enter cola; Shift+Enter cola
//! sem formatação (só `text/plain`); F alterna o favorito com a busca vazia; Esc, clique
//! direito ou clique fora do painel fecham. Nenhuma tecla, texto ou conteúdo vai para o log.
//!
//! Colar: a janela destrói a surface, espera o foco voltar (`wl_keyboard.leave` ou
//! [`FOCUS_WAIT`]) e só então manda [`ClipWindowEvent::Paste`]. O daemon chama [`paste`]:
//! `set_selection` pelo monitor de clipboard e o atalho do app pelo teclado virtual.
//!
//! Sem a janela aberta não há surface, buffer, timer nem thread além da do laço, que dorme em
//! `poll(2)` sem prazo. As miniaturas PNG são decodificadas numa thread que só vive enquanto a
//! janela está aberta.

use std::cell::{Cell, OnceCell};
use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, AsRawFd};
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState},
    delegate_compositor, delegate_keyboard, delegate_layer, delegate_output, delegate_pointer,
    delegate_registry, delegate_seat, delegate_shm,
    output::{OutputHandler, OutputState},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        Capability, SeatHandler, SeatState,
        keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers, RepeatInfo},
        pointer::{
            BTN_LEFT, BTN_RIGHT, PointerEvent, PointerEventKind, PointerHandler,
            cursor_shape::CursorShapeManager,
        },
    },
    shell::{
        WaylandSurface,
        wlr_layer::{
            Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
            LayerSurfaceConfigure,
        },
    },
    shm::{
        Shm, ShmHandler,
        slot::{Buffer, SlotPool},
    },
};
use tiny_skia::{
    Color, FillRule, FilterQuality, PathBuilder, Pixmap, PixmapPaint, Stroke, Transform,
};
use toolbox_core::clip_history::{Content, Entry, fold};
use toolbox_core::rewrite::MAX_INSTRUCTION_BYTES;
use toolbox_core::snippets::Snippet;
use toolbox_core::theme::{Rgba, Theme};
use toolbox_core::word_diff::changed_chars;
// Ponto único de troca da fonte: a Task 2 fornecerá a seleção por família do tema.
use toolbox_radial::{HeadingFace, MonoFace, Skin};
use wayland_client::{
    Connection, Dispatch, QueueHandle,
    globals::registry_queue_init,
    protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_shm, wl_surface},
};
use wayland_protocols::wp::{
    cursor_shape::v1::client::wp_cursor_shape_device_v1::{Shape, WpCursorShapeDeviceV1},
    fractional_scale::v1::client::{
        wp_fractional_scale_manager_v1 as fmanager, wp_fractional_scale_v1 as fscale,
    },
    presentation_time::client::{wp_presentation, wp_presentation_feedback as feedback},
    viewporter::client::{wp_viewport, wp_viewporter},
};

use crate::clip_widgets::{
    BUTTON_H, ButtonKind, ButtonState, Palette, PanelPlacement, SELECTED_ALPHA, button_style,
    button_width, draw_button, draw_mic_icon, field, fill_rect, fill_round, keycap, legible, over,
    paint, rounded, scrollbar, stroke_round, text as label_text,
};
pub use crate::clip_widgets::{
    HANDY_UNAVAILABLE_MSG, VOICE_CARD_MIC_HINT, VOICE_CARD_NO_SPEECH_MSG, VOICE_CARD_RECORDING_MSG,
    VOICE_CARD_TRANSCRIBE_DEADLINE, VoiceCardEvent, VoiceCardPort, VoiceCardSink,
};
use crate::clipboard::{ClipboardMonitor, SelectionContent};
use crate::keyboard::KeySink;

/// Espera máxima pela devolução do foco depois de fechar para colar.
pub const FOCUS_WAIT: Duration = Duration::from_millis(150);
/// Espera máxima pela confirmação do `set_selection` antes do atalho.
pub const SELECTION_WAIT: Duration = Duration::from_millis(500);
/// Sem `wl_pointer.enter` neste prazo após o último configure, a abertura é cancelada.
const ENTER_DEADLINE: Duration = Duration::from_millis(300);
/// Prazo antes do primeiro configure (compositor ocupado).
const CONFIGURE_DEADLINE: Duration = Duration::from_millis(1000);
/// A busca olha só o começo de cada texto (os textos chegam a 2 MiB).
const SEARCH_PREFIX_BYTES: usize = 64 * 1024;
/// Largura do cartão de prévia.
const PREVIEW_W: f32 = 560.0;
/// Opacidade do destaque na linha sob o ponteiro.
const HOVER_ALPHA: f32 = 0.08;
/// Maior largura do cartão de prévia, para as fontes largas.
const PREVIEW_MAX_W: f32 = 900.0;
/// Vão entre os botões de um cartão.
const BUTTON_GAP: f32 = 6.0;
/// Altura do cartão de prévia: segue o texto, entre estes limites.
const PREVIEW_MIN_H: f32 = 180.0;
const PREVIEW_H: f32 = 360.0;
/// Largura do botão quadrado de microfone no cartão de prévia.
const MIC_BTN_W: f32 = 36.0;
/// Altura da faixa de status/dica de voz acima do rodapé do cartão de prévia.
const VOICE_BAR_H: f32 = 26.0;
/// Cor do botão de microfone enquanto grava pelo Handy.
const RECORDING_COLOR: Rgba = Rgba::new(220, 68, 68, 255);
/// Cabeçalho (título) de toda janela.
const HEADER_H: f32 = 40.0;
/// Rodapé dos cartões, com os botões.
const CARD_FOOTER_H: f32 = 52.0;
/// Faixa dos cabeçalhos ANTES e DEPOIS.
const COLUMN_HEAD_H: f32 = 26.0;
const LINE_H: f32 = 19.0;
/// Corte de cada coluna do cartão.
const PREVIEW_MAX_BYTES: usize = 16 * 1024;
/// Maior resposta digitada num `{perguntar:…}`.
const ASK_MAX_BYTES: usize = 4 * 1024;
/// Prévia de uma linha: o bastante para encher a largura do painel.
const PREVIEW_CHARS: usize = 240;
/// Fundo do removido e do inserido na prévia: as cores do "Ver diferenças" do Estúdio.
/// Força do fundo das partes que saem e entram no diff; as cores vêm do tema (`window.danger`
/// e `window.ok`).
const DIFF_REMOVED_ALPHA: f32 = 0.25;
const DIFF_ADDED_ALPHA: f32 = 0.22;
/// Altura do cartão "Pedir à IA".
const PROMPT_H: f32 = 208.0;
/// Topo do campo do "Pedir à IA".
const PROMPT_FIELD_Y: f32 = 108.0;
/// Altura do cartão de uma pergunta `{perguntar:}` e topo do campo dele.
const ASK_H: f32 = 172.0;
const ASK_FIELD_Y: f32 = 72.0;
/// O que a janela devolve ao daemon. O `Debug` nunca expõe textos digitados ou ditados.
#[derive(Clone, PartialEq)]
pub enum ClipWindowEvent {
    /// Primeiro quadro do painel apresentado; latência desde o `open`.
    Shown { first_frame_ms: f64 },
    /// A janela recebeu o foco do teclado (on_demand concedido pelo compositor).
    Focused,
    /// O usuário escolheu uma entrada. A surface já foi destruída e o foco já voltou
    /// (`focus_returned`) ou o prazo [`FOCUS_WAIT`] acabou.
    Paste {
        id: u64,
        /// Shift+Enter: só `text/plain`.
        plain: bool,
        /// O `app_hint` passado ao `open` (o app que recebe a colagem).
        app_hint: Option<String>,
        focus_returned: bool,
    },
    /// "Colar em sequência": os ids marcados, na ordem marcada. Como no `Paste`, a surface já
    /// foi destruída.
    Sequence {
        ids: Vec<u64>,
        app_hint: Option<String>,
        focus_returned: bool,
    },
    /// Frase escolhida e respondida. Como no `Paste`, a surface já foi destruída.
    Snippet {
        name: String,
        answers: Answers,
        focus_returned: bool,
    },
    /// Escolha no cartão de prévia (Esc e clique fora dão [`ClipWindowEvent::Closed`]).
    Preview {
        choice: PreviewChoice,
        focus_returned: bool,
    },
    /// Escolha no cartão de prévia com refinamento por voz: inclui o texto final mostrado.
    PreviewVoice {
        choice: PreviewChoice,
        text: String,
        focus_returned: bool,
    },
    /// Favorito alternado na janela; o daemon aplica no histórico.
    ToggleFavorite { id: u64 },
    /// Pedido digitado no cartão "Pedir à IA" (um só item em `answers`).
    Prompt {
        answers: Answers,
        focus_returned: bool,
    },
    /// Fechada sem escolha (Esc, clique fora, foco perdido, erro).
    Closed,
    /// Falha da integração (a janela fecha e a thread segue viva).
    Error(String),
}

impl std::fmt::Debug for ClipWindowEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Shown { first_frame_ms } => f
                .debug_struct("Shown")
                .field("first_frame_ms", first_frame_ms)
                .finish(),
            Self::Focused => f.write_str("Focused"),
            Self::Paste {
                id,
                plain,
                app_hint,
                focus_returned,
            } => f
                .debug_struct("Paste")
                .field("id", id)
                .field("plain", plain)
                .field("app_hint", app_hint)
                .field("focus_returned", focus_returned)
                .finish(),
            Self::Sequence {
                ids,
                app_hint,
                focus_returned,
            } => f
                .debug_struct("Sequence")
                .field("ids", ids)
                .field("app_hint", app_hint)
                .field("focus_returned", focus_returned)
                .finish(),
            Self::Snippet {
                name,
                answers,
                focus_returned,
            } => f
                .debug_struct("Snippet")
                .field("name", name)
                .field("answers", answers)
                .field("focus_returned", focus_returned)
                .finish(),
            Self::Preview {
                choice,
                focus_returned,
            } => f
                .debug_struct("Preview")
                .field("choice", choice)
                .field("focus_returned", focus_returned)
                .finish(),
            Self::PreviewVoice {
                choice,
                text,
                focus_returned,
            } => f
                .debug_struct("PreviewVoice")
                .field("choice", choice)
                .field("bytes", &text.len())
                .field("focus_returned", focus_returned)
                .finish(),
            Self::ToggleFavorite { id } => {
                f.debug_struct("ToggleFavorite").field("id", id).finish()
            }
            Self::Prompt {
                answers,
                focus_returned,
            } => f
                .debug_struct("Prompt")
                .field("answers", answers)
                .field("focus_returned", focus_returned)
                .finish(),
            Self::Closed => f.write_str("Closed"),
            Self::Error(msg) => f.debug_tuple("Error").field(msg).finish(),
        }
    }
}

/// Uma frase na lista.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnippetItem {
    pub name: String,
    pub first_line: String,
    pub asks: Vec<String>,
}

impl SnippetItem {
    pub fn new(snippet: &Snippet) -> Self {
        Self {
            name: snippet.name.clone(),
            first_line: preview(snippet.text.lines().next().unwrap_or_default()),
            asks: toolbox_core::snippets::ask_labels(&snippet.text),
        }
    }
}

/// Respostas dos `{perguntar:…}`. O `Debug` não mostra o que foi digitado.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Answers(pub Vec<String>);

impl std::fmt::Debug for Answers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Answers({})", self.0.len())
    }
}

/// O que o cartão de prévia mostra. O `Debug` não mostra os textos.
#[derive(Clone, PartialEq, Eq)]
pub struct PreviewCard {
    pub title: String,
    pub before: String,
    /// O resultado, ou a mensagem curta do erro.
    pub after: Result<String, String>,
}

impl std::fmt::Debug for PreviewCard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreviewCard")
            .field("ok", &self.after.is_ok())
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewChoice {
    Paste,
    Copy,
    Redo,
    Shorter,
    Cancel,
}

/// Callback que aplica uma instrução falada sobre o texto atual da prévia.
/// Recebe `(texto_na_previa_agora, fala, cancel)` e devolve `Ok(novo_texto)` ou `Err(mensagem)`.
/// O `cancel` é a MESMA flag que a janela sinaliza ao fechar: quem refina a repassa ao provedor
/// em vez de copiar o valor, para que fechar interrompa a chamada em andamento.
pub type VoiceCardRefiner =
    Arc<dyn Fn(&str, &str, &Arc<AtomicBool>) -> Result<String, String> + Send + Sync>;

/// Resultado do cartão de prévia com refinamento por voz: a escolha e o texto final mostrado.
#[derive(Clone, PartialEq, Eq)]
pub struct VoicePreviewOutcome {
    pub choice: PreviewChoice,
    pub text: String,
}

impl std::fmt::Debug for VoicePreviewOutcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VoicePreviewOutcome")
            .field("choice", &self.choice)
            .field("bytes", &self.text.len())
            .finish()
    }
}

/// Permite encerrar externamente o cartão de prévia por voz (ex.: pausa/bloqueio da sessão),
/// sem polling: envia `Command::Close` e acorda o laço da janela.
#[derive(Clone)]
pub struct VoicePreviewCloser {
    commands: Sender<Command>,
    wake: Arc<UnixStream>,
}

impl std::fmt::Debug for VoicePreviewCloser {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VoicePreviewCloser").finish_non_exhaustive()
    }
}

impl VoicePreviewCloser {
    pub fn close(&self) {
        let _ = self.commands.send(Command::Close);
        let mut wake = &*self.wake;
        let _ = wake.write_all(&[1]);
    }
}

/// Mostra o cartão de prévia com o botão de microfone para refinar por voz.
/// Bloqueia até a escolha do usuário (sem polling).
pub fn voice_card_show_preview(
    card: PreviewCard,
    theme: &Theme,
    voice: Arc<dyn VoiceCardPort>,
    refine: VoiceCardRefiner,
) -> io::Result<VoicePreviewOutcome> {
    voice_card_show_preview_cancellable(card, theme, voice, refine, |_| {})
}

/// Como [`voice_card_show_preview`], entregando um [`VoicePreviewCloser`] logo ao abrir para o
/// chamador encerrar a prévia se o contexto da sessão mudar (ex.: bloqueio/suspensão).
pub fn voice_card_show_preview_cancellable(
    card: PreviewCard,
    theme: &Theme,
    voice: Arc<dyn VoiceCardPort>,
    refine: VoiceCardRefiner,
    on_open: impl FnOnce(VoicePreviewCloser),
) -> io::Result<VoicePreviewOutcome> {
    let fallback = card.after.clone().unwrap_or_default();
    let (tx, rx) = mpsc::channel();
    let window = ClipWindowHandle::spawn(tx)?;
    on_open(VoicePreviewCloser {
        commands: window.commands.clone(),
        wake: Arc::new(window.wake.try_clone()?),
    });
    window.set_theme(theme);
    window.send(Command::OpenPreviewVoice(
        card,
        voice,
        refine,
        Instant::now(),
    ));
    for event in &rx {
        match event {
            ClipWindowEvent::PreviewVoice { choice, text, .. } => {
                return Ok(VoicePreviewOutcome { choice, text });
            }
            ClipWindowEvent::Preview { choice, .. } => {
                return Ok(VoicePreviewOutcome {
                    choice,
                    text: fallback,
                });
            }
            ClipWindowEvent::Closed => {
                return Ok(VoicePreviewOutcome {
                    choice: PreviewChoice::Cancel,
                    text: fallback,
                });
            }
            ClipWindowEvent::Error(message) => return Err(io::Error::other(message)),
            _ => {}
        }
    }
    Err(io::Error::other(
        "a janela de prévia por voz terminou sem resposta",
    ))
}

/// Mostra o cartão numa conexão própria e bloqueia até a escolha (sem polling): chame de uma
/// thread de trabalho. Nada fica aberto depois.
pub fn show_preview(card: PreviewCard, theme: &Theme) -> io::Result<PreviewChoice> {
    show_preview_with(card, theme, None)
}

/// Como [`show_preview`], encerrando como cancelado se o usuário não responder até `deadline`.
/// Usado no "Editar por voz" para responder ao hook antes do prazo do Handy.
pub fn show_preview_until(
    card: PreviewCard,
    theme: &Theme,
    deadline: Instant,
) -> io::Result<PreviewChoice> {
    show_preview_with(card, theme, Some(deadline))
}

fn show_preview_with(
    card: PreviewCard,
    theme: &Theme,
    deadline: Option<Instant>,
) -> io::Result<PreviewChoice> {
    let (tx, rx) = mpsc::channel();
    let window = ClipWindowHandle::spawn(tx)?;
    window.set_theme(theme);
    window.send(Command::OpenPreview(card, Instant::now()));
    loop {
        let event = match deadline {
            Some(until) => match rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(event) => event,
                Err(mpsc::RecvTimeoutError::Timeout) => return Ok(PreviewChoice::Cancel),
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            },
            None => match rx.recv() {
                Ok(event) => event,
                Err(_) => break,
            },
        };
        match event {
            ClipWindowEvent::Preview { choice, .. } => return Ok(choice),
            ClipWindowEvent::Closed => return Ok(PreviewChoice::Cancel),
            ClipWindowEvent::Error(message) => return Err(io::Error::other(message)),
            _ => {}
        }
    }
    Err(io::Error::other("a janela de prévia terminou sem resposta"))
}

/// O que o cartão "Pedir à IA" mostra. O `Debug` não mostra os textos.
#[derive(Clone, PartialEq, Eq)]
pub struct PromptCard {
    /// O texto pego; o cartão mostra só o começo.
    pub text: String,
    /// Pedidos anteriores, do mais antigo ao mais recente (↑/↓).
    pub history: Vec<String>,
}

impl std::fmt::Debug for PromptCard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PromptCard")
            .field("history", &self.history.len())
            .finish_non_exhaustive()
    }
}

/// Mostra o cartão "Pedir à IA" e bloqueia como [`show_preview`]. `None` = cancelado.
/// Teste manual: selecione um texto, escolha "Pedir à IA" no menu, digite e dê Enter.
pub fn show_prompt(card: PromptCard, theme: &Theme) -> io::Result<Option<String>> {
    let (tx, rx) = mpsc::channel();
    let window = ClipWindowHandle::spawn(tx)?;
    window.set_theme(theme);
    window.send(Command::OpenPrompt(card, Instant::now()));
    for event in &rx {
        match event {
            ClipWindowEvent::Prompt { answers, .. } => return Ok(answers.0.into_iter().next()),
            ClipWindowEvent::Closed => return Ok(None),
            ClipWindowEvent::Error(message) => return Err(io::Error::other(message)),
            _ => {}
        }
    }
    Err(io::Error::other("o cartão do pedido terminou sem resposta"))
}

// ------------------------------------------------------------------------------ colagem

/// Atalho de colar no app: Ctrl+Shift+V nos terminais configurados (mesma regra do ditado:
/// `app_id` igual sem diferenciar maiúsculas), Ctrl+V nos demais.
pub fn paste_combo(app_id: Option<&str>, terminal_apps: &[String]) -> &'static str {
    match app_id {
        Some(app)
            if !app.is_empty() && terminal_apps.iter().any(|t| t.eq_ignore_ascii_case(app)) =>
        {
            "ctrl+shift+v"
        }
        _ => "ctrl+v",
    }
}

/// Conteúdo oferecido para uma entrada: texto com todos os aliases, ou só `text/plain` com
/// `plain`; imagem sempre como foi guardada.
pub fn selection_for(content: &Content, plain: bool) -> SelectionContent {
    match content {
        Content::Text(text) if plain => SelectionContent::plain_text(text),
        Content::Text(text) => SelectionContent::text(text),
        Content::Image { mime, data } => SelectionContent::image(mime, Arc::clone(data)),
    }
}

/// Cola `content` no app em foco: `set_selection` (espera o compositor confirmar) e depois o
/// atalho do app. Chamar depois de [`ClipWindowEvent::Paste`], com o foco já devolvido.
pub fn paste(
    monitor: &ClipboardMonitor,
    keys: &dyn KeySink,
    content: &Content,
    plain: bool,
    app_id: Option<&str>,
    terminal_apps: &[String],
) -> io::Result<()> {
    monitor.set_selection(selection_for(content, plain), SELECTION_WAIT)?;
    keys.send_combo(paste_combo(app_id, terminal_apps))
}

// ------------------------------------------------------------------------------ modelo puro

#[derive(Clone)]
enum ItemKind {
    Snippet {
        item: SnippetItem,
        folded: String,
    },
    Text {
        /// Uma linha, espaços colapsados, até [`PREVIEW_CHARS`].
        preview: String,
        /// Começo do texto já dobrado (minúsculas sem acento), calculado na 1ª busca.
        folded: Option<String>,
        full: Arc<str>,
        lines: usize,
    },
    Image {
        mime: String,
        data: Arc<[u8]>,
        dims: Option<(u32, u32)>,
    },
}

#[derive(Clone)]
struct Item {
    id: u64,
    kind: ItemKind,
    app: Option<String>,
    used_ms: u64,
    bytes: usize,
    favorite: bool,
}

impl Item {
    fn from_entry(entry: Entry) -> Self {
        let bytes = entry.content.len();
        let kind = match entry.content {
            Content::Text(text) => ItemKind::Text {
                preview: preview(&text),
                folded: None,
                lines: text.lines().count().max(1),
                full: Arc::from(text),
            },
            Content::Image { mime, data } => ItemKind::Image {
                dims: image_dims(&mime, &data),
                mime,
                data,
            },
        };
        Self {
            id: entry.id,
            kind,
            app: entry.app,
            used_ms: entry.used_ms,
            bytes,
            favorite: entry.favorite,
        }
    }
}

/// Primeira parte do texto numa linha só (quebras e tabulações viram um espaço).
fn preview(text: &str) -> String {
    let mut out = String::new();
    let mut count = 0;
    for word in text.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
            count += 1;
        }
        for c in word.chars() {
            if count >= PREVIEW_CHARS {
                return out;
            }
            out.push(c);
            count += 1;
        }
    }
    out
}

/// Largura e altura de um PNG pelo cabeçalho IHDR, sem decodificar.
pub(crate) fn image_dims(mime: &str, data: &[u8]) -> Option<(u32, u32)> {
    const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
    if mime != "image/png" || data.len() < 24 || &data[..8] != SIGNATURE || &data[12..16] != b"IHDR"
    {
        return None;
    }
    let w = u32::from_be_bytes([data[16], data[17], data[18], data[19]]);
    let h = u32::from_be_bytes([data[20], data[21], data[22], data[23]]);
    (w > 0 && h > 0).then_some((w, h))
}

/// Ação de um botão de cartão (escolha final ou o microfone de refinamento por voz).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CardAction {
    Choice(PreviewChoice),
    Mic,
}

/// Estado do botão de microfone na prévia do Editar por voz.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
enum VoiceCardState {
    #[default]
    Idle,
    Starting,
    Recording,
    Transcribing,
    Refining,
    Error(String),
}

impl VoiceCardState {
    fn is_handy_active(&self) -> bool {
        matches!(self, Self::Starting | Self::Recording | Self::Transcribing)
    }

    fn is_busy(&self) -> bool {
        matches!(
            self,
            Self::Starting | Self::Recording | Self::Transcribing | Self::Refining
        )
    }
}

/// Estado da lista: busca, filtro, seleção e rolagem. Sem Wayland.
struct View {
    items: Vec<Item>,
    query: String,
    /// Índices em `items`, na ordem mostrada.
    filtered: Vec<usize>,
    /// Posição em `filtered`.
    selected: usize,
    /// Primeira linha visível (posição em `filtered`).
    scroll: usize,
    /// Modo "frases".
    snippets: bool,
    /// Itens marcados para colar em sequência, na ordem marcada (ids do histórico).
    seq_marks: Vec<u64>,
    /// Perguntas em andamento de uma frase.
    ask: Option<Ask>,
    /// Fonte dos trechos, só no modo "frases".
    mono: Option<MonoFace>,
    /// Modo "prévia".
    preview: Option<Preview>,
    /// Modo "Pedir à IA".
    prompt: Option<Prompt>,
    /// Botão sob o ponteiro e botão apertado (cartões).
    hot: Option<CardAction>,
    pressed: Option<CardAction>,
    /// O ponteiro está sobre a estrela da linha em hover.
    star_hover: bool,
    /// Fonte dos títulos, carregada no primeiro desenho.
    heading: OnceCell<Option<HeadingFace>>,
}

struct Prompt {
    card: PromptCard,
    input: String,
    /// O que estava sendo digitado antes de andar pelo histórico.
    draft: String,
    /// Posição no histórico; `history.len()` é o rascunho.
    at: usize,
}

struct Preview {
    card: PreviewCard,
    /// O que mudou em cada coluna ([`changed_chars`]); vazio sem resultado.
    changed: (Vec<bool>, Vec<bool>),
    /// Primeira linha mostrada nas duas colunas.
    scroll: usize,
    /// Maior rolagem útil, medida no último desenho (a quebra depende da fonte).
    max_scroll: Cell<usize>,
    /// Medidas do cartão, pelo conteúdo e pela fonte ([`View::fit`]).
    width: f32,
    height: f32,
    /// `true` quando este cartão oferece o botão de microfone (Editar por voz).
    voice_enabled: bool,
    voice_state: VoiceCardState,
}

impl Preview {
    /// Texto e destaque (erro ou gravação ativa) da faixa de voz acima do rodapé.
    fn voice_bar_text(&self, mic_hover: bool) -> (&str, bool) {
        match &self.voice_state {
            VoiceCardState::Starting => ("Iniciando gravação…", false),
            VoiceCardState::Recording => (VOICE_CARD_RECORDING_MSG, true),
            VoiceCardState::Transcribing => ("Processando fala…", false),
            VoiceCardState::Refining => ("Aplicando ajuste…", false),
            VoiceCardState::Error(msg) => (msg.as_str(), true),
            VoiceCardState::Idle => (VOICE_CARD_MIC_HINT, mic_hover),
        }
    }

    /// Atualiza a coluna DEPOIS com o resultado refinado, preservando `before` (original).
    fn apply_refined(&mut self, mut refined: String) {
        refined.truncate(prefix(&refined, PREVIEW_MAX_BYTES).len());
        self.changed = changed_chars(&self.card.before, &refined);
        self.card.after = Ok(refined);
        self.scroll = 0;
        self.max_scroll.set(usize::MAX);
        self.voice_state = VoiceCardState::Idle;
    }
}

struct Ask {
    /// Índice em `items`.
    item: usize,
    answers: Vec<String>,
    input: String,
}

/// O que o Enter produz.
#[derive(Debug, PartialEq, Eq)]
enum Submit {
    Nothing,
    /// Há uma pergunta na tela.
    Asking,
    Entry(u64),
    Snippet {
        name: String,
        answers: Answers,
    },
    Prompt(Answers),
}

impl View {
    fn new(entries: Vec<Entry>) -> Self {
        let mut view = Self {
            items: entries.into_iter().map(Item::from_entry).collect(),
            query: String::new(),
            filtered: Vec::new(),
            selected: 0,
            scroll: 0,
            snippets: false,
            seq_marks: Vec::new(),
            ask: None,
            mono: None,
            preview: None,
            prompt: None,
            hot: None,
            pressed: None,
            star_hover: false,
            heading: OnceCell::new(),
        };
        view.refilter(None);
        view
    }

    /// Lista de frases; com `ask`, já nas perguntas daquela frase.
    fn snippets(snippets: Vec<SnippetItem>, ask: Option<&str>) -> Self {
        let mut view = Self::new(Vec::new());
        view.snippets = true;
        view.mono = MonoFace::load();
        view.items = snippets
            .into_iter()
            .enumerate()
            .map(|(i, item)| Item {
                id: i as u64,
                kind: ItemKind::Snippet {
                    folded: fold(&format!("{}\n{}", item.name, item.first_line)),
                    item,
                },
                app: None,
                used_ms: 0,
                bytes: 0,
                favorite: false,
            })
            .collect();
        view.refilter(None);
        if let Some(name) = ask
            && let Some(pos) = view.filtered.iter().position(|&i| {
                matches!(&view.items[i].kind, ItemKind::Snippet { item, .. } if item.name == name)
            })
        {
            view.selected = pos;
            view.submit();
        }
        view
    }

    fn favorites(&self) -> bool {
        !self.snippets && self.prompt.is_none()
    }

    fn prompt(mut card: PromptCard) -> Self {
        card.text
            .truncate(prefix(&card.text, PREVIEW_MAX_BYTES).len());
        let mut view = Self::new(Vec::new());
        view.prompt = Some(Prompt {
            at: card.history.len(),
            card,
            input: String::new(),
            draft: String::new(),
        });
        view
    }

    fn preview(card: PreviewCard) -> Self {
        Self::preview_mode(card, false)
    }

    fn preview_voice(card: PreviewCard) -> Self {
        Self::preview_mode(card, true)
    }

    fn preview_mode(mut card: PreviewCard, voice_enabled: bool) -> Self {
        // O cartão é para conferir, não para ler um livro (a IA aceita até 8 KiB).
        let cut = |text: &mut String| text.truncate(prefix(text, PREVIEW_MAX_BYTES).len());
        cut(&mut card.before);
        if let Ok(after) = &mut card.after {
            cut(after);
        }
        let changed = card
            .after
            .as_ref()
            .map(|after| changed_chars(&card.before, after))
            .unwrap_or_default();
        let mut view = Self::new(Vec::new());
        view.preview = Some(Preview {
            changed,
            card,
            scroll: 0,
            max_scroll: Cell::new(usize::MAX),
            width: PREVIEW_W,
            height: PREVIEW_H,
            voice_enabled,
            voice_state: VoiceCardState::Idle,
        });
        view
    }

    /// Ajusta o cartão de prévia: a largura aos botões e a altura ao texto.
    fn fit(&mut self, skin: &Skin) {
        let buttons = card_buttons(
            self,
            &Geometry::preview(f32::MAX, f32::MAX, (0.0, 0.0)),
            skin,
        );
        let needed: f32 = buttons
            .iter()
            .map(|b| {
                let w = if b.action == CardAction::Mic {
                    MIC_BTN_W
                } else {
                    button_width(skin, b.label, Some(b.key))
                };
                w + BUTTON_GAP
            })
            .sum::<f32>()
            + 2.0 * PAD;
        let Some(preview) = &mut self.preview else {
            return;
        };
        preview.width = needed.ceil().clamp(PREVIEW_W, PREVIEW_MAX_W);
        let inner = preview.width / 2.0 - 2.0 * PAD;
        let lines = |text: &str| wrap(skin, text, 13.0, inner).len();
        let after = match &preview.card.after {
            Ok(after) => lines(after),
            // O ícone de erro ocupa duas linhas.
            Err(message) => lines(message) + 3,
        };
        let longest = lines(&preview.card.before).max(after);
        let voice_bar = if preview.voice_enabled {
            VOICE_BAR_H
        } else {
            0.0
        };
        preview.height =
            (HEADER_H + COLUMN_HEAD_H + longest as f32 * LINE_H + PAD + voice_bar + CARD_FOOTER_H)
                .clamp(PREVIEW_MIN_H, PREVIEW_H + voice_bar);
    }

    fn action_state(&self, action: CardAction) -> ButtonState {
        if !self.allows_action(action) {
            ButtonState::Disabled
        } else if self.pressed == Some(action) && self.hot == Some(action) {
            ButtonState::Pressed
        } else if self.hot == Some(action) {
            ButtonState::Hover
        } else {
            ButtonState::Idle
        }
    }

    /// `true` se o botão sob o ponteiro mudou (redesenhar).
    fn hover_button(&mut self, over: Option<CardAction>) -> bool {
        std::mem::replace(&mut self.hot, over) != over
    }

    fn press_button(&mut self, over: Option<CardAction>) {
        self.hot = over;
        self.pressed = over.filter(|&action| self.allows_action(action));
    }

    /// O clique vale se soltou no mesmo botão em que apertou.
    fn release_button(&mut self, over: Option<CardAction>) -> Option<CardAction> {
        self.pressed.take().filter(|&action| over == Some(action))
    }

    fn allows_action(&self, action: CardAction) -> bool {
        match action {
            CardAction::Choice(choice) => self.allows(choice),
            CardAction::Mic => self.preview.as_ref().is_some_and(|p| {
                p.voice_enabled
                    && p.card.after.is_ok()
                    && matches!(
                        p.voice_state,
                        VoiceCardState::Idle | VoiceCardState::Recording | VoiceCardState::Error(_)
                    )
            }),
        }
    }

    /// Sem resultado não há o que colar nem copiar; sem pedido não há o que enviar.
    fn allows(&self, choice: PreviewChoice) -> bool {
        if let Some(prompt) = &self.prompt {
            return choice != PreviewChoice::Paste || !prompt.input.trim().is_empty();
        }
        if self.ask.is_some() {
            return true;
        }
        if let Some(preview) = &self.preview
            && preview.voice_state.is_busy()
            && choice != PreviewChoice::Cancel
        {
            return false;
        }
        match choice {
            PreviewChoice::Paste | PreviewChoice::Copy => {
                self.preview.as_ref().is_some_and(|p| p.card.after.is_ok())
            }
            _ => true,
        }
    }

    fn preview_key(&self, keysym: Keysym, mods: &Modifiers) -> KeyAction {
        let plain = !(mods.ctrl || mods.alt || mods.logo);
        let choice = match keysym {
            Keysym::Escape => return KeyAction::Close,
            Keysym::Up | Keysym::KP_Up => return KeyAction::Move(-1),
            Keysym::Down | Keysym::KP_Down => return KeyAction::Move(1),
            Keysym::Return | Keysym::KP_Enter => PreviewChoice::Paste,
            Keysym::c | Keysym::C if mods.ctrl => PreviewChoice::Copy,
            Keysym::r | Keysym::R if plain => PreviewChoice::Redo,
            Keysym::m | Keysym::M if plain => PreviewChoice::Shorter,
            _ => return KeyAction::None,
        };
        if self.allows(choice) {
            KeyAction::Choose(choice)
        } else {
            KeyAction::None
        }
    }

    /// Enter (ou clique) na seleção.
    fn submit(&mut self) -> Submit {
        if let Some(prompt) = &self.prompt {
            let text = prompt.input.trim();
            return if text.is_empty() {
                Submit::Nothing
            } else {
                Submit::Prompt(Answers(vec![text.to_owned()]))
            };
        }
        if let Some(ask) = &mut self.ask {
            ask.answers.push(std::mem::take(&mut ask.input));
        }
        let index = match &self.ask {
            Some(ask) => ask.item,
            None => match self.filtered.get(self.selected) {
                Some(&index) => index,
                None => return Submit::Nothing,
            },
        };
        let ItemKind::Snippet { item, .. } = &self.items[index].kind else {
            return Submit::Entry(self.items[index].id);
        };
        let answered = self.ask.as_ref().map_or(0, |ask| ask.answers.len());
        if answered < item.asks.len() {
            self.ask.get_or_insert(Ask {
                item: index,
                answers: Vec::new(),
                input: String::new(),
            });
            return Submit::Asking;
        }
        Submit::Snippet {
            name: item.name.clone(),
            answers: Answers(self.ask.take().map_or_else(Vec::new, |ask| ask.answers)),
        }
    }

    /// Mesma regra do `ClipHistory::search`: textos que contêm a busca (sem diferenciar
    /// maiúsculas e acentos), imagens só com a busca vazia; favoritos primeiro, depois a
    /// ordem do snapshot (recência). Mantém selecionado o item `keep`, se ainda aparecer.
    fn refilter(&mut self, keep: Option<u64>) {
        let needle = fold(self.query.trim());
        let mut hits = Vec::new();
        for (i, item) in self.items.iter_mut().enumerate() {
            let hit = match &mut item.kind {
                ItemKind::Text { folded, full, .. } => {
                    needle.is_empty()
                        || folded
                            .get_or_insert_with(|| fold(prefix(full, SEARCH_PREFIX_BYTES)))
                            .contains(&needle)
                }
                ItemKind::Image { .. } => needle.is_empty(),
                ItemKind::Snippet { folded, .. } => folded.contains(&needle),
            };
            if hit {
                hits.push(i);
            }
        }
        hits.sort_by_key(|&i| !self.items[i].favorite);
        self.filtered = hits;
        self.selected = keep
            .and_then(|id| self.filtered.iter().position(|&i| self.items[i].id == id))
            .unwrap_or(0);
        if keep.is_none() {
            self.scroll = 0;
        }
    }

    /// Marca `id` no fim da ordem, ou o desmarca (os seguintes renumeram). Só no histórico.
    fn seq_toggle(&mut self, id: u64) {
        if !self.favorites() {
            return;
        }
        match self.seq_marks.iter().position(|&m| m == id) {
            Some(i) => {
                self.seq_marks.remove(i);
            }
            None => self.seq_marks.push(id),
        }
    }

    /// Número (a partir de 1) mostrado no item marcado.
    fn seq_number(&self, id: u64) -> Option<usize> {
        self.seq_marks.iter().position(|&m| m == id).map(|i| i + 1)
    }

    /// Há o que colar em sequência (2 ou mais).
    fn seq_ready(&self) -> bool {
        self.seq_marks.len() >= 2
    }

    /// Linha a marcar por um clique em `hit`: a caixinha, ou a linha com Ctrl.
    fn mark_row(&self, hit: Hit, ctrl: bool) -> Option<usize> {
        match hit {
            _ if !self.favorites() => None,
            Hit::Mark(row) => Some(row),
            Hit::Row(row) if ctrl => Some(row),
            _ => None,
        }
    }

    /// O ponto (local do painel) está no botão "Colar em sequência" visível.
    fn seq_hit(&self, geo: &Geometry, (x, y): (f32, f32)) -> bool {
        let (bx, by, bw, bh) = geo.seq_button();
        self.seq_ready() && x >= bx && x < bx + bw && y >= by && y < by + bh
    }

    /// Na lista, o ponto faz algo ao clicar (cursor de mão): linha com item ou o botão da
    /// sequência.
    fn clickable(&self, geo: &Geometry, local: (f32, f32), hit: Hit) -> bool {
        match hit {
            Hit::Row(row) | Hit::Mark(row) | Hit::Star(row) => {
                self.scroll + row < self.filtered.len()
            }
            _ => self.seq_hit(geo, local),
        }
    }

    fn selected_item(&self) -> Option<&Item> {
        self.filtered.get(self.selected).map(|&i| &self.items[i])
    }

    fn type_text(&mut self, text: &str) {
        if let Some(prompt) = &mut self.prompt {
            if prompt.input.len() + text.len() <= MAX_INSTRUCTION_BYTES {
                prompt.input.push_str(text);
            }
            return;
        }
        if let Some(ask) = &mut self.ask {
            if ask.input.len() + text.len() <= ASK_MAX_BYTES {
                ask.input.push_str(text);
            }
            return;
        }
        // "/" é o atalho da busca, que já está ativa.
        if self.snippets && self.query.is_empty() && text == "/" {
            return;
        }
        self.query.push_str(text);
        self.refilter(None);
    }

    fn backspace(&mut self) {
        if let Some(prompt) = &mut self.prompt {
            prompt.input.pop();
            return;
        }
        if let Some(ask) = &mut self.ask {
            ask.input.pop();
            return;
        }
        if self.query.pop().is_some() {
            self.refilter(None);
        }
    }

    fn clear_query(&mut self) {
        if let Some(prompt) = &mut self.prompt {
            prompt.input.clear();
            return;
        }
        if let Some(ask) = &mut self.ask {
            ask.input.clear();
            return;
        }
        if !self.query.is_empty() {
            self.query.clear();
            self.refilter(None);
        }
    }

    fn move_by(&mut self, delta: isize) {
        if let Some(prompt) = &mut self.prompt {
            let end = prompt.card.history.len();
            let at = prompt.at.saturating_add_signed(delta).min(end);
            if at != prompt.at {
                if prompt.at == end {
                    prompt.draft = std::mem::take(&mut prompt.input);
                }
                prompt.input = prompt.card.history.get(at).unwrap_or(&prompt.draft).clone();
                prompt.at = at;
            }
            return;
        }
        if let Some(preview) = &mut self.preview {
            preview.scroll = preview
                .scroll
                .saturating_add_signed(delta)
                .min(preview.max_scroll.get());
            return;
        }
        if self.ask.is_some() || self.filtered.is_empty() {
            return;
        }
        let last = self.filtered.len() - 1;
        self.selected = self.selected.saturating_add_signed(delta).min(last);
    }

    fn select_visible(&mut self, row: usize) -> bool {
        let pos = self.scroll + row;
        if pos < self.filtered.len() {
            self.selected = pos;
            true
        } else {
            false
        }
    }

    /// Alterna o favorito da posição `pos` (em `filtered`) e reordena mantendo a seleção.
    fn toggle_favorite_at(&mut self, pos: usize) -> Option<u64> {
        let &i = self.filtered.get(pos)?;
        let keep = self.selected_item().map(|item| item.id);
        let item = &mut self.items[i];
        item.favorite = !item.favorite;
        let id = item.id;
        self.refilter(keep);
        Some(id)
    }

    /// Põe o favorito de `id` em `on` (o daemon recusou a alternância) e reordena mantendo a
    /// seleção. `false` se nada mudou.
    fn set_favorite(&mut self, id: u64, on: bool) -> bool {
        let Some(item) = self.items.iter_mut().find(|i| i.id == id) else {
            return false;
        };
        if item.favorite == on {
            return false;
        }
        item.favorite = on;
        let keep = self.selected_item().map(|item| item.id);
        self.refilter(keep);
        true
    }

    /// Rola para a seleção caber em `rows` linhas visíveis.
    fn ensure_visible(&mut self, rows: usize) {
        let rows = rows.max(1);
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + rows {
            self.scroll = self.selected + 1 - rows;
        }
        let max_scroll = self.filtered.len().saturating_sub(rows);
        self.scroll = self.scroll.min(max_scroll);
    }

    fn scroll_by(&mut self, delta: isize, rows: usize) {
        let max_scroll = self.filtered.len().saturating_sub(rows.max(1));
        self.scroll = self.scroll.saturating_add_signed(delta).min(max_scroll);
        // A seleção acompanha a rolagem para continuar visível.
        self.selected = self
            .selected
            .clamp(self.scroll, (self.scroll + rows.max(1)).saturating_sub(1))
            .min(self.filtered.len().saturating_sub(1));
    }
}

/// Os primeiros `max` bytes de `text`, cortados numa fronteira de caractere.
fn prefix(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// O que uma tecla pede.
#[derive(Debug, Clone, PartialEq, Eq)]
enum KeyAction {
    Close,
    Paste {
        plain: bool,
    },
    Move(isize),
    Page(isize),
    First,
    Last,
    Backspace,
    ClearQuery,
    ToggleFavorite,
    Type(String),
    /// Botão do cartão de prévia.
    Choose(PreviewChoice),
    None,
}

impl KeyAction {
    /// Ações que repetem com a tecla segurada.
    fn repeats(&self) -> bool {
        matches!(
            self,
            KeyAction::Move(_) | KeyAction::Page(_) | KeyAction::Backspace | KeyAction::Type(_)
        )
    }
}

/// Traduz uma tecla. `utf8` é o texto que o layout do usuário produz (xkbcommon).
fn key_action(
    keysym: Keysym,
    utf8: Option<&str>,
    mods: &Modifiers,
    query_empty: bool,
) -> KeyAction {
    match keysym {
        Keysym::Escape => return KeyAction::Close,
        Keysym::Return | Keysym::KP_Enter => return KeyAction::Paste { plain: mods.shift },
        Keysym::Up | Keysym::KP_Up => return KeyAction::Move(-1),
        Keysym::Down | Keysym::KP_Down => return KeyAction::Move(1),
        Keysym::Page_Up | Keysym::KP_Page_Up => return KeyAction::Page(-1),
        Keysym::Page_Down | Keysym::KP_Page_Down => return KeyAction::Page(1),
        Keysym::Home | Keysym::KP_Home => return KeyAction::First,
        Keysym::End | Keysym::KP_End => return KeyAction::Last,
        Keysym::BackSpace if mods.ctrl => return KeyAction::ClearQuery,
        Keysym::BackSpace => return KeyAction::Backspace,
        _ => {}
    }
    if mods.ctrl && matches!(keysym, Keysym::u | Keysym::U) {
        return KeyAction::ClearQuery;
    }
    if mods.ctrl || mods.alt || mods.logo {
        return KeyAction::None;
    }
    if query_empty && matches!(keysym, Keysym::f | Keysym::F) {
        return KeyAction::ToggleFavorite;
    }
    match utf8 {
        Some(text) if !text.is_empty() && text.chars().all(|c| !c.is_control()) => {
            KeyAction::Type(text.to_owned())
        }
        _ => KeyAction::None,
    }
}

// ------------------------------------------------------------------------------ layout

/// Medidas lógicas do painel (multiplicadas pela escala ao desenhar).
const PANEL_W: f32 = 600.0;
const PANEL_H: f32 = 500.0;
const MARGIN: f32 = 24.0;
const PAD: f32 = 12.0;
const SEARCH_H: f32 = 36.0;
const ROW_H: f32 = 52.0;
const FOOTER_H: f32 = 36.0;
const THUMB: f32 = 40.0;
const STAR: f32 = 22.0;
/// Largura do botão "Colar em sequência" no rodapé.
const SEQ_BUTTON_W: f32 = 230.0;

/// Geometria do painel numa surface `w`×`h` lógicos.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Geometry {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hit {
    Outside,
    Panel,
    Row(usize),
    Star(usize),
    /// A coluna do ícone, onde fica a caixinha de marcar (nas frases vale como a linha).
    Mark(usize),
}

impl Geometry {
    /// O painel sem a faixa da sombra dura do tema (à direita e embaixo): onde o conteúdo é
    /// desenhado e onde os cliques valem.
    fn content(&self, skin: &Skin) -> Self {
        let (room_w, room_h) = crate::clip_widgets::shadow_room(&skin.theme().window);
        Self {
            w: self.w - room_w,
            h: self.h - room_h,
            ..*self
        }
    }

    fn new(surface_w: f32, surface_h: f32) -> Self {
        let w = PANEL_W.min(surface_w - 2.0 * MARGIN).max(200.0);
        let h = PANEL_H
            .min(surface_h - 2.0 * MARGIN)
            .max(HEADER_H + SEARCH_H + ROW_H + FOOTER_H + 2.0 * PAD);
        Self {
            x: ((surface_w - w) / 2.0).round(),
            y: ((surface_h - h) / 2.0).round(),
            w,
            h,
        }
    }

    /// O cartão de prévia, abaixo e à direita do cursor, sem sair da tela.
    fn preview(surface_w: f32, surface_h: f32, cursor: (f32, f32)) -> Self {
        Self::near_cursor((PREVIEW_W, PREVIEW_H), surface_w, surface_h, cursor)
    }

    /// A pergunta de uma frase: cartão compacto no meio da tela.
    fn ask(surface_w: f32, surface_h: f32) -> Self {
        let w = PREVIEW_W.min(surface_w - 2.0 * MARGIN).max(200.0);
        Self {
            x: ((surface_w - w) / 2.0).round(),
            y: ((surface_h - ASK_H) / 2.0).round(),
            w,
            h: ASK_H,
        }
    }

    fn near_cursor(
        (width, height): (f32, f32),
        surface_w: f32,
        surface_h: f32,
        cursor: (f32, f32),
    ) -> Self {
        let w = width.min(surface_w - 2.0 * MARGIN).max(200.0);
        let h = height.min(surface_h - 2.0 * MARGIN).max(PREVIEW_MIN_H);
        let place = |at: f32, size: f32, limit: f32| (at + 12.0).min(limit - size - 8.0).max(8.0);
        Self {
            x: place(cursor.0, w, surface_w).round(),
            y: place(cursor.1, h, surface_h).round(),
            w,
            h,
        }
    }

    fn for_view(view: &View, anchor: (f64, f64), surface_w: f32, surface_h: f32) -> Self {
        if let Some(preview) = &view.preview {
            let cursor = (anchor.0 as f32, anchor.1 as f32);
            Self::near_cursor(
                (preview.width, preview.height),
                surface_w,
                surface_h,
                cursor,
            )
        } else if view.ask.is_some() {
            Self::ask(surface_w, surface_h)
        } else if view.prompt.is_some() {
            let cursor = (anchor.0 as f32, anchor.1 as f32);
            Self::near_cursor((PREVIEW_W, PROMPT_H), surface_w, surface_h, cursor)
        } else {
            Self::new(surface_w, surface_h)
        }
    }

    fn list_top(&self) -> f32 {
        HEADER_H + SEARCH_H + 2.0 * PAD
    }

    fn rows(&self) -> usize {
        (((self.h - self.list_top() - FOOTER_H) / ROW_H).floor() as usize).max(1)
    }

    /// Botão "Colar em sequência" no rodapé (x, y, largura, altura).
    fn seq_button(&self) -> (f32, f32, f32, f32) {
        (PAD, self.h - FOOTER_H + 3.0, SEQ_BUTTON_W, FOOTER_H - 6.0)
    }

    /// Posição em pixels lógicos locais do painel.
    fn hit_local(&self, x: f32, y: f32) -> Hit {
        if x < 0.0 || y < 0.0 || x >= self.w || y >= self.h {
            return Hit::Outside;
        }
        let top = self.list_top();
        if y < top {
            return Hit::Panel;
        }
        let row = ((y - top) / ROW_H) as usize;
        if row >= self.rows() {
            return Hit::Panel;
        }
        if x < PAD + 2.0 + THUMB {
            Hit::Mark(row)
        } else if x >= self.w - PAD - STAR - 8.0 {
            Hit::Star(row)
        } else {
            Hit::Row(row)
        }
    }
}

// ------------------------------------------------------------------------------ desenho

fn star(cx: f32, cy: f32, outer: f32) -> Option<tiny_skia::Path> {
    let inner = outer * 0.45;
    let mut pb = PathBuilder::new();
    for k in 0..10 {
        let r = if k % 2 == 0 { outer } else { inner };
        let a = -std::f32::consts::FRAC_PI_2 + k as f32 * std::f32::consts::PI / 5.0;
        let (x, y) = (cx + r * a.cos(), cy + r * a.sin());
        if k == 0 {
            pb.move_to(x, y);
        } else {
            pb.line_to(x, y);
        }
    }
    pb.close();
    pb.finish()
}

/// "há 5 min", "há 3 h", "há 2 dias" (o relógio pode ter andado para trás: "agora").
fn age(now_ms: u64, used_ms: u64) -> String {
    let s = now_ms.saturating_sub(used_ms) / 1000;
    match s {
        0..60 => "agora".into(),
        60..3600 => format!("há {} min", s / 60),
        3600..86_400 => format!("há {} h", s / 3600),
        86_400..172_800 => "ontem".into(),
        _ => format!("há {} dias", s / 86_400),
    }
}

fn size_label(bytes: usize) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{} KB", bytes.div_ceil(1024)),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.0),
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// Desenha o painel em `pix` e devolve os botões que entraram nesse quadro.
fn render_panel(
    pix: &mut Pixmap,
    geo: &Geometry,
    view: &View,
    hover: Option<usize>,
    thumbs: &HashMap<u64, Option<Pixmap>>,
    scale: f32,
    skin: &Skin,
) -> Vec<Button> {
    render_panel_at(pix, geo, view, hover, thumbs, scale, skin, now_ms())
}

/// [`render_panel`] com o relógio dado: a idade de cada item ("há 2 dias") depende de `now_ms`,
/// e os testes de pixel precisam de um relógio fixo para não mudar a cada dia.
#[allow(clippy::too_many_arguments)] // os mesmos argumentos de `render_panel`, mais o relógio
fn render_panel_at(
    pix: &mut Pixmap,
    geo: &Geometry,
    view: &View,
    hover: Option<usize>,
    thumbs: &HashMap<u64, Option<Pixmap>>,
    scale: f32,
    skin: &Skin,
    now: u64,
) -> Vec<Button> {
    // Cores, formas e a fonte do tema; o texto sai sempre por `skin.window_text`.
    let theme = skin.theme();
    let tokens = &theme.window;
    pix.fill(Color::TRANSPARENT);
    let s = scale;
    let id = Transform::identity();
    crate::clip_widgets::panel(pix, geo.w, geo.h, tokens, tokens.radius, s);
    // O conteúdo fica dentro do painel, sem invadir a faixa da sombra dura do tema.
    let inner = geo.content(skin);
    let geo = &inner;

    if let Some(preview) = &view.preview {
        return render_preview(pix, geo, view, preview, s, skin);
    }
    if let Some(prompt) = &view.prompt {
        return render_prompt(pix, geo, view, prompt, s, skin);
    }

    if let Some(ask) = &view.ask {
        return render_ask(pix, geo, view, ask, s, skin);
    }

    let p = Palette::new(tokens);
    let title = if view.snippets {
        "Frases"
    } else {
        "Área de transferência"
    };
    header(pix, geo, view, title, None, s, skin);

    // Campo de busca, com a lupa.
    let (fx, fy, fw) = (PAD, HEADER_H + PAD * 0.75, geo.w - 2.0 * PAD);
    field(pix, tokens, (fx, fy, fw, SEARCH_H), true, s);
    let (lx, ly) = ((fx + 17.0) * s, (fy + 17.0) * s);
    let lens = Stroke {
        width: 1.5 * s,
        ..Stroke::default()
    };
    if let Some(circle) = PathBuilder::from_circle(lx, ly, 5.0 * s) {
        pix.stroke_path(&circle, &paint(p.dim_on_field, 1.0), &lens, id, None);
    }
    let mut handle = PathBuilder::new();
    handle.move_to(lx + 3.5 * s, ly + 3.5 * s);
    handle.line_to(lx + 7.5 * s, ly + 7.5 * s);
    if let Some(handle) = handle.finish() {
        pix.stroke_path(&handle, &paint(p.dim_on_field, 1.0), &lens, id, None);
    }
    let text_x = fx + 34.0;
    let (shown, shown_color) = if view.query.is_empty() {
        let hint = if view.snippets {
            "Pesquisar nas frases…"
        } else {
            "Pesquisar no histórico…"
        };
        (hint, p.dim_on_field)
    } else {
        (view.query.as_str(), p.text_on_field)
    };
    let drawn = label_text(
        pix,
        skin,
        shown,
        (text_x, fy + 23.0),
        15.0,
        shown_color,
        1.0,
        fw - 46.0,
        s,
    );
    let typed = if view.query.is_empty() { 0.0 } else { drawn };
    fill_rect(
        pix,
        (text_x + typed + 1.0, fy + 8.0, 1.5, 20.0),
        tokens.highlight,
        1.0,
        s,
    );

    // Lista.
    let top = geo.list_top();
    let rows = geo.rows();
    if view.filtered.is_empty() {
        render_empty(pix, geo, view, s, skin);
    }
    for row in 0..rows {
        let pos = view.scroll + row;
        let Some(&index) = view.filtered.get(pos) else {
            break;
        };
        let item = &view.items[index];
        let y = top + row as f32 * ROW_H;
        let (rx, rw) = (PAD / 2.0, geo.w - PAD);
        let focus = pos == view.selected;
        if row + 1 < rows && pos + 1 < view.filtered.len() {
            fill_rect(
                pix,
                (PAD, y + ROW_H - 1.0, geo.w - 2.0 * PAD, 1.0),
                p.line,
                1.0,
                s,
            );
        }
        let fill = if focus {
            Some(SELECTED_ALPHA)
        } else if hover == Some(row) {
            Some(HOVER_ALPHA)
        } else {
            None
        };
        if let Some(alpha) = fill
            && let Some(path) = rounded(
                rx * s,
                (y + 2.0) * s,
                rw * s,
                (ROW_H - 4.0) * s,
                match theme.item.shape.get(pos) {
                    Some(
                        toolbox_core::theme::ItemShape::Square
                        | toolbox_core::theme::ItemShape::Pixel,
                    ) => 0.0,
                    Some(toolbox_core::theme::ItemShape::Rounded) => theme.item.radius * s,
                    _ => tokens.radius * 0.5 * s,
                },
            )
        {
            // Os tokens de item acrescentam borda e sombra dura; o padrão não tem ambos.
            let shadow = if focus {
                &theme.item_focus.shadow
            } else {
                &theme.item.shadow
            };
            // O destaque é translúcido: a sombra só aparece fora da linha, senão a
            // cor dela cobriria a linha inteira e apagaria o texto.
            if shadow.is_visible()
                && let Some(shade) = shadow.color.get(pos)
                && let Some(mut outside) = tiny_skia::Mask::new(pix.width(), pix.height())
            {
                outside.fill_path(&path, FillRule::Winding, true, id);
                outside.invert();
                pix.fill_path(
                    &path,
                    &paint(*shade, 1.0),
                    FillRule::Winding,
                    Transform::from_translate(shadow.x * s, shadow.y * s),
                    Some(&outside),
                );
            }
            let border = if focus {
                &theme.item_focus.border
            } else {
                &theme.item.border
            };
            let width = if focus {
                theme.item_focus.border_width
            } else {
                theme.item.border_width
            };
            pix.fill_path(
                &path,
                &paint(tokens.highlight, alpha),
                FillRule::Winding,
                id,
                None,
            );
            if width > 0.0
                && let Some(color) = border.get(pos)
            {
                pix.stroke_path(
                    &path,
                    &paint(*color, 1.0),
                    &Stroke {
                        width: width * s,
                        ..Stroke::default()
                    },
                    id,
                    None,
                );
            }
        }
        if focus {
            fill_round(
                pix,
                (rx, y + 8.0, 3.0, ROW_H - 16.0),
                1.5,
                tokens.highlight,
                1.0,
                s,
            );
        }
        let (title_color, meta_color) = if focus {
            (p.text_selected, p.dim_selected)
        } else if hover == Some(row) {
            let back = over(tokens.highlight, p.bg, HOVER_ALPHA);
            (legible(tokens.text, back), legible(tokens.dim, back))
        } else {
            (p.text, p.dim)
        };
        // Coluna fixa de ícone ou miniatura: o texto de todo item começa no mesmo x.
        let icon_x = PAD + 2.0;
        let x = icon_x + THUMB + 10.0;
        let star_x = geo.w - PAD - STAR / 2.0 - 4.0;
        let right = star_x - STAR;
        if let ItemKind::Snippet { item, .. } = &item.kind {
            row_icon(pix, tokens, icon_x, y + 6.0, true, s);
            heading_text(
                pix,
                view,
                skin,
                &item.name,
                (x, y + 22.0),
                15.0,
                title_color,
                right - x,
                s,
            );
            if let Some(mono) = &view.mono {
                mono.draw(
                    &mut pix.as_mut(),
                    &item.first_line,
                    x * s,
                    (y + 41.0) * s,
                    12.0 * s,
                    meta_color.rgb(),
                    1.0,
                    (right - x) * s,
                );
            }
            continue;
        }
        let (title, detail) = match &item.kind {
            ItemKind::Snippet { .. } => continue,
            ItemKind::Text { preview, lines, .. } => {
                row_icon(pix, tokens, icon_x, y + 6.0, false, s);
                let lines = if *lines == 1 {
                    "1 linha".to_owned()
                } else {
                    format!("{lines} linhas")
                };
                let title = if preview.is_empty() {
                    "(só espaços)".to_owned()
                } else {
                    preview.clone()
                };
                (
                    title,
                    format!("texto · {lines} · {}", size_label(item.bytes)),
                )
            }
            ItemKind::Image { mime, dims, .. } => {
                let ty = mime.strip_prefix("image/").unwrap_or(mime).to_uppercase();
                let ty = format!("imagem {ty}");
                let title = match dims {
                    Some((iw, ih)) => format!("{ty} {iw}×{ih}"),
                    None => ty,
                };
                draw_thumb(
                    pix,
                    thumbs.get(&item.id).and_then(Option::as_ref),
                    icon_x * s,
                    (y + 6.0) * s,
                    s,
                    tokens,
                );
                (title, size_label(item.bytes))
            }
        };
        // Caixinha de marcar (no hover) ou o número da ordem, sobre o canto do ícone.
        let number = view.seq_number(item.id);
        if number.is_some() || (view.favorites() && hover == Some(row)) {
            let (bx, by) = (icon_x - 2.0, y + 4.0);
            let fill = if number.is_some() {
                tokens.highlight
            } else {
                tokens.background
            };
            fill_round(pix, (bx, by, 18.0, 18.0), 5.0, fill, 1.0, s);
            stroke_round(
                pix,
                (bx, by, 18.0, 18.0),
                5.0,
                tokens.highlight,
                1.0,
                1.0,
                s,
            );
            if let Some(number) = number {
                let text = number.to_string();
                let w = skin.window_text_width(&text, 11.0);
                label_text(
                    pix,
                    skin,
                    &text,
                    (bx + (18.0 - w) / 2.0, by + 13.0),
                    11.0,
                    legible(tokens.background, tokens.highlight),
                    1.0,
                    w + 1.0,
                    s,
                );
            }
        }
        label_text(
            pix,
            skin,
            &title,
            (x, y + 22.0),
            15.0,
            title_color,
            1.0,
            right - x,
            s,
        );
        let used = age(now, item.used_ms);
        let age_w = skin.window_text_width(&used, 12.0);
        label_text(
            pix,
            skin,
            &used,
            (right - age_w, y + 41.0),
            12.0,
            meta_color,
            1.0,
            age_w + 1.0,
            s,
        );
        let detail = match &item.app {
            Some(app) => format!("{app} · {detail}"),
            None => detail,
        };
        label_text(
            pix,
            skin,
            &detail,
            (x, y + 41.0),
            12.0,
            meta_color,
            1.0,
            right - age_w - 10.0 - x,
            s,
        );
        let (cx, cy) = (star_x, y + ROW_H / 2.0);
        if view.star_hover && hover == Some(row) {
            fill_round(
                pix,
                (cx - 14.0, cy - 14.0, 28.0, 28.0),
                14.0,
                tokens.text,
                0.1,
                s,
            );
        }
        if let Some(path) = star(cx * s, cy * s, STAR * s / 2.0) {
            if item.favorite {
                pix.fill_path(&path, &paint(tokens.star, 1.0), FillRule::Winding, id, None);
            } else if focus || hover == Some(row) {
                let stroke = Stroke {
                    width: 1.2 * s,
                    ..Stroke::default()
                };
                pix.stroke_path(&path, &paint(meta_color, 0.8), &stroke, id, None);
            }
        }
    }
    scrollbar(
        pix,
        (geo.w - 5.0, top, rows as f32 * ROW_H),
        view.filtered.len(),
        rows,
        view.scroll,
        tokens.dim,
        s,
    );

    // Rodapé: teclas e rótulos à esquerda, contador à direita.
    let line_y = geo.h - FOOTER_H;
    fill_rect(pix, (1.0, line_y, geo.w - 2.0, 1.0), p.line, 1.0, s);
    let count = format!("{} de {}", view.filtered.len(), view.items.len());
    let count_w = skin.window_text_width(&count, 12.0);
    let mid = line_y + FOOTER_H / 2.0;
    label_text(
        pix,
        skin,
        &count,
        (geo.w - PAD - count_w, mid + 4.0),
        12.0,
        p.dim,
        1.0,
        count_w + 1.0,
        s,
    );
    let hints: &[(&str, &str)] = if view.snippets {
        &[("Enter", "colar"), ("Esc", "fechar")]
    } else if view.query.is_empty() {
        &[
            ("Enter", "colar"),
            ("Shift Enter", "sem formatação"),
            ("F", "favorito"),
            ("Esc", "fechar"),
        ]
    } else {
        &[
            ("Enter", "colar"),
            ("Shift Enter", "sem formatação"),
            ("Ctrl U", "limpar"),
            ("Esc", "fechar"),
        ]
    };
    let limit = geo.w - 2.0 * PAD - count_w;
    let mut x = PAD;
    // Com 2 ou mais marcados, o botão toma o lugar das dicas de teclas.
    let hints = if view.seq_ready() {
        let (bx, by, bw, bh) = geo.seq_button();
        fill_round(pix, (bx, by, bw, bh), 8.0, tokens.highlight, 1.0, s);
        let text = format!("Colar em sequência ({})", view.seq_marks.len());
        let w = skin.window_text_width(&text, 13.0);
        label_text(
            pix,
            skin,
            &text,
            (bx + (bw - w).max(0.0) / 2.0, by + bh / 2.0 + 4.5),
            13.0,
            legible(tokens.background, tokens.highlight),
            1.0,
            bw,
            s,
        );
        &[]
    } else {
        hints
    };
    for (key, what) in hints {
        let what_w = skin.window_text_width(what, 12.0);
        let key_w = skin.window_text_width(key, 11.0) + 10.0;
        if x + key_w.max(18.0) + 4.0 + what_w > limit {
            break;
        }
        x += keycap(pix, skin, key, (x, mid), p.dim, 1.0, s) + 4.0;
        x += label_text(
            pix,
            skin,
            what,
            (x, mid + 4.0),
            12.0,
            p.dim,
            1.0,
            what_w + 1.0,
            s,
        ) + 12.0;
    }
    Vec::new()
}

/// Título da janela em peso 600.
#[allow(clippy::too_many_arguments)] // como `label_text`, mais a vista que guarda a fonte
fn heading_text(
    pix: &mut Pixmap,
    view: &View,
    skin: &Skin,
    value: &str,
    at: (f32, f32),
    size: f32,
    rgba: Rgba,
    max_width: f32,
    s: f32,
) -> f32 {
    let face = view
        .heading
        .get_or_init(|| HeadingFace::load(&skin.theme().font.family));
    match face {
        Some(face) => {
            face.draw(
                &mut pix.as_mut(),
                value,
                at.0 * s,
                at.1 * s,
                size * s,
                rgba.rgb(),
                1.0,
                max_width * s,
            ) / s
        }
        None => label_text(pix, skin, value, at, size, rgba, 1.0, max_width, s),
    }
}

/// Cabeçalho de 40 px: título, uma nota à direita e a divisória.
fn header(
    pix: &mut Pixmap,
    geo: &Geometry,
    view: &View,
    title: &str,
    note: Option<&str>,
    s: f32,
    skin: &Skin,
) {
    let p = Palette::new(&skin.theme().window);
    let note_w = note.map_or(0.0, |note| skin.window_text_width(note, 12.0));
    heading_text(
        pix,
        view,
        skin,
        title,
        (PAD, 26.0),
        15.0,
        p.text,
        geo.w - 3.0 * PAD - note_w,
        s,
    );
    if let Some(note) = note {
        label_text(
            pix,
            skin,
            note,
            (geo.w - PAD - note_w, 26.0),
            12.0,
            p.dim,
            1.0,
            note_w + 1.0,
            s,
        );
    }
    fill_rect(pix, (1.0, HEADER_H, geo.w - 2.0, 1.0), p.line, 1.0, s);
}

/// Ícone da coluna fixa: linhas de texto, ou um raio de frase.
fn row_icon(
    pix: &mut Pixmap,
    tokens: &toolbox_core::theme::WindowTokens,
    x: f32,
    y: f32,
    snippet: bool,
    s: f32,
) {
    fill_round(
        pix,
        (x, y, THUMB, THUMB),
        tokens.radius / 3.0,
        tokens.field,
        1.0,
        s,
    );
    let widths: [f32; 3] = if snippet {
        [10.0, 18.0, 14.0]
    } else {
        [18.0, 18.0, 11.0]
    };
    for (row, width) in widths.into_iter().enumerate() {
        fill_rect(
            pix,
            (x + 11.0, y + 13.0 + row as f32 * 6.0, width, 2.0),
            tokens.dim,
            1.0,
            s,
        );
    }
}

/// O que dizer com a lista vazia: título e como sair disso.
fn empty_state(view: &View) -> (&'static str, String) {
    match (view.items.is_empty(), view.snippets) {
        (true, true) => (
            "Nenhuma frase ainda",
            "Crie frases em Configurações.".into(),
        ),
        (true, false) => ("Nada copiado ainda", "Copie algo para começar.".into()),
        (false, _) => (
            "Nada encontrado",
            "Tente outras palavras ou limpe a busca com Ctrl U.".into(),
        ),
    }
}

fn render_empty(pix: &mut Pixmap, geo: &Geometry, view: &View, s: f32, skin: &Skin) {
    let tokens = &skin.theme().window;
    let p = Palette::new(tokens);
    let (title, hint) = empty_state(view);
    let cx = geo.w / 2.0;
    let mid = (geo.list_top() + geo.h - FOOTER_H) / 2.0;
    // Ícone de 32 px: uma folha com duas linhas.
    stroke_round(
        pix,
        (cx - 13.0, mid - 46.0, 26.0, 32.0),
        4.0,
        tokens.dim,
        1.0,
        1.5,
        s,
    );
    for row in 0..2 {
        fill_rect(
            pix,
            (cx - 6.0, mid - 35.0 + row as f32 * 7.0, 12.0, 2.0),
            tokens.dim,
            1.0,
            s,
        );
    }
    for (value, baseline, size, color) in [
        (title, mid + 8.0, 15.0, p.text),
        (hint.as_str(), mid + 30.0, 13.0, p.dim),
    ] {
        let width = skin.window_text_width(value, size).min(geo.w - 2.0 * PAD);
        label_text(
            pix,
            skin,
            value,
            (cx - width / 2.0, baseline),
            size,
            color,
            1.0,
            width + 1.0,
            s,
        );
    }
}

/// Um botão de cartão, em pixels lógicos relativos ao painel.
#[derive(Debug, Clone, Copy)]
struct Button {
    action: CardAction,
    kind: ButtonKind,
    label: &'static str,
    key: &'static str,
    /// O atalho cabe ao lado do rótulo.
    keycap: bool,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

/// Os botões do cartão na tela: o fantasma (e microfone, quando ligado) à esquerda, o primário na ponta direita.
fn card_buttons(view: &View, geo: &Geometry, skin: &Skin) -> Vec<Button> {
    use ButtonKind::{Ghost, Primary, Secondary};
    use CardAction::{Choice, Mic};
    use PreviewChoice::{Cancel, Copy, Paste, Redo, Shorter};
    let list: Vec<(CardAction, ButtonKind, &str, &str)> = if let Some(preview) = &view.preview {
        let failed = preview.card.after.is_err();
        let mut buttons = vec![(Choice(Cancel), Ghost, "Cancelar", "Esc")];
        if preview.voice_enabled {
            buttons.push((Mic, Secondary, "", ""));
        }
        buttons.extend([
            (Choice(Shorter), Secondary, "Mais curto", "M"),
            (
                Choice(Redo),
                if failed { Primary } else { Secondary },
                "Refazer",
                "R",
            ),
            (Choice(Copy), Secondary, "Copiar", "Ctrl C"),
            (
                Choice(Paste),
                if failed { Secondary } else { Primary },
                "Colar",
                "Enter",
            ),
        ]);
        buttons
    } else if let Some(ask) = &view.ask {
        let asks = match view.items.get(ask.item).map(|i| &i.kind) {
            Some(ItemKind::Snippet { item, .. }) => item.asks.len(),
            _ => 0,
        };
        let label = if ask.answers.len() + 1 < asks {
            "Continuar"
        } else {
            "Colar"
        };
        vec![
            (Choice(Cancel), Ghost, "Cancelar", "Esc"),
            (Choice(Paste), Primary, label, "Enter"),
        ]
    } else if view.prompt.is_some() {
        vec![
            (Choice(Cancel), Ghost, "Cancelar", "Esc"),
            (Choice(Paste), Primary, "Enviar", "Enter"),
        ]
    } else {
        return Vec::new();
    };
    let room = geo.w - 2.0 * PAD - BUTTON_GAP * (list.len() - 1) as f32;
    let widths = |keys: bool| -> Vec<f32> {
        list.iter()
            .map(|&(action, _, label, key)| {
                if action == Mic {
                    MIC_BTN_W
                } else {
                    button_width(skin, label, keys.then_some(key))
                }
            })
            .collect()
    };
    // Fonte larga ou tela estreita: primeiro saem os keycaps, depois encolhe.
    let mut keys = true;
    let mut sizes = widths(true);
    if sizes.iter().sum::<f32>() > room {
        keys = false;
        sizes = widths(false);
    }
    let shrink = (room / sizes.iter().sum::<f32>()).min(1.0);
    let y = geo.h - (CARD_FOOTER_H + BUTTON_H) / 2.0;
    let mut left = PAD;
    let mut right = geo.w - PAD;
    let mut placed: Vec<Option<Button>> = vec![None; list.len()];
    // Esquerda: Cancelar (e o botão de microfone logo ao lado dele).
    for (i, (&(action, kind, label, key), &width)) in list.iter().zip(&sizes).enumerate() {
        if matches!(action, Choice(Cancel) | Mic) {
            let w = width * shrink;
            placed[i] = Some(Button {
                action,
                kind,
                label,
                key,
                keycap: keys && action != Mic,
                x: left,
                y,
                w,
                h: BUTTON_H,
            });
            left += w + BUTTON_GAP;
        }
    }
    // Direita: demais ações, alinhadas à borda direita.
    for (i, (&(action, kind, label, key), &width)) in list.iter().zip(&sizes).enumerate().rev() {
        if !matches!(action, Choice(Cancel) | Mic) {
            let w = width * shrink;
            let x = right - w;
            right = x - BUTTON_GAP;
            placed[i] = Some(Button {
                action,
                kind,
                label,
                key,
                keycap: keys,
                x,
                y,
                w,
                h: BUTTON_H,
            });
        }
    }
    placed.into_iter().flatten().collect()
}

/// Divisória do rodapé e os botões do cartão.
fn card_footer(pix: &mut Pixmap, geo: &Geometry, view: &View, s: f32, skin: &Skin) -> Vec<Button> {
    let tokens = &skin.theme().window;
    let p = Palette::new(tokens);
    fill_rect(
        pix,
        (1.0, geo.h - CARD_FOOTER_H, geo.w - 2.0, 1.0),
        p.line,
        1.0,
        s,
    );
    let buttons = card_buttons(view, geo, skin);
    for b in &buttons {
        let state = view.action_state(b.action);
        if b.action == CardAction::Mic {
            let recording = view
                .preview
                .as_ref()
                .is_some_and(|pv| pv.voice_state == VoiceCardState::Recording);
            let mut style = button_style(tokens, b.kind, state);
            if recording {
                style.fill = Some(RECORDING_COLOR);
                style.border = None;
                style.text = legible(tokens.background, RECORDING_COLOR);
            }
            let a = style.opacity;
            if let Some(fill) = style.fill {
                fill_round(pix, (b.x, b.y, b.w, b.h), 8.0, fill, a, s);
            }
            if let Some(border) = style.border {
                stroke_round(
                    pix,
                    (b.x + 0.5, b.y + 0.5, b.w - 1.0, b.h - 1.0),
                    8.0,
                    border,
                    a,
                    1.0,
                    s,
                );
            }
            draw_mic_icon(pix, (b.x + b.w / 2.0, b.y + b.h / 2.0), style.text, a, s);
            continue;
        }
        let style = button_style(tokens, b.kind, state);
        draw_button(
            pix,
            skin,
            (b.x, b.y, b.w, b.h),
            b.label,
            b.keycap.then_some(b.key),
            &style,
            s,
        );
    }
    buttons
}

/// O que cabe num campo de largura `width`: o fim do texto, onde está o cursor.
fn tail<'a>(skin: &Skin, text: &'a str, size: f32, width: f32) -> &'a str {
    let mut shown = text;
    while skin.window_text_width(shown, size) > width {
        let mut rest = shown.chars();
        rest.next();
        shown = rest.as_str();
    }
    shown
}

/// Campo focado de um cartão, com o texto, o cursor e o exemplo quando vazio.
#[allow(clippy::too_many_arguments)] // alvo, geometria, texto, exemplo, posição, escala e fonte
fn card_field(
    pix: &mut Pixmap,
    geo: &Geometry,
    input: &str,
    placeholder: &str,
    y: f32,
    s: f32,
    skin: &Skin,
) {
    let tokens = &skin.theme().window;
    let p = Palette::new(tokens);
    field(pix, tokens, (PAD, y, geo.w - 2.0 * PAD, SEARCH_H), true, s);
    let x = PAD + 10.0;
    let width = geo.w - 2.0 * x;
    let shown = tail(skin, input, 15.0, width - 4.0);
    let typed = if input.is_empty() {
        label_text(
            pix,
            skin,
            placeholder,
            (x + 4.0, y + 23.0),
            15.0,
            p.dim_on_field,
            1.0,
            width,
            s,
        );
        0.0
    } else {
        label_text(
            pix,
            skin,
            shown,
            (x, y + 23.0),
            15.0,
            p.text_on_field,
            1.0,
            width,
            s,
        )
    };
    fill_rect(
        pix,
        (x + typed + 1.0, y + 8.0, 1.5, 20.0),
        tokens.highlight,
        1.0,
        s,
    );
}

/// A pergunta de um `{perguntar:…}`: nome da frase, rótulo, campo e botões.
fn render_ask(
    pix: &mut Pixmap,
    geo: &Geometry,
    view: &View,
    ask: &Ask,
    s: f32,
    skin: &Skin,
) -> Vec<Button> {
    let Some(ItemKind::Snippet { item, .. }) = view.items.get(ask.item).map(|i| &i.kind) else {
        return Vec::new();
    };
    let p = Palette::new(&skin.theme().window);
    let step = format!("Pergunta {} de {}", ask.answers.len() + 1, item.asks.len());
    header(pix, geo, view, &item.name, Some(&step), s, skin);
    let label = item.asks.get(ask.answers.len()).map_or("", String::as_str);
    label_text(
        pix,
        skin,
        label,
        (PAD, 62.0),
        14.0,
        p.text,
        1.0,
        geo.w - 2.0 * PAD,
        s,
    );
    card_field(pix, geo, &ask.input, "", ASK_FIELD_Y, s, skin);
    card_footer(pix, geo, view, s, skin)
}

/// O começo do texto num bloco com barra lateral, o campo do pedido e os botões.
fn render_prompt(
    pix: &mut Pixmap,
    geo: &Geometry,
    view: &View,
    prompt: &Prompt,
    s: f32,
    skin: &Skin,
) -> Vec<Button> {
    let tokens = &skin.theme().window;
    let p = Palette::new(tokens);
    header(pix, geo, view, "Pedir à IA", None, s, skin);
    fill_rect(
        pix,
        (PAD, 50.0, 2.0, 2.0 * LINE_H + 8.0),
        tokens.highlight,
        1.0,
        s,
    );
    let width = geo.w - 2.0 * PAD - 10.0;
    let excerpt = wrap(skin, prompt.card.text.trim(), 13.0, width - 12.0);
    for (row, text) in excerpt.iter().take(2).enumerate() {
        let more = row == 1 && excerpt.len() > 2;
        let text = if more {
            format!("{text}…")
        } else {
            text.clone()
        };
        label_text(
            pix,
            skin,
            &text,
            (PAD + 10.0, 68.0 + row as f32 * LINE_H),
            13.0,
            p.dim,
            1.0,
            width,
            s,
        );
    }
    card_field(
        pix,
        geo,
        &prompt.input,
        "ex.: deixe mais formal",
        PROMPT_FIELD_Y,
        s,
        skin,
    );
    let buttons = card_footer(pix, geo, view, s, skin);
    if !prompt.card.history.is_empty() {
        // Entre o Cancelar e o Enviar.
        let from = buttons.first().map_or(PAD, |b| b.x + b.w) + PAD;
        let to = buttons.last().map_or(geo.w, |b| b.x) - PAD;
        let what = "pedidos anteriores";
        let what_w = skin.window_text_width(what, 12.0);
        let mid = geo.h - CARD_FOOTER_H / 2.0;
        if from + 48.0 + what_w <= to {
            let key = keycap(pix, skin, "Setas", (from, mid), p.dim, 1.0, s);
            label_text(
                pix,
                skin,
                what,
                (from + key + 4.0, mid + 4.0),
                12.0,
                p.dim,
                1.0,
                what_w + 1.0,
                s,
            );
        }
    }
    buttons
}

/// O botão sob o ponto, em coordenadas locais do painel.
fn card_hit(buttons: &[Button], (x, y): (f32, f32)) -> Option<CardAction> {
    buttons
        .iter()
        .find(|b| x >= b.x && x < b.x + b.w && y >= b.y && y < b.y + b.h)
        .map(|b| b.action)
}

/// Medidas do corpo da prévia.
struct PreviewLayout {
    headers: [&'static str; 2],
    top: f32,
    /// A linha que separa o rodapé (ou a faixa de voz).
    bottom: f32,
    divider_x: f32,
}

fn preview_layout(geo: &Geometry, voice_enabled: bool) -> PreviewLayout {
    let voice_bar = if voice_enabled { VOICE_BAR_H } else { 0.0 };
    PreviewLayout {
        headers: ["ANTES", "DEPOIS"],
        top: HEADER_H + 1.0,
        bottom: geo.h - CARD_FOOTER_H - voice_bar,
        divider_x: (geo.w / 2.0).round(),
    }
}

/// Quebra por palavras para caber em `width`; palavra maior que a coluna é partida.
pub(crate) fn wrap(skin: &Skin, text: &str, size: f32, width: f32) -> Vec<String> {
    let space = skin.window_text_width(" ", size);
    let mut out = Vec::new();
    for paragraph in text.lines() {
        let mut line = String::new();
        let mut used = 0.0;
        for word in paragraph.split_whitespace() {
            let word_w = skin.window_text_width(word, size);
            if !line.is_empty() && used + space + word_w > width {
                out.push(std::mem::take(&mut line));
                used = 0.0;
            }
            if !line.is_empty() {
                line.push(' ');
                used += space;
            }
            if word_w <= width {
                line.push_str(word);
                used += word_w;
                continue;
            }
            let mut buf = [0; 4];
            for c in word.chars() {
                let c_w = skin.window_text_width(c.encode_utf8(&mut buf), size);
                if !line.is_empty() && used + c_w > width {
                    out.push(std::mem::take(&mut line));
                    used = 0.0;
                }
                line.push(c);
                used += c_w;
            }
            // A soma por caractere ignora o kerning: confere a linha inteira.
            used = skin.window_text_width(&line, size);
        }
        out.push(line);
    }
    out
}

/// Trechos de `line` (em bytes) marcados em `flags`, que são indexados pelos caracteres que
/// não são espaço a partir de `at`; o espaço entre duas palavras mudadas entra junto.
fn changed_runs(line: &str, flags: &[bool], at: &mut usize) -> Vec<(usize, usize)> {
    let mut runs: Vec<(usize, usize)> = Vec::new();
    let mut open = false;
    for (i, c) in line.char_indices() {
        if c.is_whitespace() {
            continue;
        }
        let changed = flags.get(*at) == Some(&true);
        *at += 1;
        if changed {
            let end = i + c.len_utf8();
            match runs.last_mut() {
                Some(run) if open => run.1 = end,
                _ => runs.push((i, end)),
            }
        }
        open = changed;
    }
    runs
}

/// Duas colunas separadas por uma linha (antes apagado, depois em destaque) e os botões.
fn render_preview(
    pix: &mut Pixmap,
    geo: &Geometry,
    view: &View,
    preview: &Preview,
    s: f32,
    skin: &Skin,
) -> Vec<Button> {
    let theme = skin.theme();
    let tokens = &theme.window;
    let p = Palette::new(tokens);
    let layout = preview_layout(geo, preview.voice_enabled);
    header(
        pix,
        geo,
        view,
        &preview.card.title,
        Some("Texto com IA"),
        s,
        skin,
    );

    let mid = layout.divider_x;
    let height = layout.bottom - layout.top;
    // Só o DEPOIS ganha um fundo sutil.
    fill_rect(
        pix,
        (mid, layout.top, geo.w - mid - 1.0, height),
        tokens.field,
        0.5,
        s,
    );
    fill_rect(pix, (mid, layout.top, 1.0, height), p.line, 1.0, s);
    let after_back = over(tokens.field, p.bg, 0.5);

    let text_top = layout.top + COLUMN_HEAD_H;
    let visible = (((layout.bottom - text_top - 4.0) / LINE_H).floor() as usize).max(1);
    let columns = [
        (0.0, Some(&preview.card.before), p.dim),
        (
            mid,
            preview.card.after.as_ref().ok(),
            legible(tokens.text, after_back),
        ),
    ];
    let mut longest = 0;
    for (i, (x, value, rgba)) in columns.into_iter().enumerate() {
        let head = if i == 0 {
            p.dim
        } else {
            legible(tokens.highlight, after_back)
        };
        heading_text(
            pix,
            view,
            skin,
            layout.headers[i],
            (x + PAD, layout.top + 18.0),
            11.0,
            head,
            mid - 2.0 * PAD,
            s,
        );
        let Some(value) = value else { continue };
        let inner = mid - 2.0 * PAD;
        let lines = wrap(skin, value, 13.0 * s, inner * s);
        longest = longest.max(lines.len());
        let (flags, tint) = if i == 0 {
            (
                &preview.changed.0,
                (skin.theme().window.danger, DIFF_REMOVED_ALPHA),
            )
        } else {
            (
                &preview.changed.1,
                (skin.theme().window.ok, DIFF_ADDED_ALPHA),
            )
        };
        // Posição em `flags` da primeira linha visível (a quebra só mexe nos espaços).
        let mut at: usize = lines
            .iter()
            .take(preview.scroll)
            .map(|line| line.chars().filter(|c| !c.is_whitespace()).count())
            .sum();
        for (row, line) in lines.iter().skip(preview.scroll).take(visible).enumerate() {
            let baseline = text_top + 14.0 + row as f32 * LINE_H;
            for (from, to) in changed_runs(line, flags, &mut at) {
                let width = |end: usize| skin.window_text_width(&line[..end], 13.0 * s) / s;
                let (left, right) = (width(from), width(to).min(inner));
                let area = (x + PAD + left, baseline - 13.0, right - left, 17.0);
                fill_rect(pix, area, tint.0, tint.1, s);
                if i == 0 {
                    let strike = (area.0, baseline - 4.0, area.2, 1.0);
                    fill_rect(pix, strike, tint.0, 1.0, s);
                }
            }
            label_text(
                pix,
                skin,
                line,
                (x + PAD, baseline),
                13.0,
                rgba,
                1.0,
                inner,
                s,
            );
        }
    }
    if let Err(message) = &preview.card.after {
        render_error(pix, geo, &layout, message, s, skin);
    }
    let max_scroll = longest.saturating_sub(visible);
    preview.max_scroll.set(max_scroll);
    if max_scroll > 0 {
        // Há mais texto: degradê no pé e barra de rolagem.
        if preview.scroll < max_scroll {
            for step in 0..5 {
                fill_rect(
                    pix,
                    (
                        1.0,
                        layout.bottom - 15.0 + step as f32 * 3.0,
                        geo.w - 2.0,
                        3.0,
                    ),
                    p.bg,
                    0.18 * (step + 1) as f32,
                    s,
                );
            }
        }
        scrollbar(
            pix,
            (geo.w - 5.0, text_top, layout.bottom - text_top - 4.0),
            longest,
            visible,
            preview.scroll.min(max_scroll),
            tokens.dim,
            s,
        );
    }
    if preview.voice_enabled {
        let bar_y = layout.bottom;
        fill_rect(pix, (1.0, bar_y, geo.w - 2.0, 1.0), p.line, 1.0, s);
        let mic_hover = view.hot == Some(CardAction::Mic);
        let (msg, emphasized) = preview.voice_bar_text(mic_hover);
        let recording = preview.voice_state == VoiceCardState::Recording;
        let is_error = matches!(preview.voice_state, VoiceCardState::Error(_));
        let mut x = PAD;
        if recording {
            fill_round(
                pix,
                (x, bar_y + (VOICE_BAR_H - 8.0) / 2.0, 8.0, 8.0),
                4.0,
                RECORDING_COLOR,
                1.0,
                s,
            );
            x += 14.0;
        }
        let color = if recording {
            legible(RECORDING_COLOR, p.bg)
        } else if is_error {
            legible(theme.notice.accent, p.bg)
        } else if emphasized {
            p.text
        } else {
            p.dim
        };
        label_text(
            pix,
            skin,
            msg,
            (x, bar_y + VOICE_BAR_H / 2.0 + 4.0),
            12.0,
            color,
            1.0,
            geo.w - x - PAD,
            s,
        );
    }
    card_footer(pix, geo, view, s, skin)
}

/// Erro na coluna do DEPOIS: "!" nas cores de aviso do tema e a mensagem, centrados.
fn render_error(
    pix: &mut Pixmap,
    geo: &Geometry,
    layout: &PreviewLayout,
    message: &str,
    s: f32,
    skin: &Skin,
) {
    let notice = &skin.theme().notice;
    let column = geo.w - layout.divider_x;
    let cx = layout.divider_x + column / 2.0;
    let lines = wrap(skin, message, 13.0 * s, (column - 3.0 * PAD) * s);
    let lines = &lines[..lines.len().min(3)];
    let block = 36.0 + lines.len() as f32 * LINE_H;
    let top =
        (layout.top + (layout.bottom - layout.top - block) / 2.0).max(layout.top + COLUMN_HEAD_H);
    let back = over(notice.fill, Palette::new(&skin.theme().window).bg, 1.0);
    fill_round(
        pix,
        (
            layout.divider_x + PAD / 2.0,
            top - 8.0,
            column - PAD,
            block + 12.0,
        ),
        8.0,
        back,
        1.0,
        s,
    );
    fill_round(
        pix,
        (cx - 12.0, top, 24.0, 24.0),
        12.0,
        notice.accent,
        1.0,
        s,
    );
    fill_round(pix, (cx - 1.5, top + 5.0, 3.0, 9.0), 1.5, back, 1.0, s);
    fill_round(pix, (cx - 1.5, top + 16.0, 3.0, 3.0), 1.5, back, 1.0, s);
    for (row, line) in lines.iter().enumerate() {
        let width = skin.window_text_width(line, 13.0);
        label_text(
            pix,
            skin,
            line,
            (cx - width / 2.0, top + 44.0 + row as f32 * LINE_H),
            13.0,
            legible(notice.text, back),
            1.0,
            width + 1.0,
            s,
        );
    }
}

fn draw_thumb(
    pix: &mut Pixmap,
    thumb: Option<&Pixmap>,
    x: f32,
    y: f32,
    s: f32,
    tokens: &toolbox_core::theme::WindowTokens,
) {
    let side = THUMB * s;
    if let Some(path) = rounded(x, y, side, side, tokens.radius / 3.0 * s) {
        pix.fill_path(
            &path,
            &paint(tokens.field, 1.0),
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
    let Some(thumb) = thumb else {
        return;
    };
    // Miniatura gerada para a escala da abertura; ajusta se a escala mudou.
    let k = side / thumb.width().max(thumb.height()) as f32;
    let (tw, th) = (thumb.width() as f32 * k, thumb.height() as f32 * k);
    let paint = PixmapPaint {
        quality: FilterQuality::Bilinear,
        ..PixmapPaint::default()
    };
    let t = Transform::from_row(k, 0.0, 0.0, k, x + (side - tw) / 2.0, y + (side - th) / 2.0);
    pix.draw_pixmap(0, 0, thumb.as_ref(), &paint, t, None);
}

/// Pede RGBA pré-multiplicada ao auxiliar; nunca decodifica PNG neste processo.
fn make_thumb(data: &[u8], side: u32) -> Option<Pixmap> {
    crate::isolated::thumbnail(data, side)
}

/// Pedido de miniatura: id da entrada, PNG e lado máximo em pixels.
type ThumbRequest = (u64, Arc<[u8]>, u32);

/// Laço da thread de miniaturas. Cada pedido custa um auxiliar isolado; com `cancel` ligado
/// (janela fechada), os pedidos ainda na fila são descartados e nenhum resultado é entregue.
fn run_thumb_worker(
    requests: Receiver<ThumbRequest>,
    results: &Sender<(u64, Option<Pixmap>)>,
    cancel: &AtomicBool,
    wake: &mut impl Write,
    mut make: impl FnMut(&[u8], u32) -> Option<Pixmap>,
) {
    for (id, data, side) in requests {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let thumb = make(&data, side);
        if cancel.load(Ordering::Relaxed) || results.send((id, thumb)).is_err() {
            return;
        }
        let _ = wake.write_all(&[2]);
    }
}

/// Solicita miniaturas ao auxiliar numa thread que vive enquanto a janela está aberta: ao fechar,
/// o `Sender` cai, o cancelamento é ligado e a thread termina depois da imagem em curso.
struct ThumbLoader {
    requests: Option<Sender<ThumbRequest>>,
    cancel: Option<Arc<AtomicBool>>,
    results: Receiver<(u64, Option<Pixmap>)>,
    result_tx: Sender<(u64, Option<Pixmap>)>,
    wake: UnixStream,
}

impl ThumbLoader {
    fn new(wake: UnixStream) -> Self {
        let (result_tx, results) = mpsc::channel();
        Self {
            requests: None,
            cancel: None,
            results,
            result_tx,
            wake,
        }
    }

    fn request(&mut self, id: u64, data: Arc<[u8]>, side: u32) {
        if self.requests.is_none() {
            let (tx, rx) = mpsc::channel::<ThumbRequest>();
            let results = self.result_tx.clone();
            let wake = match self.wake.try_clone() {
                Ok(w) => w,
                Err(error) => {
                    tracing::warn!(%error, "miniaturas indisponíveis");
                    return;
                }
            };
            let cancel = Arc::new(AtomicBool::new(false));
            let worker_cancel = Arc::clone(&cancel);
            let spawned = thread::Builder::new()
                .name("toolbox-clip-thumbs".into())
                .spawn(move || {
                    let mut wake = wake;
                    run_thumb_worker(rx, &results, &worker_cancel, &mut wake, make_thumb);
                });
            if let Err(error) = spawned {
                tracing::warn!(%error, "thread de miniaturas indisponível");
                return;
            }
            self.requests = Some(tx);
            self.cancel = Some(cancel);
        }
        if let Some(tx) = &self.requests {
            let _ = tx.send((id, data, side));
        }
    }

    fn stop(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.requests = None;
        while self.results.try_recv().is_ok() {}
    }
}

// ------------------------------------------------------------------------------ handle

enum Command {
    Open(Vec<Entry>, Option<String>, Instant),
    OpenSnippets(Vec<SnippetItem>, Option<String>, Instant),
    OpenPreview(PreviewCard, Instant),
    OpenPreviewVoice(
        PreviewCard,
        Arc<dyn VoiceCardPort>,
        VoiceCardRefiner,
        Instant,
    ),
    OpenPrompt(PromptCard, Instant),
    Close,
    SetFavorite(u64, bool),
    SetTheme(Box<Theme>),
    Shutdown,
}

/// Dono da thread da janela; o `Drop` fecha a janela e encerra a thread.
#[derive(Debug)]
pub struct ClipWindowHandle {
    commands: Sender<Command>,
    wake: UnixStream,
    worker: Option<JoinHandle<()>>,
    events: Sender<ClipWindowEvent>,
}

impl std::fmt::Debug for Command {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Só contagens: nunca o conteúdo das entradas.
        match self {
            Command::Open(entries, _, _) => write!(f, "Open({} entradas)", entries.len()),
            Command::OpenSnippets(items, _, _) => write!(f, "OpenSnippets({})", items.len()),
            Command::OpenPreview(..) => f.write_str("OpenPreview"),
            Command::OpenPreviewVoice(..) => f.write_str("OpenPreviewVoice"),
            Command::OpenPrompt(..) => f.write_str("OpenPrompt"),
            Command::Close => f.write_str("Close"),
            Command::SetFavorite(id, on) => write!(f, "SetFavorite({id}, {on})"),
            Command::SetTheme(_) => f.write_str("SetTheme"),
            Command::Shutdown => f.write_str("Shutdown"),
        }
    }
}

impl ClipWindowHandle {
    /// Conecta ao compositor numa thread própria. Sem layer-shell (ou sem Wayland) devolve
    /// `Err`, e o daemon desliga a janela com `DaemonEvent::IntegrationError`.
    pub fn spawn(tx: Sender<ClipWindowEvent>) -> io::Result<Self> {
        let (wake, read) = UnixStream::pair()?;
        wake.set_nonblocking(true)?;
        read.set_nonblocking(true)?;
        let thumb_wake = wake.try_clone()?;
        let (commands, rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let events = tx.clone();
        let worker = thread::Builder::new()
            .name("toolbox-clip-window".into())
            .spawn(move || match Runtime::connect(tx.clone(), thumb_wake) {
                Ok(runtime) => {
                    if ready_tx.send(Ok(())).is_ok()
                        && let Err(error) = runtime.run(rx, read)
                    {
                        let _ = tx.send(ClipWindowEvent::Error(error.to_string()));
                    }
                }
                Err(error) => {
                    let _ = ready_tx.send(Err(error.to_string()));
                }
            })?;
        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                commands,
                wake,
                worker: Some(worker),
                events,
            }),
            other => {
                let _ = worker.join();
                Err(io::Error::other(match other {
                    Ok(Err(message)) => message,
                    _ => "thread da janela do clipboard terminou antes da inicialização".into(),
                }))
            }
        }
    }

    /// Abre a janela com uma cópia das entradas (mais recentes primeiro, como
    /// `ClipHistory::entries`). `app_hint` é o `app_id` da janela ativa, devolvido no
    /// [`ClipWindowEvent::Paste`]. Abrir com a janela aberta recomeça.
    pub fn open(&self, entries_snapshot: Vec<Entry>, app_hint: Option<String>) {
        self.send(Command::Open(entries_snapshot, app_hint, Instant::now()));
    }

    /// Abre a janela no modo "frases"; com `ask`, já nas perguntas daquela frase.
    pub fn open_snippets(&self, snippets: Vec<SnippetItem>, ask: Option<String>) {
        self.send(Command::OpenSnippets(snippets, ask, Instant::now()));
    }

    /// Fecha sem escolha (gera [`ClipWindowEvent::Closed`] se estava aberta).
    pub fn close(&self) {
        self.send(Command::Close);
    }

    /// Põe a estrela de `id` em `on` na janela aberta (desfaz uma alternância que o histórico
    /// recusou, como o teto de `max_favorites_mib`). Sem janela aberta, não faz nada.
    pub fn set_favorite(&self, id: u64, on: bool) {
        self.send(Command::SetFavorite(id, on));
    }

    /// Atualiza o tema e redesenha somente se a janela estiver aberta.
    pub fn set_theme(&self, theme: &Theme) {
        self.send(Command::SetTheme(Box::new(theme.clone())));
    }

    fn send(&self, command: Command) {
        if self.commands.send(command).is_err() {
            let _ = self.events.send(ClipWindowEvent::Error(
                "thread da janela do clipboard indisponível".into(),
            ));
            return;
        }
        let mut wake = &self.wake;
        if let Err(e) = wake.write_all(&[1])
            && e.kind() != io::ErrorKind::WouldBlock
        {
            let _ = self.events.send(ClipWindowEvent::Error(e.to_string()));
        }
    }
}

impl Drop for ClipWindowHandle {
    fn drop(&mut self) {
        self.send(Command::Shutdown);
        if let Some(worker) = self.worker.take()
            && worker.join().is_err()
        {
            let _ = self.events.send(ClipWindowEvent::Error(
                "panic na thread da janela do clipboard".into(),
            ));
        }
    }
}

fn io_error(e: impl std::fmt::Display) -> io::Error {
    io::Error::other(e.to_string())
}

// ------------------------------------------------------------------------------ runtime

/// Geometria e alvos do último quadro enviado para esta surface.
struct PanelFrame {
    geo: Geometry,
    placement: PanelPlacement,
    buttons: Vec<Button>,
}

struct Surf {
    layer: LayerSurface,
    fs: Option<fscale::WpFractionalScaleV1>,
    viewport: Option<wp_viewport::WpViewport>,
    pool: Option<SlotPool>,
    bufs: Vec<Buffer>,
    buf_dims: (i32, i32),
    cur: usize,
    width: u32,
    height: u32,
    scale120: u32,
    configured: bool,
    frame_pending: bool,
    dirty: bool,
    /// Os buffers acabaram de ser criados: o próximo quadro declara damage total.
    need_full: bool,
    panel_frame: Option<PanelFrame>,
}

impl Surf {
    fn destroy(mut self) {
        if let Some(v) = self.viewport.take() {
            v.destroy();
        }
        if let Some(f) = self.fs.take() {
            f.destroy();
        }
    }

    fn scale(&self) -> f32 {
        if self.viewport.is_some() {
            self.scale120 as f32 / 120.0
        } else {
            self.scale120.div_ceil(120) as f32
        }
    }

    /// Garante `count` buffers `w`×`h` num pool novo (memória zerada = transparente).
    fn ensure_buffers(&mut self, shm: &Shm, w: i32, h: i32, count: usize) -> io::Result<()> {
        if self.buf_dims == (w, h) && self.bufs.len() == count {
            return Ok(());
        }
        self.bufs.clear();
        self.pool = None;
        let stride = w * 4;
        let mut pool =
            SlotPool::new(stride as usize * h as usize * count, shm).map_err(io_error)?;
        for _ in 0..count {
            let (buffer, _) = pool
                .create_buffer(w, h, stride, wl_shm::Format::Argb8888)
                .map_err(io_error)?;
            self.bufs.push(buffer);
        }
        self.pool = Some(pool);
        self.buf_dims = (w, h);
        self.cur = 0;
        self.need_full = true;
        Ok(())
    }
}

/// Uma abertura da janela.
struct Session {
    view: View,
    app_hint: Option<String>,
    /// A surface que recebeu `enter` (as outras já foram destruídas).
    entered: bool,
    /// O teclado entrou na nossa surface em algum momento.
    had_focus: bool,
    hover: Option<usize>,
    /// Onde o cursor entrou: o cartão de prévia fica junto dele.
    anchor: (f64, f64),
    request_ns: u64,
    requested: Instant,
    shown: FirstFrame,
}

/// Medição do primeiro quadro (`wp_presentation`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FirstFrame {
    /// O próximo quadro pede feedback.
    Pending,
    /// Feedback pedido; um `discarded` volta para `Pending`.
    Waiting,
    Done,
}

/// Colagem à espera da devolução do foco.
struct PendingPaste {
    /// O evento a mandar; `focus_returned` é preenchido na hora.
    event: ClipWindowEvent,
    deadline: Instant,
}

/// Repetição de tecla segurada (só enquanto a tecla está segurada).
struct Repeat {
    raw: u32,
    action: KeyAction,
    next: Instant,
}

struct Runtime {
    connection: Connection,
    queue: wayland_client::EventQueue<App>,
    app: App,
}

/// Estado de execução do microfone e do refinamento por voz enquanto o cartão está aberto.
struct VoiceRuntime {
    port: Arc<dyn VoiceCardPort>,
    refine: VoiceCardRefiner,
    events_tx: Sender<VoiceCardEvent>,
    events_rx: Receiver<VoiceCardEvent>,
    refine_tx: Sender<(u64, Result<String, String>)>,
    refine_rx: Receiver<(u64, Result<String, String>)>,
    refine_gen: u64,
    refine_cancel: Option<Arc<AtomicBool>>,
    /// Prazo único da transcrição depois do segundo clique (só existe em `Transcribing`).
    transcribe_deadline: Option<Instant>,
}

impl VoiceRuntime {
    fn new(port: Arc<dyn VoiceCardPort>, refine: VoiceCardRefiner) -> Self {
        let (events_tx, events_rx) = mpsc::channel();
        let (refine_tx, refine_rx) = mpsc::channel();
        Self {
            port,
            refine,
            events_tx,
            events_rx,
            refine_tx,
            refine_rx,
            refine_gen: 0,
            refine_cancel: None,
            transcribe_deadline: None,
        }
    }
}

struct App {
    /// Tema ativo, com a fonte já carregada.
    skin: Skin,
    registry_state: RegistryState,
    seat_state: SeatState,
    output_state: OutputState,
    compositor: CompositorState,
    shell: LayerShell,
    shm: Shm,
    surfs: Vec<Surf>,
    pointer: Option<wl_pointer::WlPointer>,
    /// `wp_cursor_shape`: sem ele no compositor, o cursor fica como está.
    cursor_shapes: Option<CursorShapeManager>,
    cursor_device: Option<WpCursorShapeDeviceV1>,
    /// Cursor pedido desde o último `enter` (`true` = mão) e o serial dele.
    cursor_hand: Option<bool>,
    enter_serial: u32,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    modifiers: Modifiers,
    repeat_info: (Duration, Duration),
    repeat: Option<Repeat>,
    fm: Option<fmanager::WpFractionalScaleManagerV1>,
    vm: Option<wp_viewporter::WpViewporter>,
    presentation: Option<wp_presentation::WpPresentation>,
    clock: u32,
    session: Option<Session>,
    pending: Option<PendingPaste>,
    panel: Option<Pixmap>,
    thumbs: HashMap<u64, Option<Pixmap>>,
    thumb_requested: std::collections::HashSet<u64>,
    loader: ThumbLoader,
    /// Canal de acorde compartilhado para eventos de voz e refinamento (sem polling).
    wake: UnixStream,
    /// Integração de voz da sessão aberta, quando `OpenPreviewVoice`.
    voice: Option<VoiceRuntime>,
    deadline: Option<Instant>,
    tx: Sender<ClipWindowEvent>,
}

fn clock_ns(clock: u32) -> io::Result<u64> {
    let mut t = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: ponteiro válido e clock_id anunciado pelo compositor, verificado pelo retorno.
    if unsafe { libc::clock_gettime(clock as libc::clockid_t, &mut t) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(t.tv_sec as u64 * 1_000_000_000 + t.tv_nsec as u64)
}

impl Runtime {
    fn connect(tx: Sender<ClipWindowEvent>, thumb_wake: UnixStream) -> io::Result<Self> {
        let connection = Connection::connect_to_env().map_err(io_error)?;
        Self::from_connection(connection, tx, thumb_wake)
    }

    fn from_connection(
        connection: Connection,
        tx: Sender<ClipWindowEvent>,
        thumb_wake: UnixStream,
    ) -> io::Result<Self> {
        let (globals, queue) = registry_queue_init(&connection).map_err(io_error)?;
        let qh = queue.handle();
        let voice_wake = thumb_wake.try_clone()?;
        let app = App {
            skin: Skin::toolbox(),
            registry_state: RegistryState::new(&globals),
            seat_state: SeatState::new(&globals, &qh),
            output_state: OutputState::new(&globals, &qh),
            compositor: CompositorState::bind(&globals, &qh).map_err(io_error)?,
            shell: LayerShell::bind(&globals, &qh).map_err(io_error)?,
            shm: Shm::bind(&globals, &qh).map_err(io_error)?,
            surfs: Vec::new(),
            pointer: None,
            cursor_shapes: CursorShapeManager::bind(&globals, &qh).ok(),
            cursor_device: None,
            cursor_hand: None,
            enter_serial: 0,
            keyboard: None,
            modifiers: Modifiers::default(),
            repeat_info: (Duration::from_millis(400), Duration::from_millis(40)),
            repeat: None,
            fm: globals.bind(&qh, 1..=1, ()).ok(),
            vm: globals.bind(&qh, 1..=1, ()).ok(),
            presentation: globals.bind(&qh, 1..=2, ()).ok(),
            clock: libc::CLOCK_MONOTONIC as u32,
            session: None,
            pending: None,
            panel: None,
            thumbs: HashMap::new(),
            thumb_requested: std::collections::HashSet::new(),
            loader: ThumbLoader::new(thumb_wake),
            wake: voice_wake,
            voice: None,
            deadline: None,
            tx,
        };
        let mut runtime = Self {
            connection,
            queue,
            app,
        };
        runtime
            .queue
            .roundtrip(&mut runtime.app)
            .map_err(io_error)?;
        Ok(runtime)
    }

    fn run(mut self, commands: Receiver<Command>, mut wake: UnixStream) -> io::Result<()> {
        let result = (|| {
            loop {
                self.queue
                    .dispatch_pending(&mut self.app)
                    .map_err(io_error)?;
                for command in commands.try_iter() {
                    match command {
                        Command::Open(entries, app_hint, requested) => {
                            let qh = self.queue.handle();
                            let view = View::new(entries);
                            if let Err(error) = self.app.open(view, app_hint, requested, &qh) {
                                self.app.abort(error);
                            }
                        }
                        Command::OpenSnippets(items, ask, requested) => {
                            let qh = self.queue.handle();
                            let view = View::snippets(items, ask.as_deref());
                            if let Err(error) = self.app.open(view, None, requested, &qh) {
                                self.app.abort(error);
                            }
                        }
                        Command::OpenPreview(card, requested) => {
                            let qh = self.queue.handle();
                            let view = View::preview(card);
                            if let Err(error) = self.app.open(view, None, requested, &qh) {
                                self.app.abort(error);
                            }
                        }
                        Command::OpenPreviewVoice(card, port, refine, requested) => {
                            let qh = self.queue.handle();
                            let view = View::preview_voice(card);
                            if let Err(error) = self.app.open(view, None, requested, &qh) {
                                self.app.abort(error);
                            } else {
                                self.app.voice = Some(VoiceRuntime::new(port, refine));
                            }
                        }
                        Command::OpenPrompt(card, requested) => {
                            let qh = self.queue.handle();
                            let view = View::prompt(card);
                            if let Err(error) = self.app.open(view, None, requested, &qh) {
                                self.app.abort(error);
                            }
                        }
                        Command::Close => self.app.cancel(),
                        Command::SetFavorite(id, on) => self.app.set_favorite(id, on),
                        Command::SetTheme(theme) => {
                            // As fontes do tema são lidas aqui, fora do desenho.
                            self.app.skin = Skin::new(*theme);
                            self.app.mark_dirty();
                        }
                        Command::Shutdown => return Ok(()),
                    }
                }
                self.app.collect_thumbs();
                self.app.collect_voice();
                self.app.tick(Instant::now());
                if let Err(error) = self.app.draw_dirty(&self.queue.handle()) {
                    self.app.abort(error);
                }
                let flush_blocked = match self.connection.flush() {
                    Ok(()) => false,
                    Err(wayland_client::backend::WaylandError::Io(e))
                        if e.kind() == io::ErrorKind::WouldBlock =>
                    {
                        true
                    }
                    Err(e) => return Err(io_error(e)),
                };
                let Some(guard) = self.queue.prepare_read() else {
                    continue;
                };
                let mut fds = [
                    libc::pollfd {
                        fd: self.connection.as_fd().as_raw_fd(),
                        events: libc::POLLIN | if flush_blocked { libc::POLLOUT } else { 0 },
                        revents: 0,
                    },
                    libc::pollfd {
                        fd: wake.as_raw_fd(),
                        events: libc::POLLIN,
                        revents: 0,
                    },
                ];
                let timeout = self
                    .app
                    .next_deadline()
                    .map(|d| d.saturating_duration_since(Instant::now()));
                crate::sys::poll(&mut fds, timeout)?;
                if fds[0].revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
                    drop(guard);
                    return Err(io::Error::other("conexão Wayland encerrada"));
                }
                if fds[0].revents & libc::POLLIN != 0 {
                    guard.read().map_err(io_error)?;
                } else {
                    drop(guard);
                }
                if fds[1].revents & libc::POLLIN != 0 {
                    let mut bytes = [0; 128];
                    loop {
                        match wake.read(&mut bytes) {
                            Ok(0) => return Ok(()),
                            Ok(_) => {}
                            Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                            Err(e) => return Err(e),
                        }
                    }
                }
            }
        })();
        self.app.cancel();
        let _ = self.connection.flush();
        result
    }
}

impl App {
    fn find(&self, surface: &wl_surface::WlSurface) -> Option<usize> {
        self.surfs
            .iter()
            .position(|s| s.layer.wl_surface() == surface)
    }

    fn make_surface(&self, qh: &QueueHandle<Self>, output: Option<&wl_output::WlOutput>) -> Surf {
        let s = self.compositor.create_surface(qh);
        let fs = self.fm.as_ref().map(|m| m.get_fractional_scale(&s, qh, ()));
        let viewport = self.vm.as_ref().map(|m| m.get_viewport(&s, qh, ()));
        let l = self.shell.create_layer_surface(
            qh,
            s,
            Layer::Overlay,
            Some("toolbox-clipboard"),
            output,
        );
        l.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
        l.set_size(0, 0);
        l.set_exclusive_zone(-1);
        // Teclado só depois de escolhida a saída (senão o foco iria para a surface errada).
        l.set_keyboard_interactivity(KeyboardInteractivity::None);
        l.commit();
        Surf {
            layer: l,
            fs,
            viewport,
            pool: None,
            bufs: Vec::new(),
            buf_dims: (0, 0),
            cur: 0,
            width: 0,
            height: 0,
            scale120: 120,
            configured: false,
            frame_pending: false,
            dirty: false,
            need_full: false,
            panel_frame: None,
        }
    }

    fn open(
        &mut self,
        mut view: View,
        app_hint: Option<String>,
        requested: Instant,
        qh: &QueueHandle<Self>,
    ) -> io::Result<()> {
        self.cancel();
        view.fit(&self.skin);
        // Uma colagem ainda à espera do foco sai agora: a abertura nova vence.
        self.flush_pending(false);
        let request_ns = clock_ns(self.clock)?
            .saturating_sub(requested.elapsed().as_nanos().min(u64::MAX as u128) as u64);
        let outputs: Vec<wl_output::WlOutput> = self.output_state.outputs().collect();
        if outputs.is_empty() {
            let surf = self.make_surface(qh, None);
            self.surfs.push(surf);
        } else {
            for output in &outputs {
                let surf = self.make_surface(qh, Some(output));
                self.surfs.push(surf);
            }
        }
        tracing::debug!(
            entries = view.items.len(),
            surfaces = self.surfs.len(),
            "janela do clipboard solicitada"
        );
        self.session = Some(Session {
            view,
            app_hint,
            entered: false,
            had_focus: false,
            hover: None,
            anchor: (0.0, 0.0),
            request_ns,
            requested,
            shown: FirstFrame::Pending,
        });
        self.deadline = Some(Instant::now() + CONFIGURE_DEADLINE);
        Ok(())
    }

    /// Destrói surfaces e buffers; devolve a sessão encerrada, se havia uma.
    fn teardown(&mut self) -> Option<Session> {
        let session = self.session.take();
        if let Some(voice) = self.voice.take() {
            if let Some(cancel) = voice.refine_cancel {
                cancel.store(true, Ordering::Release);
            }
            if session
                .as_ref()
                .and_then(|s| s.view.preview.as_ref())
                .is_some_and(|p| p.voice_state.is_handy_active())
            {
                voice.port.cancel();
            }
        }
        for surf in self.surfs.drain(..) {
            surf.destroy();
        }
        self.panel = None;
        self.thumbs.clear();
        self.thumb_requested.clear();
        self.loader.stop();
        self.repeat = None;
        self.deadline = None;
        if session.is_some() {
            tracing::debug!("janela do clipboard fechada e buffers liberados");
        }
        session
    }

    fn cancel(&mut self) {
        if self.teardown().is_some() {
            let _ = self.tx.send(ClipWindowEvent::Closed);
        }
    }

    fn abort(&mut self, error: impl std::fmt::Display) {
        tracing::warn!(%error, "janela do clipboard: erro de integração");
        let _ = self.tx.send(ClipWindowEvent::Error(error.to_string()));
        self.cancel();
    }

    /// Escolha feita: fecha já e cola quando o foco voltar. Uma frase com perguntas fica
    /// aberta até a última resposta.
    fn choose(&mut self, plain: bool) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let submit = session.view.submit();
        let event = match submit {
            Submit::Nothing => return,
            Submit::Asking => {
                self.repeat = None;
                // O painel muda de tamanho: o quadro anterior precisa sumir inteiro.
                for surf in &mut self.surfs {
                    surf.need_full = true;
                }
                return self.mark_dirty();
            }
            Submit::Entry(id) => ClipWindowEvent::Paste {
                id,
                plain,
                app_hint: session.app_hint.clone(),
                focus_returned: false,
            },
            Submit::Snippet { name, answers } => ClipWindowEvent::Snippet {
                name,
                answers,
                focus_returned: false,
            },
            Submit::Prompt(answers) => ClipWindowEvent::Prompt {
                answers,
                focus_returned: false,
            },
        };
        self.close_then_send(event);
    }

    /// Botão "Colar em sequência": fecha já e manda os ids quando o foco voltar.
    fn choose_sequence(&mut self) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let event = ClipWindowEvent::Sequence {
            ids: session.view.seq_marks.clone(),
            app_hint: session.app_hint.clone(),
            focus_returned: false,
        };
        self.close_then_send(event);
    }

    fn close_then_send(&mut self, event: ClipWindowEvent) {
        if self.teardown().is_none() {
            return;
        }
        // Sem foco de teclado não haverá `leave`: o prazo cobre o compositor tirar a surface.
        self.pending = Some(PendingPaste {
            event,
            deadline: Instant::now() + FOCUS_WAIT,
        });
    }

    fn flush_pending(&mut self, focus_returned: bool) {
        if let Some(mut p) = self.pending.take() {
            if let ClipWindowEvent::Paste {
                focus_returned: returned,
                ..
            }
            | ClipWindowEvent::Sequence {
                focus_returned: returned,
                ..
            }
            | ClipWindowEvent::Snippet {
                focus_returned: returned,
                ..
            }
            | ClipWindowEvent::Prompt {
                focus_returned: returned,
                ..
            }
            | ClipWindowEvent::Preview {
                focus_returned: returned,
                ..
            }
            | ClipWindowEvent::PreviewVoice {
                focus_returned: returned,
                ..
            } = &mut p.event
            {
                *returned = focus_returned;
            }
            tracing::debug!(focus_returned, "colagem pedida pela janela");
            let _ = self.tx.send(p.event);
        }
    }

    fn next_deadline(&self) -> Option<Instant> {
        [
            self.deadline,
            self.pending.as_ref().map(|p| p.deadline),
            self.repeat.as_ref().map(|r| r.next),
            self.voice.as_ref().and_then(|v| v.transcribe_deadline),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    fn tick(&mut self, now: Instant) {
        if self.deadline.is_some_and(|d| now >= d) {
            if self
                .session
                .as_ref()
                .is_some_and(|s| !s.entered && s.view.preview.is_some())
                && let Some(idx) = self.surfs.iter().position(|s| s.configured)
            {
                let (w, h) = (self.surfs[idx].width as f64, self.surfs[idx].height as f64);
                let anchor = (
                    (w - f64::from(PREVIEW_W)) / 2.0,
                    (h - f64::from(PREVIEW_H)) / 2.0,
                );
                self.settle_surface(idx, anchor);
            } else {
                tracing::warn!(
                    "janela do clipboard sem wl_pointer.enter no prazo; abertura cancelada"
                );
                self.cancel();
            }
        }
        if self.pending.as_ref().is_some_and(|p| now >= p.deadline) {
            self.flush_pending(false);
        }
        self.expire_voice_transcription(now);
        if let Some(repeat) = self.repeat.as_mut()
            && now >= repeat.next
        {
            repeat.next = now + self.repeat_info.1;
            let action = repeat.action.clone();
            self.apply(action);
        }
    }

    /// Fim do prazo único da transcrição: sem hook (o Handy ignora texto vazio), cancela o
    /// processamento no Handy, descarta um hook tardio e ressincroniza o estado do cartão.
    fn expire_voice_transcription(&mut self, now: Instant) {
        let Some(voice) = self.voice.as_mut() else {
            return;
        };
        if !voice.transcribe_deadline.is_some_and(|d| now >= d) {
            return;
        }
        voice.transcribe_deadline = None;
        let waiting = self
            .session
            .as_mut()
            .and_then(|s| s.view.preview.as_mut())
            .filter(|p| p.voice_state == VoiceCardState::Transcribing);
        if let Some(preview) = waiting {
            preview.voice_state = VoiceCardState::Error(VOICE_CARD_NO_SPEECH_MSG.into());
            voice.port.cancel();
            self.mark_dirty();
        }
    }

    fn settle_surface(&mut self, idx: usize, anchor: (f64, f64)) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        session.entered = true;
        session.anchor = anchor;
        self.deadline = None;
        let keep = self.surfs.swap_remove(idx);
        for other in self.surfs.drain(..) {
            other.destroy();
        }
        keep.layer
            .set_keyboard_interactivity(KeyboardInteractivity::OnDemand);
        self.surfs.push(keep);
        self.set_cursor(false);
        self.mark_dirty();
    }

    fn rows(&self) -> usize {
        self.surfs
            .first()
            .filter(|s| s.configured)
            .map_or(1, |s| Geometry::new(s.width as f32, s.height as f32).rows())
    }

    fn mark_dirty(&mut self) {
        for surf in &mut self.surfs {
            surf.dirty = true;
        }
    }

    fn set_favorite(&mut self, id: u64, on: bool) {
        let rows = self.rows();
        let Some(session) = self.session.as_mut() else {
            return;
        };
        if session.view.set_favorite(id, on) {
            session.view.ensure_visible(rows);
            self.mark_dirty();
        }
    }

    fn apply(&mut self, action: KeyAction) {
        let rows = self.rows();
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let view = &mut session.view;
        match action {
            KeyAction::Close => return self.cancel(),
            KeyAction::Paste { plain } => return self.choose(plain),
            KeyAction::Move(d) => view.move_by(d),
            KeyAction::Page(d) => view.move_by(d * rows as isize),
            KeyAction::First => view.move_by(isize::MIN / 2),
            KeyAction::Last => view.move_by(isize::MAX / 2),
            KeyAction::Backspace => view.backspace(),
            KeyAction::ClearQuery => view.clear_query(),
            KeyAction::ToggleFavorite => {
                if let Some(id) = view.toggle_favorite_at(view.selected) {
                    let _ = self.tx.send(ClipWindowEvent::ToggleFavorite { id });
                }
            }
            KeyAction::Type(text) => view.type_text(&text),
            KeyAction::Choose(PreviewChoice::Cancel) => return self.cancel(),
            KeyAction::Choose(choice) => {
                let event = if let Some(preview) = &session.view.preview
                    && preview.voice_enabled
                {
                    ClipWindowEvent::PreviewVoice {
                        choice,
                        text: preview.card.after.clone().unwrap_or_default(),
                        focus_returned: false,
                    }
                } else {
                    ClipWindowEvent::Preview {
                        choice,
                        focus_returned: false,
                    }
                };
                return self.close_then_send(event);
            }
            KeyAction::None => return,
        }
        session.view.ensure_visible(rows);
        self.mark_dirty();
    }

    fn collect_thumbs(&mut self) {
        let mut any = false;
        while let Ok((id, thumb)) = self.loader.results.try_recv() {
            if self.session.is_some() {
                self.thumbs.insert(id, thumb);
                any = true;
            }
        }
        if any {
            self.mark_dirty();
        }
    }

    /// Alterna o botão de microfone no cartão da prévia do Editar por voz.
    fn toggle_voice_mic(&mut self) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let Some(preview) = session.view.preview.as_mut() else {
            return;
        };
        let Some(voice) = self.voice.as_mut() else {
            return;
        };
        match preview.voice_state {
            VoiceCardState::Idle | VoiceCardState::Error(_) => {
                preview.voice_state = VoiceCardState::Starting;
                let tx = voice.events_tx.clone();
                let wake = self.wake.try_clone().ok();
                let sink: VoiceCardSink = Arc::new(move |ev| {
                    if tx.send(ev).is_ok()
                        && let Some(mut w) = wake.as_ref().and_then(|s| s.try_clone().ok())
                    {
                        let _ = w.write_all(&[3]);
                    }
                });
                voice.port.start(sink);
                self.mark_dirty();
            }
            VoiceCardState::Recording => {
                preview.voice_state = VoiceCardState::Transcribing;
                voice.transcribe_deadline = Some(Instant::now() + VOICE_CARD_TRANSCRIBE_DEADLINE);
                voice.port.stop();
                self.mark_dirty();
            }
            _ => {}
        }
    }

    /// Recebe eventos assíncronos do Handy e da thread de refinamento por voz.
    fn collect_voice(&mut self) {
        let mut dirty = false;
        let mut resized = false;
        let mut start_refine: Option<String> = None;

        if let (Some(session), Some(voice)) = (self.session.as_mut(), self.voice.as_mut())
            && let Some(preview) = session.view.preview.as_mut()
        {
            while let Ok(ev) = voice.events_rx.try_recv() {
                match ev {
                    VoiceCardEvent::Started(Ok(())) => {
                        if preview.voice_state == VoiceCardState::Starting {
                            preview.voice_state = VoiceCardState::Recording;
                            dirty = true;
                        }
                    }
                    VoiceCardEvent::Started(Err(msg)) => {
                        if preview.voice_state.is_handy_active() {
                            preview.voice_state = VoiceCardState::Error(msg);
                            dirty = true;
                        }
                    }
                    VoiceCardEvent::Cancelled => {
                        if preview.voice_state.is_handy_active() {
                            preview.voice_state = VoiceCardState::Idle;
                            dirty = true;
                        }
                    }
                    VoiceCardEvent::Transcript(spoken) => {
                        if matches!(
                            preview.voice_state,
                            VoiceCardState::Recording | VoiceCardState::Transcribing
                        ) {
                            if spoken.trim().is_empty() {
                                preview.voice_state =
                                    VoiceCardState::Error("Nenhuma fala detectada".into());
                                dirty = true;
                            } else {
                                preview.voice_state = VoiceCardState::Refining;
                                start_refine = Some(spoken);
                                dirty = true;
                            }
                        }
                    }
                }
            }

            if preview.voice_state != VoiceCardState::Transcribing {
                voice.transcribe_deadline = None;
            }
            if let Some(spoken) = start_refine {
                if let Some(prev) = voice.refine_cancel.take() {
                    prev.store(true, Ordering::Release);
                }
                let current = preview.card.after.clone().unwrap_or_default();
                voice.refine_gen = voice.refine_gen.wrapping_add(1);
                let generation = voice.refine_gen;
                let cancel = Arc::new(AtomicBool::new(false));
                voice.refine_cancel = Some(Arc::clone(&cancel));
                let refine = Arc::clone(&voice.refine);
                let tx = voice.refine_tx.clone();
                let wake = self.wake.try_clone().ok();
                if thread::Builder::new()
                    .name("toolbox-voice-refine".into())
                    .spawn(move || {
                        let res = refine(&current, &spoken, &cancel);
                        if tx.send((generation, res)).is_ok()
                            && let Some(mut w) = wake
                        {
                            let _ = w.write_all(&[4]);
                        }
                    })
                    .is_err()
                {
                    preview.voice_state =
                        VoiceCardState::Error("Não deu para iniciar o refinamento".into());
                    dirty = true;
                }
            }

            while let Ok((generation, res)) = voice.refine_rx.try_recv() {
                if generation != voice.refine_gen {
                    continue;
                }
                voice.refine_cancel = None;
                match res {
                    Ok(refined) => {
                        preview.apply_refined(refined);
                        resized = true;
                        dirty = true;
                    }
                    Err(msg) => {
                        preview.voice_state = VoiceCardState::Error(msg);
                        dirty = true;
                    }
                }
            }
        }

        if resized {
            if let Some(session) = self.session.as_mut() {
                session.view.fit(&self.skin);
            }
            for surf in &mut self.surfs {
                surf.need_full = true;
            }
        }
        if dirty {
            self.mark_dirty();
        }
    }

    /// Pede as miniaturas das linhas visíveis que ainda não foram pedidas.
    fn request_thumbs(&mut self, scale: f32) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let rows = self.rows();
        let side = (THUMB * scale).ceil() as u32;
        let view = &session.view;
        let mut wanted = Vec::new();
        for &index in view.filtered.iter().skip(view.scroll).take(rows) {
            let item = &view.items[index];
            if let ItemKind::Image {
                data,
                dims: Some(_),
                ..
            } = &item.kind
                && !self.thumb_requested.contains(&item.id)
            {
                wanted.push((item.id, Arc::clone(data)));
            }
        }
        for (id, data) in wanted {
            self.thumb_requested.insert(id);
            self.loader.request(id, data, side);
        }
    }

    fn draw_dirty(&mut self, qh: &QueueHandle<Self>) -> io::Result<()> {
        for idx in 0..self.surfs.len() {
            if self.surfs[idx].dirty && !self.surfs[idx].frame_pending {
                self.draw(idx, qh)?;
            }
        }
        Ok(())
    }

    fn draw(&mut self, idx: usize, qh: &QueueHandle<Self>) -> io::Result<()> {
        let Some(session) = self.session.as_ref() else {
            return Ok(());
        };
        let surf = &mut self.surfs[idx];
        if !surf.configured {
            return Ok(());
        }
        let scale = surf.scale();
        let w = (surf.width as f32 * scale).ceil() as i32;
        let h = (surf.height as f32 * scale).ceil() as i32;
        if w <= 0 || h <= 0 || w > 16384 || h > 16384 {
            return Err(io::Error::other("dimensões da janela fora do limite"));
        }
        let s = surf.layer.wl_surface().clone();
        if let Some(v) = &surf.viewport {
            s.set_buffer_scale(1);
            v.set_destination(surf.width as i32, surf.height as i32);
        }
        if !session.entered {
            // Sondagem: só mapeia a surface para receber `enter` (como o overlay do menu).
            let (pw, ph) = if surf.viewport.is_some() {
                (1, 1)
            } else {
                (w, h)
            };
            if surf.viewport.is_none() {
                s.set_buffer_scale(scale as i32);
            }
            surf.ensure_buffers(&self.shm, pw, ph, 1)?;
            if let Some(buf) = surf.bufs.first()
                && !buf.slot().has_active_buffers()
            {
                s.damage_buffer(0, 0, pw, ph);
                buf.attach_to(&s).map_err(io_error)?;
            }
            s.commit();
            surf.dirty = false;
            return Ok(());
        }
        if surf.viewport.is_none() {
            s.set_buffer_scale(scale as i32);
        }
        let geo = Geometry::for_view(
            &session.view,
            session.anchor,
            surf.width as f32,
            surf.height as f32,
        );
        let pw = (geo.w * scale).ceil() as u32;
        let ph = (geo.h * scale).ceil() as u32;
        if self
            .panel
            .as_ref()
            .is_none_or(|p| p.width() != pw || p.height() != ph)
        {
            self.panel = Some(
                Pixmap::new(pw, ph).ok_or_else(|| io::Error::other("falha ao alocar o painel"))?,
            );
        }
        let Some(panel) = self.panel.as_mut() else {
            return Ok(());
        };
        let buttons = render_panel(
            panel,
            &geo,
            &session.view,
            session.hover,
            &self.thumbs,
            scale,
            &self.skin,
        );
        surf.ensure_buffers(&self.shm, w, h, 2)?;
        // Com viewport, o compositor mapeia todo o buffer (arredondado para cima)
        // ao tamanho lógico. O hit usa a mesma origem e a mesma conversão do desenho.
        let buffer_per_logical = if surf.viewport.is_some() {
            (w as f32 / surf.width as f32, h as f32 / surf.height as f32)
        } else {
            (scale, scale)
        };
        let placement = PanelPlacement::new((geo.x, geo.y), scale, buffer_per_logical);
        let origin = placement.origin;
        let n = surf.bufs.len();
        let Some(pool) = surf.pool.as_mut() else {
            return Ok(());
        };
        let mut picked = None;
        for k in 1..=n {
            let i = (surf.cur + k) % n;
            let Some(canvas) = surf.bufs[i].canvas(pool) else {
                continue;
            };
            if session.view.ask.is_some() {
                // O cartão é menor que a lista que estava no buffer.
                canvas.fill(0);
            }
            blit(panel, origin, canvas, w, h);
            picked = Some(i);
            break;
        }
        let Some(i) = picked else {
            return Ok(());
        };
        surf.cur = i;
        if surf.need_full {
            s.damage_buffer(0, 0, w, h);
            surf.need_full = false;
        } else {
            s.damage_buffer(origin.0, origin.1, pw as i32, ph as i32);
        }
        s.frame(qh, s.clone());
        surf.frame_pending = true;
        let measure = session.shown == FirstFrame::Pending;
        if measure && let Some(p) = &self.presentation {
            p.feedback(&s, qh, session.request_ns);
        }
        surf.bufs[i].attach_to(&s).map_err(io_error)?;
        s.commit();
        surf.panel_frame = Some(PanelFrame {
            // Cliques no mesmo painel que foi desenhado: sem a faixa da sombra dura do tema.
            geo: geo.content(&self.skin),
            placement,
            buttons,
        });
        surf.dirty = false;
        if measure {
            let requested = session.requested;
            let next = if self.presentation.is_some() {
                FirstFrame::Waiting
            } else {
                // Sem `wp_presentation`: o melhor que há é o tempo até o commit.
                let ms = requested.elapsed().as_secs_f64() * 1000.0;
                let _ = self.tx.send(ClipWindowEvent::Shown { first_frame_ms: ms });
                FirstFrame::Done
            };
            if let Some(session) = self.session.as_mut() {
                session.shown = next;
            }
        }
        self.request_thumbs(scale);
        Ok(())
    }

    /// Pede a mão ou a seta, só quando muda.
    fn set_cursor(&mut self, hand: bool) {
        if self.cursor_hand.replace(hand) == Some(hand) {
            return;
        }
        if let Some(device) = &self.cursor_device {
            let shape = if hand { Shape::Pointer } else { Shape::Default };
            device.set_shape(self.enter_serial, shape);
        }
    }

    fn pointer_event(&mut self, idx: usize, kind: &PointerEventKind, position: (f64, f64)) {
        match kind {
            PointerEventKind::Enter { serial } => {
                self.enter_serial = *serial;
                self.cursor_hand = None;
            }
            PointerEventKind::Leave { .. } => self.cursor_hand = None,
            _ => {}
        }
        let Some(session) = self.session.as_mut() else {
            return;
        };
        if !session.entered {
            if matches!(kind, PointerEventKind::Enter { .. }) {
                self.settle_surface(idx, position);
            }
            return;
        }
        if matches!(
            kind,
            PointerEventKind::Press {
                button: BTN_RIGHT,
                ..
            }
        ) {
            return self.cancel();
        }
        let Some(frame) = self.surfs[idx].panel_frame.as_ref() else {
            return;
        };
        let local = frame.placement.local(position);
        let hit = frame.geo.hit_local(local.0, local.1);
        let rows = frame.geo.rows();
        let over = || card_hit(&frame.buttons, local);
        match kind {
            PointerEventKind::Motion { .. } | PointerEventKind::Enter { .. } => {
                let card = session.view.preview.is_some()
                    || session.view.prompt.is_some()
                    || session.view.ask.is_some();
                let (hover, on_star) = match hit {
                    _ if card => (None, false),
                    Hit::Row(r) | Hit::Mark(r) => (Some(r), false),
                    Hit::Star(r) => (Some(r), session.view.favorites()),
                    _ => (None, false),
                };
                let mut changed = session.view.hover_button(over());
                changed |= std::mem::replace(&mut session.view.star_hover, on_star) != on_star;
                changed |= std::mem::replace(&mut session.hover, hover) != hover;
                let hand = if card {
                    over().is_some_and(|action| session.view.allows_action(action))
                } else {
                    session.view.clickable(&frame.geo, local, hit)
                };
                if changed {
                    self.mark_dirty();
                }
                self.set_cursor(hand);
            }
            PointerEventKind::Leave { .. } => {
                let mut changed = session.view.hover_button(None);
                changed |= session.view.pressed.take().is_some();
                changed |= session.hover.take().is_some();
                session.view.star_hover = false;
                if changed {
                    self.mark_dirty();
                }
            }
            PointerEventKind::Press { button, .. } if *button == BTN_LEFT => match hit {
                Hit::Outside => self.cancel(),
                // Nos cartões só há botões, que valem ao soltar.
                _ if session.view.preview.is_some()
                    || session.view.prompt.is_some()
                    || session.view.ask.is_some() =>
                {
                    session.view.press_button(over());
                    self.mark_dirty();
                }
                _ if session.view.seq_hit(&frame.geo, local) => self.choose_sequence(),
                Hit::Panel => {}
                hit if session.view.mark_row(hit, self.modifiers.ctrl).is_some() => {
                    if let Some(row) = session.view.mark_row(hit, self.modifiers.ctrl)
                        && session.view.select_visible(row)
                        && let Some(id) = session.view.selected_item().map(|item| item.id)
                    {
                        session.view.seq_toggle(id);
                        self.mark_dirty();
                    }
                }
                Hit::Star(row) if !session.view.favorites() => {
                    if session.view.select_visible(row) {
                        self.choose(false);
                    }
                }
                Hit::Row(row) | Hit::Mark(row) => {
                    if session.view.select_visible(row) {
                        self.choose(false);
                    }
                }
                Hit::Star(row) => {
                    let pos = session.view.scroll + row;
                    if let Some(id) = session.view.toggle_favorite_at(pos) {
                        let _ = self.tx.send(ClipWindowEvent::ToggleFavorite { id });
                        self.mark_dirty();
                    }
                }
            },
            PointerEventKind::Release { button, .. } if *button == BTN_LEFT => {
                if session.view.pressed.is_none() {
                    return;
                }
                let chosen = session.view.release_button(over());
                let preview = session.view.preview.is_some();
                self.mark_dirty();
                match chosen {
                    Some(CardAction::Mic) => self.toggle_voice_mic(),
                    Some(CardAction::Choice(PreviewChoice::Cancel)) => self.cancel(),
                    Some(CardAction::Choice(choice)) if preview => {
                        self.apply(KeyAction::Choose(choice))
                    }
                    Some(CardAction::Choice(_)) => self.choose(false),
                    None => {}
                }
            }
            PointerEventKind::Axis { vertical, .. } if session.entered => {
                let steps = if vertical.discrete != 0 {
                    vertical.discrete as isize
                } else {
                    (vertical.absolute / 15.0).round() as isize
                };
                if steps != 0 {
                    session.view.scroll_by(steps, rows);
                    self.mark_dirty();
                }
            }
            _ => {}
        }
    }
}

/// Copia o painel RGBA pré-multiplicado para o canvas ARGB8888 (BGRA em memória), com
/// origem em `origin`. Fora do painel o canvas continua zerado (transparente).
pub(crate) fn blit(panel: &Pixmap, origin: (i32, i32), canvas: &mut [u8], w: i32, h: i32) {
    let (pw, ph) = (panel.width() as i32, panel.height() as i32);
    let x0 = origin.0.max(0);
    let x1 = (origin.0 + pw).min(w);
    if x1 <= x0 {
        return;
    }
    for y in origin.1.max(0)..(origin.1 + ph).min(h) {
        let src = (((y - origin.1) * pw + (x0 - origin.0)) * 4) as usize;
        let dst = ((y * w + x0) * 4) as usize;
        let n = (x1 - x0) as usize * 4;
        let (Some(from), Some(to)) = (panel.data().get(src..src + n), canvas.get_mut(dst..dst + n))
        else {
            continue;
        };
        let (to, _) = to.as_chunks_mut::<4>();
        let (from, _) = from.as_chunks::<4>();
        for (d, s) in to.iter_mut().zip(from) {
            *d = [s[2], s[1], s[0], s[3]];
        }
    }
}

// ------------------------------------------------------------------------------ handlers

impl CompositorHandler for App {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        n: i32,
    ) {
        let Some(idx) = self.find(surface) else {
            return;
        };
        let fractional = self.fm.is_some();
        let surf = &mut self.surfs[idx];
        if !fractional || surf.viewport.is_none() {
            surf.scale120 = n.max(1) as u32 * 120;
            surf.dirty = true;
        }
    }
    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }
    fn frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        _: u32,
    ) {
        if let Some(idx) = self.find(surface) {
            self.surfs[idx].frame_pending = false;
        }
    }
    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}

impl LayerShellHandler for App {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface) {
        let Some(idx) = self.find(layer.wl_surface()) else {
            return;
        };
        if self.surfs.len() == 1 || self.session.as_ref().is_some_and(|s| s.entered) {
            self.cancel();
        } else {
            self.surfs.swap_remove(idx).destroy();
        }
    }
    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        layer: &LayerSurface,
        c: LayerSurfaceConfigure,
        _: u32,
    ) {
        let Some(idx) = self.find(layer.wl_surface()) else {
            return;
        };
        let (w, h) = c.new_size;
        if w == 0 || h == 0 || w > 16384 || h > 16384 {
            self.abort("configure inválido do compositor");
            return;
        }
        let surf = &mut self.surfs[idx];
        surf.width = w;
        surf.height = h;
        surf.configured = true;
        surf.dirty = true;
        if self.session.as_ref().is_some_and(|s| !s.entered) {
            self.deadline = Some(Instant::now() + ENTER_DEADLINE);
        }
    }
}

impl PointerHandler for App {
    fn pointer_frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        for e in events {
            if let Some(idx) = self.find(&e.surface) {
                self.pointer_event(idx, &e.kind, e.position);
            }
        }
    }
}

impl KeyboardHandler for App {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        surface: &wl_surface::WlSurface,
        _: u32,
        _: &[u32],
        _: &[Keysym],
    ) {
        if self.find(surface).is_some()
            && let Some(session) = self.session.as_mut()
        {
            session.had_focus = true;
            tracing::debug!("janela do clipboard recebeu o foco do teclado");
            let _ = self.tx.send(ClipWindowEvent::Focused);
        }
    }

    fn leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: &wl_surface::WlSurface,
        _: u32,
    ) {
        self.repeat = None;
        if self.pending.is_some() {
            // O foco saiu da surface destruída: pode colar.
            self.flush_pending(true);
        } else if self.session.as_ref().is_some_and(|s| s.had_focus) {
            // Foco foi para outra janela (Alt+Tab, por exemplo): fecha sem escolha.
            self.cancel();
        }
    }

    fn press_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let action = if session.view.preview.is_some() {
            session.view.preview_key(event.keysym, &self.modifiers)
        } else {
            key_action(
                event.keysym,
                event.utf8.as_deref(),
                &self.modifiers,
                session.view.favorites() && session.view.query.is_empty(),
            )
        };
        self.repeat = action.repeats().then(|| Repeat {
            raw: event.raw_code,
            action: action.clone(),
            next: Instant::now() + self.repeat_info.0,
        });
        self.apply(action);
    }

    fn release_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        if self
            .repeat
            .as_ref()
            .is_some_and(|r| r.raw == event.raw_code)
        {
            self.repeat = None;
        }
    }

    fn update_modifiers(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        modifiers: Modifiers,
        _: u32,
    ) {
        self.modifiers = modifiers;
    }

    fn update_repeat_info(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        info: RepeatInfo,
    ) {
        self.repeat_info = match info {
            RepeatInfo::Repeat { rate, delay } => (
                Duration::from_millis(u64::from(delay)),
                Duration::from_millis(1000 / u64::from(rate.get()).max(1)),
            ),
            // Sem repetição: um prazo que nunca chega na prática não é criado.
            RepeatInfo::Disable => (Duration::MAX / 4, Duration::MAX / 4),
        };
    }
}

impl ShmHandler for App {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl OutputHandler for App {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {
        if self.session.is_some() {
            self.cancel();
        }
    }
}

impl SeatHandler for App {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }
    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        c: Capability,
    ) {
        if c == Capability::Pointer && self.pointer.is_none() {
            match self.seat_state.get_pointer(qh, &seat) {
                Ok(p) => {
                    self.cursor_device = self
                        .cursor_shapes
                        .as_ref()
                        .map(|shapes| shapes.get_shape_device(&p, qh));
                    self.pointer = Some(p);
                }
                Err(e) => self.abort(e),
            }
        }
        if c == Capability::Keyboard && self.keyboard.is_none() {
            match self.seat_state.get_keyboard(qh, &seat, None) {
                Ok(k) => self.keyboard = Some(k),
                Err(e) => self.abort(e),
            }
        }
    }
    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: wl_seat::WlSeat,
        c: Capability,
    ) {
        if c == Capability::Pointer
            && let Some(p) = self.pointer.take()
        {
            if let Some(device) = self.cursor_device.take() {
                device.destroy();
            }
            p.release();
            self.cancel();
        }
        if c == Capability::Keyboard
            && let Some(k) = self.keyboard.take()
        {
            k.release();
            self.repeat = None;
        }
    }
    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl Dispatch<fmanager::WpFractionalScaleManagerV1, ()> for App {
    fn event(
        _: &mut Self,
        _: &fmanager::WpFractionalScaleManagerV1,
        _: fmanager::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<fscale::WpFractionalScaleV1, ()> for App {
    fn event(
        state: &mut Self,
        proxy: &fscale::WpFractionalScaleV1,
        event: fscale::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let fscale::Event::PreferredScale { scale } = event
            && let Some(surf) = state
                .surfs
                .iter_mut()
                .find(|s| s.fs.as_ref() == Some(proxy))
        {
            surf.scale120 = scale.max(1);
            surf.dirty = true;
        }
    }
}

impl Dispatch<wp_viewporter::WpViewporter, ()> for App {
    fn event(
        _: &mut Self,
        _: &wp_viewporter::WpViewporter,
        _: wp_viewporter::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wp_viewport::WpViewport, ()> for App {
    fn event(
        _: &mut Self,
        _: &wp_viewport::WpViewport,
        _: wp_viewport::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wp_presentation::WpPresentation, ()> for App {
    fn event(
        s: &mut Self,
        _: &wp_presentation::WpPresentation,
        e: wp_presentation::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wp_presentation::Event::ClockId { clk_id } = e {
            s.clock = clk_id;
        }
    }
}

impl Dispatch<feedback::WpPresentationFeedback, u64> for App {
    fn event(
        state: &mut Self,
        _: &feedback::WpPresentationFeedback,
        e: feedback::Event,
        request_ns: &u64,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(session) = state
            .session
            .as_mut()
            .filter(|s| s.request_ns == *request_ns && s.shown == FirstFrame::Waiting)
        else {
            return;
        };
        if let feedback::Event::Discarded = e {
            // Substituído antes de aparecer (a ativação pelo foco gera outro commit): mede o
            // próximo quadro.
            session.shown = FirstFrame::Pending;
            state.mark_dirty();
            return;
        }
        if let feedback::Event::Presented {
            tv_sec_hi,
            tv_sec_lo,
            tv_nsec,
            ..
        } = e
        {
            session.shown = FirstFrame::Done;
            let now =
                (((tv_sec_hi as u64) << 32) | tv_sec_lo as u64) * 1_000_000_000 + tv_nsec as u64;
            let ms = now.saturating_sub(*request_ns) as f64 / 1e6;
            tracing::info!(
                first_frame_ms = ms,
                "janela do clipboard: primeiro quadro apresentado"
            );
            let _ = state.tx.send(ClipWindowEvent::Shown { first_frame_ms: ms });
        }
    }
}

delegate_compositor!(App);
delegate_output!(App);
delegate_shm!(App);
delegate_seat!(App);
delegate_pointer!(App);
delegate_keyboard!(App);
delegate_layer!(App);
delegate_registry!(App);

impl ProvidesRegistryState for App {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }
    registry_handlers![OutputState, SeatState];
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clip_widgets::contrast;

    fn text(id: u64, s: &str, fav: bool) -> Entry {
        Entry::restore(id, Content::Text(s.into()), None, id, 1000 - id, fav)
    }

    /// PNG RGBA `w`×`h` de uma cor só.
    fn png_with(w: u32, h: u32, rgba: [u8; 4]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, w, h);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("cabeçalho");
        let pixels: Vec<u8> = (0..w * h).flat_map(|_| rgba).collect();
        writer.write_image_data(&pixels).expect("dados");
        drop(writer);
        out
    }

    fn png(w: u32, h: u32) -> Vec<u8> {
        png_with(w, h, [0, 0, 0, 0])
    }

    /// PNG 4×4 em tons de cinza, entrelaçado (Adam7), montado à mão porque o encoder do crate
    /// não entrelaça: linhas ímpares (7º passe) valem 200 e as demais 0.
    fn adam7_fixture() -> Vec<u8> {
        fn crc32(bytes: &[u8]) -> u32 {
            let mut crc = !0u32;
            for &b in bytes {
                crc ^= u32::from(b);
                for _ in 0..8 {
                    crc = if crc & 1 != 0 {
                        (crc >> 1) ^ 0xEDB8_8320
                    } else {
                        crc >> 1
                    };
                }
            }
            !crc
        }
        fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
            out.extend((data.len() as u32).to_be_bytes());
            let start = out.len();
            out.extend(kind);
            out.extend(data);
            let crc = crc32(&out[start..]);
            out.extend(crc.to_be_bytes());
        }
        // Passes não vazios de uma imagem 4×4: 1, 4, 5, 6 (2 linhas) e 7 (2 linhas); cada
        // linha começa com o filtro 0.
        let raw: Vec<u8> = [
            &[0, 0][..],
            &[0, 0],
            &[0, 0, 0],
            &[0, 0, 0],
            &[0, 0, 0],
            &[0, 200, 200, 200, 200],
            &[0, 200, 200, 200, 200],
        ]
        .concat();
        // zlib com um bloco deflate "stored" (sem compressão) e Adler-32.
        let (mut a, mut b) = (1u32, 0u32);
        for &x in &raw {
            a = (a + u32::from(x)) % 65_521;
            b = (b + a) % 65_521;
        }
        let len = raw.len() as u16;
        let mut zlib = vec![0x78, 0x01, 0x01];
        zlib.extend(len.to_le_bytes());
        zlib.extend((!len).to_le_bytes());
        zlib.extend(&raw);
        zlib.extend(((b << 16) | a).to_be_bytes());
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        // 4×4, 8 bits, tons de cinza, compressão 0, filtro 0, entrelaçamento 1 (Adam7).
        let ihdr = [0, 0, 0, 4, 0, 0, 0, 4, 8, 0, 0, 0, 1];
        chunk(&mut out, b"IHDR", &ihdr);
        chunk(&mut out, b"IDAT", &zlib);
        chunk(&mut out, b"IEND", &[]);
        out
    }

    fn mods(shift: bool, ctrl: bool) -> Modifiers {
        Modifiers {
            shift,
            ctrl,
            ..Modifiers::default()
        }
    }

    fn ids(view: &View) -> Vec<u64> {
        view.filtered.iter().map(|&i| view.items[i].id).collect()
    }

    #[test]
    fn closed_window_discards_queued_thumbnail_requests() {
        let (tx, rx) = mpsc::channel::<ThumbRequest>();
        let (results_tx, results) = mpsc::channel();
        let cancel = AtomicBool::new(false);
        let data: Arc<[u8]> = Arc::from(&b"png"[..]);
        for id in 1..=3 {
            tx.send((id, Arc::clone(&data), 40)).expect("fila");
        }
        drop(tx);
        let mut calls = 0;
        let mut wake = Vec::new();
        // A janela fecha durante a primeira miniatura: o resultado dela e o resto da fila caem.
        run_thumb_worker(rx, &results_tx, &cancel, &mut wake, |_, _| {
            calls += 1;
            cancel.store(true, Ordering::Relaxed);
            None
        });
        assert_eq!(calls, 1);
        assert!(results.try_recv().is_err());
        assert!(wake.is_empty());
    }

    #[test]
    fn busca_ignora_maiusculas_e_acentos_e_poe_favoritos_primeiro() {
        let image = Entry::restore(
            9,
            Content::Image {
                mime: "image/png".into(),
                data: Arc::from(png(2, 2)),
            },
            None,
            0,
            0,
            false,
        );
        let mut view = View::new(vec![
            text(1, "Ação rápida", false),
            text(2, "outra coisa", false),
            text(3, "acao favorita", true),
            image,
        ]);
        // Busca vazia: tudo, favorito primeiro, imagem incluída.
        assert_eq!(ids(&view), [3, 1, 2, 9]);
        view.type_text("AÇÃ");
        assert_eq!(ids(&view), [3, 1]);
        view.backspace();
        assert_eq!(view.query, "AÇ");
        view.clear_query();
        view.type_text("o r");
        assert_eq!(ids(&view), [1]);
        view.clear_query();
        assert_eq!(ids(&view), [3, 1, 2, 9]);
        view.type_text("zzz");
        assert!(view.selected_item().is_none());
    }

    #[test]
    fn selecao_rolagem_e_favorito_mantem_o_item_escolhido() {
        let entries: Vec<Entry> = (1..=20)
            .map(|i| text(i, &format!("item {i}"), false))
            .collect();
        let mut view = View::new(entries);
        view.move_by(-5);
        assert_eq!(view.selected, 0);
        view.move_by(12);
        view.ensure_visible(5);
        assert_eq!((view.selected, view.scroll), (12, 8));
        view.move_by(100);
        view.ensure_visible(5);
        assert_eq!((view.selected, view.scroll), (19, 15));
        // Favoritar o selecionado o leva ao topo e a seleção vai junto.
        let id = view.selected_item().map(|i| i.id);
        assert_eq!(view.toggle_favorite_at(view.selected), id);
        assert_eq!(view.selected, 0);
        assert_eq!(view.selected_item().map(|i| i.id), id);
        // O daemon recusou (teto dos favoritos): a estrela volta e a seleção acompanha.
        let star = id.expect("item");
        assert!(view.set_favorite(star, false));
        assert!(!view.set_favorite(star, false), "já desfeito");
        assert!(!view.set_favorite(9_999, true), "id que não existe");
        assert_eq!(view.selected_item().map(|i| i.id), id);
        assert!(!view.items.iter().any(|i| i.favorite));
        assert!(view.set_favorite(star, true));
        assert_eq!(view.selected, 0);
        view.ensure_visible(5);
        assert_eq!(view.scroll, 0);
        view.scroll_by(3, 5);
        assert_eq!((view.scroll, view.selected), (3, 3));
        assert!(view.select_visible(2));
        assert_eq!(view.selected, 5);
        assert!(!view.select_visible(40));
    }

    #[test]
    fn busca_olha_so_o_comeco_de_textos_enormes() {
        let mut big = "a".repeat(SEARCH_PREFIX_BYTES + 10);
        big.push_str("agulha");
        let mut view = View::new(vec![text(1, &big, false), text(2, "agulha", false)]);
        view.type_text("agulha");
        assert_eq!(ids(&view), [2]);
        assert_eq!(prefix("ção", 2), "ç");
        assert_eq!(prefix("abc", 10), "abc");
    }

    #[test]
    fn previa_numa_linha_e_limitada() {
        assert_eq!(preview("  um\n\tdois   três \n"), "um dois três");
        assert_eq!(preview(&"x".repeat(1000)).chars().count(), PREVIEW_CHARS);
        assert_eq!(preview("   "), "");
    }

    #[test]
    fn teclas_viram_acoes() {
        let none = Modifiers::default();
        assert_eq!(
            key_action(Keysym::Escape, None, &none, true),
            KeyAction::Close
        );
        assert_eq!(
            key_action(Keysym::Return, Some("\r"), &none, true),
            KeyAction::Paste { plain: false }
        );
        assert_eq!(
            key_action(Keysym::KP_Enter, None, &mods(true, false), false),
            KeyAction::Paste { plain: true }
        );
        assert_eq!(
            key_action(Keysym::Down, None, &none, true),
            KeyAction::Move(1)
        );
        assert_eq!(
            key_action(Keysym::Page_Up, None, &none, true),
            KeyAction::Page(-1)
        );
        // F com a busca vazia alterna o favorito; com texto, digita.
        assert_eq!(
            key_action(Keysym::f, Some("f"), &none, true),
            KeyAction::ToggleFavorite
        );
        assert_eq!(
            key_action(Keysym::F, Some("F"), &mods(true, false), true),
            KeyAction::ToggleFavorite
        );
        assert_eq!(
            key_action(Keysym::f, Some("f"), &none, false),
            KeyAction::Type("f".into())
        );
        // O layout do usuário decide o caractere (ABNT2: ç).
        assert_eq!(
            key_action(Keysym::ccedilla, Some("ç"), &none, true),
            KeyAction::Type("ç".into())
        );
        assert_eq!(
            key_action(Keysym::BackSpace, None, &none, false),
            KeyAction::Backspace
        );
        assert_eq!(
            key_action(Keysym::BackSpace, None, &mods(false, true), false),
            KeyAction::ClearQuery
        );
        assert_eq!(
            key_action(Keysym::u, Some("\u{15}"), &mods(false, true), false),
            KeyAction::ClearQuery
        );
        // Atalhos com Ctrl e caracteres de controle não viram texto.
        assert_eq!(
            key_action(Keysym::c, Some("\u{3}"), &mods(false, true), false),
            KeyAction::None
        );
        assert_eq!(
            key_action(Keysym::Tab, Some("\t"), &none, false),
            KeyAction::None
        );
        assert!(KeyAction::Move(1).repeats() && !KeyAction::Close.repeats());
    }

    #[test]
    fn geometria_centraliza_e_acerta_linhas_e_estrela() {
        let geo = Geometry::new(1920.0, 1080.0);
        assert_eq!(
            (geo.x, geo.y, geo.w, geo.h),
            (660.0, 290.0, PANEL_W, PANEL_H)
        );
        assert_eq!(geo.rows(), 7);
        let hit = |x, y| geo.hit_local(x - geo.x, y - geo.y);
        assert_eq!(hit(10.0, 10.0), Hit::Outside);
        assert_eq!(hit(700.0, 320.0), Hit::Panel);
        let row1 = geo.y + geo.list_top() + ROW_H * 1.5;
        assert_eq!(hit(800.0, row1), Hit::Row(1));
        assert_eq!(hit(geo.x + geo.w - PAD - 5.0, row1), Hit::Star(1));
        // Tela pequena: o painel encolhe e continua dentro dela.
        let small = Geometry::new(400.0, 300.0);
        assert!(small.x >= 0.0 && small.x + small.w <= 400.0);
        assert!(small.y >= 0.0 && small.y + small.h <= 300.0);
        assert!(small.rows() >= 1);
    }

    #[test]
    fn dimensoes_do_png_pelo_cabecalho_e_miniatura_limitada() {
        let data = png(300, 100);
        assert_eq!(image_dims("image/png", &data), Some((300, 100)));
        assert_eq!(image_dims("image/jpeg", &data), None);
        assert_eq!(image_dims("image/png", b"nao e png"), None);
        let thumb = crate::isolated::decode_thumb(&data, 40).expect("miniatura");
        assert_eq!((thumb.width(), thumb.height()), (40, 13));
        // Cor e alfa preservados na média (pré-multiplicado: 50% de alfa → metade).
        let half = png_with(64, 32, [200, 100, 0, 128]);
        let thumb = crate::isolated::decode_thumb(&half, 16).expect("miniatura");
        assert_eq!((thumb.width(), thumb.height()), (16, 8));
        let px = &thumb.data()[..4];
        assert_eq!(px[3], 128);
        assert!((i32::from(px[0]) - 100).abs() <= 1 && (i32::from(px[1]) - 50).abs() <= 1);
        // Imagem menor que a miniatura não é ampliada.
        let tiny =
            crate::isolated::decode_thumb(&png_with(3, 2, [9, 9, 9, 255]), 40).expect("miniatura");
        assert_eq!((tiny.width(), tiny.height()), (3, 2));
        assert!(crate::isolated::decode_thumb(b"\x89PNG\r\n\x1a\n lixo", 40).is_none());
        // Entrelaçado: só o 7º passe entra na média.
        let adam7 = adam7_fixture();
        assert_eq!(image_dims("image/png", &adam7), Some((4, 4)));
        let thumb = crate::isolated::decode_thumb(&adam7, 2).expect("miniatura do Adam7");
        assert_eq!((thumb.width(), thumb.height()), (2, 2));
        assert!(
            thumb
                .data()
                .as_chunks::<4>()
                .0
                .iter()
                .all(|p| *p == [200, 200, 200, 255]),
            "{:?}",
            thumb.data()
        );
        // Cabeçalho que promete uma imagem gigante: nem tenta decodificar.
        let mut huge = data.clone();
        huge[16..20].copy_from_slice(&100_000u32.to_be_bytes());
        assert!(crate::isolated::decode_thumb(&huge, 40).is_none());
    }

    #[test]
    fn colagem_usa_o_atalho_do_terminal_e_o_formato_pedido() {
        let terminals = vec!["org.kde.konsole".to_owned(), "kitty".to_owned()];
        assert_eq!(
            paste_combo(Some("org.kde.Konsole"), &terminals),
            "ctrl+shift+v"
        );
        assert_eq!(paste_combo(Some("firefox"), &terminals), "ctrl+v");
        assert_eq!(paste_combo(Some(""), &terminals), "ctrl+v");
        assert_eq!(paste_combo(None, &terminals), "ctrl+v");
        let t = Content::Text("olá".into());
        assert_eq!(selection_for(&t, false).mimes().len(), 5);
        assert_eq!(
            selection_for(&t, true).mimes(),
            crate::clipboard::PLAIN_OFFER_MIMES
        );
        let i = Content::Image {
            mime: "image/png".into(),
            data: Arc::from(&[1u8][..]),
        };
        assert_eq!(selection_for(&i, true).mimes(), ["image/png"]);
    }

    #[test]
    fn idade_e_tamanho_legiveis() {
        assert_eq!(age(10_000, 9_000), "agora");
        assert_eq!(age(10 * 60_000, 0), "há 10 min");
        assert_eq!(age(3 * 3_600_000, 0), "há 3 h");
        assert_eq!(age(30 * 3_600_000, 0), "ontem");
        assert_eq!(age(0, 5_000), "agora");
        assert_eq!(size_label(10), "10 B");
        assert_eq!(size_label(2048), "2 KB");
        assert_eq!(size_label(3 * 1_048_576), "3.0 MB");
    }

    #[test]
    fn hard_shadow_stays_outside_the_translucent_selection() {
        let geo = Geometry::new(800.0, 600.0);
        let view = View::new(vec![text(1, "primeiro", true)]);
        let thumbs = HashMap::new();
        let render = |theme: &Theme| {
            let mut pix = Pixmap::new(geo.w as u32, geo.h as u32).expect("pixmap");
            render_panel(
                &mut pix,
                &geo,
                &view,
                None,
                &thumbs,
                1.0,
                &Skin::new(theme.clone()),
            );
            pix
        };
        let plain = Theme::toolbox();
        let mut shaded = plain.clone();
        shaded.item_focus.shadow.color =
            toolbox_core::theme::Cycle::one(Rgba::new(0, 255, 255, 255));
        shaded.item_focus.shadow.y = 5.0;
        let (a, b) = (render(&plain), render(&shaded));
        // Interior da linha selecionada (y 102..150), à esquerda do texto: sem sombra.
        assert_eq!(a.pixel(10, 126), b.pixel(10, 126));
        // Faixa logo abaixo da linha: a sombra aparece.
        let below = b.pixel(40, 152).expect("sombra").demultiply();
        assert_eq!((below.red(), below.green(), below.blue()), (0, 255, 255));
    }

    #[test]
    fn theme_pixels_preserve_default_and_change_with_contrasting_tokens() {
        let geo = Geometry::new(800.0, 600.0);
        let view = View::new(vec![text(1, "primeiro", true)]);
        let thumbs = HashMap::new();
        let render = |theme: &Theme| {
            let mut pix = Pixmap::new(geo.w as u32, geo.h as u32).expect("pixmap");
            render_panel(
                &mut pix,
                &geo,
                &view,
                None,
                &thumbs,
                1.0,
                &Skin::new(theme.clone()),
            );
            pix
        };
        let theme = Theme::toolbox();
        let original = render(&theme);
        // Pontos fora dos glifos: fundo original com 97% de alfa, campo opaco e seleção.
        assert_eq!(original.pixel(300, 450).expect("fundo").alpha(), 247);
        assert_eq!(
            original.pixel(400, 60).expect("campo").demultiply().red(),
            46
        );
        assert_eq!(
            original.pixel(400, 60).expect("campo").demultiply().green(),
            47
        );
        let selected = original.pixel(10, 106).expect("seleção");
        assert!(selected.demultiply().blue() > 55);
        let mut contrast = theme.clone();
        contrast.window.background = Rgba::new(200, 0, 0, 255);
        contrast.window.field = Rgba::new(0, 255, 0, 255);
        contrast.window.highlight = Rgba::new(255, 0, 255, 255);
        contrast.window.radius = 0.0;
        contrast.window.text = Rgba::new(255, 255, 255, 255);
        contrast.window.dim = Rgba::new(0, 0, 255, 255);
        contrast.window.star = Rgba::new(255, 0, 0, 255);
        contrast.window.border = Rgba::new(0, 255, 255, 255);
        contrast.item_focus.border = toolbox_core::theme::Cycle::one(Rgba::new(255, 255, 0, 255));
        contrast.item_focus.border_width = 2.0;
        contrast.item_focus.shadow.color =
            toolbox_core::theme::Cycle::one(Rgba::new(0, 255, 255, 255));
        contrast.item_focus.shadow.y = 5.0;
        let changed = render(&contrast);
        let field = changed.pixel(400, 60).expect("campo").demultiply();
        assert_eq!((field.red(), field.green(), field.blue()), (0, 255, 0));
        for rgba in [
            [255, 255, 255, 255],
            [0, 0, 255, 255],
            [255, 0, 0, 255],
            [255, 255, 0, 255],
            [0, 255, 255, 255],
        ] {
            assert!(
                changed.data().as_chunks::<4>().0.contains(&rgba),
                "cor do tema ausente: {rgba:?}"
            );
        }
        assert_ne!(original.pixel(300, 450), changed.pixel(300, 450));
        assert_ne!(Some(selected), changed.pixel(10, 106));
        assert_ne!(original.pixel(10, 96), changed.pixel(10, 96));
        assert_ne!(original.pixel(300, 149), changed.pixel(300, 149));
        assert_eq!(original.pixel(0, 0).expect("canto").alpha(), 0);
        assert!(changed.pixel(0, 0).expect("canto quadrado").alpha() > 0);
    }

    #[test]
    fn painel_desenha_sem_panico_e_blit_respeita_bordas() {
        let geo = Geometry::new(800.0, 600.0);
        let mut view = View::new(vec![
            text(1, "primeiro", true),
            Entry::restore(
                2,
                Content::Image {
                    mime: "image/png".into(),
                    data: Arc::from(png(8, 8)),
                },
                Some("org.kde.spectacle".into()),
                0,
                0,
                false,
            ),
        ]);
        let mut thumbs = HashMap::new();
        thumbs.insert(2, crate::isolated::decode_thumb(&png(8, 8), 40));
        let mut panel = Pixmap::new((geo.w * 1.5) as u32, (geo.h * 1.5) as u32).expect("pixmap");
        render_panel(
            &mut panel,
            &geo,
            &view,
            Some(1),
            &thumbs,
            1.5,
            &Skin::toolbox(),
        );
        assert!(panel.data().iter().any(|&b| b != 0));
        view.type_text("nada disso");
        render_panel(
            &mut panel,
            &geo,
            &view,
            None,
            &thumbs,
            1.5,
            &Skin::toolbox(),
        );
        // Painel maior que o canvas e com origem negativa: só copia a interseção.
        let (w, h) = (100, 80);
        let mut canvas = vec![0u8; (w * h * 4) as usize];
        blit(&panel, (-10, -5), &mut canvas, w, h);
        assert!(canvas.iter().any(|&b| b != 0));
    }

    /// Hash dos pixels do painel no tema padrão, em várias escalas e estados: a troca da fonte
    /// pelo tema não pode mudar nada no padrão.
    fn default_panel_hashes() -> Vec<u64> {
        let fnv = |data: &[u8]| {
            data.iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
                (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
            })
        };
        let skin = Skin::toolbox();
        let thumbs = HashMap::new();
        let mut out = Vec::new();
        for scale in [1.0_f32, 1.25, 2.0] {
            for hover in [None, Some(1)] {
                let geo = Geometry::new(800.0, 600.0);
                let mut view = View::new(vec![
                    text(1, "primeiro item com acentuação: ação, ônibus", true),
                    text(2, "segundo", false),
                    text(3, &"longo ".repeat(40), false),
                ]);
                view.query = "pri".into();
                let mut pix =
                    Pixmap::new((geo.w * scale).ceil() as u32, (geo.h * scale).ceil() as u32)
                        .expect("pixmap");
                // Relógio fixo: os itens têm 1–3 s de idade e mostram sempre "agora".
                render_panel_at(&mut pix, &geo, &view, hover, &thumbs, scale, &skin, 4_000);
                out.push(fnv(pix.data()));
            }
        }
        out
    }

    /// O painel do tema padrão não muda sem querer. Os hashes vieram do commit 39a5e3e (antes de a
    /// fonte vir do tema) e foram refeitos com o relógio fixo, quando a idade dos itens deixou de
    /// depender do dia em que o teste roda.
    /// Refeitos de novo no acabamento da Leva 2 (título, campo, linhas e rodapé novos).
    /// Leva 3: só os quadros com hover mudaram (a caixinha de marcar na linha apontada).
    /// Estilização por tema: na escala 1 nada muda; em 1,25 e 2 a borda passou a ser recuada meia
    /// largura na escala da tela (antes, meio pixel fixo).
    #[test]
    fn default_panel_is_unchanged_by_the_theme_font() {
        assert_eq!(
            default_panel_hashes(),
            [
                0xf945_6145_08d8_e894,
                0x2344_a7ba_2e65_df28,
                0x8547_0149_f827_7b90,
                0xad65_1a71_f109_1a41,
                0xe9b3_a5ff_5ddb_d4c8,
                0x6cab_2494_ce72_39c8,
            ]
        );
    }

    #[test]
    fn panel_text_uses_the_theme_font() {
        let geo = Geometry::new(800.0, 600.0);
        let view = View::new(vec![text(1, "primeiro item", false)]);
        let thumbs = HashMap::new();
        let render = |theme: Theme| {
            let mut pix = Pixmap::new(geo.w as u32, geo.h as u32).expect("pixmap");
            render_panel(&mut pix, &geo, &view, None, &thumbs, 1.0, &Skin::new(theme));
            pix
        };
        let fira = render(Theme::toolbox());
        let mut jost = Theme::toolbox();
        jost.font.family = "Jost".into();
        jost.font.weight = 700;
        // Mesmas cores e medidas; só a fonte muda os pixels (do texto).
        let other = render(jost);
        assert_ne!(fira.data(), other.data());
        assert_eq!(fira.pixel(300, 450), other.pixel(300, 450));
    }

    #[test]
    #[ignore = "imprime os hashes do painel padrão; para achar o que mudou"]
    fn dump_default_panel_hashes() {
        for hash in default_panel_hashes() {
            println!("{hash:#018x}");
        }
    }
    // Leva 1, Task 4 — modo "frases".
    fn snippet_view(ask: Option<&str>) -> View {
        let item = |name: &str, text: &str| {
            SnippetItem::new(&Snippet {
                name: name.into(),
                text: text.into(),
            })
        };
        View::snippets(
            vec![
                item("Data de hoje", "{data}"),
                item(
                    "Assinatura",
                    "Atenciosamente,\n{perguntar:Nome} {perguntar:Cargo}",
                ),
            ],
            ask,
        )
    }

    #[test]
    fn snippets_search_by_name_or_first_line_and_f_is_typed() {
        let mut view = snippet_view(None);
        let none = Modifiers::default();
        // Com a busca vazia, "f" é texto: frases não têm favorito.
        assert_eq!(
            key_action(
                Keysym::f,
                Some("f"),
                &none,
                view.favorites() && view.query.is_empty()
            ),
            KeyAction::Type("f".into())
        );
        view.type_text("/");
        assert!(view.query.is_empty(), "\"/\" só aponta a busca");
        view.type_text("atenciosa");
        assert_eq!(view.filtered.len(), 1);
    }

    #[test]
    fn snippet_without_asks_submits_directly() {
        let mut view = snippet_view(None);
        assert_eq!(
            view.submit(),
            Submit::Snippet {
                name: "Data de hoje".into(),
                answers: Answers(Vec::new()),
            }
        );
    }

    #[test]
    fn ask_window_collects_each_answer_before_submitting() {
        let mut view = snippet_view(Some("Assinatura"));
        view.type_text("Anax");
        view.backspace();
        assert_eq!(view.submit(), Submit::Asking);
        view.type_text("Dev");
        assert_eq!(
            view.submit(),
            Submit::Snippet {
                name: "Assinatura".into(),
                answers: Answers(vec!["Ana".into(), "Dev".into()]),
            }
        );
        let shown = format!("{:?}", Answers(vec!["segredo".into()]));
        assert!(!shown.contains("segredo"));
    }

    #[test]
    fn esc_on_ask_pastes_nothing() {
        let mut view = snippet_view(None);
        view.move_by(1);
        assert_eq!(view.submit(), Submit::Asking);
        view.type_text("Ana");
        // Esc fecha a janela inteira: nenhuma frase é submetida.
        let none = Modifiers::default();
        assert_eq!(
            key_action(Keysym::Escape, None, &none, false),
            KeyAction::Close
        );
    }

    #[test]
    fn snippet_panel_renders_list_and_question() {
        let geo = Geometry::new(1000.0, 800.0);
        let skin = Skin::toolbox();
        let mut list = Pixmap::new(600, 470).expect("pixmap");
        let mut view = snippet_view(None);
        render_panel_at(&mut list, &geo, &view, None, &HashMap::new(), 1.0, &skin, 0);
        view.move_by(1);
        view.submit();
        let mut ask = Pixmap::new(600, 470).expect("pixmap");
        render_panel_at(&mut ask, &geo, &view, None, &HashMap::new(), 1.0, &skin, 0);
        assert_ne!(list.data(), ask.data());
    }
    /// Galeria da estilização por tema: grava o histórico, a prévia e o seletor de miniaturas
    /// de cada tema embutido como PNG em `$TOOLBOX_GALLERY_DIR`. Só roda à mão:
    /// `TOOLBOX_GALLERY_DIR=/tmp/x cargo test -p toolbox-linux gallery_of_surfaces -- --ignored`.
    #[test]
    #[ignore]
    fn gallery_of_surfaces_in_every_theme() {
        let Some(dir) = std::env::var_os("TOOLBOX_GALLERY_DIR") else {
            return;
        };
        let dir = std::path::PathBuf::from(dir);
        let catalog = toolbox_radial::builtin_catalog();
        let mut names: Vec<String> = toolbox_radial::BUILTIN_THEMES
            .iter()
            .map(|(n, _)| (*n).to_owned())
            .collect();
        names.push("toolbox".into());
        for name in names {
            let theme = catalog.resolve(&name).expect("tema");
            let skin = Skin::new(theme.clone());
            // Histórico.
            let geo = Geometry::new(600.0, 420.0);
            let mut view = View::new(vec![
                text(1, "Reunião às 15h com o time de produto", true),
                text(2, "https://exemplo.com/relatorio", false),
                text(3, "Obrigado pelo retorno! Segue o arquivo.", false),
                text(4, "cargo test --workspace", false),
            ]);
            view.query = "".into();
            let mut pix = Pixmap::new(600, 420).expect("pixmap");
            render_panel_at(
                &mut pix,
                &geo,
                &view,
                Some(1),
                &HashMap::new(),
                1.0,
                &skin,
                4_000,
            );
            pix.save_png(dir.join(format!("{name}-historico.png")))
                .expect("png");
            // Prévia com diff.
            let mut card = View::preview(PreviewCard {
                title: "Corrigir".into(),
                before: "isso ta errado e precisa de acento".into(),
                after: Ok("Isso está errado e precisa de acento.".into()),
            });
            card.query.clear();
            let geo = Geometry::new(PREVIEW_W, PREVIEW_H);
            let mut pix = Pixmap::new(PREVIEW_W as u32, PREVIEW_H as u32).expect("pixmap");
            render_panel_at(
                &mut pix,
                &geo,
                &card,
                None,
                &HashMap::new(),
                1.0,
                &skin,
                4_000,
            );
            pix.save_png(dir.join(format!("{name}-previa.png")))
                .expect("png");
            // Seletor de miniaturas (Alt+Tab).
            let layout = toolbox_radial::thumbnail_layout::ThumbnailLayout::new(900.0, 520.0, 4);
            let cards: Vec<toolbox_radial::ThumbnailCard<'_>> =
                ["Navegador", "Terminal", "Editor", "Música"]
                    .iter()
                    .map(|t| toolbox_radial::ThumbnailCard {
                        title: t,
                        app: "",
                        image: None,
                        icon: None,
                    })
                    .collect();
            let mut pix = Pixmap::new(900, 520).expect("pixmap");
            skin.render_window_thumbnails(&mut pix.as_mut(), layout, 1.0, &cards, Some(1), (0, 1));
            pix.save_png(dir.join(format!("{name}-alttab.png")))
                .expect("png");
        }
    }

    // Leva 1, Task 5 — cartão de prévia.
    fn card(after: Result<&str, &str>) -> View {
        View::preview(PreviewCard {
            title: "Corrigir".into(),
            before: "isso ta errado ".repeat(80),
            after: after.map(str::to_owned).map_err(str::to_owned),
        })
    }

    #[test]
    fn preview_keys_map_to_the_card_actions() {
        let view = card(Ok("certo"));
        let none = Modifiers::default();
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        for (keysym, mods, choice) in [
            (Keysym::Return, none, PreviewChoice::Paste),
            (Keysym::c, ctrl, PreviewChoice::Copy),
            (Keysym::r, none, PreviewChoice::Redo),
            (Keysym::m, none, PreviewChoice::Shorter),
        ] {
            assert_eq!(view.preview_key(keysym, &mods), KeyAction::Choose(choice));
        }
        assert_eq!(view.preview_key(Keysym::Escape, &none), KeyAction::Close);
        assert_eq!(view.preview_key(Keysym::c, &none), KeyAction::None);
    }

    #[test]
    fn preview_with_error_cannot_paste_or_copy() {
        let view = card(Err("IA indisponível"));
        assert!(!view.allows(PreviewChoice::Paste));
        assert!(!view.allows(PreviewChoice::Copy));
        assert!(view.allows(PreviewChoice::Redo));
        let none = Modifiers::default();
        assert_eq!(view.preview_key(Keysym::Return, &none), KeyAction::None);
    }

    #[test]
    fn preview_card_sits_near_the_cursor_inside_the_screen() {
        let near = Geometry::preview(1920.0, 1080.0, (300.0, 200.0));
        assert_eq!((near.w, near.x, near.y), (560.0, 312.0, 212.0));
        let corner = Geometry::preview(1920.0, 1080.0, (1910.0, 1070.0));
        assert!(corner.x + corner.w <= 1920.0 && corner.y + corner.h <= 1080.0);
        // Cada botão é clicável no lugar em que é desenhado.
        let (skin, view) = (Skin::toolbox(), card(Ok("certo")));
        let buttons = card_buttons(&view, &near, &skin);
        assert_eq!(buttons.len(), 5);
        for b in &buttons {
            let (px, py) = (near.x + b.x + b.w / 2.0, near.y + b.y + b.h / 2.0);
            assert_eq!(
                card_hit(&buttons, (px - near.x, py - near.y)),
                Some(b.action)
            );
        }
    }

    #[test]
    fn preview_wraps_scrolls_and_renders() {
        let skin = Skin::toolbox();
        let lines = wrap(&skin, &"palavra ".repeat(100), 13.0, 200.0);
        assert!(lines.len() > 5);
        assert!(
            lines
                .iter()
                .all(|l| skin.window_text_width(l, 13.0) <= 200.0)
        );
        let long = wrap(&skin, &"x".repeat(500), 13.0, 200.0);
        assert!(long.len() > 1, "palavra maior que a coluna é partida");
        let geo = Geometry::preview(1000.0, 800.0, (10.0, 10.0));
        let draw = |view: &View| {
            let mut pix = Pixmap::new(560, geo.h as u32).expect("pixmap");
            render_panel_at(&mut pix, &geo, view, None, &HashMap::new(), 1.0, &skin, 0);
            pix
        };
        let mut view = card(Ok("certo"));
        let top = draw(&view);
        view.move_by(1);
        assert_ne!(top.data(), draw(&view).data());
        assert_ne!(top.data(), draw(&card(Err("falhou"))).data());
    }

    // Pedir à IA.
    fn typed(view: &View) -> &str {
        view.prompt.as_ref().map_or("", |p| &p.input)
    }

    fn prompt_view() -> View {
        View::prompt(PromptCard {
            text: "primeira linha\nsegunda\nterceira".into(),
            history: vec!["antigo".into(), "recente".into()],
        })
    }

    #[test]
    fn prompt_card_types_recalls_history_and_submits() {
        let mut view = prompt_view();
        assert!(!view.favorites(), "f é só uma letra aqui");
        assert_eq!(view.submit(), Submit::Nothing, "campo vazio não envia");
        view.type_text("novo");
        view.move_by(-1);
        assert_eq!(typed(&view), "recente");
        view.move_by(-1);
        view.move_by(-1);
        assert_eq!(typed(&view), "antigo");
        view.move_by(1);
        view.move_by(1);
        assert_eq!(typed(&view), "novo", "o rascunho volta");
        view.backspace();
        view.type_text("a");
        assert_eq!(view.submit(), Submit::Prompt(Answers(vec!["nova".into()])));
        view.clear_query();
        view.type_text("   ");
        assert_eq!(view.submit(), Submit::Nothing);
    }

    #[test]
    fn prompt_card_renders_near_the_cursor() {
        let skin = Skin::toolbox();
        let mut view = prompt_view();
        let geo = Geometry::for_view(&view, (300.0, 200.0), 1920.0, 1080.0);
        assert_eq!((geo.x, geo.y, geo.h), (312.0, 212.0, PROMPT_H));
        let draw = |view: &View| {
            let mut pix = Pixmap::new(geo.w as u32, geo.h as u32).expect("pixmap");
            render_panel_at(&mut pix, &geo, view, None, &HashMap::new(), 1.0, &skin, 0);
            pix
        };
        let empty = draw(&view);
        view.type_text("resuma");
        assert_ne!(empty.data(), draw(&view).data());
    }

    // Leva 2, Task 2 — acabamento das janelas do serviço.
    fn themes() -> Vec<(String, Theme)> {
        let catalog = toolbox_radial::builtin_catalog();
        let names: Vec<String> = catalog.names().map(|(n, _)| n.to_owned()).collect();
        names
            .into_iter()
            .map(|n| {
                let theme = catalog.resolve(&n).expect("tema embutido");
                (n, theme)
            })
            .collect()
    }

    fn light_theme() -> Theme {
        toolbox_radial::builtin_catalog()
            .resolve("bege")
            .expect("tema claro")
    }

    fn render(view: &View, geo: &Geometry, theme: Theme) -> Pixmap {
        let mut pix = Pixmap::new(geo.w as u32, geo.h as u32).expect("pixmap");
        let skin = Skin::new(theme);
        render_panel_at(&mut pix, geo, view, None, &HashMap::new(), 1.0, &skin, 0);
        pix
    }

    fn rgb(pix: &Pixmap, x: f32, y: f32) -> [u8; 3] {
        let p = pix.pixel(x as u32, y as u32).expect("pixel").demultiply();
        [p.red(), p.green(), p.blue()]
    }

    fn close_to(a: [u8; 3], b: [u8; 3]) -> bool {
        a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 3)
    }

    fn button(buttons: &[Button], choice: PreviewChoice) -> Button {
        *buttons
            .iter()
            .find(|b| b.action == CardAction::Choice(choice))
            .expect("botão")
    }

    impl View {
        fn button_state(&self, choice: PreviewChoice) -> ButtonState {
            self.action_state(CardAction::Choice(choice))
        }
    }

    #[test]
    fn preview_buttons_have_hierarchy_and_keycaps() {
        use PreviewChoice::{Cancel, Copy, Paste, Redo, Shorter};
        let theme = light_theme();
        let skin = Skin::new(theme.clone());
        let view = card(Ok("certo"));
        let geo = Geometry::preview(1920.0, 1080.0, (100.0, 100.0));
        let buttons = card_buttons(&view, &geo, &skin);
        let kinds: Vec<_> = [Paste, Copy, Redo, Shorter, Cancel]
            .map(|c| (button(&buttons, c).kind, button(&buttons, c).key))
            .into();
        assert_eq!(
            kinds,
            [
                (ButtonKind::Primary, "Enter"),
                (ButtonKind::Secondary, "Ctrl C"),
                (ButtonKind::Secondary, "R"),
                (ButtonKind::Secondary, "M"),
                (ButtonKind::Ghost, "Esc"),
            ]
        );
        for b in &buttons {
            assert_eq!(b.h, 32.0);
            assert!(b.keycap, "o atalho de {:?} sumiu", b.action);
            assert!(!b.label.contains(b.key) || b.key.len() == 1);
            assert!(b.x >= 0.0 && b.x + b.w <= geo.w, "{b:?} fora do cartão");
        }
        // Cancelar à esquerda, Colar na ponta direita, sem sobreposição.
        let mut by_x = buttons.clone();
        by_x.sort_by(|a, b| a.x.total_cmp(&b.x));
        assert_eq!(by_x[0].action, CardAction::Choice(Cancel));
        assert_eq!(by_x[4].action, CardAction::Choice(Paste));
        assert!(by_x.windows(2).all(|p| p[0].x + p[0].w <= p[1].x));
        // O primário é preenchido na cor de destaque do tema.
        let pix = render(&view, &geo, theme.clone());
        let p = button(&buttons, Paste);
        assert!(close_to(
            rgb(&pix, p.x + 4.0, p.y + p.h / 2.0),
            theme.window.highlight.rgb()
        ));
        // Com erro, Refazer vira o primário e Colar fica desligado.
        let failed = card(Err("IA indisponível"));
        let buttons = card_buttons(&failed, &geo, &skin);
        assert_eq!(button(&buttons, Redo).kind, ButtonKind::Primary);
        assert_eq!(failed.button_state(Paste), ButtonState::Disabled);
    }

    #[test]
    fn preview_columns_have_headers_and_divider() {
        let theme = light_theme();
        let view = card(Ok("certo"));
        let outer = Geometry::preview(1920.0, 1080.0, (100.0, 100.0));
        // O conteúdo fica fora da faixa da sombra dura do tema.
        let geo = outer.content(&Skin::new(theme.clone()));
        let layout = preview_layout(&geo, false);
        assert_eq!(layout.headers, ["ANTES", "DEPOIS"]);
        assert_eq!(layout.divider_x, (geo.w / 2.0).round());
        let pix = render(&view, &outer, theme.clone());
        let bg = theme.window.background.rgb();
        let mid = (layout.top + layout.bottom) / 2.0;
        // A divisória vertical e a linha do rodapé se distinguem do fundo.
        assert!(!close_to(rgb(&pix, layout.divider_x, mid), bg));
        assert!(!close_to(rgb(&pix, 6.0, layout.bottom), bg));
        // Cada cabeçalho pinta algo na faixa dele.
        for x0 in [PAD, layout.divider_x + PAD] {
            let painted = (0..40).any(|dx| {
                (4..20).any(|dy| {
                    let here = rgb(&pix, x0 + dx as f32, layout.top + dy as f32);
                    let blank = rgb(&pix, x0 + 150.0, layout.top + dy as f32);
                    !close_to(here, blank)
                })
            });
            assert!(painted, "sem cabeçalho em x={x0}");
        }
    }

    #[test]
    fn preview_height_follows_the_content() {
        let skin = Skin::toolbox();
        let geo = |after: &str, before: &str| {
            let mut view = View::preview(PreviewCard {
                title: "Corrigir".into(),
                before: before.into(),
                after: Ok(after.into()),
            });
            view.fit(&skin);
            Geometry::for_view(&view, (10.0, 10.0), 1920.0, 1080.0).h
        };
        assert_eq!(geo("oi", "oi"), 180.0);
        assert_eq!(geo(&"palavra ".repeat(400), "oi"), 360.0);
    }

    /// Só anuncia os objetos necessários e responde aos dois syncs iniciais.
    /// O buffer e os eventos são exercitados no cliente, sem compositor ou dispositivos reais.
    fn local_registry(mut socket: UnixStream) -> UnixStream {
        fn send(socket: &mut UnixStream, object: u32, opcode: u32, payload: &[u8]) {
            socket.write_all(&object.to_ne_bytes()).unwrap();
            let header = ((8 + payload.len() as u32) << 16) | opcode;
            socket.write_all(&header.to_ne_bytes()).unwrap();
            socket.write_all(payload).unwrap();
        }

        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut syncs = 0;
        while syncs < 2 {
            let mut header = [0; 8];
            socket.read_exact(&mut header).unwrap();
            let object = u32::from_ne_bytes(header[..4].try_into().unwrap());
            let code = u32::from_ne_bytes(header[4..].try_into().unwrap());
            let mut body = vec![0; (code >> 16) as usize - 8];
            socket.read_exact(&mut body).unwrap();
            if object != 1 {
                continue;
            }
            let id = u32::from_ne_bytes(body.try_into().unwrap());
            if code & 0xffff == 1 {
                for (index, (interface, version)) in [
                    ("wl_compositor", 4_u32),
                    ("wl_shm", 1),
                    ("zwlr_layer_shell_v1", 4),
                    ("wp_viewporter", 1),
                    ("wp_fractional_scale_manager_v1", 1),
                ]
                .into_iter()
                .enumerate()
                {
                    let len = interface.len() + 1;
                    let mut global = Vec::new();
                    global.extend(((index + 1) as u32).to_ne_bytes());
                    global.extend((len as u32).to_ne_bytes());
                    global.extend(interface.as_bytes());
                    global.resize(8 + len.next_multiple_of(4), 0);
                    global.extend(version.to_ne_bytes());
                    send(&mut socket, id, 0, &global);
                }
            } else {
                send(&mut socket, id, 0, &0_u32.to_ne_bytes()); // wl_callback.done
                send(&mut socket, 1, 1, &id.to_ne_bytes()); // wl_display.delete_id
                syncs += 1;
            }
        }
        socket
    }

    struct PointerTest {
        runtime: Runtime,
        events: Receiver<ClipWindowEvent>,
        _socket: UnixStream,
    }

    impl PointerTest {
        fn open(view: View, (width, height): (u32, u32), scale120: u32) -> Self {
            let (client, socket) = UnixStream::pair().unwrap();
            let server = thread::spawn(|| local_registry(socket));
            let (tx, events) = mpsc::channel();
            let (wake, _read) = UnixStream::pair().unwrap();
            let mut runtime =
                Runtime::from_connection(Connection::from_socket(client).unwrap(), tx, wake)
                    .expect("registro Wayland local");
            let socket = server.join().unwrap();
            runtime
                .app
                .open(view, None, Instant::now(), &runtime.queue.handle())
                .unwrap();
            let mut this = Self {
                runtime,
                events,
                _socket: socket,
            };
            this.configure(width, height);
            this.runtime.app.surfs[0].scale120 = scale120;
            this.pointer(PointerEventKind::Enter { serial: 1 }, (89.0, 61.0));
            this.draw();
            assert!(matches!(
                this.events.try_recv(),
                Ok(ClipWindowEvent::Shown { .. })
            ));
            this
        }

        fn configure(&mut self, width: u32, height: u32) {
            let surf = &mut self.runtime.app.surfs[0];
            surf.width = width;
            surf.height = height;
            surf.configured = true;
            surf.dirty = true;
        }

        fn draw(&mut self) {
            self.runtime
                .app
                .draw(0, &self.runtime.queue.handle())
                .unwrap();
        }

        fn pointer(&mut self, kind: PointerEventKind, pos: (f64, f64)) {
            self.runtime.app.pointer_event(0, &kind, pos);
        }

        fn motion(&mut self, pos: (f64, f64)) {
            self.pointer(PointerEventKind::Motion { time: 1 }, pos);
        }

        fn press(&mut self, pos: (f64, f64)) {
            self.pointer(
                PointerEventKind::Press {
                    time: 2,
                    button: BTN_LEFT,
                    serial: 2,
                },
                pos,
            );
            assert_eq!(self.events.try_recv(), Err(mpsc::TryRecvError::Empty));
        }

        fn release(&mut self, pos: (f64, f64)) {
            self.pointer(
                PointerEventKind::Release {
                    time: 3,
                    button: BTN_LEFT,
                    serial: 3,
                },
                pos,
            );
        }

        fn result(&mut self) -> Result<ClipWindowEvent, mpsc::TryRecvError> {
            self.runtime.app.tick(Instant::now() + FOCUS_WAIT);
            self.events.try_recv()
        }

        fn open_voice(
            view: View,
            size: (u32, u32),
            scale120: u32,
            port: Arc<dyn VoiceCardPort>,
            refine: VoiceCardRefiner,
        ) -> Self {
            let mut this = Self::open(view, size, scale120);
            this.runtime.app.voice = Some(VoiceRuntime::new(port, refine));
            this
        }

        fn mic_pos(&self) -> (f64, f64) {
            let app = &self.runtime.app;
            let session = app.session.as_ref().unwrap();
            let surf = &app.surfs[0];
            let geo = Geometry::for_view(
                &session.view,
                session.anchor,
                surf.width as f32,
                surf.height as f32,
            );
            let b = *card_buttons(&session.view, &geo, &app.skin)
                .iter()
                .find(|b| b.action == CardAction::Mic)
                .expect("botão microfone");
            (
                f64::from(geo.x + b.x + b.w / 2.0),
                f64::from(geo.y + b.y + b.h / 2.0),
            )
        }

        fn button_pos(&self, choice: PreviewChoice) -> (f64, f64) {
            let app = &self.runtime.app;
            let session = app.session.as_ref().unwrap();
            let surf = &app.surfs[0];
            let geo = Geometry::for_view(
                &session.view,
                session.anchor,
                surf.width as f32,
                surf.height as f32,
            );
            let b = button(&card_buttons(&session.view, &geo, &app.skin), choice);
            (
                f64::from(geo.x + b.x + b.w / 2.0),
                f64::from(geo.y + b.y + b.h / 2.0),
            )
        }
    }

    #[test]
    fn click_on_preview_paste_button_applies() {
        let mut t = PointerTest::open(card(Ok("certo")), (1920, 1080), 150);
        let paste = t.button_pos(PreviewChoice::Paste);
        t.press(paste);
        // O compositor já anunciou outro tamanho, mas o botão da prévia continua no quadro anterior.
        t.configure(360, 240);
        t.release(paste);
        assert_eq!(
            t.result(),
            Ok(ClipWindowEvent::Preview {
                choice: PreviewChoice::Paste,
                focus_returned: false
            })
        );
    }

    #[test]
    fn click_after_hover_still_applies() {
        use PreviewChoice::{Cancel, Copy, Paste, Redo, Shorter};
        for (size, scale) in [((360, 240), 240), ((1920, 1080), 150)] {
            for choice in [Paste, Copy, Redo, Shorter, Cancel] {
                let mut t = PointerTest::open(card(Ok("certo")), size, scale);
                let target = t.button_pos(choice);
                t.motion(target);
                t.press(target);
                t.draw();
                t.motion((target.0 + 1.0, target.1));
                t.release(target);
                let expected = match choice {
                    Cancel => ClipWindowEvent::Closed,
                    choice => ClipWindowEvent::Preview {
                        choice,
                        focus_returned: false,
                    },
                };
                assert_eq!(t.result(), Ok(expected), "{size:?}, {choice:?}");
            }
        }
    }

    // Leva 3, Task 7 — cursor de mão e diferença na prévia.
    #[test]
    fn cursor_is_a_hand_only_over_what_can_be_clicked() {
        let mut t = PointerTest::open(card(Ok("certo")), (1920, 1080), 120);
        assert_eq!(t.runtime.app.cursor_hand, Some(false));
        let paste = t.button_pos(PreviewChoice::Paste);
        t.motion(paste);
        assert_eq!(t.runtime.app.cursor_hand, Some(true));
        t.motion((paste.0, paste.1 - 80.0));
        assert_eq!(t.runtime.app.cursor_hand, Some(false), "texto do cartão");
        // Ao voltar para a surface o compositor esquece o cursor: manda de novo.
        t.pointer(PointerEventKind::Leave { serial: 5 }, paste);
        assert_eq!(t.runtime.app.cursor_hand, None);
        t.pointer(PointerEventKind::Enter { serial: 6 }, paste);
        assert_eq!(t.runtime.app.cursor_hand, Some(true));

        let mut failed = PointerTest::open(card(Err("falhou")), (1920, 1080), 120);
        let disabled = failed.button_pos(PreviewChoice::Paste);
        failed.motion(disabled);
        assert_eq!(failed.runtime.app.cursor_hand, Some(false), "desabilitado");
    }

    #[test]
    fn cursor_is_a_hand_over_list_rows() {
        let mut t = PointerTest::open(snippet_view(None), (1920, 1080), 120);
        let geo = Geometry::new(1920.0, 1080.0);
        let at = |x: f32, y: f32| (f64::from(geo.x + x), f64::from(geo.y + y));
        let row = geo.list_top() + ROW_H / 2.0;
        t.motion(at(geo.w / 2.0, row));
        assert_eq!(t.runtime.app.cursor_hand, Some(true));
        t.motion(at(geo.w / 2.0, PAD + SEARCH_H / 2.0));
        assert_eq!(t.runtime.app.cursor_hand, Some(false), "busca");
    }

    #[test]
    fn preview_highlights_the_changed_words_in_both_columns() {
        let view = |before: &str, after: &str| {
            View::preview(PreviewCard {
                title: "Corrigir".into(),
                before: before.into(),
                after: Ok(after.into()),
            })
        };
        let geo = Geometry::preview(1920.0, 1080.0, (100.0, 100.0));
        let theme = light_theme();
        let same = render(&view("o gato preto", "o gato preto"), &geo, theme.clone());
        let changed = render(&view("o gato preto", "o gato verde"), &geo, theme);
        let mid = preview_layout(&geo, false).divider_x as u32;
        // Pixels que ficaram mais vermelhos (esquerda) ou mais verdes (direita).
        let tinted = |left: bool, channel: usize| {
            let columns = if left { 0..mid } else { mid + 1..geo.w as u32 };
            let mut count = 0;
            for y in HEADER_H as u32 + 30..HEADER_H as u32 + 55 {
                for x in columns.clone() {
                    let bias = |pix: &Pixmap| {
                        let c = rgb(pix, x as f32, y as f32).map(i32::from);
                        c[channel] - c[1 - channel]
                    };
                    count += usize::from(bias(&changed) > bias(&same) + 12);
                }
            }
            count
        };
        assert!(tinted(true, 0) > 50, "removido em vermelho no ANTES");
        assert!(tinted(false, 1) > 50, "inserido em verde no DEPOIS");
    }

    #[test]
    fn click_at_fractionally_scaled_button_edge_applies() {
        let mut t = PointerTest::open(card(Ok("certo")), (1920, 1080), 150);
        let app = &t.runtime.app;
        let session = app.session.as_ref().unwrap();
        let geo = Geometry::for_view(&session.view, session.anchor, 1920.0, 1080.0);
        let paste = button(
            &card_buttons(&session.view, &geo, &app.skin),
            PreviewChoice::Paste,
        );
        // Com escala de 125%, x=101 vai para a coluna 126 do buffer. O ponto está
        // dentro do botão desenhado, na faixa à esquerda do limite lógico antigo.
        let target = (
            126.0 / 1.25 + f64::from(paste.x) + 0.125,
            f64::from(geo.y + paste.y + 16.0),
        );
        t.press(target);
        t.release(target);
        assert_eq!(
            t.result(),
            Ok(ClipWindowEvent::Preview {
                choice: PreviewChoice::Paste,
                focus_returned: false
            })
        );
    }

    #[test]
    fn pointer_leave_drops_the_preserved_press() {
        let mut t = PointerTest::open(card(Ok("certo")), (360, 240), 150);
        let paste = t.button_pos(PreviewChoice::Paste);
        t.press(paste);
        t.pointer(PointerEventKind::Leave { serial: 3 }, paste);
        t.pointer(PointerEventKind::Enter { serial: 4 }, paste);
        t.release(paste);
        assert_eq!(t.result(), Err(mpsc::TryRecvError::Empty));
    }

    #[test]
    fn click_on_ask_ai_send_button() {
        let mut view = prompt_view();
        view.type_text("  resuma  ");
        let mut t = PointerTest::open(view, (1920, 1080), 120);
        let send = t.button_pos(PreviewChoice::Paste);
        t.configure(360, 240);
        t.motion(send);
        t.press(send);
        t.release(send);
        assert_eq!(
            t.result(),
            Ok(ClipWindowEvent::Prompt {
                answers: Answers(vec!["resuma".into()]),
                focus_returned: false
            })
        );
    }

    #[test]
    fn click_on_ask_ai_cancel_button() {
        let mut t = PointerTest::open(prompt_view(), (360, 240), 240);
        let cancel = t.button_pos(PreviewChoice::Cancel);
        t.motion(cancel);
        t.press(cancel);
        t.release(cancel);
        assert_eq!(t.result(), Ok(ClipWindowEvent::Closed));
    }

    #[test]
    fn press_on_button_release_outside_cancels() {
        let mut t = PointerTest::open(card(Ok("certo")), (360, 240), 150);
        let paste = t.button_pos(PreviewChoice::Paste);
        t.press(paste);
        t.motion((1.0, 1.0));
        t.release((1.0, 1.0));
        assert_eq!(t.result(), Err(mpsc::TryRecvError::Empty));
        t.release(paste);
        assert_eq!(
            t.result(),
            Err(mpsc::TryRecvError::Empty),
            "o release consome o press"
        );
    }

    #[test]
    fn click_on_history_row_uses_visible_panel() {
        let mut t = PointerTest::open(
            View::new(vec![text(1, "exemplo", false)]),
            (1920, 1080),
            150,
        );
        t.configure(360, 240);
        t.motion((960.0, 400.0));
        // O histórico continua selecionando no press.
        t.pointer(
            PointerEventKind::Press {
                time: 2,
                button: BTN_LEFT,
                serial: 2,
            },
            (960.0, 400.0),
        );
        assert_eq!(
            t.result(),
            Ok(ClipWindowEvent::Paste {
                id: 1,
                plain: false,
                app_hint: None,
                focus_returned: false,
            })
        );
    }

    #[test]
    fn clicking_snippet_row_and_answer_buttons_submits_both_answers() {
        let mut t = PointerTest::open(snippet_view(None), (1920, 1080), 120);
        t.press((960.0, 450.0));
        t.release((960.0, 450.0));
        t.draw();
        t.runtime.app.apply(KeyAction::Type("Ana".into()));
        let next = t.button_pos(PreviewChoice::Paste);
        t.motion(next);
        t.press(next);
        t.release(next);
        assert_eq!(t.result(), Err(mpsc::TryRecvError::Empty));
        t.runtime.app.apply(KeyAction::Type("Dev".into()));
        t.press(next);
        t.release(next);
        assert_eq!(
            t.result(),
            Ok(ClipWindowEvent::Snippet {
                name: "Assinatura".into(),
                answers: Answers(vec!["Ana".into(), "Dev".into()]),
                focus_returned: false,
            })
        );
    }

    #[test]
    fn buttons_hover_pressed_disabled() {
        use PreviewChoice::{Paste, Redo};
        let theme = light_theme();
        let skin = Skin::new(theme.clone());
        let mut view = card(Ok("certo"));
        let geo = Geometry::preview(1920.0, 1080.0, (100.0, 100.0));
        let b = button(&card_buttons(&view, &geo, &skin), Redo);
        let sample = |view: &View| rgb(&render(view, &geo, theme.clone()), b.x + 4.0, b.y + 16.0);
        let idle = sample(&view);
        assert!(
            view.hover_button(Some(CardAction::Choice(Redo))),
            "hover novo pede redesenho"
        );
        assert!(!view.hover_button(Some(CardAction::Choice(Redo))));
        assert_eq!(view.button_state(Redo), ButtonState::Hover);
        let hover = sample(&view);
        view.press_button(Some(CardAction::Choice(Redo)));
        assert_eq!(view.button_state(Redo), ButtonState::Pressed);
        let pressed = sample(&view);
        assert!(idle != hover && hover != pressed && idle != pressed);
        // Soltar fora cancela o clique; soltar em cima escolhe.
        assert_eq!(view.release_button(None), None);
        view.press_button(Some(CardAction::Choice(Redo)));
        assert_eq!(
            view.release_button(Some(CardAction::Choice(Redo))),
            Some(CardAction::Choice(Redo))
        );
        assert_eq!(view.release_button(Some(CardAction::Choice(Redo))), None);

        let mut failed = card(Err("falhou"));
        failed.hover_button(Some(CardAction::Choice(Paste)));
        failed.press_button(Some(CardAction::Choice(Paste)));
        assert_eq!(failed.button_state(Paste), ButtonState::Disabled);
        assert_eq!(failed.release_button(Some(CardAction::Choice(Paste))), None);
        let style = button_style(&theme.window, ButtonKind::Primary, ButtonState::Disabled);
        assert_eq!(style.opacity, 0.4);
    }

    #[test]
    fn light_theme_text_contrast_4_5() {
        let mut light = 0;
        for (name, theme) in themes() {
            let t = &theme.window;
            if contrast(t.background, Rgba::new(0, 0, 0, 255)) > 10.0 {
                light += 1;
            }
            let p = Palette::new(t);
            let selected = over(t.highlight, p.bg, SELECTED_ALPHA);
            let hovered = over(t.highlight, p.bg, HOVER_ALPHA);
            let mut pairs = vec![
                ("texto", p.text, p.bg),
                ("secundário", p.dim, p.bg),
                ("texto no campo", p.text_on_field, p.field),
                ("secundário no campo", p.dim_on_field, p.field),
                ("texto na seleção", p.text_selected, selected),
                ("secundário na seleção", p.dim_selected, selected),
            ];
            for kind in [
                ButtonKind::Primary,
                ButtonKind::Secondary,
                ButtonKind::Ghost,
            ] {
                for state in [ButtonState::Idle, ButtonState::Hover, ButtonState::Pressed] {
                    let style = button_style(t, kind, state);
                    let back = style.fill.unwrap_or(p.bg);
                    pairs.push(("botão", style.text, back));
                    pairs.push(("keycap", style.key_text, back));
                }
            }
            pairs.push(("texto em hover", legible(t.text, hovered), hovered));
            pairs.push(("secundário em hover", legible(t.dim, hovered), hovered));
            for (what, fg, bg) in pairs {
                let ratio = contrast(fg, bg);
                assert!(ratio >= 4.5, "{name}: {what} com {ratio:.2}:1");
            }
        }
        assert!(light >= 3, "os temas claros precisam entrar no teste");
        // Cor do tema que já passa não é mexida.
        let t = Theme::toolbox().window;
        assert_eq!(Palette::new(&t).text.rgb(), t.text.rgb());
    }

    #[test]
    fn history_empty_state_message() {
        let mut view = View::new(Vec::new());
        assert_eq!(
            empty_state(&view),
            ("Nada copiado ainda", "Copie algo para começar.".to_owned())
        );
        view.type_text("x");
        assert_eq!(empty_state(&view).0, "Nada copiado ainda");
        let mut view = View::new(vec![text(1, "abc", false)]);
        view.type_text("zzz");
        let (title, hint) = empty_state(&view);
        assert_eq!(title, "Nada encontrado");
        assert!(hint.contains("Ctrl U"));
        let view = View::snippets(Vec::new(), None);
        assert_eq!(empty_state(&view).1, "Crie frases em Configurações.");
        // O aviso fica no meio da lista, não no canto.
        let geo = Geometry::new(800.0, 600.0);
        let theme = Theme::toolbox();
        let pix = render(&View::new(Vec::new()), &geo, theme.clone());
        let bg = theme.window.background.rgb();
        let mid = (geo.list_top() + geo.h - FOOTER_H) / 2.0;
        assert!((-40..40).any(|dy| {
            (-60..60).any(|dx| !close_to(rgb(&pix, geo.w / 2.0 + dx as f32, mid + dy as f32), bg))
        }));
    }

    #[test]
    fn ask_ai_field_has_focus_border() {
        let theme = light_theme();
        let border = theme.window.highlight.rgb();
        let view = prompt_view();
        let geo = Geometry::for_view(&view, (100.0, 100.0), 1920.0, 1080.0);
        let pix = render(&view, &geo, theme.clone());
        assert!(close_to(rgb(&pix, geo.w / 2.0, PROMPT_FIELD_Y), border));
        // Enviar desligado com o campo vazio.
        let mut view = view;
        assert_eq!(
            view.button_state(PreviewChoice::Paste),
            ButtonState::Disabled
        );
        view.type_text("resuma");
        assert_eq!(view.button_state(PreviewChoice::Paste), ButtonState::Idle);
    }

    #[test]
    fn snippet_question_is_a_compact_card_with_buttons_and_focus() {
        let theme = light_theme();
        let skin = Skin::new(theme.clone());
        let view = snippet_view(Some("Assinatura"));
        let geo = Geometry::for_view(&view, (0.0, 0.0), 1920.0, 1080.0);
        assert_eq!((geo.w, geo.h), (560.0, ASK_H));
        assert_eq!(geo.x, (1920.0 - 560.0) / 2.0);
        let pix = render(&view, &geo, theme.clone());
        assert!(close_to(
            rgb(&pix, geo.w / 2.0, ASK_FIELD_Y),
            theme.window.highlight.rgb()
        ));
        let buttons = card_buttons(&view, &geo, &skin);
        assert_eq!(
            button(&buttons, PreviewChoice::Cancel).kind,
            ButtonKind::Ghost
        );
        let next = button(&buttons, PreviewChoice::Paste);
        assert_eq!((next.kind, next.label), (ButtonKind::Primary, "Continuar"));
        let mut view = view;
        view.submit();
        let last = button(&card_buttons(&view, &geo, &skin), PreviewChoice::Paste);
        assert_eq!(last.label, "Colar");
    }

    #[test]
    fn preview_footer_keeps_labels_and_keycaps_in_every_theme() {
        for (name, theme) in themes() {
            let skin = Skin::new(theme);
            let mut view = card(Ok("certo"));
            view.fit(&skin);
            let geo = Geometry::for_view(&view, (10.0, 10.0), 1920.0, 1080.0);
            for b in card_buttons(&view, &geo, &skin) {
                assert!(b.keycap, "{name}: {} sem keycap", b.label);
                assert!(
                    b.w >= button_width(&skin, b.label, Some(b.key)),
                    "{name}: {} cortado",
                    b.label
                );
            }
        }
    }

    #[test]
    fn marcar_numera_na_ordem_e_desmarcar_renumera() {
        let mut view = View::new(vec![
            text(1, "um", false),
            text(2, "dois", false),
            text(3, "três", false),
        ]);
        for id in [3, 1, 2] {
            view.seq_toggle(id);
        }
        assert_eq!(
            [1, 2, 3].map(|id| view.seq_number(id)),
            [Some(2), Some(3), Some(1)]
        );
        view.seq_toggle(3);
        assert_eq!(
            [1, 2, 3].map(|id| view.seq_number(id)),
            [Some(1), Some(2), None]
        );
        assert!(view.seq_ready());
        view.seq_toggle(1);
        assert!(!view.seq_ready(), "um item só não é sequência");
    }

    #[test]
    fn marcas_sobrevivem_a_busca_e_so_existem_no_historico() {
        let mut view = View::new(vec![text(1, "um", false), text(2, "dois", false)]);
        view.seq_toggle(2);
        view.type_text("um");
        view.seq_toggle(1);
        assert_eq!(view.seq_marks, [2, 1]);
        let mut frases = snippet_view(None);
        frases.seq_toggle(frases.items[0].id);
        assert!(frases.seq_marks.is_empty());
    }

    #[test]
    fn clique_na_caixinha_ou_com_ctrl_marca_e_no_resto_cola() {
        let geo = Geometry::new(1920.0, 1080.0);
        let y = geo.list_top() + ROW_H * 1.5;
        let icon = geo.hit_local(PAD + 10.0, y);
        let body = geo.hit_local(200.0, y);
        assert_eq!(icon, Hit::Mark(1));
        assert_eq!(body, Hit::Row(1));
        let view = View::new(vec![text(1, "um", false), text(2, "dois", false)]);
        assert_eq!(view.mark_row(icon, false), Some(1));
        assert_eq!(view.mark_row(body, true), Some(1));
        assert_eq!(view.mark_row(body, false), None);
        assert_eq!(snippet_view(None).mark_row(icon, true), None);
    }

    #[test]
    fn cliques_na_janela_escolhem_a_sequencia_na_ordem_marcada() {
        for (size, scale) in [((400, 300), 240), ((1920, 1080), 150)] {
            let view = View::new(vec![text(1, "um", false), text(2, "dois", false)]);
            let mut window = PointerTest::open(view, size, scale);
            let geo = Geometry::new(size.0 as f32, size.1 as f32);
            for row in [1, 0] {
                let x = f64::from(geo.x + PAD + 10.0);
                let y = f64::from(geo.y + geo.list_top() + ROW_H * (row as f32 + 0.5));
                window.motion((x, y));
                window.draw();
                window.press((x, y));
                window.release((x, y));
                window.draw();
                assert_eq!(
                    window
                        .runtime
                        .app
                        .session
                        .as_ref()
                        .unwrap()
                        .view
                        .seq_marks
                        .len(),
                    if row == 1 { 1 } else { 2 }
                );
            }
            let (x, y, w, h) = geo.seq_button();
            window.press((
                f64::from(geo.x + x + w / 2.0),
                f64::from(geo.y + y + h / 2.0),
            ));
            assert_eq!(
                window.result(),
                Ok(ClipWindowEvent::Sequence {
                    ids: vec![2, 1],
                    app_hint: None,
                    focus_returned: false,
                })
            );
        }
    }

    #[test]
    fn botao_de_sequencia_vira_evento_com_a_ordem_marcada() {
        let geo = Geometry::new(1920.0, 1080.0);
        let (x, y, w, h) = geo.seq_button();
        assert!(y >= geo.h - FOOTER_H && y + h <= geo.h && x + w < geo.w);
        let mut view = View::new(vec![text(1, "um", false), text(2, "dois", false)]);
        view.seq_toggle(2);
        assert!(!view.seq_hit(&geo, (x + 5.0, y + 5.0)), "só um marcado");
        view.seq_toggle(1);
        assert!(view.seq_hit(&geo, (x + 5.0, y + 5.0)));
        assert!(!view.seq_hit(&geo, (x + w + 5.0, y + 5.0)));
    }

    #[derive(Default)]
    struct FakeVoicePort {
        starts: std::sync::Mutex<usize>,
        stops: std::sync::Mutex<usize>,
        cancels: std::sync::Mutex<usize>,
        sink: std::sync::Mutex<Option<VoiceCardSink>>,
    }

    impl FakeVoicePort {
        fn emit(&self, ev: VoiceCardEvent) {
            if let Some(sink) = self.sink.lock().unwrap().clone() {
                sink(ev);
            }
        }
    }

    impl VoiceCardPort for FakeVoicePort {
        fn start(&self, sink: VoiceCardSink) {
            *self.starts.lock().unwrap() += 1;
            *self.sink.lock().unwrap() = Some(sink);
        }
        fn stop(&self) {
            *self.stops.lock().unwrap() += 1;
        }
        fn cancel(&self) {
            *self.cancels.lock().unwrap() += 1;
            *self.sink.lock().unwrap() = None;
        }
    }

    #[test]
    fn voice_card_mic_records_refines_current_preview_and_cancels_on_close() {
        for (size, scale) in [((480, 320), 120), ((1920, 1080), 150)] {
            let voice = Arc::new(FakeVoicePort::default());
            let seen_refines = Arc::new(std::sync::Mutex::new(Vec::<(String, String)>::new()));
            let seen_cb = Arc::clone(&seen_refines);
            let refine: VoiceCardRefiner = Arc::new(move |current, spoken, _cancel| {
                seen_cb
                    .lock()
                    .unwrap()
                    .push((current.to_owned(), spoken.to_owned()));
                Ok(format!("{current} [{spoken}]"))
            });
            let card = PreviewCard {
                title: "Editar por voz".into(),
                before: "texto inicial".into(),
                after: Ok("primeira edicao".into()),
            };
            let view = View::preview_voice(card);
            let mut t = PointerTest::open_voice(
                view,
                size,
                scale,
                Arc::clone(&voice) as Arc<dyn VoiceCardPort>,
                refine,
            );
            // Dica inicial antes de gravar.
            let preview = t
                .runtime
                .app
                .session
                .as_ref()
                .unwrap()
                .view
                .preview
                .as_ref()
                .unwrap();
            assert_eq!(preview.voice_bar_text(false).0, VOICE_CARD_MIC_HINT);
            assert_eq!(preview.voice_bar_text(true).0, VOICE_CARD_MIC_HINT);

            // 1. Clique no microfone inicia gravação e mostra "Gravando… clique de novo para terminar".
            let mic = t.mic_pos();
            t.motion(mic);
            t.press(mic);
            t.release(mic);
            assert_eq!(*voice.starts.lock().unwrap(), 1);
            voice.emit(VoiceCardEvent::Started(Ok(())));
            t.runtime.app.collect_voice();
            t.draw();
            let preview = t
                .runtime
                .app
                .session
                .as_ref()
                .unwrap()
                .view
                .preview
                .as_ref()
                .unwrap();
            assert_eq!(preview.voice_bar_text(false).0, VOICE_CARD_RECORDING_MSG);

            // 2. Segundo clique no microfone encerra a gravação e a transcrição refina sobre a prévia atual.
            let mic = t.mic_pos();
            t.press(mic);
            t.release(mic);
            assert_eq!(*voice.stops.lock().unwrap(), 1);
            voice.emit(VoiceCardEvent::Transcript("mais curto".into()));
            t.runtime.app.collect_voice();
            let deadline = Instant::now() + Duration::from_secs(2);
            while t
                .runtime
                .app
                .session
                .as_ref()
                .unwrap()
                .view
                .preview
                .as_ref()
                .unwrap()
                .card
                .after
                .as_deref()
                != Ok("primeira edicao [mais curto]")
            {
                assert!(Instant::now() < deadline, "refinamento não concluiu");
                t.runtime.app.collect_voice();
                thread::sleep(Duration::from_millis(5));
            }
            t.draw();
            let preview = t
                .runtime
                .app
                .session
                .as_ref()
                .unwrap()
                .view
                .preview
                .as_ref()
                .unwrap();
            assert_eq!(preview.card.before, "texto inicial");
            assert_eq!(
                preview.card.after.as_deref(),
                Ok("primeira edicao [mais curto]")
            );

            // 3. Fim pelo próprio Handy (sem segundo clique): aplica sobre o texto ATUAL da prévia.
            let mic = t.mic_pos();
            t.press(mic);
            t.release(mic);
            voice.emit(VoiceCardEvent::Started(Ok(())));
            t.runtime.app.collect_voice();
            voice.emit(VoiceCardEvent::Transcript("em topicos".into()));
            t.runtime.app.collect_voice();
            let deadline = Instant::now() + Duration::from_secs(2);
            while t
                .runtime
                .app
                .session
                .as_ref()
                .unwrap()
                .view
                .preview
                .as_ref()
                .unwrap()
                .card
                .after
                .as_deref()
                != Ok("primeira edicao [mais curto] [em topicos]")
            {
                assert!(
                    Instant::now() < deadline,
                    "segundo refinamento não concluiu"
                );
                t.runtime.app.collect_voice();
                thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(
                *seen_refines.lock().unwrap(),
                vec![
                    ("primeira edicao".into(), "mais curto".into()),
                    ("primeira edicao [mais curto]".into(), "em topicos".into()),
                ]
            );

            // 4. Colar entrega o texto refinado; Debug do evento nunca expõe o texto.
            let paste = t.button_pos(PreviewChoice::Paste);
            t.motion(paste);
            t.press(paste);
            t.release(paste);
            let ev = t.result().expect("evento");
            assert!(!format!("{ev:?}").contains("primeira edicao"));
            match ev {
                ClipWindowEvent::PreviewVoice { choice, text, .. } => {
                    assert_eq!(choice, PreviewChoice::Paste);
                    assert_eq!(text, "primeira edicao [mais curto] [em topicos]");
                }
                other => panic!("esperava PreviewVoice, veio {other:?}"),
            }
        }
    }

    #[test]
    fn voice_card_close_during_recording_cancels_handy_and_missing_handy_shows_notice() {
        // 1. Handy indisponível mostra a mensagem padrão no cartão sem fechar.
        let voice = Arc::new(FakeVoicePort::default());
        let refine: VoiceCardRefiner = Arc::new(|_, _, _| Ok(String::new()));
        let card = PreviewCard {
            title: "Editar por voz".into(),
            before: "antes".into(),
            after: Ok("depois".into()),
        };
        let mut t = PointerTest::open_voice(
            View::preview_voice(card),
            (1920, 1080),
            120,
            Arc::clone(&voice) as Arc<dyn VoiceCardPort>,
            Arc::clone(&refine),
        );
        let mic = t.mic_pos();
        t.motion(mic);
        t.press(mic);
        t.release(mic);
        voice.emit(VoiceCardEvent::Started(Err(HANDY_UNAVAILABLE_MSG.into())));
        t.runtime.app.collect_voice();
        t.draw();
        let preview = t
            .runtime
            .app
            .session
            .as_ref()
            .unwrap()
            .view
            .preview
            .as_ref()
            .unwrap();
        assert_eq!(preview.voice_bar_text(false).0, HANDY_UNAVAILABLE_MSG);

        // 2. Fechar o cartão durante a gravação chama voice.cancel() e devolve Closed.
        let mic = t.mic_pos();
        t.press(mic);
        t.release(mic);
        voice.emit(VoiceCardEvent::Started(Ok(())));
        t.runtime.app.collect_voice();
        t.runtime.app.cancel();
        assert_eq!(*voice.cancels.lock().unwrap(), 1);
        assert_eq!(t.events.try_recv(), Ok(ClipWindowEvent::Closed));
    }

    #[test]
    fn voice_card_stop_without_speech_resyncs_by_single_deadline_and_cancels_handy() {
        let voice = Arc::new(FakeVoicePort::default());
        let refine: VoiceCardRefiner = Arc::new(|_, _, _| Ok(String::new()));
        let card = PreviewCard {
            title: "Editar por voz".into(),
            before: "antes".into(),
            after: Ok("depois".into()),
        };
        let mut t = PointerTest::open_voice(
            View::preview_voice(card),
            (1920, 1080),
            120,
            Arc::clone(&voice) as Arc<dyn VoiceCardPort>,
            refine,
        );
        let mic = t.mic_pos();
        t.motion(mic);
        t.press(mic);
        t.release(mic);
        voice.emit(VoiceCardEvent::Started(Ok(())));
        t.runtime.app.collect_voice();
        // Segundo clique: Handy ignora texto vazio e o hook nunca chega.
        t.press(mic);
        t.release(mic);
        assert_eq!(*voice.stops.lock().unwrap(), 1);
        assert!(
            t.runtime.app.next_deadline().is_some(),
            "processando fala precisa de um prazo único"
        );
        // Antes do prazo nada muda.
        t.runtime.app.tick(Instant::now());
        assert_eq!(*voice.cancels.lock().unwrap(), 0);
        // Depois do prazo: cancela no Handy e volta a poder gravar.
        t.runtime
            .app
            .tick(Instant::now() + VOICE_CARD_TRANSCRIBE_DEADLINE + Duration::from_secs(1));
        assert_eq!(*voice.cancels.lock().unwrap(), 1);
        let preview = t
            .runtime
            .app
            .session
            .as_ref()
            .unwrap()
            .view
            .preview
            .as_ref()
            .unwrap();
        assert_eq!(
            preview.voice_state,
            VoiceCardState::Error(VOICE_CARD_NO_SPEECH_MSG.into())
        );
        assert!(
            t.runtime.app.next_deadline().is_none(),
            "o prazo é único: nada fica armado depois"
        );
        t.press(mic);
        t.release(mic);
        assert_eq!(
            *voice.starts.lock().unwrap(),
            2,
            "o microfone volta a gravar"
        );
    }

    #[test]
    #[ignore = "ao vivo isolado: rodar dentro de kwin_wayland --virtual"]
    fn voice_card_live_isolated_kwin() {
        let voice = Arc::new(FakeVoicePort::default());
        let refine: VoiceCardRefiner = Arc::new(|cur, spoken, _| Ok(format!("{cur} ({spoken})")));
        let card = PreviewCard {
            title: "Editar por voz".into(),
            before: "texto original".into(),
            after: Ok("primeira edicao".into()),
        };
        let (tx, rx) = mpsc::channel();
        let window = ClipWindowHandle::spawn(tx).expect("conectar ao KWin isolado");
        window.set_theme(&Theme::toolbox());
        window.send(Command::OpenPreviewVoice(
            card,
            Arc::clone(&voice) as Arc<dyn VoiceCardPort>,
            refine,
            Instant::now(),
        ));
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut shown = false;
        while Instant::now() < deadline {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(ClipWindowEvent::Shown { first_frame_ms }) => {
                    eprintln!("voice_card_live_isolated_kwin: 1º quadro em {first_frame_ms:.2} ms");
                    shown = true;
                    break;
                }
                Ok(ClipWindowEvent::Error(e)) => panic!("erro do KWin isolado: {e}"),
                Ok(_) => {}
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => panic!("janela desconectou"),
            }
        }
        assert!(
            shown,
            "cartão de prévia por voz deveria ter sido apresentado no KWin isolado"
        );
        window.close();
        let closed = rx.recv_timeout(Duration::from_secs(2));
        assert_eq!(closed, Ok(ClipWindowEvent::Closed));
    }
}
