//! "Perguntar sobre a tela": o cartão que aparece depois do recorte, com a miniatura, as
//! escolhas, a pergunta livre e a resposta.
//!
//! A surface cobre a saída do cursor, mas só o cartão recebe o ponteiro (região de entrada), e
//! o teclado só chega com o foco na própria surface. A imagem e a resposta ficam só em memória
//! e são soltas ao fechar. Autoteste: `examples/screen_ask_live.rs`.

use std::io::{self, Read, Write};
use std::os::fd::{AsFd, AsRawFd};
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::clip_widgets::{
    BUTTON_H, ButtonKind, ButtonState, HANDY_UNAVAILABLE_MSG, Palette, VOICE_CARD_NO_SPEECH_MSG,
    VOICE_CARD_RECORDING_MSG, VOICE_CARD_TRANSCRIBE_DEADLINE, VoiceCardEvent, VoiceCardPort,
    VoiceCardSink, button_style, button_width, draw_button, draw_mic_icon, field, fill_rect,
    fill_round, legible, scrollbar, stroke_round, text as draw_text,
};
use crate::clip_window::{blit, wrap};
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState, Region},
    delegate_compositor, delegate_keyboard, delegate_layer, delegate_output, delegate_pointer,
    delegate_registry, delegate_seat, delegate_shm,
    output::{OutputHandler, OutputState},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        Capability, SeatHandler, SeatState,
        keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers},
        pointer::{BTN_LEFT, BTN_RIGHT, PointerEvent, PointerEventKind, PointerHandler},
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
use tiny_skia::{FilterQuality, Pixmap, PixmapPaint, Transform};
use toolbox_core::theme::Theme;
use toolbox_radial::Skin;
use wayland_client::{
    Connection, Dispatch, QueueHandle,
    globals::registry_queue_init,
    protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_shm, wl_surface},
};
use wayland_protocols::wp::{
    fractional_scale::v1::client::{
        wp_fractional_scale_manager_v1 as fmanager, wp_fractional_scale_v1 as fscale,
    },
    viewporter::client::{wp_viewport, wp_viewporter},
};

/// Aviso do cartão quando o config revogou o ChatGPT (`consent = false`); `None` = pode
/// enviar. Escolher uma opção no cartão já é o aceite de cada imagem, então não há interruptor
/// na ação; o consentimento geral do provedor (aceite do login ou `consent = true`) continua
/// exigido no envio, e a falta dele aparece no cartão como erro, sem nada sair.
pub fn consent_block(config_consent: Option<bool>) -> Option<String> {
    (config_consent == Some(false)).then(|| {
        "Envio bloqueado: consentimento do ChatGPT revogado no config. Nada foi enviado.".into()
    })
}

/// O que foi pedido sobre o recorte. O `Debug` não mostra a pergunta.
#[derive(Clone, PartialEq, Eq)]
pub enum ScreenAsk {
    Explain,
    Translate,
    SolveError,
    Table,
    Question(String),
}

impl std::fmt::Debug for ScreenAsk {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Explain => "Explain",
            Self::Translate => "Translate",
            Self::SolveError => "SolveError",
            Self::Table => "Table",
            Self::Question(_) => "Question",
        })
    }
}

/// As quatro escolhas numeradas, na ordem das teclas 1–4.
pub const CHOICES: [(&str, ScreenAsk); 4] = [
    ("Explicar", ScreenAsk::Explain),
    ("Traduzir", ScreenAsk::Translate),
    ("Resolver erro", ScreenAsk::SolveError),
    ("Extrair tabela", ScreenAsk::Table),
];

/// Teto da resposta mostrada no cartão.
pub const MAX_ANSWER_BYTES: usize = 64 * 1024;
/// Teto da pergunta livre.
pub const MAX_QUESTION_BYTES: usize = 4 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// 0 a 3, na ordem de [`CHOICES`].
    Choice(usize),
    Mic,
    Send,
    Copy,
    Close,
}

/// Estado do botão de microfone no cartão "Perguntar sobre a tela".
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ScreenAskVoiceState {
    #[default]
    Idle,
    Starting,
    Recording,
    Transcribing,
    Error(String),
}

impl ScreenAskVoiceState {
    fn is_active(&self) -> bool {
        matches!(self, Self::Starting | Self::Recording | Self::Transcribing)
    }
}

#[derive(Clone, Copy)]
pub enum Input<'a> {
    Escape,
    Enter,
    Backspace,
    ClearField,
    Text(&'a str),
    Click(Target),
    Scroll(isize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    None,
    Redraw,
    VoiceStart,
    VoiceStop,
    Send(ScreenAsk),
    Copy(String),
    Close,
}

/// Sem `Debug` com conteúdo: ver a implementação abaixo.
#[derive(Clone, PartialEq, Eq)]
pub enum Phase {
    Choosing,
    Waiting,
    Answer(String),
    Error(String),
}

impl std::fmt::Debug for Phase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Choosing => "Choosing",
            Self::Waiting => "Waiting",
            Self::Answer(_) => "Answer",
            Self::Error(_) => "Error",
        })
    }
}

/// `Debug` sem o texto digitado.
impl std::fmt::Debug for Input<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Input")
    }
}

impl std::fmt::Debug for CardState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CardState")
            .field("phase", &self.phase)
            .finish_non_exhaustive()
    }
}

/// Consome a fila de voz do ciclo. Com o cartão fechando (`Drop`, clique direito ou Esc no mesmo
/// ciclo) a fila é descartada: uma transcrição já enfileirada não pode criar um envio.
fn drain_voice_events(
    closing: bool,
    state: &mut CardState,
    events: impl IntoIterator<Item = VoiceCardEvent>,
) -> Vec<Effect> {
    if closing {
        return Vec::new();
    }
    events
        .into_iter()
        .map(|ev| state.screen_ask_voice_event(ev))
        .collect()
}

/// Roda `call` só se o cartão ainda está aberto: a thread de envio pode ser iniciada um instante
/// antes do fechamento e não deve chamar o provedor depois dele.
fn run_unless_closed<R>(closed: &dyn Fn() -> bool, call: impl FnOnce() -> R) -> Option<R> {
    (!closed()).then(call)
}

/// Depois do fechamento só o próprio fechamento (e o que não envia nada) tem efeito.
fn effect_allowed_when_closing(effect: &Effect) -> bool {
    !matches!(effect, Effect::Send(_) | Effect::VoiceStart)
}

/// Estado do cartão: lógica pura, sem Wayland nem rede.
pub struct CardState {
    pub phase: Phase,
    pub query: String,
    /// Sem consentimento: o aviso a mostrar. Nada é enviado.
    pub blocked: Option<String>,
    /// Primeira linha visível da resposta (o desenho limita ao fim).
    pub scroll: usize,
    pub copied: bool,
    /// `true` quando o cartão tem a porta de voz (Handy) disponível.
    pub voice_enabled: bool,
    pub voice: ScreenAskVoiceState,
    /// Prazo único da transcrição, contado do segundo clique (só vale em `Transcribing`).
    transcribe_deadline: Option<Instant>,
    /// A pergunta livre efetivamente enviada (nunca o rascunho de uma opção pronta).
    waiting_question: Option<String>,
}

impl CardState {
    pub fn new(blocked: Option<String>) -> Self {
        Self::new_with_voice(blocked, false)
    }

    pub fn new_with_voice(blocked: Option<String>, voice_enabled: bool) -> Self {
        Self {
            phase: Phase::Choosing,
            query: String::new(),
            blocked,
            scroll: 0,
            copied: false,
            voice_enabled,
            voice: ScreenAskVoiceState::Idle,
            transcribe_deadline: None,
            waiting_question: None,
        }
    }

    /// Há uma gravação por voz em andamento (ou aguardando início/transcrição)?
    pub fn screen_ask_voice_active(&self) -> bool {
        self.voice.is_active()
    }

    /// Mensagem de status/dica de voz mostrada no rodapé do cartão.
    pub fn screen_ask_voice_status(&self, mic_hover: bool) -> Option<String> {
        if !self.voice_enabled || self.phase != Phase::Choosing || self.blocked.is_some() {
            return None;
        }
        match &self.voice {
            ScreenAskVoiceState::Starting => Some("Iniciando gravação…".into()),
            ScreenAskVoiceState::Recording => Some(VOICE_CARD_RECORDING_MSG.into()),
            ScreenAskVoiceState::Transcribing => Some("Processando fala…".into()),
            ScreenAskVoiceState::Error(msg) => Some(msg.clone()),
            ScreenAskVoiceState::Idle if mic_hover => Some("Perguntar por voz".into()),
            ScreenAskVoiceState::Idle => None,
        }
    }

    /// Prazo da transcrição em curso (o Handy ignora texto vazio e o hook nunca chega).
    pub fn voice_deadline(&self) -> Option<Instant> {
        self.transcribe_deadline
            .filter(|_| self.voice == ScreenAskVoiceState::Transcribing)
    }

    /// Vencido o prazo único, ressincroniza o microfone. `true` = o chamador cancela o
    /// processamento pendente no Handy (descartando um hook tardio) e redesenha.
    pub fn screen_ask_voice_expire(&mut self, now: Instant) -> bool {
        if !self.voice_deadline().is_some_and(|d| now >= d) {
            return false;
        }
        self.transcribe_deadline = None;
        self.voice = ScreenAskVoiceState::Error(VOICE_CARD_NO_SPEECH_MSG.into());
        true
    }

    /// Trata um evento assíncrono vindo do destino de janela do daemon.
    pub fn screen_ask_voice_event(&mut self, event: VoiceCardEvent) -> Effect {
        match event {
            VoiceCardEvent::Started(Ok(())) => {
                if self.voice == ScreenAskVoiceState::Starting {
                    self.voice = ScreenAskVoiceState::Recording;
                    Effect::Redraw
                } else {
                    Effect::None
                }
            }
            VoiceCardEvent::Started(Err(msg)) => {
                if self.voice.is_active() {
                    self.voice = ScreenAskVoiceState::Error(msg);
                    Effect::Redraw
                } else {
                    Effect::None
                }
            }
            VoiceCardEvent::Cancelled => {
                if self.voice.is_active() {
                    self.voice = ScreenAskVoiceState::Idle;
                    Effect::Redraw
                } else {
                    Effect::None
                }
            }
            VoiceCardEvent::Transcript(spoken) => {
                if self.phase != Phase::Choosing
                    || self.blocked.is_some()
                    || !matches!(
                        self.voice,
                        ScreenAskVoiceState::Recording | ScreenAskVoiceState::Transcribing
                    )
                {
                    return Effect::None;
                }
                self.voice = ScreenAskVoiceState::Idle;
                let mut cleaned = String::new();
                for c in spoken.chars() {
                    let mapped = if c.is_control() { ' ' } else { c };
                    if cleaned.len() + mapped.len_utf8() > MAX_QUESTION_BYTES {
                        break;
                    }
                    cleaned.push(mapped);
                }
                let trimmed = cleaned.trim();
                if trimmed.is_empty() {
                    return Effect::Redraw;
                }
                self.query = trimmed.to_owned();
                self.send(ScreenAsk::Question(self.query.clone()))
            }
        }
    }

    /// Texto da fase de espera: a pergunta enviada (digitada ou ditada) continua à vista.
    pub fn waiting_text(&self) -> String {
        match self.waiting_question.as_deref().map(str::trim) {
            Some(question) if !question.is_empty() => format!("Perguntando: “{question}”"),
            _ => "Perguntando…".into(),
        }
    }

    pub fn input(&mut self, input: Input<'_>) -> Effect {
        match input {
            Input::Escape | Input::Click(Target::Close) => Effect::Close,
            Input::Click(Target::Copy) => match &self.phase {
                Phase::Answer(answer) => Effect::Copy(answer.clone()),
                _ => Effect::None,
            },
            Input::Scroll(lines) => match self.phase {
                Phase::Answer(_) => {
                    self.scroll = self.scroll.saturating_add_signed(lines);
                    Effect::Redraw
                }
                _ => Effect::None,
            },
            _ if self.phase != Phase::Choosing || self.blocked.is_some() => Effect::None,
            Input::Click(Target::Mic) => {
                if !self.voice_enabled {
                    return Effect::None;
                }
                match self.voice {
                    ScreenAskVoiceState::Idle | ScreenAskVoiceState::Error(_) => {
                        self.voice = ScreenAskVoiceState::Starting;
                        Effect::VoiceStart
                    }
                    ScreenAskVoiceState::Recording => {
                        self.voice = ScreenAskVoiceState::Transcribing;
                        self.transcribe_deadline =
                            Some(Instant::now() + VOICE_CARD_TRANSCRIBE_DEADLINE);
                        Effect::VoiceStop
                    }
                    ScreenAskVoiceState::Starting | ScreenAskVoiceState::Transcribing => {
                        Effect::None
                    }
                }
            }
            Input::Click(Target::Choice(i)) => self.choose(i),
            Input::Enter | Input::Click(Target::Send) => {
                let question = self.query.trim();
                if question.is_empty() {
                    Effect::None
                } else {
                    let ask = ScreenAsk::Question(question.to_owned());
                    self.send(ask)
                }
            }
            Input::Backspace => {
                self.query.pop();
                Effect::Redraw
            }
            Input::ClearField => {
                self.query.clear();
                Effect::Redraw
            }
            Input::Text(text) => {
                // Com o campo vazio, 1–4 escolhem; depois do primeiro caractere são texto.
                if self.query.is_empty()
                    && let Some(i) = ["1", "2", "3", "4"].iter().position(|d| *d == text)
                {
                    return self.choose(i);
                }
                for c in text.chars().filter(|c| !c.is_control()) {
                    if self.query.len() + c.len_utf8() > MAX_QUESTION_BYTES {
                        break;
                    }
                    self.query.push(c);
                }
                Effect::Redraw
            }
        }
    }

    fn choose(&mut self, i: usize) -> Effect {
        match CHOICES.get(i) {
            Some((_, ask)) => self.send(ask.clone()),
            None => Effect::None,
        }
    }

    fn send(&mut self, ask: ScreenAsk) -> Effect {
        self.waiting_question = match &ask {
            ScreenAsk::Question(question) => Some(question.clone()),
            _ => None,
        };
        self.phase = Phase::Waiting;
        Effect::Send(ask)
    }

    /// A resposta (ou o erro) chegou. `false` se o cartão já não esperava.
    pub fn finish(&mut self, result: Result<String, String>) -> bool {
        if self.phase != Phase::Waiting {
            return false;
        }
        self.phase = match result {
            Ok(answer) => Phase::Answer(answer),
            Err(why) => Phase::Error(why),
        };
        true
    }
}

/// Cartão desenhado: o painel, o tamanho lógico e onde se clica.
struct Rendered {
    pix: Pixmap,
    size: (f32, f32),
    targets: Vec<((f32, f32, f32, f32), Target)>,
}

const CARD_W: f32 = 520.0;
const PAD: f32 = 12.0;
const GAP: f32 = 8.0;
const HEADER_H: f32 = 36.0;
const NOTICE_H: f32 = 18.0;
const FIELD_H: f32 = 36.0;
const FOOTER_H: f32 = 44.0;
const LINE_H: f32 = 19.0;
const TEXT_SIZE: f32 = 13.0;
const SMALL_SIZE: f32 = 12.0;
const GRID_H: f32 = 2.0 * BUTTON_H + 6.0;
const THUMB_MAX_H: f32 = 160.0;
const THUMB_SMALL_H: f32 = 72.0;
/// Menor que isto a miniatura não diz nada: some.
const THUMB_MIN_H: f32 = 40.0;
/// Linhas de resposta visíveis, no máximo.
const MAX_LINES: usize = 18;

/// Aviso fixo do cartão antes da escolha.
const NOTICE: &str = "A imagem só vai para o ChatGPT depois que você escolher.";
/// Cor do botão de microfone durante a gravação (mesmo tom da Task 3).
const RECORDING_COLOR: toolbox_core::theme::Rgba = toolbox_core::theme::Rgba::new(220, 68, 68, 255);

/// Desenha o cartão dentro de `max` (px lógicos). Ajusta `state.scroll` ao fim da resposta.
fn render_card(
    skin: &Skin,
    state: &mut CardState,
    thumb: Option<&Pixmap>,
    hover: Option<Target>,
    max: (f32, f32),
    scale: f32,
) -> Option<Rendered> {
    let tokens = &skin.theme().window;
    let colors = Palette::new(tokens);
    let w = CARD_W.min(max.0);
    let inner = w - 2.0 * PAD;
    let chrome = HEADER_H + FOOTER_H;

    // Corpo: linhas de texto (resposta, erro ou aviso) e a altura da miniatura.
    let waiting = state.waiting_text();
    let body_text = match &state.phase {
        Phase::Choosing => state.blocked.as_deref(),
        Phase::Waiting => Some(waiting.as_str()),
        Phase::Answer(text) | Phase::Error(text) => Some(text.as_str()),
    };
    let lines = body_text.map_or_else(Vec::new, |text| wrap(skin, text, TEXT_SIZE, inner - 8.0));
    let choosing = state.phase == Phase::Choosing && state.blocked.is_none();
    let fixed = chrome
        + if choosing {
            NOTICE_H + GRID_H + FIELD_H + 2.0 * GAP
        } else {
            0.0
        };
    let (thumb_limit, reserved) = match state.phase {
        // A resposta tem prioridade: a miniatura só fica se sobrar espaço para 10 linhas.
        Phase::Answer(_) => (THUMB_SMALL_H, lines.len().min(10) as f32 * LINE_H),
        _ if choosing => (THUMB_MAX_H, 0.0),
        _ => (THUMB_MAX_H, lines.len().min(6) as f32 * LINE_H),
    };
    let room = max.1 - fixed - reserved - 2.0 * GAP;
    let thumb_box = thumb.and_then(|t| {
        let limit = thumb_limit.min(room);
        if limit < THUMB_MIN_H {
            return None;
        }
        let fit = (inner / t.width() as f32)
            .min(limit / t.height() as f32)
            .min(1.0);
        Some((t, fit, t.width() as f32 * fit, t.height() as f32 * fit))
    });
    let thumb_h = thumb_box.map_or(0.0, |(_, _, _, h)| h + 2.0 * GAP);
    let visible = (((max.1 - fixed - thumb_h) / LINE_H).floor().max(0.0) as usize)
        .min(MAX_LINES)
        .min(lines.len());
    state.scroll = state.scroll.min(lines.len() - visible);
    let h = (fixed + thumb_h + visible as f32 * LINE_H)
        .ceil()
        .min(max.1);

    let mut pix = Pixmap::new((w * scale).ceil() as u32, (h * scale).ceil() as u32)?;
    let s = scale;
    crate::clip_widgets::panel(&mut pix, w, h, tokens, tokens.radius, s);
    draw_text(
        &mut pix,
        skin,
        "Perguntar sobre a tela",
        (PAD, 23.0),
        14.0,
        colors.text,
        1.0,
        inner,
        s,
    );
    fill_rect(&mut pix, (0.0, HEADER_H - 1.0, w, 1.0), colors.line, 1.0, s);

    let mut y = HEADER_H;
    if let Some((thumb, fit, tw, th)) = thumb_box {
        y += GAP;
        let x = (w - tw) / 2.0;
        let paint = PixmapPaint {
            quality: FilterQuality::Bilinear,
            ..PixmapPaint::default()
        };
        pix.draw_pixmap(
            0,
            0,
            thumb.as_ref(),
            &paint,
            Transform::from_row(fit * s, 0.0, 0.0, fit * s, x * s, y * s),
            None,
        );
        stroke_round(&mut pix, (x, y, tw, th), 2.0, colors.line, 1.0, 1.0, s);
        y += th + GAP;
    }

    let mut targets = Vec::new();
    let mut mic_target = None;
    let mut button = |pix: &mut Pixmap,
                      rect: (f32, f32, f32, f32),
                      label: &str,
                      key: Option<&str>,
                      kind: ButtonKind,
                      target: Target| {
        let look = if hover == Some(target) {
            ButtonState::Hover
        } else {
            ButtonState::Idle
        };
        draw_button(
            pix,
            skin,
            rect,
            label,
            key,
            &button_style(tokens, kind, look),
            s,
        );
        targets.push((rect, target));
    };

    if choosing {
        draw_text(
            &mut pix,
            skin,
            NOTICE,
            (PAD, y + 13.0),
            SMALL_SIZE,
            colors.dim,
            1.0,
            inner,
            s,
        );
        y += NOTICE_H + GAP;
        let half = (inner - 6.0) / 2.0;
        for (i, (label, _)) in CHOICES.iter().enumerate() {
            let rect = (
                PAD + (i % 2) as f32 * (half + 6.0),
                y + (i / 2) as f32 * (BUTTON_H + 6.0),
                half,
                BUTTON_H,
            );
            let key = (i + 1).to_string();
            let target = Target::Choice(i);
            button(
                &mut pix,
                rect,
                label,
                Some(&key),
                ButtonKind::Secondary,
                target,
            );
        }
        y += GRID_H + GAP;
        let field_w = if state.voice_enabled {
            (inner - FIELD_H - 6.0).max(80.0)
        } else {
            inner
        };
        field(&mut pix, tokens, (PAD, y, field_w, FIELD_H), true, s);
        let room = field_w - 20.0;
        let baseline = y + FIELD_H / 2.0 + 4.5;
        if state.query.is_empty() {
            let placeholder = if state.voice == ScreenAskVoiceState::Recording {
                VOICE_CARD_RECORDING_MSG
            } else {
                "Ou pergunte…"
            };
            draw_text(
                &mut pix,
                skin,
                placeholder,
                (PAD + 10.0, baseline),
                TEXT_SIZE,
                colors.dim_on_field,
                1.0,
                room,
                s,
            );
        } else {
            // O fim do texto fica à vista, com o cursor.
            let mut start = 0;
            for (at, _) in state.query.char_indices() {
                start = at;
                if skin.window_text_width(&state.query[at..], TEXT_SIZE) <= room {
                    break;
                }
            }
            let shown = &state.query[start..];
            draw_text(
                &mut pix,
                skin,
                shown,
                (PAD + 10.0, baseline),
                TEXT_SIZE,
                colors.text_on_field,
                1.0,
                room + 8.0,
                s,
            );
            let caret = PAD + 11.0 + skin.window_text_width(shown, TEXT_SIZE);
            fill_rect(
                &mut pix,
                (caret.min(PAD + field_w - 4.0), y + 9.0, 1.0, FIELD_H - 18.0),
                colors.text_on_field,
                1.0,
                s,
            );
        }
        if state.voice_enabled {
            let mic_rect = (PAD + field_w + 6.0, y, FIELD_H, FIELD_H);
            let recording = state.voice == ScreenAskVoiceState::Recording;
            let disabled = matches!(
                state.voice,
                ScreenAskVoiceState::Starting | ScreenAskVoiceState::Transcribing
            );
            let look = if disabled {
                ButtonState::Disabled
            } else if hover == Some(Target::Mic) {
                ButtonState::Hover
            } else {
                ButtonState::Idle
            };
            let mut style = button_style(tokens, ButtonKind::Secondary, look);
            if recording {
                style.fill = Some(RECORDING_COLOR);
                style.border = None;
                style.text = legible(tokens.background, RECORDING_COLOR);
            }
            if let Some(fill) = style.fill {
                fill_round(&mut pix, mic_rect, 8.0, fill, style.opacity, s);
            }
            if let Some(border) = style.border {
                stroke_round(
                    &mut pix,
                    (
                        mic_rect.0 + 0.5,
                        mic_rect.1 + 0.5,
                        mic_rect.2 - 1.0,
                        mic_rect.3 - 1.0,
                    ),
                    8.0,
                    border,
                    style.opacity,
                    1.0,
                    s,
                );
            }
            draw_mic_icon(
                &mut pix,
                (mic_rect.0 + mic_rect.2 / 2.0, mic_rect.1 + mic_rect.3 / 2.0),
                style.text,
                style.opacity,
                s,
            );
            mic_target = Some((mic_rect, Target::Mic));
        }
    } else {
        for (row, line) in lines.iter().skip(state.scroll).take(visible).enumerate() {
            draw_text(
                &mut pix,
                skin,
                line,
                (PAD, y + row as f32 * LINE_H + 14.0),
                TEXT_SIZE,
                colors.text,
                1.0,
                inner,
                s,
            );
        }
        scrollbar(
            &mut pix,
            (w - 7.0, y, visible as f32 * LINE_H),
            lines.len(),
            visible,
            state.scroll,
            colors.text,
            s,
        );
    }

    // Rodapé: botões alinhados à direita.
    let close = match state.phase {
        Phase::Waiting => "Cancelar",
        _ => "Fechar",
    };
    let main = match state.phase {
        Phase::Choosing if state.blocked.is_none() => Some(("Perguntar", "Enter", Target::Send)),
        Phase::Answer(_) => Some((
            if state.copied { "Copiado" } else { "Copiar" },
            "Ctrl+C",
            Target::Copy,
        )),
        _ => None,
    };
    let top = h - FOOTER_H + (FOOTER_H - BUTTON_H) / 2.0;
    let close_w = button_width(skin, close, Some("Esc")).max(88.0);
    let close_x = w - PAD - close_w;
    let mut left_limit = close_x - 8.0;
    if let Some((label, key, target)) = main {
        let main_w = button_width(skin, label, Some(key)).max(104.0);
        let rect = (close_x - 6.0 - main_w, top, main_w, BUTTON_H);
        left_limit = rect.0 - 8.0;
        button(
            &mut pix,
            rect,
            label,
            Some(key),
            ButtonKind::Primary,
            target,
        );
    }
    if let Some(status) = state.screen_ask_voice_status(hover == Some(Target::Mic)) {
        let mut sx = PAD;
        let recording = state.voice == ScreenAskVoiceState::Recording;
        let is_error = matches!(state.voice, ScreenAskVoiceState::Error(_));
        if recording {
            fill_round(
                &mut pix,
                (sx, h - FOOTER_H / 2.0 - 4.0, 8.0, 8.0),
                4.0,
                RECORDING_COLOR,
                1.0,
                s,
            );
            sx += 14.0;
        }
        let color = if recording {
            legible(RECORDING_COLOR, colors.bg)
        } else if is_error {
            legible(skin.theme().notice.accent, colors.bg)
        } else {
            colors.dim
        };
        let avail = (left_limit - sx).max(0.0);
        if avail > 24.0 {
            draw_text(
                &mut pix,
                skin,
                &status,
                (sx, h - FOOTER_H / 2.0 + 4.0),
                SMALL_SIZE,
                color,
                1.0,
                avail,
                s,
            );
        }
    }
    button(
        &mut pix,
        (close_x, top, close_w, BUTTON_H),
        close,
        Some("Esc"),
        ButtonKind::Ghost,
        Target::Close,
    );
    drop(button);
    if let Some(mic) = mic_target {
        targets.push(mic);
    }

    Some(Rendered {
        pix,
        size: (w, h),
        targets,
    })
}

// ------------------------------------------------------------------------------ janela

/// Espaço livre entre o cartão e as bordas da tela.
const MARGIN: f32 = 24.0;
/// Prazo para o ponteiro entrar numa das surfaces; sem isso, o cartão vai ao centro.
const ENTER_DEADLINE: Duration = Duration::from_millis(300);
/// Maior miniatura guardada (px): o cartão a 3×.
const THUMB_MAX_PX: (u32, u32) = (1488, 480);

/// Envia o recorte e devolve a resposta ou a frase do erro. Roda numa thread própria.
pub type Ask = Arc<dyn Fn(&[u8], &ScreenAsk, &AtomicBool) -> Result<String, String> + Send + Sync>;
/// Põe a resposta no clipboard.
pub type CopyText = Arc<dyn Fn(&str) -> io::Result<()> + Send + Sync>;

/// Um cartão aberto. Largá-lo fecha o cartão e solta a imagem e a resposta.
pub struct ScreenAskHandle {
    stop: Arc<AtomicBool>,
    wake: UnixStream,
    worker: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for ScreenAskHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScreenAskHandle").finish_non_exhaustive()
    }
}

impl ScreenAskHandle {
    pub fn is_open(&self) -> bool {
        self.worker.as_ref().is_some_and(|w| !w.is_finished())
    }
}

impl Drop for ScreenAskHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // Falha só se a thread já saiu (a ponta de leitura fechou).
        let _ = (&self.wake).write_all(&[1]);
        if let Some(worker) = self.worker.take()
            && worker.join().is_err()
        {
            tracing::warn!("panic na thread do cartão de pergunta");
        }
    }
}

/// Abre o cartão com o recorte `png`. `blocked` = falta consentimento: mostra o aviso e nunca
/// chama `ask`.
pub fn open(
    png: Vec<u8>,
    theme: &Theme,
    blocked: Option<String>,
    ask: Ask,
    copy: CopyText,
) -> io::Result<ScreenAskHandle> {
    screen_ask_voice_open(png, theme, blocked, ask, copy, None, None)
}

/// Como [`open`], com a porta de voz opcional (Handy) para o botão de microfone ao lado da
/// pergunta livre. `hold` é o pedido do modo mouse do controle, solto quando o cartão fecha.
pub fn screen_ask_voice_open(
    png: Vec<u8>,
    theme: &Theme,
    blocked: Option<String>,
    ask: Ask,
    copy: CopyText,
    voice: Option<Arc<dyn VoiceCardPort>>,
    hold: Option<Box<dyn Send>>,
) -> io::Result<ScreenAskHandle> {
    let (reader, wake) = UnixStream::pair()?;
    reader.set_nonblocking(true)?;
    wake.set_nonblocking(true)?;
    let sender = wake.try_clone()?;
    let stop = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&stop);
    let theme = theme.clone();
    let (ready_tx, ready_rx) = mpsc::channel();
    let worker = thread::Builder::new()
        .name("toolbox-screen-ask".into())
        .spawn(move || {
            // O pedido do modo mouse do controle vale enquanto o cartão existir: cai com a
            // thread, seja Esc, clique direito, `Drop` ou erro.
            let _hold = hold;
            let (tx, rx) = mpsc::channel();
            let (voice_tx, voice_rx) = mpsc::channel();
            let request = Request {
                png: Arc::from(png),
                blocked,
                ask,
                copy,
                tx,
                voice,
                voice_tx,
                wake: Arc::new(sender),
                stop: Arc::clone(&flag),
            };
            match Runtime::connect(theme, request) {
                Ok(runtime) => {
                    let _ = ready_tx.send(Ok(()));
                    if let Err(error) = runtime.run(rx, voice_rx, reader, &flag) {
                        tracing::warn!(%error, "cartão de pergunta encerrado com erro");
                    }
                }
                Err(error) => {
                    let _ = ready_tx.send(Err(error.to_string()));
                }
            }
        })?;
    match ready_rx.recv() {
        Ok(Ok(())) => Ok(ScreenAskHandle {
            stop,
            wake,
            worker: Some(worker),
        }),
        other => {
            let _ = worker.join();
            Err(io::Error::other(match other {
                Ok(Err(message)) => message,
                _ => "o cartão terminou antes de abrir".into(),
            }))
        }
    }
}

struct Request {
    png: Arc<[u8]>,
    blocked: Option<String>,
    ask: Ask,
    copy: CopyText,
    tx: Sender<Result<String, String>>,
    voice: Option<Arc<dyn VoiceCardPort>>,
    voice_tx: Sender<VoiceCardEvent>,
    /// Escritor único do canal de acorde, compartilhado por referência (sem `dup` por evento,
    /// que falharia perto de `RLIMIT_NOFILE` e deixaria o laço dormindo).
    wake: Arc<UnixStream>,
    /// O `Drop` do cartão pede o fechamento por aqui; vale em qualquer ponto do ciclo.
    stop: Arc<AtomicBool>,
}

/// Recorte reduzido para o cartão; a imagem inteira decodificada não fica guardada.
fn thumbnail(png: &[u8]) -> Option<Pixmap> {
    let full = crate::pin::decode_png(png).ok()?;
    let fit = (THUMB_MAX_PX.0 as f32 / full.width() as f32)
        .min(THUMB_MAX_PX.1 as f32 / full.height() as f32);
    if fit >= 1.0 {
        return Some(full);
    }
    let size = |side: u32| ((side as f32 * fit).round() as u32).max(1);
    let mut out = Pixmap::new(size(full.width()), size(full.height()))?;
    let paint = PixmapPaint {
        quality: FilterQuality::Bilinear,
        ..PixmapPaint::default()
    };
    out.draw_pixmap(
        0,
        0,
        full.as_ref(),
        &paint,
        Transform::from_scale(fit, fit),
        None,
    );
    Some(out)
}

struct Surf {
    layer: LayerSurface,
    fs: Option<fscale::WpFractionalScaleV1>,
    viewport: Option<wp_viewport::WpViewport>,
    pool: Option<SlotPool>,
    buffer: Option<Buffer>,
    width: u32,
    height: u32,
    scale120: u32,
    configured: bool,
    dirty: bool,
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
}

/// Onde o último quadro pôs o cartão, para o clique usar as mesmas medidas.
struct Frame {
    origin: (f32, f32),
    targets: Vec<((f32, f32, f32, f32), Target)>,
}

impl Frame {
    fn target(&self, (x, y): (f64, f64)) -> Option<Target> {
        let (x, y) = (x as f32 - self.origin.0, y as f32 - self.origin.1);
        self.targets
            .iter()
            .find(|((tx, ty, w, h), _)| x >= *tx && x < tx + w && y >= *ty && y < ty + h)
            .map(|(_, t)| *t)
    }
}

struct App {
    skin: Skin,
    registry_state: RegistryState,
    seat_state: SeatState,
    output_state: OutputState,
    compositor: CompositorState,
    shell: LayerShell,
    shm: Shm,
    fm: Option<fmanager::WpFractionalScaleManagerV1>,
    vm: Option<wp_viewporter::WpViewporter>,
    surfs: Vec<Surf>,
    pointer: Option<wl_pointer::WlPointer>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    modifiers: Modifiers,
    request: Request,
    cancel: Arc<AtomicBool>,
    state: CardState,
    thumb: Option<Pixmap>,
    /// Onde o cursor estava; `None` até escolher a surface.
    anchor: Option<(f64, f64)>,
    deadline: Option<Instant>,
    frame: Option<Frame>,
    hover: Option<Target>,
    pressed: Option<Target>,
    done: bool,
}

struct Runtime {
    connection: Connection,
    queue: wayland_client::EventQueue<App>,
    app: App,
}

impl Runtime {
    fn connect(theme: Theme, request: Request) -> io::Result<Self> {
        let connection = Connection::connect_to_env().map_err(io_error)?;
        let (globals, queue) = registry_queue_init(&connection).map_err(io_error)?;
        let qh = queue.handle();
        let thumb = thumbnail(&request.png);
        let state = CardState::new_with_voice(request.blocked.clone(), request.voice.is_some());
        let app = App {
            skin: Skin::new(theme),
            registry_state: RegistryState::new(&globals),
            seat_state: SeatState::new(&globals, &qh),
            output_state: OutputState::new(&globals, &qh),
            compositor: CompositorState::bind(&globals, &qh).map_err(io_error)?,
            shell: LayerShell::bind(&globals, &qh).map_err(io_error)?,
            shm: Shm::bind(&globals, &qh).map_err(io_error)?,
            fm: globals.bind(&qh, 1..=1, ()).ok(),
            vm: globals.bind(&qh, 1..=1, ()).ok(),
            surfs: Vec::new(),
            pointer: None,
            keyboard: None,
            modifiers: Modifiers::default(),
            request,
            cancel: Arc::new(AtomicBool::new(false)),
            state,
            thumb,
            anchor: None,
            deadline: None,
            frame: None,
            hover: None,
            pressed: None,
            done: false,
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
        // Uma surface por saída: a que receber o ponteiro fica.
        let qh = runtime.queue.handle();
        let outputs: Vec<_> = runtime.app.output_state.outputs().collect();
        if outputs.is_empty() {
            let surf = runtime.app.make_surface(&qh, None);
            runtime.app.surfs.push(surf);
        }
        for output in &outputs {
            let surf = runtime.app.make_surface(&qh, Some(output));
            runtime.app.surfs.push(surf);
        }
        Ok(runtime)
    }

    /// Laço sem polling: dorme até o compositor, a resposta, a voz ou o pedido de fechar.
    fn run(
        mut self,
        answers: Receiver<Result<String, String>>,
        voice_events: Receiver<VoiceCardEvent>,
        mut wake: UnixStream,
        stop: &AtomicBool,
    ) -> io::Result<()> {
        let result = (|| {
            loop {
                self.queue
                    .dispatch_pending(&mut self.app)
                    .map_err(io_error)?;
                // Fechar (Drop, clique direito, Esc) vem antes de consumir resposta ou voz: uma
                // transcrição já enfileirada não pode disparar um envio durante o fechamento.
                if self.app.closing() || stop.load(Ordering::Acquire) {
                    return Ok(());
                }
                for answer in answers.try_iter() {
                    if self.app.state.finish(answer) {
                        self.app.mark_dirty();
                    }
                }
                let closing = self.app.closing();
                for effect in
                    drain_voice_events(closing, &mut self.app.state, voice_events.try_iter())
                {
                    self.app.apply(effect);
                }
                if self.app.closing() {
                    return Ok(());
                }
                if self.app.state.screen_ask_voice_expire(Instant::now()) {
                    if let Some(voice) = &self.app.request.voice {
                        voice.cancel();
                    }
                    self.app.mark_dirty();
                }
                if self.app.deadline.is_some_and(|d| d <= Instant::now()) {
                    self.app.settle_at_center();
                }
                self.app.draw_dirty()?;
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
                let timeout = [self.app.deadline, self.app.state.voice_deadline()]
                    .into_iter()
                    .flatten()
                    .min()
                    .map(|d| d.saturating_duration_since(Instant::now()));
                crate::sys::poll(&mut fds, timeout)?;
                if fds[0].revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
                    return Err(io::Error::other("conexão Wayland encerrada"));
                }
                if fds[0].revents & libc::POLLIN != 0 {
                    guard.read().map_err(io_error)?;
                } else {
                    drop(guard);
                }
                if fds[1].revents & libc::POLLIN != 0 {
                    let mut bytes = [0; 64];
                    while matches!(wake.read(&mut bytes), Ok(n) if n > 0) {}
                }
            }
        })();
        // O pedido em curso para na próxima leitura; a resposta dele é descartada.
        // Se havia gravação por voz em curso, cancela no Handy antes de destruir a janela.
        self.app.cancel.store(true, Ordering::Release);
        self.app.cancel_voice_if_active();
        for surf in self.app.surfs.drain(..) {
            surf.destroy();
        }
        let _ = self.connection.flush();
        result
    }
}

impl App {
    fn make_surface(&self, qh: &QueueHandle<Self>, output: Option<&wl_output::WlOutput>) -> Surf {
        let s = self.compositor.create_surface(qh);
        let fs = self.fm.as_ref().map(|m| m.get_fractional_scale(&s, qh, ()));
        let viewport = self.vm.as_ref().map(|m| m.get_viewport(&s, qh, ()));
        let layer = self.shell.create_layer_surface(
            qh,
            s,
            Layer::Overlay,
            Some("toolbox-screen-ask"),
            output,
        );
        layer.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
        layer.set_size(0, 0);
        layer.set_exclusive_zone(-1);
        // Teclado só depois de escolhida a saída.
        layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        layer.commit();
        Surf {
            layer,
            fs,
            viewport,
            pool: None,
            buffer: None,
            width: 0,
            height: 0,
            scale120: 120,
            configured: false,
            dirty: false,
        }
    }

    fn find(&self, surface: &wl_surface::WlSurface) -> Option<usize> {
        self.surfs
            .iter()
            .position(|s| s.layer.wl_surface() == surface)
    }

    fn mark_dirty(&mut self) {
        for surf in &mut self.surfs {
            surf.dirty = true;
        }
    }

    /// Fica só com a surface `idx` e dá a ela o teclado.
    fn settle(&mut self, idx: usize, anchor: (f64, f64)) {
        let keep = self.surfs.swap_remove(idx);
        for other in self.surfs.drain(..) {
            other.destroy();
        }
        keep.layer
            .set_keyboard_interactivity(KeyboardInteractivity::OnDemand);
        self.surfs.push(keep);
        self.anchor = Some(anchor);
        self.deadline = None;
        self.mark_dirty();
    }

    fn settle_at_center(&mut self) {
        self.deadline = None;
        if let Some(idx) = self.surfs.iter().position(|s| s.configured) {
            let surf = &self.surfs[idx];
            let center = (
                (f64::from(surf.width) - f64::from(CARD_W)) / 2.0,
                f64::from(surf.height) / 4.0,
            );
            self.settle(idx, center);
        }
    }

    fn draw_dirty(&mut self) -> io::Result<()> {
        for idx in 0..self.surfs.len() {
            if self.surfs[idx].dirty && self.surfs[idx].configured {
                self.draw(idx)?;
            }
        }
        Ok(())
    }

    fn draw(&mut self, idx: usize) -> io::Result<()> {
        let surf = &mut self.surfs[idx];
        let scale = surf.scale();
        let (mut w, mut h) = (
            (surf.width as f32 * scale).ceil() as i32,
            (surf.height as f32 * scale).ceil() as i32,
        );
        if w <= 0 || h <= 0 || w > 16384 || h > 16384 {
            return Err(io::Error::other("dimensões do cartão fora do limite"));
        }
        let s = surf.layer.wl_surface().clone();
        if let Some(v) = &surf.viewport {
            s.set_buffer_scale(1);
            v.set_destination(surf.width as i32, surf.height as i32);
        } else {
            s.set_buffer_scale(scale as i32);
        }
        // Antes do `enter` a surface é só uma sondagem transparente.
        let card = match self.anchor {
            None => {
                if surf.viewport.is_some() {
                    (w, h) = (1, 1);
                }
                None
            }
            Some(anchor) => {
                let max = (
                    surf.width as f32 - 2.0 * MARGIN,
                    surf.height as f32 - 2.0 * MARGIN,
                );
                let card = render_card(
                    &self.skin,
                    &mut self.state,
                    self.thumb.as_ref(),
                    self.hover,
                    max,
                    scale,
                )
                .ok_or_else(|| io::Error::other("falha ao desenhar o cartão"))?;
                let place = |at: f64, size: f32, limit: u32| {
                    (at as f32 + 12.0)
                        .min(limit as f32 - size - 8.0)
                        .max(8.0)
                        .round()
                };
                let origin = (
                    place(anchor.0, card.size.0, surf.width),
                    place(anchor.1, card.size.1, surf.height),
                );
                Some((card, origin))
            }
        };
        let stride = w * 4;
        // Um pool novo por quadro: só há redesenho em evento, e o buffer anterior pode estar
        // em uso pelo compositor.
        let mut pool = SlotPool::new(stride as usize * h as usize, &self.shm).map_err(io_error)?;
        let (buffer, canvas) = pool
            .create_buffer(w, h, stride, wl_shm::Format::Argb8888)
            .map_err(io_error)?;
        canvas.fill(0);
        if let Some((card, origin)) = &card {
            let per_logical = (w as f32 / surf.width as f32, h as f32 / surf.height as f32);
            let at = (
                (origin.0 * per_logical.0).round() as i32,
                (origin.1 * per_logical.1).round() as i32,
            );
            blit(&card.pix, at, canvas, w, h);
            // Só o cartão recebe o ponteiro: o resto da tela continua utilizável.
            let region = Region::new(&self.compositor).map_err(io_error)?;
            region.add(
                origin.0 as i32,
                origin.1 as i32,
                card.size.0.ceil() as i32,
                card.size.1.ceil() as i32,
            );
            s.set_input_region(Some(region.wl_region()));
        }
        s.damage_buffer(0, 0, w, h);
        buffer.attach_to(&s).map_err(io_error)?;
        s.commit();
        surf.pool = Some(pool);
        surf.buffer = Some(buffer);
        surf.dirty = false;
        if let Some((card, origin)) = card {
            self.frame = Some(Frame {
                origin,
                targets: card.targets,
            });
        }
        Ok(())
    }

    fn cancel_voice_if_active(&mut self) {
        if self.state.screen_ask_voice_active() {
            self.state.voice = ScreenAskVoiceState::Idle;
            if let Some(voice) = &self.request.voice {
                voice.cancel();
            }
        }
    }

    /// O cartão está fechando (Esc, clique direito ou `Drop` em qualquer ponto do ciclo)?
    fn closing(&self) -> bool {
        self.done || self.request.stop.load(Ordering::Acquire)
    }

    fn apply(&mut self, effect: Effect) {
        if self.closing() && !effect_allowed_when_closing(&effect) {
            return;
        }
        match effect {
            Effect::None => return,
            Effect::Redraw => {}
            Effect::VoiceStart => {
                if let Some(voice) = self.request.voice.clone() {
                    let tx = self.request.voice_tx.clone();
                    let wake = Arc::clone(&self.request.wake);
                    let sink: VoiceCardSink = Arc::new(move |ev| {
                        if tx.send(ev).is_ok() {
                            // Cheio = já há um acorde pendente; o laço vai ler a fila.
                            let _ = (&*wake).write_all(&[2]);
                        }
                    });
                    voice.start(sink);
                } else {
                    self.state.voice = ScreenAskVoiceState::Error(HANDY_UNAVAILABLE_MSG.into());
                }
            }
            Effect::VoiceStop => {
                if let Some(voice) = &self.request.voice {
                    voice.stop();
                }
            }
            Effect::Close => {
                self.cancel_voice_if_active();
                self.done = true;
            }
            Effect::Send(ask) => {
                self.cancel_voice_if_active();
                self.send(ask);
            }
            Effect::Copy(text) => match (self.request.copy)(&text) {
                Ok(()) => self.state.copied = true,
                Err(error) => tracing::warn!(%error, "não foi possível copiar a resposta"),
            },
        }
        self.mark_dirty();
    }

    fn send(&mut self, ask: ScreenAsk) {
        let png = Arc::clone(&self.request.png);
        let run = Arc::clone(&self.request.ask);
        let tx = self.request.tx.clone();
        let cancel = Arc::clone(&self.cancel);
        let wake = Arc::clone(&self.request.wake);
        let stop = Arc::clone(&self.request.stop);
        let started = thread::Builder::new()
            .name("toolbox-screen-ai".into())
            .spawn(move || {
                // Cartão fechado entre a decisão e a thread: o provedor nem é chamado.
                let closed = || cancel.load(Ordering::Acquire) || stop.load(Ordering::Acquire);
                if let Some(answer) = run_unless_closed(&closed, || run(&png, &ask, &cancel))
                    && tx.send(answer).is_ok()
                {
                    let _ = (&*wake).write_all(&[1]);
                }
            });
        if let Err(error) = started {
            tracing::warn!(%error, "thread da pergunta");
            self.state
                .finish(Err("Não foi possível enviar a pergunta".into()));
        }
    }

    fn pointer_event(&mut self, idx: usize, kind: &PointerEventKind, position: (f64, f64)) {
        if self.anchor.is_none() {
            if matches!(kind, PointerEventKind::Enter { .. }) {
                self.settle(idx, position);
            }
            return;
        }
        let over = self.frame.as_ref().and_then(|f| f.target(position));
        match kind {
            PointerEventKind::Enter { .. } | PointerEventKind::Motion { .. } => {
                if std::mem::replace(&mut self.hover, over) != over {
                    self.mark_dirty();
                }
            }
            PointerEventKind::Leave { .. } => {
                self.pressed = None;
                if self.hover.take().is_some() {
                    self.mark_dirty();
                }
            }
            PointerEventKind::Press { button, .. } if *button == BTN_LEFT => self.pressed = over,
            PointerEventKind::Press { button, .. } if *button == BTN_RIGHT => {
                // O mesmo fechamento do Esc: cancela a voz ativa antes de marcar `done`.
                let effect = self.state.input(Input::Escape);
                self.apply(effect);
            }
            PointerEventKind::Release { button, .. } if *button == BTN_LEFT => {
                if let Some(target) = self.pressed.take().filter(|t| over == Some(*t)) {
                    let effect = self.state.input(Input::Click(target));
                    self.apply(effect);
                }
            }
            PointerEventKind::Axis { vertical, .. } => {
                let steps = if vertical.discrete != 0 {
                    vertical.discrete as isize * 3
                } else {
                    (vertical.absolute / 5.0).round() as isize
                };
                if steps != 0 {
                    let effect = self.state.input(Input::Scroll(steps));
                    self.apply(effect);
                }
            }
            _ => {}
        }
    }

    fn key(&mut self, event: &KeyEvent) {
        let ctrl = self.modifiers.ctrl;
        let input = match event.keysym {
            Keysym::Escape => Input::Escape,
            Keysym::Return | Keysym::KP_Enter => Input::Enter,
            Keysym::BackSpace if ctrl => Input::ClearField,
            Keysym::BackSpace => Input::Backspace,
            Keysym::Up => Input::Scroll(-1),
            Keysym::Down => Input::Scroll(1),
            Keysym::Page_Up => Input::Scroll(-10),
            Keysym::Page_Down => Input::Scroll(10),
            Keysym::c | Keysym::C if ctrl => Input::Click(Target::Copy),
            _ if ctrl || self.modifiers.alt || self.modifiers.logo => return,
            _ => match event.utf8.as_deref() {
                Some(text) => Input::Text(text),
                None => return,
            },
        };
        let effect = self.state.input(input);
        self.apply(effect);
    }
}

fn io_error(error: impl std::fmt::Display) -> io::Error {
    io::Error::other(error.to_string())
}

impl CompositorHandler for App {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        n: i32,
    ) {
        let fractional = self.fm.is_some();
        if let Some(idx) = self.find(surface) {
            let surf = &mut self.surfs[idx];
            if !fractional || surf.viewport.is_none() {
                surf.scale120 = n.max(1) as u32 * 120;
                surf.dirty = true;
            }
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
    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {}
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
        if self.surfs.len() == 1 {
            self.done = true;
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
        if w == 0 || h == 0 {
            self.done = true;
            return;
        }
        let surf = &mut self.surfs[idx];
        (surf.width, surf.height) = (w, h);
        surf.configured = true;
        surf.dirty = true;
        if self.anchor.is_none() {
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
        _: &wl_surface::WlSurface,
        _: u32,
        _: &[u32],
        _: &[Keysym],
    ) {
        tracing::debug!("cartão de pergunta recebeu o foco do teclado");
    }
    // O cartão continua aberto ao ir para outra janela: dá para ler a resposta ao lado.
    fn leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: &wl_surface::WlSurface,
        _: u32,
    ) {
    }
    fn press_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        self.key(&event);
    }
    fn release_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        _: KeyEvent,
    ) {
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
        capability: Capability,
    ) {
        if capability == Capability::Pointer && self.pointer.is_none() {
            self.pointer = self.seat_state.get_pointer(qh, &seat).ok();
        }
        if capability == Capability::Keyboard && self.keyboard.is_none() {
            self.keyboard = self.seat_state.get_keyboard(qh, &seat, None).ok();
        }
    }
    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Pointer
            && let Some(pointer) = self.pointer.take()
        {
            pointer.release();
        }
        if capability == Capability::Keyboard
            && let Some(keyboard) = self.keyboard.take()
        {
            keyboard.release();
        }
    }
    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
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
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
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

wayland_client::delegate_noop!(App: ignore fmanager::WpFractionalScaleManagerV1);
wayland_client::delegate_noop!(App: ignore wp_viewporter::WpViewporter);
wayland_client::delegate_noop!(App: ignore wp_viewport::WpViewport);

delegate_compositor!(App);
delegate_output!(App);
delegate_shm!(App);
delegate_seat!(App);
delegate_keyboard!(App);
delegate_pointer!(App);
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

    fn text(card: &mut CardState, value: &str) -> Effect {
        card.input(Input::Text(value))
    }

    #[test]
    fn digits_and_clicks_choose_only_with_an_empty_field() {
        let expected = [
            ScreenAsk::Explain,
            ScreenAsk::Translate,
            ScreenAsk::SolveError,
            ScreenAsk::Table,
        ];
        for (i, ask) in expected.iter().enumerate() {
            let mut card = CardState::new(None);
            assert_eq!(
                text(&mut card, &(i + 1).to_string()),
                Effect::Send(ask.clone())
            );
            assert!(card.phase == Phase::Waiting);
            let mut card = CardState::new(None);
            assert_eq!(
                card.input(Input::Click(Target::Choice(i))),
                Effect::Send(ask.clone())
            );
        }
        let mut card = CardState::new(None);
        text(&mut card, "a");
        assert_eq!(text(&mut card, "1"), Effect::Redraw);
        assert_eq!(card.query, "a1");
    }

    #[test]
    fn free_question_is_sent_by_enter_or_button_and_never_empty() {
        let mut card = CardState::new(None);
        assert_eq!(card.input(Input::Enter), Effect::None);
        text(&mut card, " ");
        assert_eq!(card.input(Input::Enter), Effect::None);
        text(&mut card, "por quê?");
        card.input(Input::Backspace);
        assert_eq!(card.query, " por quê");
        // Controle e quebra de linha não entram no campo.
        text(&mut card, "\u{1b}\r\n\t");
        assert_eq!(card.query, " por quê");
        assert_eq!(
            card.input(Input::Click(Target::Send)),
            Effect::Send(ScreenAsk::Question("por quê".into()))
        );
        let mut card = CardState::new(None);
        text(&mut card, "abc");
        card.input(Input::ClearField);
        assert_eq!(card.query, "");
        text(&mut card, &"é".repeat(MAX_QUESTION_BYTES));
        assert!(card.query.len() <= MAX_QUESTION_BYTES);
    }

    #[test]
    fn waiting_ignores_new_choices_and_escape_cancels() {
        let mut card = CardState::new(None);
        text(&mut card, "1");
        assert_eq!(text(&mut card, "2"), Effect::None);
        assert_eq!(card.input(Input::Click(Target::Choice(1))), Effect::None);
        assert_eq!(card.input(Input::Enter), Effect::None);
        assert_eq!(card.input(Input::Escape), Effect::Close);
    }

    #[test]
    fn answer_can_be_scrolled_copied_and_closed() {
        let mut card = CardState::new(None);
        assert!(!card.finish(Ok("cedo demais".into())));
        text(&mut card, "4");
        assert!(card.finish(Ok("| a |\n|---|".into())));
        assert!(!card.finish(Err("tarde".into())));
        assert_eq!(card.input(Input::Scroll(3)), Effect::Redraw);
        assert_eq!(card.scroll, 3);
        card.input(Input::Scroll(-10));
        assert_eq!(card.scroll, 0);
        assert_eq!(
            card.input(Input::Click(Target::Copy)),
            Effect::Copy("| a |\n|---|".into())
        );
        assert_eq!(card.input(Input::Click(Target::Close)), Effect::Close);
        assert_eq!(card.input(Input::Escape), Effect::Close);
    }

    #[test]
    fn error_is_shown_and_nothing_is_copied() {
        let mut card = CardState::new(None);
        text(&mut card, "1");
        assert!(card.finish(Err("sem rede".into())));
        assert!(card.phase == Phase::Error("sem rede".into()));
        assert_eq!(card.input(Input::Click(Target::Copy)), Effect::None);
        assert_eq!(card.input(Input::Escape), Effect::Close);
    }

    #[test]
    fn without_consent_nothing_is_ever_sent() {
        let mut card = CardState::new(Some("falta consentimento".into()));
        for effect in [
            text(&mut card, "1"),
            text(&mut card, "pergunta"),
            card.input(Input::Enter),
            card.input(Input::Click(Target::Choice(0))),
            card.input(Input::Click(Target::Send)),
        ] {
            assert_eq!(effect, Effect::None);
        }
        assert!(card.phase == Phase::Choosing);
        assert_eq!(card.input(Input::Escape), Effect::Close);
    }

    fn check(state: &mut CardState, max: (f32, f32), scale: f32) -> Vec<Target> {
        let skin = Skin::toolbox();
        let thumb = Pixmap::new(900, 300).expect("miniatura");
        let card = render_card(&skin, state, Some(&thumb), None, max, scale).expect("cartão");
        let (w, h) = card.size;
        assert!(w <= max.0 && h <= max.1, "{w}x{h} não cabe em {max:?}");
        assert_eq!(card.pix.width(), (w * scale).ceil() as u32);
        assert_eq!(card.pix.height(), (h * scale).ceil() as u32);
        for (i, ((x, y, tw, th), target)) in card.targets.iter().enumerate() {
            assert!(
                *x >= 0.0 && *y >= 0.0 && x + tw <= w && y + th <= h,
                "{target:?} fora do cartão {w}x{h}"
            );
            for ((ox, oy, ow, oh), other) in &card.targets[i + 1..] {
                let apart = x + tw <= *ox || ox + ow <= *x || y + th <= *oy || oy + oh <= *y;
                assert!(apart, "{target:?} sobre {other:?}");
            }
        }
        card.targets.iter().map(|(_, t)| *t).collect()
    }

    /// Telas lógicas: 1080p, 720p, 1080p a 200% e a 300%.
    const SCREENS: [((f32, f32), f32); 4] = [
        ((1872.0, 1032.0), 1.0),
        ((1232.0, 672.0), 1.5),
        ((912.0, 492.0), 2.0),
        ((592.0, 312.0), 3.0),
    ];

    #[test]
    fn card_fits_every_screen_with_its_buttons() {
        let long = "uma resposta comprida de várias palavras\n".repeat(200);
        for (max, scale) in SCREENS {
            let mut card = CardState::new(None);
            let targets = check(&mut card, max, scale);
            for i in 0..4 {
                assert!(targets.contains(&Target::Choice(i)), "{max:?}");
            }
            assert!(targets.contains(&Target::Send) && targets.contains(&Target::Close));

            card.input(Input::Text("1"));
            assert_eq!(check(&mut card, max, scale), [Target::Close]);

            card.finish(Ok(long.clone()));
            assert_eq!(check(&mut card, max, scale), [Target::Copy, Target::Close]);

            let mut failed = CardState::new(None);
            failed.input(Input::Text("1"));
            failed.finish(Err(long.clone()));
            assert_eq!(check(&mut failed, max, scale), [Target::Close]);

            let mut blocked = CardState::new(Some("sem consentimento ".repeat(12)));
            assert_eq!(check(&mut blocked, max, scale), [Target::Close]);
        }
    }

    #[test]
    fn long_answer_scrolls_and_stops_at_the_last_line() {
        let mut card = CardState::new(None);
        card.input(Input::Text("1"));
        card.finish(Ok("linha\n".repeat(200)));
        let first = {
            check(&mut card, (912.0, 492.0), 1.0);
            render_card(&Skin::toolbox(), &mut card, None, None, (912.0, 492.0), 1.0)
                .expect("cartão")
        };
        card.input(Input::Scroll(100_000));
        let last = render_card(&Skin::toolbox(), &mut card, None, None, (912.0, 492.0), 1.0)
            .expect("cartão");
        assert!(card.scroll > 0 && card.scroll < 200, "{}", card.scroll);
        assert!(
            first.pix.data() != last.pix.data(),
            "a rolagem muda o desenho"
        );
    }

    #[test]
    fn card_is_blocked_only_by_a_revoked_consent() {
        assert_eq!(consent_block(None), None);
        assert_eq!(consent_block(Some(true)), None);
        let why = consent_block(Some(false)).expect("revogado");
        assert!(why.contains("revogado"), "{why}");
    }

    #[test]
    fn screen_ask_voice_transcript_fills_query_and_sends_immediately() {
        let mut card = CardState::new_with_voice(None, true);
        assert_eq!(card.input(Input::Click(Target::Mic)), Effect::VoiceStart);
        assert!(card.screen_ask_voice_active());

        assert_eq!(
            card.screen_ask_voice_event(VoiceCardEvent::Started(Ok(()))),
            Effect::Redraw
        );
        assert_eq!(card.voice, ScreenAskVoiceState::Recording);
        assert_eq!(
            card.screen_ask_voice_status(false).as_deref(),
            Some(VOICE_CARD_RECORDING_MSG)
        );

        // Segundo clique para a gravação.
        assert_eq!(card.input(Input::Click(Target::Mic)), Effect::VoiceStop);
        assert_eq!(card.voice, ScreenAskVoiceState::Transcribing);

        // Texto ditado aparece na caixa e é enviado na hora.
        assert_eq!(
            card.screen_ask_voice_event(VoiceCardEvent::Transcript("  que erro é esse?\n".into())),
            Effect::Send(ScreenAsk::Question("que erro é esse?".into()))
        );
        assert_eq!(card.query, "que erro é esse?");
        assert_eq!(card.phase, Phase::Waiting);
        assert!(!card.screen_ask_voice_active());
    }

    #[test]
    fn screen_ask_voice_empty_transcript_does_not_send_and_handy_auto_stop_sends() {
        // Texto vazio ou só espaços/controle não é enviado.
        let mut card = CardState::new_with_voice(None, true);
        card.input(Input::Click(Target::Mic));
        card.screen_ask_voice_event(VoiceCardEvent::Started(Ok(())));
        assert_eq!(
            card.screen_ask_voice_event(VoiceCardEvent::Transcript("   \n\t ".into())),
            Effect::Redraw
        );
        assert_eq!(card.phase, Phase::Choosing);
        assert_eq!(card.query, "");
        assert_eq!(card.voice, ScreenAskVoiceState::Idle);

        // Fim pelo próprio Handy (sem segundo clique): também envia na hora.
        card.input(Input::Click(Target::Mic));
        card.screen_ask_voice_event(VoiceCardEvent::Started(Ok(())));
        assert_eq!(
            card.screen_ask_voice_event(VoiceCardEvent::Transcript("resuma a tabela".into())),
            Effect::Send(ScreenAsk::Question("resuma a tabela".into()))
        );
        assert_eq!(card.query, "resuma a tabela");
        assert_eq!(card.phase, Phase::Waiting);
    }

    #[test]
    fn screen_ask_voice_closed_card_never_calls_the_provider() {
        let calls = std::cell::Cell::new(0);
        let call = || {
            calls.set(calls.get() + 1);
            "resposta"
        };
        assert_eq!(run_unless_closed(&|| true, call), None);
        assert_eq!(calls.get(), 0, "cartão fechado: nada de chamada");
        assert_eq!(run_unless_closed(&|| false, call), Some("resposta"));
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn screen_ask_voice_closing_never_consumes_a_queued_transcript() {
        let mut card = CardState::new_with_voice(None, true);
        card.input(Input::Click(Target::Mic));
        card.screen_ask_voice_event(VoiceCardEvent::Started(Ok(())));
        let queued = vec![VoiceCardEvent::Transcript("pergunta já na fila".into())];
        // Drop/clique direito no mesmo ciclo: a fila de voz é descartada, nada é enviado.
        assert!(drain_voice_events(true, &mut card, queued.clone()).is_empty());
        assert_eq!(card.phase, Phase::Choosing, "não pode entrar em Waiting");
        assert_eq!(card.voice, ScreenAskVoiceState::Recording);
        // Aberto: a mesma fila envia.
        let effects = drain_voice_events(false, &mut card, queued);
        assert_eq!(
            effects,
            [Effect::Send(ScreenAsk::Question(
                "pergunta já na fila".into()
            ))]
        );
        // Depois de fechado, nem o Enviar nem o microfone fazem efeito.
        assert!(!effect_allowed_when_closing(&Effect::Send(
            ScreenAsk::Question("x".into())
        )));
        assert!(!effect_allowed_when_closing(&Effect::VoiceStart));
        assert!(effect_allowed_when_closing(&Effect::Close));
    }

    #[test]
    fn screen_ask_voice_stop_without_speech_resyncs_by_single_deadline() {
        let mut card = CardState::new_with_voice(None, true);
        let t0 = Instant::now();
        card.input(Input::Click(Target::Mic));
        card.screen_ask_voice_event(VoiceCardEvent::Started(Ok(())));
        assert_eq!(card.voice_deadline(), None, "gravando não tem prazo");
        card.input(Input::Click(Target::Mic));
        assert_eq!(card.voice, ScreenAskVoiceState::Transcribing);
        let deadline = card.voice_deadline().expect("prazo único");
        assert!(deadline >= t0 + VOICE_CARD_TRANSCRIBE_DEADLINE);
        assert!(
            !card.screen_ask_voice_expire(t0),
            "antes do prazo nada muda"
        );
        assert!(card.screen_ask_voice_expire(deadline));
        assert_eq!(
            card.voice,
            ScreenAskVoiceState::Error(VOICE_CARD_NO_SPEECH_MSG.into())
        );
        assert_eq!(card.voice_deadline(), None, "o prazo é único");
        // O microfone volta a gravar.
        assert_eq!(card.input(Input::Click(Target::Mic)), Effect::VoiceStart);
        // Transcrição que chega a tempo cancela o prazo.
        card.screen_ask_voice_event(VoiceCardEvent::Started(Ok(())));
        card.input(Input::Click(Target::Mic));
        card.screen_ask_voice_event(VoiceCardEvent::Transcript("oi".into()));
        assert_eq!(card.voice_deadline(), None);
    }

    #[test]
    fn screen_ask_voice_dictated_question_stays_visible_while_waiting() {
        let mut card = CardState::new_with_voice(None, true);
        card.input(Input::Click(Target::Mic));
        card.screen_ask_voice_event(VoiceCardEvent::Started(Ok(())));
        let sent = card.screen_ask_voice_event(VoiceCardEvent::Transcript(
            "que erro é esse na tela?".into(),
        ));
        assert!(matches!(sent, Effect::Send(_)));
        assert_eq!(card.phase, Phase::Waiting);
        let shown = card.waiting_text();
        assert!(shown.contains("que erro é esse na tela?"), "{shown}");
        assert!(shown.contains("Perguntando"), "{shown}");
        // Escolha pronta (sem texto digitado): só o aviso de espera.
        let mut choice = CardState::new_with_voice(None, true);
        choice.input(Input::Click(Target::Choice(0)));
        assert_eq!(choice.waiting_text(), "Perguntando…");
        // Rascunho digitado + opção pronta: o rascunho NÃO é a pergunta enviada.
        let mut draft = CardState::new_with_voice(None, true);
        draft.input(Input::Text("rascunho a meio"));
        assert!(matches!(
            draft.input(Input::Click(Target::Choice(1))),
            Effect::Send(ScreenAsk::Translate)
        ));
        assert_eq!(draft.waiting_text(), "Perguntando…");
        // Pergunta longa ditada cabe em todas as telas, sem sobrepor o rodapé.
        for (max, scale) in SCREENS {
            let mut long = CardState::new_with_voice(None, true);
            long.phase = Phase::Waiting;
            long.waiting_question =
                Some("explique em detalhes o que aparece nesta tela ".repeat(20));
            let targets = check(&mut long, max, scale);
            assert!(targets.contains(&Target::Close), "sem Cancelar em {max:?}");
        }
    }

    #[test]
    fn screen_ask_voice_close_cancels_error_shows_and_mic_fits_every_screen() {
        let mut card = CardState::new_with_voice(None, true);
        card.input(Input::Click(Target::Mic));
        assert_eq!(
            card.screen_ask_voice_event(VoiceCardEvent::Started(Err(HANDY_UNAVAILABLE_MSG.into()))),
            Effect::Redraw
        );
        assert_eq!(
            card.screen_ask_voice_status(false).as_deref(),
            Some(HANDY_UNAVAILABLE_MSG)
        );
        assert!(!card.screen_ask_voice_active());

        // Fechar durante gravação: estado continua marcando voz ativa para o runtime cancelar o Handy.
        card.input(Input::Click(Target::Mic));
        card.screen_ask_voice_event(VoiceCardEvent::Started(Ok(())));
        assert!(card.screen_ask_voice_active());
        assert_eq!(card.input(Input::Escape), Effect::Close);
        assert!(card.screen_ask_voice_active());

        // Sem consentimento: microfone não inicia gravação.
        let mut blocked = CardState::new_with_voice(Some("revogado".into()), true);
        assert_eq!(blocked.input(Input::Click(Target::Mic)), Effect::None);

        // O botão de microfone cabe sem sobrepor nada em todas as 4 telas (inclusive 300%).
        for (max, scale) in SCREENS {
            let mut card = CardState::new_with_voice(None, true);
            let targets = check(&mut card, max, scale);
            assert!(targets.contains(&Target::Mic), "sem microfone em {max:?}");
            assert!(targets.contains(&Target::Send) && targets.contains(&Target::Close));
        }
    }

    /// Entrada falsa do KWin virtual (`org_kde_kwin_fake_input`): só existe no compositor isolado.
    struct FakeInputState;
    impl
        wayland_client::Dispatch<
            wayland_client::protocol::wl_registry::WlRegistry,
            wayland_client::globals::GlobalListContents,
        > for FakeInputState
    {
        fn event(
            _: &mut Self,
            _: &wayland_client::protocol::wl_registry::WlRegistry,
            _: wayland_client::protocol::wl_registry::Event,
            _: &wayland_client::globals::GlobalListContents,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    wayland_client::delegate_noop!(FakeInputState: ignore wayland_protocols_plasma::fake_input::client::org_kde_kwin_fake_input::OrgKdeKwinFakeInput);

    /// Ao vivo, só em KWin isolado e com a porta de voz falsa (nunca o Handy real): clica de
    /// verdade no microfone, confere o envio único, o texto vazio sem envio, a reabertura do
    /// microfone e o cancelamento por Esc e por `Drop` durante a gravação.
    ///
    /// ```text
    /// cargo test -p toolbox-linux --lib screen_ask_voice_live -- --ignored --nocapture
    /// ```
    /// dentro de `dbus-run-session -- sh -c 'kwin_wayland --virtual --socket tbx-voz ... &'` com
    /// `WAYLAND_DISPLAY=tbx-voz TOOLBOX_ISOLATED=1 KWIN_WAYLAND_NO_PERMISSION_CHECKS=1`.
    #[test]
    #[ignore = "ao vivo isolado: rodar dentro de kwin_wayland --virtual"]
    fn screen_ask_voice_live_isolated_kwin() {
        use std::sync::Mutex;
        use std::sync::atomic::AtomicUsize;
        use wayland_client::globals::registry_queue_init;
        use wayland_protocols_plasma::fake_input::client::org_kde_kwin_fake_input::OrgKdeKwinFakeInput;

        const BTN_LEFT: u32 = 0x110;
        const KEY_ESC: u32 = 1;
        assert!(
            std::env::var_os("TOOLBOX_ISOLATED").is_some(),
            "rode só em KWin isolado (injeta cliques e teclas)"
        );

        /// Porta de voz falsa: guarda o `sink` e conta o que o cartão pediu.
        #[derive(Default)]
        struct FakeVoice {
            starts: AtomicUsize,
            stops: AtomicUsize,
            cancels: AtomicUsize,
            sink: Mutex<Option<VoiceCardSink>>,
        }
        impl FakeVoice {
            fn emit(&self, ev: VoiceCardEvent) {
                let sink = self.sink.lock().unwrap().clone();
                sink.expect("microfone nunca iniciado")(ev);
            }
        }
        impl VoiceCardPort for FakeVoice {
            fn start(&self, sink: VoiceCardSink) {
                self.starts.fetch_add(1, Ordering::SeqCst);
                *self.sink.lock().unwrap() = Some(sink);
            }
            fn stop(&self) {
                self.stops.fetch_add(1, Ordering::SeqCst);
            }
            fn cancel(&self) {
                self.cancels.fetch_add(1, Ordering::SeqCst);
            }
        }

        // PNG 400x200: no cartão vira 320x160, o que fixa a posição do microfone.
        let png = || {
            let mut out = Vec::new();
            let mut enc = png::Encoder::new(&mut out, 400, 200);
            enc.set_color(png::ColorType::Rgb);
            let mut w = enc.write_header().expect("cabeçalho png");
            w.write_image_data(&vec![200; 400 * 200 * 3])
                .expect("pixels png");
            drop(w);
            out
        };

        let connection = Connection::connect_to_env().expect("Wayland virtual");
        let (globals, mut queue) =
            registry_queue_init::<FakeInputState>(&connection).expect("globais");
        let input: OrgKdeKwinFakeInput = globals
            .bind(&queue.handle(), 4..=4, ())
            .expect("fake_input");
        input.authenticate("ToolBox".into(), "Autoteste no KWin virtual".into());
        let pause = || thread::sleep(Duration::from_millis(400));
        let point = |x: f64, y: f64| {
            input.pointer_motion_absolute(x, y);
            connection.roundtrip().expect("ponteiro");
        };
        let click = |x: f64, y: f64| {
            point(x, y);
            pause();
            input.button(BTN_LEFT, 1);
            input.button(BTN_LEFT, 0);
            connection.roundtrip().expect("clique");
            pause();
        };
        // O cartão abre junto do cursor: com o ponteiro em (200,100) o canto fica em (212,112);
        // o microfone fica na coluna direita da caixa da pergunta (abaixo da miniatura e dos 4
        // botões de escolha).
        let (mic_x, mic_y) = (212.0 + 490.0, 112.0 + 334.0);

        let asks = Arc::new(AtomicUsize::new(0));
        let open = |voice: &Arc<FakeVoice>| {
            point(200.0, 100.0);
            let counter = Arc::clone(&asks);
            let ask: Ask = Arc::new(move |_, _, _| {
                counter.fetch_add(1, Ordering::SeqCst);
                Ok("ok".into())
            });
            let copy: CopyText = Arc::new(|_| Ok(()));
            let handle = screen_ask_voice_open(
                png(),
                &Theme::toolbox(),
                None,
                ask,
                copy,
                Some(Arc::clone(voice) as Arc<dyn VoiceCardPort>),
                None,
            )
            .expect("abrir cartão no KWin isolado");
            pause();
            handle
        };
        let wait = |what: &str, cond: &dyn Fn() -> bool| {
            let until = Instant::now() + Duration::from_secs(3);
            while !cond() {
                assert!(Instant::now() < until, "{what}");
                thread::sleep(Duration::from_millis(10));
            }
        };

        // 1. Clique no microfone -> Handy; segundo clique encerra; texto vazio não envia e o
        //    microfone reabre; depois a fala válida envia UMA vez.
        let voice = Arc::new(FakeVoice::default());
        let card = open(&voice);
        click(mic_x, mic_y);
        wait("clique no microfone não iniciou o Handy", &|| {
            voice.starts.load(Ordering::SeqCst) == 1
        });
        voice.emit(VoiceCardEvent::Started(Ok(())));
        pause();
        click(mic_x, mic_y);
        wait("segundo clique não parou o Handy", &|| {
            voice.stops.load(Ordering::SeqCst) == 1
        });
        voice.emit(VoiceCardEvent::Transcript("  \n ".into()));
        pause();
        assert_eq!(asks.load(Ordering::SeqCst), 0, "texto vazio não envia");
        assert!(card.is_open());
        click(mic_x, mic_y);
        wait("o microfone não reabriu depois do texto vazio", &|| {
            voice.starts.load(Ordering::SeqCst) == 2
        });
        voice.emit(VoiceCardEvent::Started(Ok(())));
        pause();
        voice.emit(VoiceCardEvent::Transcript("que erro é esse?".into()));
        wait("a pergunta falada não foi enviada", &|| {
            asks.load(Ordering::SeqCst) == 1
        });
        pause();
        assert_eq!(asks.load(Ordering::SeqCst), 1, "um único envio");
        drop(card);
        assert_eq!(
            voice.cancels.load(Ordering::SeqCst),
            0,
            "sem gravação ativa"
        );

        // 2. Esc durante a gravação cancela no Handy e nada é enviado.
        let voice = Arc::new(FakeVoice::default());
        let card = open(&voice);
        click(mic_x, mic_y);
        wait("clique no microfone não iniciou o Handy", &|| {
            voice.starts.load(Ordering::SeqCst) == 1
        });
        voice.emit(VoiceCardEvent::Started(Ok(())));
        pause();
        input.keyboard_key(KEY_ESC, 1);
        input.keyboard_key(KEY_ESC, 0);
        connection.roundtrip().expect("Esc");
        wait("Esc não fechou o cartão", &|| !card.is_open());
        assert_eq!(
            voice.cancels.load(Ordering::SeqCst),
            1,
            "Esc cancela o Handy"
        );
        drop(card);

        // 3. Drop durante a gravação: cancela o Handy exatamente uma vez e nada é enviado. (A
        //    transcrição já enfileirada no mesmo ciclo é coberta de forma determinística pelos
        //    testes de `drain_voice_events` e `effect_allowed_when_closing`; emitir e largar
        //    daqui seria uma corrida contra o laço.)
        let voice = Arc::new(FakeVoice::default());
        let card = open(&voice);
        click(mic_x, mic_y);
        wait("clique no microfone não iniciou o Handy", &|| {
            voice.starts.load(Ordering::SeqCst) == 1
        });
        voice.emit(VoiceCardEvent::Started(Ok(())));
        pause();
        drop(card);
        // `Drop` espera a thread do cartão terminar: aqui o ciclo de fechamento já acabou.
        assert_eq!(asks.load(Ordering::SeqCst), 1, "fechar não dispara a fila");
        assert_eq!(
            voice.cancels.load(Ordering::SeqCst),
            1,
            "Drop com gravação ativa cancela o Handy exatamente uma vez"
        );
        drop(queue.roundtrip(&mut FakeInputState));
    }
}
