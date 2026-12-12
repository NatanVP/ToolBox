//! Peças comuns das janelas do serviço: cores legíveis a partir do tema, botões, keycaps,
//! campos e linhas. Só desenho com tiny-skia; sem Wayland.

use std::sync::Arc;

use tiny_skia::{Color, FillRule, LineCap, Paint, PathBuilder, Pixmap, Stroke, Transform};
use toolbox_core::theme::{Rgba, WindowTokens};
use toolbox_radial::Skin;

/// Mensagem padrão quando o Handy não está disponível ou falha ao iniciar.
pub const HANDY_UNAVAILABLE_MSG: &str = "Não foi possível iniciar o Handy";
/// Dica do botão de microfone nos cartões (prévia do Editar por voz).
pub const VOICE_CARD_MIC_HINT: &str = "Ditar um ajuste";
/// Texto mostrado enquanto um cartão grava voz pelo Handy.
pub const VOICE_CARD_RECORDING_MSG: &str = "Gravando… clique de novo para terminar";
/// Mensagem quando o Handy encerra sem transcrição (texto vazio nunca chega ao hook).
pub const VOICE_CARD_NO_SPEECH_MSG: &str = "Nenhuma fala detectada";
/// Prazo único, contado do segundo clique, para a transcrição chegar. Vencido, o cartão cancela
/// o processamento no Handy, descarta um hook tardio e volta a poder gravar.
pub const VOICE_CARD_TRANSCRIBE_DEADLINE: std::time::Duration = std::time::Duration::from_secs(30);

/// Evento assíncrono de ditado entregue a um cartão do ToolBox.
/// O `Debug` nunca expõe o texto ditado.
#[derive(Clone, PartialEq, Eq)]
pub enum VoiceCardEvent {
    /// Resultado do início da gravação pelo Handy (`Ok(())` = gravando; `Err(msg)` = falha).
    Started(Result<(), String>),
    /// Transcrição recebida pelo hook do Handy (pode ser vazia).
    Transcript(String),
    /// A gravação foi encerrada ou cancelada externamente.
    Cancelled,
}

impl std::fmt::Debug for VoiceCardEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Started(Ok(())) => f.write_str("VoiceCardEvent::Started(Ok)"),
            Self::Started(Err(_)) => f.write_str("VoiceCardEvent::Started(Err)"),
            Self::Transcript(t) => write!(f, "VoiceCardEvent::Transcript({} bytes)", t.len()),
            Self::Cancelled => f.write_str("VoiceCardEvent::Cancelled"),
        }
    }
}

/// Callback chamado pelo daemon/hook para entregar eventos de voz ao cartão.
pub type VoiceCardSink = Arc<dyn Fn(VoiceCardEvent) + Send + Sync>;

/// Porta de voz injetada num cartão (`clip_window` ou `screen_ask`) para gravar pelo Handy
/// sem colar no app em foco.
pub trait VoiceCardPort: Send + Sync {
    /// Inicia a gravação pelo Handy destinada a este cartão; os eventos chegam por `sink`.
    fn start(&self, sink: VoiceCardSink);
    /// Encerra a gravação em curso (segundo clique no microfone).
    fn stop(&self);
    /// Cancela a gravação em curso (fechar o cartão durante a gravação).
    fn cancel(&self);
}

/// Converte o ponto lógico da surface para as coordenadas em que os widgets foram desenhados.
pub(crate) struct PanelPlacement {
    pub origin: (i32, i32),
    scale: f32,
    buffer_per_logical: (f32, f32),
}

impl PanelPlacement {
    pub fn new((x, y): (f32, f32), scale: f32, buffer_per_logical: (f32, f32)) -> Self {
        Self {
            origin: ((x * scale).round() as i32, (y * scale).round() as i32),
            scale,
            buffer_per_logical,
        }
    }

    pub fn local(&self, (x, y): (f64, f64)) -> (f32, f32) {
        (
            (x as f32 * self.buffer_per_logical.0 - self.origin.0 as f32) / self.scale,
            (y as f32 * self.buffer_per_logical.1 - self.origin.1 as f32) / self.scale,
        )
    }
}

/// Contraste mínimo de qualquer texto (WCAG AA).
const MIN_CONTRAST: f32 = 4.5;
pub(crate) const BUTTON_H: f32 = 32.0;
const BUTTON_RADIUS: f32 = 8.0;
const BUTTON_PAD: f32 = 8.0;
const KEY_GAP: f32 = 6.0;
const KEY_PAD: f32 = 5.0;
const LABEL_SIZE: f32 = 13.0;
const KEY_SIZE: f32 = 11.0;

// ------------------------------------------------------------------------------ cores

/// `top` com opacidade `alpha` sobre `base`; o resultado é opaco.
pub(crate) fn over(top: Rgba, base: Rgba, alpha: f32) -> Rgba {
    let a = (alpha * f32::from(top.a) / 255.0).clamp(0.0, 1.0);
    let mix = |t: u8, b: u8| (f32::from(t) * a + f32::from(b) * (1.0 - a)).round() as u8;
    Rgba::new(
        mix(top.r, base.r),
        mix(top.g, base.g),
        mix(top.b, base.b),
        255,
    )
}

fn luminance(c: Rgba) -> f32 {
    let linear = |v: u8| {
        let v = f32::from(v) / 255.0;
        if v <= 0.040_45 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(c.r) + 0.7152 * linear(c.g) + 0.0722 * linear(c.b)
}

/// Razão de contraste entre um texto e o fundo opaco dele.
pub(crate) fn contrast(fg: Rgba, bg: Rgba) -> f32 {
    let (a, b) = (luminance(over(fg, bg, 1.0)), luminance(bg));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// A cor do tema, se já se lê sobre `bg`; senão, puxada para o preto ou o branco (o que mais
/// contrastar) só até passar do mínimo. Um dos dois sempre passa de 4,5:1.
pub(crate) fn legible(fg: Rgba, bg: Rgba) -> Rgba {
    let start = over(fg, bg, 1.0);
    if contrast(start, bg) >= MIN_CONTRAST {
        return start;
    }
    let black = Rgba::new(0, 0, 0, 255);
    let white = Rgba::new(255, 255, 255, 255);
    let end = if contrast(black, bg) > contrast(white, bg) {
        black
    } else {
        white
    };
    (1..20)
        .map(|k| over(end, start, k as f32 / 20.0))
        .find(|&c| contrast(c, bg) >= MIN_CONTRAST)
        .unwrap_or(end)
}

/// As cores das janelas, sempre derivadas dos tokens `[window]` do tema.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Palette {
    pub bg: Rgba,
    pub field: Rgba,
    /// Linhas divisórias.
    pub line: Rgba,
    pub text: Rgba,
    pub dim: Rgba,
    pub text_on_field: Rgba,
    pub dim_on_field: Rgba,
    pub text_selected: Rgba,
    pub dim_selected: Rgba,
}

/// Opacidade do destaque na linha selecionada.
pub(crate) const SELECTED_ALPHA: f32 = 0.16;

impl Palette {
    pub fn new(t: &WindowTokens) -> Self {
        let bg = Rgba::new(t.background.r, t.background.g, t.background.b, 255);
        let field = over(t.field, bg, 1.0);
        let selected = over(t.highlight, bg, SELECTED_ALPHA);
        Self {
            bg,
            field,
            line: over(t.text, bg, 0.12),
            text: legible(t.text, bg),
            dim: legible(t.dim, bg),
            text_on_field: legible(t.text, field),
            dim_on_field: legible(t.dim, field),
            text_selected: legible(t.text, selected),
            dim_selected: legible(t.dim, selected),
        }
    }
}

// ------------------------------------------------------------------------------ botões

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ButtonKind {
    /// Preenchido na cor de destaque: um por cartão.
    Primary,
    /// Com borda.
    Secondary,
    /// Sem borda nem fundo.
    Ghost,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ButtonState {
    Idle,
    Hover,
    Pressed,
    Disabled,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ButtonStyle {
    pub fill: Option<Rgba>,
    pub border: Option<Rgba>,
    pub text: Rgba,
    pub key_text: Rgba,
    /// Do botão inteiro: desligado fica a 40%.
    pub opacity: f32,
}

pub(crate) fn button_style(t: &WindowTokens, kind: ButtonKind, state: ButtonState) -> ButtonStyle {
    let p = Palette::new(t);
    let base = match kind {
        ButtonKind::Primary => Some(over(t.highlight, p.bg, 1.0)),
        ButtonKind::Secondary => Some(p.field),
        ButtonKind::Ghost => None,
    };
    let overlay = match state {
        ButtonState::Hover => 0.08,
        ButtonState::Pressed => 0.14,
        ButtonState::Idle | ButtonState::Disabled => 0.0,
    };
    let fill = if overlay > 0.0 {
        Some(over(t.text, base.unwrap_or(p.bg), overlay))
    } else {
        base
    };
    let back = fill.unwrap_or(p.bg);
    let wanted = match kind {
        ButtonKind::Primary => t.background,
        ButtonKind::Secondary => t.text,
        ButtonKind::Ghost => t.dim,
    };
    let text = legible(wanted, back);
    ButtonStyle {
        fill,
        border: (kind == ButtonKind::Secondary).then(|| over(t.text, p.bg, 0.12)),
        text,
        key_text: text,
        opacity: if state == ButtonState::Disabled {
            0.4
        } else {
            1.0
        },
    }
}

fn key_width(skin: &Skin, key: &str) -> f32 {
    (skin.window_text_width(key, KEY_SIZE) + 2.0 * KEY_PAD).max(18.0)
}

/// Largura de um botão pelo conteúdo (px lógicos).
pub(crate) fn button_width(skin: &Skin, label: &str, key: Option<&str>) -> f32 {
    let key = key.map_or(0.0, |key| KEY_GAP + key_width(skin, key));
    (skin.window_text_width(label, LABEL_SIZE) + key + 2.0 * BUTTON_PAD).ceil()
}

/// Desenha um botão em `rect` (px lógicos): rótulo e, se houver, o atalho num keycap próprio.
#[allow(clippy::too_many_arguments)] // alvo, fonte, geometria, textos, estilo e escala
pub(crate) fn draw_button(
    pix: &mut Pixmap,
    skin: &Skin,
    rect: (f32, f32, f32, f32),
    label: &str,
    key: Option<&str>,
    style: &ButtonStyle,
    s: f32,
) {
    let (x, y, w, h) = rect;
    let a = style.opacity;
    if let Some(fill) = style.fill {
        fill_round(pix, rect, BUTTON_RADIUS, fill, a, s);
    }
    if let Some(border) = style.border {
        stroke_round(
            pix,
            (x + 0.5, y + 0.5, w - 1.0, h - 1.0),
            BUTTON_RADIUS,
            border,
            a,
            1.0,
            s,
        );
    }
    let label_w = skin.window_text_width(label, LABEL_SIZE);
    let content = button_width(skin, label, key) - 2.0 * BUTTON_PAD;
    let start = x + ((w - content) / 2.0).max(4.0);
    text(
        pix,
        skin,
        label,
        (start, y + h / 2.0 + 4.5),
        LABEL_SIZE,
        style.text,
        a,
        (w - 8.0).max(0.0),
        s,
    );
    if let Some(key) = key {
        keycap(
            pix,
            skin,
            key,
            (start + label_w + KEY_GAP, y + h / 2.0),
            style.key_text,
            a,
            s,
        );
    }
}

/// Uma tecla desenhada, com o meio em `at.1`; devolve a largura.
pub(crate) fn keycap(
    pix: &mut Pixmap,
    skin: &Skin,
    key: &str,
    at: (f32, f32),
    color: Rgba,
    alpha: f32,
    s: f32,
) -> f32 {
    let (x, cy) = at;
    let w = key_width(skin, key);
    stroke_round(
        pix,
        (x, cy - 9.0, w, 18.0),
        4.0,
        color,
        0.35 * alpha,
        1.0,
        s,
    );
    let text_w = skin.window_text_width(key, KEY_SIZE);
    text(
        pix,
        skin,
        key,
        (x + (w - text_w) / 2.0, cy + 4.0),
        KEY_SIZE,
        color,
        alpha,
        w,
        s,
    );
    w
}

// ------------------------------------------------------------------------------ primitivas

pub(crate) fn paint(rgba: Rgba, alpha: f32) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color(Color::from_rgba8(
        rgba.r,
        rgba.g,
        rgba.b,
        (alpha * f32::from(rgba.a)).round() as u8,
    ));
    paint.anti_alias = true;
    paint
}

pub(crate) fn rounded(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    let r = r.min(w / 2.0).min(h / 2.0);
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.quad_to(x + w, y, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.quad_to(x + w, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.quad_to(x, y + h, x, y + h - r);
    pb.line_to(x, y + r);
    pb.quad_to(x, y, x + r, y);
    pb.close();
    pb.finish()
}

/// Texto numa linha: `at` é (x, linha de base), em px lógicos.
#[allow(clippy::too_many_arguments)] // os mesmos de `Skin::window_text`, mais a escala
pub(crate) fn text(
    pix: &mut Pixmap,
    skin: &Skin,
    value: &str,
    at: (f32, f32),
    size: f32,
    rgba: Rgba,
    alpha: f32,
    max_width: f32,
    s: f32,
) -> f32 {
    skin.window_text(
        &mut pix.as_mut(),
        value,
        at.0 * s,
        at.1 * s,
        size * s,
        rgba.rgb(),
        alpha * f32::from(rgba.a) / 255.0,
        max_width * s,
    ) / s
}

/// Painel que ocupa a superfície inteira (`w`×`h`, em unidades lógicas), no jeito do tema: a
/// sombra dura (`window.shadow`, o painel encolhe para ela caber), o fundo na opacidade do tema
/// e a borda na largura do tema.
/// Espaço que a sombra dura do tema ocupa à direita e embaixo do painel (o painel começa sempre
/// em `(0, 0)`; deslocamentos negativos contam como zero).
pub(crate) fn shadow_room(tokens: &WindowTokens) -> (f32, f32) {
    if tokens.shadow.is_visible() {
        (tokens.shadow.x.max(0.0), tokens.shadow.y.max(0.0))
    } else {
        (0.0, 0.0)
    }
}

pub(crate) fn panel(pix: &mut Pixmap, w: f32, h: f32, tokens: &WindowTokens, radius: f32, s: f32) {
    let shadow = &tokens.shadow;
    let (dx, dy) = shadow_room(tokens);
    let (x, y) = (0.0, 0.0);
    let (pw, ph) = ((w - dx).max(1.0), (h - dy).max(1.0));
    if let Some(color) = shadow.color.get(0).filter(|_| shadow.is_visible()) {
        fill_round(pix, (x + dx, y + dy, pw, ph), radius, *color, 1.0, s);
    }
    // Fundo e borda no mesmo contorno, recuado meia borda: nada do fundo passa da borda.
    let bw = tokens.border_width;
    let half = bw / 2.0;
    let inner = (x + half, y + half, pw - bw, ph - bw);
    fill_round(pix, inner, radius, tokens.background, tokens.opacity, s);
    if bw > 0.0 {
        stroke_round(pix, inner, radius, tokens.border, 1.0, bw, s);
    }
}

pub(crate) fn fill_round(
    pix: &mut Pixmap,
    rect: (f32, f32, f32, f32),
    radius: f32,
    rgba: Rgba,
    alpha: f32,
    s: f32,
) {
    let (x, y, w, h) = rect;
    if let Some(path) = rounded(x * s, y * s, w * s, h * s, radius * s) {
        pix.fill_path(
            &path,
            &paint(rgba, alpha),
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
}

pub(crate) fn stroke_round(
    pix: &mut Pixmap,
    rect: (f32, f32, f32, f32),
    radius: f32,
    rgba: Rgba,
    alpha: f32,
    width: f32,
    s: f32,
) {
    let (x, y, w, h) = rect;
    if let Some(path) = rounded(x * s, y * s, w * s, h * s, radius * s) {
        let stroke = Stroke {
            width: width * s,
            ..Stroke::default()
        };
        pix.stroke_path(
            &path,
            &paint(rgba, alpha),
            &stroke,
            Transform::identity(),
            None,
        );
    }
}

/// Retângulo cheio em pixels inteiros: linhas finas, barras e o cursor.
pub(crate) fn fill_rect(
    pix: &mut Pixmap,
    rect: (f32, f32, f32, f32),
    rgba: Rgba,
    alpha: f32,
    s: f32,
) {
    let (x, y, w, h) = rect;
    if let Some(rect) = tiny_skia::Rect::from_xywh(
        (x * s).round(),
        (y * s).round(),
        (w * s).round().max(1.0),
        (h * s).round().max(1.0),
    ) {
        pix.fill_rect(rect, &paint(rgba, alpha), Transform::identity(), None);
    }
}

/// Campo de texto de 36 px; o foco ganha a borda de destaque.
pub(crate) fn field(
    pix: &mut Pixmap,
    t: &WindowTokens,
    rect: (f32, f32, f32, f32),
    focused: bool,
    s: f32,
) {
    let radius = t.radius * (2.0 / 3.0);
    fill_round(pix, rect, radius, t.field, 1.0, s);
    let (x, y, w, h) = rect;
    let (color, width) = if focused {
        (t.highlight, 2.0)
    } else {
        (t.border, 1.0)
    };
    stroke_round(pix, (x, y + 0.5, w, h - 1.0), radius, color, 1.0, width, s);
}

/// Barra de rolagem de 3 px na faixa `(x, topo, altura)`; nada se tudo já cabe.
pub(crate) fn scrollbar(
    pix: &mut Pixmap,
    track: (f32, f32, f32),
    total: usize,
    visible: usize,
    first: usize,
    color: Rgba,
    s: f32,
) {
    if total <= visible || total == 0 {
        return;
    }
    let (x, top, height) = track;
    let thumb = (height * visible as f32 / total as f32).max(16.0);
    let at = (height - thumb) * first as f32 / (total - visible) as f32;
    fill_round(pix, (x, top + at, 3.0, thumb), 1.5, color, 0.4, s);
}

/// Desenha o ícone vetorial de microfone centrado em `center` (px lógicos), ~16×16 px.
pub(crate) fn draw_mic_icon(pix: &mut Pixmap, center: (f32, f32), color: Rgba, alpha: f32, s: f32) {
    let (cx, cy) = center;
    let id = Transform::identity();
    // Cápsula do microfone (5×8 px arredondada).
    fill_round(pix, (cx - 2.5, cy - 6.5, 5.0, 8.0), 2.5, color, alpha, s);
    let stroke = Stroke {
        width: 1.5 * s,
        line_cap: LineCap::Round,
        ..Stroke::default()
    };
    let p = paint(color, alpha);
    // Arco em U ao redor da base da cápsula.
    let mut arc = PathBuilder::new();
    arc.move_to((cx - 4.8) * s, (cy - 1.0) * s);
    arc.cubic_to(
        (cx - 4.8) * s,
        (cy + 4.4) * s,
        (cx + 4.8) * s,
        (cy + 4.4) * s,
        (cx + 4.8) * s,
        (cy - 1.0) * s,
    );
    if let Some(path) = arc.finish() {
        pix.stroke_path(&path, &p, &stroke, id, None);
    }
    // Haste vertical e base horizontal.
    let mut stand = PathBuilder::new();
    stand.move_to(cx * s, (cy + 3.2) * s);
    stand.line_to(cx * s, (cy + 6.5) * s);
    stand.move_to((cx - 3.0) * s, (cy + 6.5) * s);
    stand.line_to((cx + 3.0) * s, (cy + 6.5) * s);
    if let Some(path) = stand.finish() {
        pix.stroke_path(&path, &p, &stroke, id, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgb(pix: &Pixmap, x: u32, y: u32) -> [u8; 4] {
        let c = pix.pixel(x, y).expect("pixel").demultiply();
        [c.red(), c.green(), c.blue(), c.alpha()]
    }

    #[test]
    fn panel_wears_the_theme_hard_shadow_border_and_opacity() {
        let catalog = toolbox_radial::builtin_catalog();
        let memphis = catalog.resolve("memphis").expect("tema").window;
        let mut pix = Pixmap::new(200, 120).expect("pix");
        panel(&mut pix, 200.0, 120.0, &memphis, 12.0, 1.0);
        let shadow = memphis.shadow.color.get(0).expect("cor").rgb();
        // A sombra aparece na faixa de baixo, fora do painel encolhido.
        let below = rgb(&pix, 100, 117);
        assert_eq!(&below[..3], &shadow);
        // O meio é o fundo, opaco (opacidade 1 no Memphis).
        let mid = rgb(&pix, 100, 60);
        assert_eq!(&mid[..3], &memphis.background.rgb());
        assert_eq!(mid[3], 255);
        // A borda grossa (3) é da cor da borda do tema.
        assert_eq!(&rgb(&pix, 100, 1)[..3], &memphis.border.rgb());

        // Sem sombra no tema: o painel ocupa tudo, com a opacidade de antes.
        let base = toolbox_core::Theme::toolbox().window;
        let mut pix = Pixmap::new(200, 120).expect("pix");
        panel(&mut pix, 200.0, 120.0, &base, 12.0, 1.0);
        let corner_free = rgb(&pix, 100, 118);
        assert_eq!(corner_free[3], (0.97_f32 * 255.0).round() as u8);
    }
}
